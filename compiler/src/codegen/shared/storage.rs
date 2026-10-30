//! Retain original item shapes and reference operands before either backend consumes SSA.
use super::SharedProgram;
use crate::codegen::{
    ir::{self, PortableInstruction as Instruction},
    types::ExecutableType,
};
use crate::error::FosterError;

pub(super) fn preserve(shared: &mut SharedProgram) -> Result<(), FosterError> {
    use crate::codegen::flow::{Site, ValueFact};
    let mut program = shared.program().clone();
    let mut schemas = shared.schemas().clone();
    let mut facts = shared.all_facts().clone();
    for _ in 0..=schemas.len() {
        let mut changed = false;
        let mut changed_schemas = std::collections::HashSet::new();
        for (id, body) in &program.bodies {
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
                    let mut replacement = instruction.clone();
                    let mut edited = false;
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
                        replacements.push((*id, block_index, index, replacement));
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
        for (id, block, index, replacement) in replacements {
            affected.insert(id);
            std::sync::Arc::make_mut(&mut program)
                .bodies
                .get_mut(&id)
                .unwrap()
                .blocks[block]
                .instructions[index]
                .instruction = ir::Instruction::Portable(replacement);
        }
        // Only revised graphs and users of changed result evidence need new flow.
        for id in affected {
            let body = &program.bodies[&id];
            super::places::validate_bindings(body, shared.write_bindings(id))?;
            let evidence = crate::codegen::flow::analyze(
                &program.metadata,
                &schemas,
                &schemas[&id],
                body,
                shared.write_bindings(id),
            )?;
            facts.insert(id, std::sync::Arc::new(evidence));
        }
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
