//! Conservative placement evidence for fresh owned results. No language-level
//! ownership decision is changed: only trivial, unobservable storage is removed.
use super::*;

#[derive(Clone, Copy)]
pub(super) struct FreshResult {
    pub layout: LayoutId,
    pub constructor: ir::Value,
    size: u32,
}

pub(super) fn fresh(function: &NativeFunction, layouts: NativeLayouts<'_>) -> Option<FreshResult> {
    let NativeType::Object(layout) = function.ir.signature.result else {
        return None;
    };
    if !matches!(
        function.logical_signature().result,
        ExecutableType::Record { .. }
    ) || layouts.cleanup_plan(layout).requires_complete_item()
    {
        return None;
    }
    let physical = layouts.physical.get(layout);
    let PhysicalKind::Record { fields, .. } = &physical.kind else {
        return None;
    };
    let LayoutKind::Record { record, .. } = layouts.logical.get(layout).kind else {
        return None;
    };
    if !layouts.metadata.records[&record].fields().iter().all(|f| {
        matches!(
            f.ty,
            ExecutableType::Unit
                | ExecutableType::Bool
                | ExecutableType::Integer
                | ExecutableType::Float
                | ExecutableType::CodePoint
                | ExecutableType::Byte
        )
    }) {
        return None;
    }
    if physical.size > 4096 || fields.iter().any(|f| f.value.pointee.is_some()) {
        return None;
    }
    let mut returns = function.ir.blocks.iter().filter_map(|b| {
        if let ir::Terminator::Return(v) = b.terminator {
            Some((b, v))
        } else {
            None
        }
    });
    let (block, returned) = returns.next()?;
    if returns.next().is_some() {
        return None;
    }
    let index = block.instructions.iter().position(|e| {
        matches!(&e.instruction,
        ir::Instruction::Portable(Instruction::MakeRecord { destination, fields: initialized, .. })
            if *destination == returned && initialized.len() == fields.len())
    })?;
    // Construction must be the last operation that can fail. No borrowed view,
    // incoming identity, deferred field, or post-construction user code is accepted.
    if block.instructions[index + 1..].iter().any(|e| {
        !matches!(e.instruction,
        ir::Instruction::Portable(Instruction::Drop { value })
            if !matches!(function.ir.value_type(value), NativeType::Object(_) | NativeType::String))
    }) {
        return None;
    }
    Some(FreshResult {
        layout,
        constructor: returned,
        size: physical.size,
    })
}

#[derive(Default)]
pub(super) struct Placement {
    pub calls: HashMap<ir::Value, FunctionId>,
    values: HashSet<ir::Value>,
    homes: HashSet<u16>,
}

impl Placement {
    pub fn analyze(function: &NativeFunction, fresh: &HashMap<FunctionId, FreshResult>) -> Self {
        let mut result = Self::default();
        let mut storage_bytes = 0u32;
        for block in &function.ir.blocks {
            for entry in &block.instructions {
                let ir::Instruction::Call {
                    destination,
                    function: target,
                    ..
                } = entry.instruction
                else {
                    continue;
                };
                if !fresh.contains_key(&target) {
                    continue;
                }
                if storage_bytes + fresh[&target].size > 16384 {
                    continue;
                }
                let mut aliases = HashSet::from([destination]);
                loop {
                    let size = aliases.len();
                    for e in &block.instructions {
                        if let ir::Instruction::Portable(Instruction::Move {
                            destination,
                            source,
                        }) = e.instruction
                            && aliases.contains(&source)
                        {
                            aliases.insert(destination);
                        }
                    }
                    if size == aliases.len() {
                        break;
                    }
                }
                // Every use must stay in this block; no call, reference, capture,
                // comparison, field store, return, or CFG edge can expose identity.
                let safe = function.ir.blocks.iter().all(|b| {
                    b.instructions.iter().all(|e| {
                        if !e.operands().iter().any(|v| aliases.contains(v)) {
                            return true;
                        }
                        std::ptr::eq(b, block)
                            && match &e.instruction {
                                ir::Instruction::Portable(Instruction::Move { source, .. }) => {
                                    aliases.contains(source)
                                }
                                ir::Instruction::Portable(Instruction::LoadField {
                                    object,
                                    by_reference: false,
                                    ..
                                }) => aliases.contains(object),
                                ir::Instruction::Portable(Instruction::Drop { value }) => {
                                    aliases.contains(value)
                                }
                                _ => false,
                            }
                    }) && match &b.terminator {
                        ir::Terminator::Return(v) => !aliases.contains(v),
                        ir::Terminator::Jump { arguments, .. } => {
                            !arguments.iter().any(|v| aliases.contains(v))
                        }
                        ir::Terminator::Branch {
                            condition,
                            then_arguments,
                            else_arguments,
                            ..
                        } => {
                            !aliases.contains(condition)
                                && !then_arguments
                                    .iter()
                                    .chain(else_arguments)
                                    .any(|v| aliases.contains(v))
                        }
                        ir::Terminator::Unreachable => true,
                    }
                });
                if !safe {
                    continue;
                }
                let homes = aliases
                    .iter()
                    .filter_map(|v| function.ir.values.hint(v.index()))
                    .collect::<HashSet<_>>();
                // A home must never contain a different managed identity. Null
                // entry seeds are harmless; all real managed definitions count.
                if function
                    .ir
                    .parameters
                    .iter()
                    .chain(function.ir.blocks.iter().flat_map(|b| b.parameters.iter()))
                    .copied()
                    .chain(
                        function
                            .ir
                            .blocks
                            .iter()
                            .flat_map(|b| b.instructions.iter().flat_map(|e| e.destinations())),
                    )
                    .any(|v| {
                        !aliases.contains(&v)
                            && matches!(
                                function.ir.value_type(v),
                                NativeType::Object(_) | NativeType::String
                            )
                            && function
                                .ir
                                .values
                                .hint(v.index())
                                .is_some_and(|h| homes.contains(&h))
                    })
                {
                    continue;
                }
                result.calls.insert(destination, target);
                result.values.extend(aliases);
                result.homes.extend(homes);
                // Each site has a distinct fixed slot, including in loops.
                storage_bytes += fresh[&target].size;
            }
        }
        result
    }

