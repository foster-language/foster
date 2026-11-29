//! Write-through scalar fields of fresh, nonescaping, proven-unique records.
//! Ownership uniqueness alone does not rule out borrowed field aliases.
use super::*;

#[cfg(test)]
thread_local! { static DISABLED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) }; }

pub(super) fn enabled() -> bool {
    #[cfg(test)]
    if DISABLED.get() {
        return false;
    }
    true
}

#[cfg(test)]
pub(super) fn without<T>(action: impl FnOnce() -> T) -> T {
    struct Reset(bool);
    impl Drop for Reset {
        fn drop(&mut self) {
            DISABLED.set(self.0);
        }
    }
    let _reset = Reset(DISABLED.replace(true));
    action()
}

pub(super) fn private_values(
    f: &NativeFunction,
    unique: &super::uniqueness::Plan,
    backend: &NativeBackend<'_>,
) -> HashSet<ir::Value> {
    use ir::{Instruction as I, PortableInstruction as P};
    let body = &f.ir;
    if !backend.ownership_optimization
        || !enabled()
        || body.blocks.len() > 128
        || body
            .blocks
            .iter()
            .map(|b| b.instructions.len())
            .sum::<usize>()
            > 2048
    {
        return HashSet::new();
    }
    let concrete = |v| match body.value_type(v) {
        NativeType::Object(layout) => {
            matches!(backend.ir.layouts.get(layout).kind,
            LayoutKind::Record { record, .. } if !backend.ir.program.metadata.records[&record].interface)
                && !backend.ir.contract_views.contains_key(&layout)
        }
        _ => false,
    };
    let nodes = body
        .parameters
        .iter()
        .chain(&body.entry_seeds)
        .copied()
        .chain(body.blocks.iter().flat_map(|b| {
            b.parameters
                .iter()
                .copied()
                .chain(b.instructions.iter().flat_map(|i| i.destinations()))
        }))
        .filter(|v| concrete(*v))
        .collect::<HashSet<_>>();
    if nodes.is_empty()
        || nodes.len() > 256
        || !body
            .blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .any(|e| matches!(e.instruction, I::Portable(P::MakeRecord { .. })))
    {
        return HashSet::new();
    }
    let mut links = HashMap::<ir::Value, Vec<ir::Value>>::new();
    let mut connect = |a, b| {
        if nodes.contains(&a) && nodes.contains(&b) && body.value_type(a) == body.value_type(b) {
            links.entry(a).or_default().push(b);
            links.entry(b).or_default().push(a);
            true
        } else {
            false
        }
    };
    let mut bad = body
        .parameters
        .iter()
        .chain(&body.entry_seeds)
        .copied()
        .filter(|v| nodes.contains(v))
        .collect::<HashSet<_>>();
    let addressable = super::optimization::addressable_homes(body);
    bad.extend(nodes.iter().copied().filter(|v| {
        body.values
            .hint(v.index())
            .is_some_and(|h| addressable.contains(&h) || f.mutable_parameter_homes.contains(&h))
    }));
    let mut fresh = HashSet::new();
    for (target, args) in std::iter::once((body.entry, body.entry_arguments.as_slice())).chain(
        body.blocks
            .iter()
            .flat_map(|b| super::optimization::edges(&b.terminator)),
    ) {
        for (p, a) in body.blocks[target.0 as usize].parameters.iter().zip(args) {
            if (nodes.contains(p) || nodes.contains(a)) && !connect(*p, *a) {
                bad.extend([*p, *a]);
            }
        }
    }
    let mut callees = HashMap::new();
    for (bi, block) in body.blocks.iter().enumerate() {
        for (ii, entry) in block.instructions.iter().enumerate() {
            let record_operands = entry
                .operands()
                .into_iter()
                .filter(|v| nodes.contains(v))
                .collect::<Vec<_>>();
            match &entry.instruction {
                I::Portable(P::MakeRecord { destination, .. }) => {
                    if f.ownership()[bi][ii].borrowed_result {
                        bad.insert(*destination);
                    } else {
                        fresh.insert(*destination);
                    }
                    bad.extend(record_operands);
                }
                I::Portable(
                    P::Move {
                        destination,
                        source,
                    }
                    | P::CopyOnWrite {
                        destination,
                        source,
                    }
                    | P::MoveOut {
                        destination,
                        source,
                        by_reference: false,
                    },
                ) => {
                    if (nodes.contains(destination) || nodes.contains(source))
                        && !connect(*destination, *source)
                    {
                        bad.extend([*destination, *source]);
                    }
                }
                I::Portable(P::Drop { .. }) => {}
                I::Portable(P::LoadField {
                    destination,
                    by_reference: false,
                    ..
                }) if !matches!(
                    body.value_type(*destination),
                    NativeType::Object(_) | NativeType::Opaque | NativeType::String
                ) => {}
                I::Portable(P::StoreField { source, .. })
                    if !matches!(
                        body.value_type(*source),
                        NativeType::Object(_) | NativeType::Opaque | NativeType::String
                    ) => {}
                I::Call {
                    destination,
                    function,
                    arguments,
                    ..
                } => {
                    let safe = (0..arguments.len()).find(|p| {
                        unique.calls.contains(&(bi, ii, *p))
                            && *callees.entry((*function, *p)).or_insert_with(|| {
                                backend.prepared_functions.iter().any(|f| {
                                    f.instance.ir_function == *function
                                        && super::unique_inlining::plan(f, *p, backend).is_some()
                                })
                            })
                    });
                    if let Some(p) = safe {
                        if !connect(*destination, arguments[p]) {
                            bad.extend([*destination, arguments[p]]);
                        }
                    } else {
                        bad.extend(record_operands);
                        bad.insert(*destination);
                    }
                }
                _ => {
                    bad.extend(record_operands);
                    bad.extend(
                        entry
                            .destinations()
                            .into_iter()
                            .filter(|v| nodes.contains(v)),
                    );
                }
            }
        }
    }
    // Every related definition and use must be private, even if COW later
    // reestablishes reference-count uniqueness after an earlier field borrow.
    let mut result = HashSet::new();
    let mut seen = HashSet::<ir::Value>::new();
    for node in nodes {
        if seen.contains(&node) {
            continue;
        }
        let mut component = HashSet::new();
        let mut pending = vec![node];
        while let Some(v) = pending.pop() {
            if component.insert(v) {
                pending.extend(links.get(&v).into_iter().flatten().copied());
            }
        }
        seen.extend(component.iter().copied());
        if component.iter().any(|v| fresh.contains(v)) && component.is_disjoint(&bad) {
            result.extend(component);
        }
    }
    result
}

pub(super) fn store(builder: &mut FunctionBuilder<'_>, object: ClifValue, value: ValueLayout) {
    if value.pointee.is_none()
        && value.kind != ScalarKind::Pointer
        && builder.promoted_records.contains(&object)
    {
        let inst = builder
            .func
            .layout
            .last_inst(builder.current_block().unwrap())
            .unwrap();
        builder.reference_facts.stores.insert(inst);
    }
}

#[cfg(test)]
#[path = "record_promotion_test.rs"]
mod tests;
