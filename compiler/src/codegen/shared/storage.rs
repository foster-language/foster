//! Retain original item shapes and reference operands before either backend consumes SSA.
use super::SharedProgram;
use crate::codegen::{
    ir::{self, PortableInstruction as Instruction},
    types::ExecutableType,
};
use crate::error::FosterError;

pub(super) fn preserve(shared: &mut SharedProgram) -> Result<(), FosterError> {
    preserve_scheduled::<true>(shared)
}

fn preserve_scheduled<const INCREMENTAL: bool>(
    shared: &mut SharedProgram,
) -> Result<(), FosterError> {
    use crate::codegen::flow::{Site, ValueFact};
    let mut program = shared.program().clone();
    let mut schemas = shared.schemas().clone();
    let mut facts = shared.all_facts().clone();
    let mut dirty = program
        .bodies
        .keys()
        .copied()
        .collect::<std::collections::HashSet<_>>();
    for _ in 0..=schemas.len() {
        crate::compiler::profile::count("shared.refinement_rounds");
        let mut changed = false;
        let mut changed_schemas = std::collections::HashSet::new();
        for (id, body) in &program.bodies {
            if INCREMENTAL && !dirty.contains(id) {
                continue;
            }
            crate::compiler::profile::count("shared.refinement_function");
            let returned = body
                .blocks
                .iter()
                .enumerate()
                .filter_map(|(block, body)| {
                    let ir::Terminator::Return(value) = body.terminator else {
                        return None;
                    };
                    match facts[id].at(
                        Site {
                            block: ir::Block(block as u32),
                            instruction: body.instructions.len(),
                        },
                        value,
                    ) {
                        ValueFact::Known(ty) => {
                            Some(result_type(ty, schemas[id].returns_reference))
                        }
                        ValueFact::Unreachable => None,
                        ValueFact::Unavailable | ValueFact::NotAnOperand => {
                            Some(ExecutableType::Unknown)
                        }
                    }
                })
                .collect::<Vec<_>>();
            let retained = returned
                .first()
                .filter(|first| single_item_shape(first) && returned.iter().all(|ty| ty == *first));
            let result = retained.unwrap_or(&program.functions[id].result_type);
            if schemas[id].result_type != *result {
                schemas.get_mut(id).unwrap().result_type = result.clone();
                changed_schemas.insert(*id);
                changed = true;
            }
        }
        let mut replacements = Vec::new();
        let mut affected = std::collections::HashSet::new();
        let changed_slots = program
            .metadata
            .dispatch
            .iter()
            .filter_map(|((_, slot), function)| changed_schemas.contains(function).then_some(*slot))
            .collect::<std::collections::HashSet<_>>();
        for (id, body) in &program.bodies {
            let refine_body = !INCREMENTAL || dirty.contains(id);
            for (block_index, block) in body.blocks.iter().enumerate() {
                for (index, entry) in block.instructions.iter().enumerate() {
                    let site = Site {
                        block: ir::Block(block_index as u32),
                        instruction: index,
                    };
                    if !facts[id].reachable(site) {
                        continue;
                    }
                    let ir::Instruction::Portable(instruction) = &entry.instruction else {
                        continue;
                    };
                    let depends = match instruction {
                        Instruction::Call { function, .. }
                        | Instruction::CallMethod { function, .. }
                        | Instruction::CallClosure { function, .. }
                        | Instruction::MakeClosure { function, .. }
                        | Instruction::RemoteCall { function, .. } => {
                            changed_schemas.contains(function)
                        }
                        Instruction::CallContractMethod { slot, .. } => {
                            changed_slots.contains(slot)
                        }
                        _ => false,
                    };
                    if depends {
                        affected.insert(*id);
                    }
                    // Result-schema changes still invalidate every reachable caller,
                    // including closure, remote and contract calls. Annotation
                    // refinement itself only depends on this body's flow facts.
                    if !refine_body
                        || !matches!(
                            instruction,
                            Instruction::MakeWholeReference { .. }
                                | Instruction::MakeFieldReference { .. }
                                | Instruction::MakeReference { .. }
                                | Instruction::Call { .. }
                                | Instruction::CallClosure { .. }
                                | Instruction::CallMethod { .. }
                        )
                    {
                        continue;
                    }
                    let mut replacement = instruction.clone();
                    let mut edited = false;
                    let mut requires_flow = true;
                    match &mut replacement {
                        Instruction::MakeWholeReference {
                            pointee_type,
                            object,
                            ..
                        } => {
                            if let ValueFact::Known(ty) = facts[id].at(site, *object) {
                                let ty = match ty {
                                    ExecutableType::Reference(value) => value.as_ref(),
                                    ty => ty,
                                };
                                if !matches!(ty, ExecutableType::Unknown | ExecutableType::Erased)
                                    && *pointee_type != *ty
                                {
                                    *pointee_type = ty.clone();
                                    edited = true;
                                    // The transfer already returns Reference(inferred)
                                    // for a known pointee. An exact hint only replaces
                                    // its old validation bound, not its output/state.
                                    // Nested references and alternatives need the full
                                    // transfer's read/unwrapping rules, so stay conservative.
                                    requires_flow = matches!(
                                        ty,
                                        ExecutableType::Reference(_)
                                            | ExecutableType::Alternatives(_)
                                    );
                                }
                            }
                        }
                        Instruction::MakeFieldReference {
                            destination,
                            pointee_type,
                            ..
                        }
                        | Instruction::MakeReference {
                            destination,
                            pointee_type,
                            ..
                        } => {
                            let types = facts[id].value_types(*destination);
                            if let [ExecutableType::Reference(actual)] = types
                                && !matches!(
                                    actual.as_ref(),
                                    ExecutableType::Unknown | ExecutableType::Erased
                                )
                                && pointee_type != actual.as_ref()
                            {
                                *pointee_type = (**actual).clone();
                                edited = true;
                            }
                        }
                        Instruction::Call {
                            function,
                            specialization,
                            arguments,
                            ..
                        }
                        | Instruction::CallClosure {
                            function,
                            specialization,
                            arguments,
                            ..
                        } => {
                            let mut bindings = std::collections::BTreeMap::new();
                            for (parameter, argument) in
                                schemas[function].parameters.iter().zip(arguments)
                            {
                                if matches!(parameter.ty, ExecutableType::Reference(_))
                                    && let ValueFact::Known(actual) = facts[id].at(site, *argument)
                                {
                                    parameter.ty.infer_specialization(actual, &mut bindings);
                                }
                            }
                            let mut retained = specialization
                                .iter()
                                .cloned()
                                .collect::<std::collections::BTreeMap<_, _>>();
                            for (name, value) in bindings {
                                if !matches!(
                                    value,
                                    ExecutableType::Unknown | ExecutableType::Erased
                                ) {
                                    retained.insert(name, value);
                                }
                            }
                            let retained = retained.into();
                            if *specialization != retained {
                                *specialization = retained;
                                edited = true;
                            }
                        }
                        Instruction::CallMethod {
                            function,
                            specialization,
                            receiver,
                            arguments,
                            ..
                        } => {
                            let mut bindings = std::collections::BTreeMap::new();
                            for (parameter, argument) in schemas[function]
                                .parameters
                                .iter()
                                .zip(std::iter::once(&*receiver).chain(arguments.iter()))
                            {
                                if matches!(parameter.ty, ExecutableType::Reference(_))
                                    && let ValueFact::Known(actual) = facts[id].at(site, *argument)
                                {
                                    parameter.ty.infer_specialization(actual, &mut bindings);
                                }
                            }
                            let mut retained = specialization
                                .iter()
                                .cloned()
                                .collect::<std::collections::BTreeMap<_, _>>();
                            for (name, value) in bindings {
                                if !matches!(
                                    value,
                                    ExecutableType::Unknown | ExecutableType::Erased
                                ) {
                                    retained.insert(name, value);
                                }
                            }
                            let retained = retained.into();
                            if *specialization != retained {
                                *specialization = retained;
                                edited = true;
                            }
                        }
                        _ => {}
                    }
                    if edited {
                        replacements.push((*id, block_index, index, replacement, requires_flow));
                    }
                }
            }
        }
        changed |= !replacements.is_empty();
        if !changed {
            shared.program = program;
            shared.schemas = schemas;
            shared.facts = facts;
            return Ok(());
        }
        for (id, block, index, replacement, requires_flow) in replacements {
            if !INCREMENTAL || requires_flow {
                affected.insert(id);
            }
            std::sync::Arc::make_mut(&mut program)
                .bodies
                .get_mut(&id)
                .unwrap()
                .blocks[block]
                .instructions[index]
                .instruction = ir::Instruction::Portable(replacement);
        }
        // Only revised graphs and users of changed result evidence need new flow.
        for id in affected.iter().copied() {
            let body = &program.bodies[&id];
            super::places::validate_bindings(body, shared.write_bindings(id))?;
            let evidence = crate::compiler::profile::measure("shared.refine_flow", || {
                crate::compiler::profile::count("shared.refinement_flow_analysis");
                crate::codegen::flow::analyze(
                    &program.metadata,
                    &schemas,
                    &schemas[&id],
                    body,
                    shared.write_bindings(id),
                )
            })?;
            facts.insert(id, std::sync::Arc::new(evidence));
        }
        // Only rebuilt flow can change a body's return evidence or operand
        // annotations in the next round. Unchanged bodies stay at their fixed point.
        dirty = affected;
    }
    Err(FosterError::runtime(
        "shared storage evidence did not converge",
    ))
}