    pub fn omit_trivial_storage(&self, effects: &OwnershipEffects) -> OwnershipEffects {
        omit_trivial_storage(effects, &self.values, &self.homes)
    }

    pub fn is_stack(&self, value: ir::Value) -> bool {
        self.values.contains(&value)
    }
}

/// Shared physical elision mechanics; each placement analysis supplies its own
/// proof that these identities have no observable cleanup or escaped storage.
pub(super) fn omit_trivial_storage(
    effects: &OwnershipEffects,
    values: &HashSet<ir::Value>,
    homes: &HashSet<u16>,
) -> OwnershipEffects {
    let mut effects = effects.clone();
    let retained = |r: &Release| !match r.source {
        OwnershipSource::Value(v) => values.contains(&v),
        OwnershipSource::Home(h) => homes.contains(&h),
    };
    effects.failure.releases.retain(retained);
    effects.failure_after_result.releases.retain(retained);
    effects.overwrites.retain(retained);
    effects.release = effects.release.filter(retained);
    if effects
        .retain_source
        .is_some_and(|(v, _)| values.contains(&v))
    {
        effects.retain_source = None;
    }
    effects
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn result_storage_rejects_observable_and_escaping_storage() {
        let prefix = "type Pair { left: Int, right: Int }\nfunc make(value: Int) -> Pair { Pair { left: value, right: value + 1 } }\n";
        for (name, source, expected) in [
            (
                "read",
                "func main() -> Int { let pair = make(20)\npair.left + pair.right + 1 }",
                1,
            ),
            (
                "borrow",
                "func main() -> Int { let pair = make(20)\nlet view = & pair\nview.left + view.right + 1 }",
                0,
            ),
            ("return", "func main() -> Pair { make(20) }", 0),
            (
                "argument",
                "func take(pair: Pair) -> Int { pair.left + pair.right + 1 }\nfunc main() -> Int { take(make(20)) }",
                0,
            ),
            (
                "nested",
                "type Outer { pair: Pair }\nfunc main() -> Int { let outer = Outer { pair: make(20) }\nouter.pair.left + outer.pair.right + 1 }",
                0,
            ),
            (
                "edge",
                "func main() -> Int { let pair = make(20)\nlet index = 0\nwhile index < 1 { index = index + 1 }\npair.left + pair.right + 1 }",
                0,
            ),
            (
                "replacement",
                "func main() -> Int { let pair = make(20)\npair = make(21)\npair.left + pair.right - 1 }",
                0,
            ),
        ] {
            let compilation = crate::compile(&format!("{prefix}{source}")).unwrap();
            let prepared =
                prepare_with_options(&compilation, CompileOptions { optimize: false }).unwrap();
            let layouts = NativeLayouts {
                metadata: &prepared.program.metadata,
                logical: &prepared.layouts,
                physical: &prepared.physical_layouts,
            };
            let fresh = prepared
                .functions
                .iter()
                .filter_map(|f| super::fresh(f, layouts).map(|p| (f.instance.ir_function, p)))
                .collect();
            let main = prepared
                .functions
                .iter()
                .find(|f| f.ir.name == "main")
                .unwrap();
            assert_eq!(
                Placement::analyze(main, &fresh).calls.len(),
                expected,
                "{name}: {}",
                prepared.emit_ir()
            );
        }
    }

    #[test]
    fn fresh_result_proof_excludes_original_items_and_nontrivial_cleanup() {
        for source in [
            "type Item { value: Int }\nfunc make(item: Item) -> Item { move item }\nfunc main() -> Int { make(Item { value: 42 }).value }",
            "type Item { value: Int }\nfunc make(item: &Item) -> &[item] Item { & item }\nfunc main() -> Int { let item = Item { value: 42 }\nmake(item).value }",
            "type Item { value: Int }\nimpl Item { func deinit() -> () { assert(self.value == 42) } }\nfunc make() -> Item { Item { value: 42 } }\nfunc main() -> Int { make().value }",
            "import core.string.String\ntype Item { value: Int, text: String }\nfunc make() -> Item { Item { value: 42, text: \"owned\" } }\nfunc main() -> Int { make().value }",
            "type Item { value: Int }\nfunc make() -> Item { let item = Item { value: ?? }\nitem.value = 42\nmove item }\nfunc main() -> Int { make().value }",
        ] {
            let compilation = crate::compile(source).unwrap();
            let prepared =
                prepare_with_options(&compilation, CompileOptions { optimize: false }).unwrap();
            let layouts = NativeLayouts {
                metadata: &prepared.program.metadata,
                logical: &prepared.layouts,
                physical: &prepared.physical_layouts,
            };
            let make = prepared
                .functions
                .iter()
                .find(|f| f.ir.name == "make")
                .unwrap();
            assert!(
                super::fresh(make, layouts).is_none(),
                "{}",
                prepared.emit_ir()
            );
        }
    }
}
