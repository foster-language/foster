//! Inline a unique owned record's scalar updates without changing its token.
//! Failure exits release the callee's owner before the caller's remaining owners.
use super::*;

pub(super) const MAX_SITES: usize = 16;

pub(super) struct Plan {
    pub(super) root: ir::Value,
    pub(super) aliases: HashSet<ir::Value>,
    pub(super) ownership: Vec<Vec<OwnershipEffects>>,
    pub(super) copies: HashSet<(usize, usize)>,
    pub(super) drops: HashSet<(usize, usize)>,
}

fn scalar(ty: NativeType) -> bool {
    matches!(
        ty,
        NativeType::Unit
            | NativeType::Bool
            | NativeType::Int
            | NativeType::Float
            | NativeType::Byte
            | NativeType::CodePoint
    )
}

pub(super) fn plan(
    f: &NativeFunction,
    parameter: usize,
    backend: &NativeBackend<'_>,
) -> Option<Plan> {
    use ir::{Instruction as I, PortableInstruction as P};
    let body = &f.ir;
    if !super::callable_specialization::borrowed_inlineable(f)
        || !body.captures.is_empty()
        || body.parameters.len() != f.logical_signature().parameters.len()
        || f.logical_signature().parameters.get(parameter)?.mode != ParameterMode::Consume
        || !super::optimization::addressable_homes(body).is_empty()
    {
        return None;
    }
    let root = *body.parameters.get(parameter)?;
    let NativeType::Object(layout) = body.value_type(root) else {
        return None;
    };
    let LayoutKind::Record { record, .. } = backend.ir.layouts.get(layout).kind else {
        return None;
    };
    if body.signature.result != body.value_type(root)
        || backend.ir.program.metadata.records[&record].interface
        || backend.ir.contract_views.contains_key(&layout)
        || body
            .parameters
            .iter()
            .enumerate()
            .any(|(i, v)| i != parameter && !scalar(body.value_type(*v)))
    {
        return None;
    }
    let rc = super::rc_elision::extended_plan(f);
    let unique = super::uniqueness::plan_with_entry(
        f,
        backend.ir.layouts,
        &rc,
        backend.uniqueness_summaries,
        Some(parameter),
    );
    let mut aliases = HashSet::from([root]);
    let mut edges = vec![(body.entry, body.entry_arguments.as_slice())];
    for block in &body.blocks {
        match &block.terminator {
            ir::Terminator::Jump { target, arguments } => edges.push((*target, arguments)),
            ir::Terminator::Branch {
                then_target,
                then_arguments,
                else_target,
                else_arguments,
                ..
            } => {
                edges.push((*then_target, then_arguments));
                edges.push((*else_target, else_arguments));
            }
            _ => {}
        }
    }
    for _ in 0..32 {
        let before = aliases.len();
        for (target, args) in &edges {
            for (arg, param) in args.iter().zip(&body.blocks[target.0 as usize].parameters) {
                if aliases.contains(arg) {
                    aliases.insert(*param);
                }
            }
        }
        for entry in body.blocks.iter().flat_map(|b| &b.instructions) {
            if let I::Portable(
                P::Move {
                    source,
                    destination,
                }
                | P::MoveOut {
                    source,
                    destination,
                    by_reference: false,
                }
                | P::CopyOnWrite {
                    source,
                    destination,
                },
            ) = entry.instruction
                && aliases.contains(&source)
            {
                aliases.insert(destination);
            }
        }
        if before == aliases.len() {
            break;
        }
    }
    if aliases
        .iter()
        .any(|v| body.value_type(*v) != NativeType::Object(layout))
        || edges.iter().any(|(target, args)| {
            args.iter()
                .zip(&body.blocks[target.0 as usize].parameters)
                .any(|(arg, param)| aliases.contains(arg) != aliases.contains(param))
        })
        || body
            .blocks
            .iter()
            .any(|b| matches!(b.terminator, ir::Terminator::Return(v) if !aliases.contains(&v)))
    {
        return None;
    }

    let mut ownership = f.ownership().to_vec();
    let mut drops = HashSet::new();
    let mut available = body
        .parameters
        .iter()
        .chain(&body.entry_seeds)
        .copied()
        .collect::<HashSet<_>>();
    for (bi, block) in body.blocks.iter().enumerate() {
        available.extend(&block.parameters);
        for (ii, entry) in block.instructions.iter().enumerate() {
            if entry.operands().iter().any(|v| !available.contains(v)) {
                return None;
            }
            available.extend(entry.destinations());
            let effects = &mut ownership[bi][ii];
            rc.apply(bi, ii, effects);
            if rc.release_elided(bi, ii) {
                drops.insert((bi, ii));
            }
            let pod = entry
                .operands()
                .into_iter()
                .chain(entry.destinations())
                .all(|v| scalar(body.value_type(v)));
            let allowed = match &entry.instruction {
                I::Constant { .. }
                | I::Unary { .. }
                | I::Binary { .. }
                | I::IntegerExtend { .. } => pod,
                I::RuntimeCall { helper, .. } => *helper == abi::CANCELLATION_POINT && pod,
                I::Call { function, .. } => {
                    pod && backend.prepared_functions.iter().any(|callee| {
                        callee.instance.ir_function == *function
                            && super::callable_specialization::inlineable(callee)
                    })
                }
                I::Portable(P::LoadField {
                    object,
                    destination,
                    by_reference: false,
                    ..
                }) => aliases.contains(object) && scalar(body.value_type(*destination)),
                I::Portable(P::StoreField { object, source, .. }) => {
                    aliases.contains(object) && scalar(body.value_type(*source))
                }
                I::Portable(P::CopyOnWrite {
                    source,
                    destination,
                }) => {
                    if !unique.copies.contains(&(bi, ii)) || effects.replacement != Some(*source) {
                        return None;
                    }
                    effects.replacement = None;
                    aliases.contains(source) && aliases.contains(destination)
                }
                I::Portable(P::MoveOut {
                    source,
                    destination,
                    by_reference: false,
                }) => {
                    if aliases.contains(source) {
                        if effects.transfers.as_slice() != [*source] {
                            return None;
                        }
                        effects.transfers.clear();
                    }
                    pod || (aliases.contains(source) && aliases.contains(destination))
                }
                I::Portable(P::Move {
                    source,
                    destination,
                }) => {
                    pod || (aliases.contains(source)
                        && aliases.contains(destination)
                        && rc.retain_elided(bi, ii))
                }
                I::Portable(P::Drop { .. }) => !effects.has_normal_actions(),
                _ => false,
            };
            // No other owner, publication, replacement, managed store or cleanup
            // temporary can be hidden by this expansion. MoveOut is infallible
            // and transfers the one token before its result is registered.
            if !allowed
                || effects.borrowed_result
                || effects.has_normal_actions()
                || !effects.dispatch_failure.releases.is_empty()
                || !effects.failure_after_result.releases.is_empty()
                || effects.failure.releases.len() > 1
                || effects.failure.releases.iter().any(|r| {
                    r.layout != layout
                        || !matches!(r.source, OwnershipSource::Value(v) if aliases.contains(&v))
                })
                || (effects.failure.releases.is_empty()
                    && !matches!(
                        entry.instruction,
                        I::Portable(P::MoveOut {
                            by_reference: false,
                            ..
                        })
                    ))
            {
                return None;
            }
        }
    }
    Some(Plan {
        root,
        aliases,
        ownership,
        copies: unique.copies,
        drops,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets(
        physical: &super::super::physical::PhysicalProgram,
        id: FunctionId,
    ) -> HashSet<FuncId> {
        let id = id.into_raw().into_u32();
        physical
            .functions
            .iter()
            .filter(|f| {
                let name = physical
                    .module
                    .declarations()
                    .get_function_decl(f.id)
                    .name
                    .as_deref()
                    .unwrap_or("");
                name == format!("foster_body_{id}")
                    || name == format!("foster_region_{id}")
                    || name.starts_with(&format!("foster_unique_{id}_"))
                    || name.starts_with(&format!("foster_unique_region_{id}_"))
            })
            .map(|f| f.id)
            .collect()
    }

    #[test]
    fn unique_inlining_selects_updates_and_keeps_alias_callback_and_growth_fallbacks() {
        let c = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/native_unique_inlining.fos"
        ))
        .unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let physical = p.physical_ir().unwrap();
        for (name, outlined) in [
            ("update", false),
            ("aliased", true),
            ("callback", true),
            ("managed", true),
            ("looped", true),
            ("wide", true),
            ("indirect", true),
        ] {
            let f = p.functions.iter().find(|f| f.ir.name == name).unwrap();
            let targets = targets(&physical, f.instance.ir_function);
            assert!(!targets.is_empty());
            let main = p.functions.iter().find(|f| f.ir.name == "main").unwrap();
            let id = main.instance.ir_function.into_raw().into_u32();
            let caller_names = [format!("foster_body_{id}"), format!("foster_region_{id}")];
            let called = physical
                .functions
                .iter()
                .filter(|f| {
                    physical
                        .module
                        .declarations()
                        .get_function_decl(f.id)
                        .name
                        .as_ref()
                        .is_some_and(|n| caller_names.contains(n))
                })
                .any(|f| {
                    f.body
                        .layout
                        .blocks()
                        .flat_map(|b| f.body.layout.block_insts(b))
                        .any(|i| {
                            super::super::function_summaries::target(&f.body, i)
                                .is_some_and(|id| targets.contains(&id))
                        })
                });
            assert_eq!(called, outlined, "{name}");
        }
        assert_eq!(vm::run(&c).unwrap(), vm::Value::Integer(42));
    }

    #[test]
    fn unique_inlining_bounds_sites_and_supports_nonfirst_owned_parameters() {
        let mut source = String::from(
            "type Item { value: Int, text: String }\nfunc update(extra: Int, item: Item) -> Item { item.value = item.value + extra\nmove item }\nfunc main() -> Int { let item = Item { value: 22, text: \"owned\" }\n",
        );
        for _ in 0..20 {
            source.push_str("item = update(1, move item)\n");
        }
        source.push_str("item.value }\n");
        let c = crate::compile(&source).unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let physical = p.physical_ir().unwrap();
        let update = p.functions.iter().find(|f| f.ir.name == "update").unwrap();
        let targets = targets(&physical, update.instance.ir_function);
        let main = p.functions.iter().find(|f| f.ir.name == "main").unwrap();
        let name = format!(
            "foster_body_{}",
            main.instance.ir_function.into_raw().into_u32()
        );
        let main = physical
            .functions
            .iter()
            .find(|f| {
                physical
                    .module
                    .declarations()
                    .get_function_decl(f.id)
                    .name
                    .as_deref()
                    == Some(&name)
            })
            .unwrap();
        let count = main
            .body
            .layout
            .blocks()
            .flat_map(|b| main.body.layout.block_insts(b))
            .filter(|i| {
                super::super::function_summaries::target(&main.body, *i)
                    .is_some_and(|id| targets.contains(&id))
            })
            .count();
        assert_eq!(count, 20 - MAX_SITES);
        assert_eq!(vm::run(&c).unwrap(), vm::Value::Integer(42));
    }
}