fn result_type(ty: &ExecutableType, borrowed: bool) -> ExecutableType {
    match ty {
        ExecutableType::Reference(value) if !borrowed => (**value).clone(),
        ExecutableType::Alternatives(values) => ExecutableType::alternatives(
            values
                .iter()
                .map(|value| result_type(value, borrowed))
                .collect(),
        ),
        _ => ty.clone(),
    }
}

fn single_item_shape(ty: &ExecutableType) -> bool {
    match ty {
        ExecutableType::Unknown
        | ExecutableType::Erased
        | ExecutableType::Alternatives(_)
        | ExecutableType::Intersection(_)
        | ExecutableType::AliasArguments { .. } => false,
        ExecutableType::Reference(value) => single_item_shape(value),
        _ => true,
    }
}

#[cfg(all(test, feature = "test-support"))]
mod tests {
    use super::*;
    use crate::codegen::flow::PointFacts;

    #[test]
    fn incremental_refinement_matches_full_scan_through_contract_calls_and_loans() {
        let source =
            include_str!("../../../../tests/fixtures/programs/shared_contract_storage.fos")
                .replace("func owned() -> View {", "func leaf() -> View {")
                + "\nfunc middle() -> View { leaf() }\nfunc owned() -> View { middle() }\n";
        let compilation = crate::compile(&source).unwrap();
        let mut initial = compilation.shared_program(false).unwrap().as_ref().clone();
        // Recreate the initial public result contracts, before concrete storage
        // evidence has propagated through the call chain.
        for (id, schema) in &mut initial.schemas {
            schema.result_type = initial.program.functions[id].result_type.clone();
        }
        initial.facts = initial
            .functions()
            .iter()
            .map(|(id, body)| {
                (
                    *id,
                    std::sync::Arc::new(
                        crate::codegen::flow::analyze(
                            initial.metadata(),
                            &initial.schemas,
                            &initial.schemas[id],
                            body,
                            initial.write_bindings(*id),
                        )
                        .unwrap(),
                    ),
                )
            })
            .collect();
        // Deliberately coarsen exact whole-reference hints. Their input facts
        // already prove the pointee, so strengthening these bounds must preserve
        // every flow state without requiring another transfer of the body.
        let mut hints = 0;
        for (id, body) in &mut std::sync::Arc::make_mut(&mut initial.program).bodies {
            for (block, body) in body.blocks.iter_mut().enumerate() {
                for (index, entry) in body.instructions.iter_mut().enumerate() {
                    if let ir::Instruction::Portable(Instruction::MakeWholeReference {
                        object,
                        pointee_type,
                        ..
                    }) = &mut entry.instruction
                        && let crate::codegen::flow::ValueFact::Known(ty) = initial.facts[id].at(
                            crate::codegen::flow::Site {
                                block: ir::Block(block as u32),
                                instruction: index,
                            },
                            *object,
                        )
                    {
                        let ty = match ty {
                            ExecutableType::Reference(inner) => inner.as_ref(),
                            ty => ty,
                        };
                        if !matches!(
                            ty,
                            ExecutableType::Unknown
                                | ExecutableType::Erased
                                | ExecutableType::Reference(_)
                                | ExecutableType::Alternatives(_)
                        ) {
                            *pointee_type = ExecutableType::Unknown;
                            hints += 1;
                        }
                    }
                }
            }
        }
        assert!(hints > 0);
        let mut incremental = initial.clone();
        let mut full = initial;
        let (result, scheduled) = crate::compiler::profile::collect_counters(|| {
            preserve_scheduled::<true>(&mut incremental)
        });
        result.unwrap();
        let (result, scanned) =
            crate::compiler::profile::collect_counters(|| preserve_scheduled::<false>(&mut full));
        result.unwrap();
        assert!(scheduled["shared.refinement_rounds"] >= 3);
        assert!(scheduled["shared.refinement_function"] < scanned["shared.refinement_function"]);
        assert!(
            scheduled["shared.refinement_flow_analysis"]
                < scanned["shared.refinement_flow_analysis"]
        );
        for (id, body) in incremental.functions() {
            assert_eq!(
                incremental.schemas[id].result_type,
                full.schemas[id].result_type
            );
            assert_eq!(incremental.facts[id].values, full.facts[id].values);
            let instructions = |body: &ir::Function| {
                body.blocks
                    .iter()
                    .flat_map(|b| &b.instructions)
                    .map(|entry| format!("{:?}", entry.instruction))
                    .collect::<Vec<_>>()
            };
            assert_eq!(instructions(body), instructions(&full.functions()[id]));
            for (actual, expected) in incremental.facts[id]
                .points
                .iter()
                .flatten()
                .zip(full.facts[id].points.iter().flatten())
            {
                match (actual, expected) {
                    (PointFacts::Unreachable, PointFacts::Unreachable) => {}
                    (PointFacts::Reachable(a), PointFacts::Reachable(b)) => assert_eq!(a, b),
                    _ => panic!("refinement changed reachability in {}", body.name),
                }
            }
        }
    }
}
