//! Retained storage layouts are independent of a reference result's source contract.
use super::*;

pub(super) fn retained_reference_flow(
    shared: &crate::codegen::shared::SharedProgram,
) -> Result<(std::sync::Arc<Program>, specialization::FlowFacts), FosterError> {
    use crate::codegen::flow::{Site, ValueFact};
    let mut program = shared.program().clone();
    let mut schemas = shared.schemas().clone();
    let mut facts = shared.all_facts().clone();
    for _ in 0..=schemas.len() {
        let mut changed = false;
        for (id, body) in &program.bodies {
            if !schemas[id].returns_reference {
                continue;
            }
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
                        ValueFact::Known(ty) if matches!(ty, ExecutableType::Reference(_)) => {
                            Some(ty.clone())
                        }
                        _ => None,
                    }
                })
                .collect::<Vec<_>>();
            if let Some(first) = returned.first()
                && returned.iter().all(|ty| ty == first)
                && schemas[id].result_type != *first
            {
                schemas.get_mut(id).unwrap().result_type = first.clone();
                changed = true;
            }
        }
        let mut replacements = Vec::new();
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
                                if !matches!(ty, ExecutableType::Unknown) && *pointee_type != *ty {
                                    *pointee_type = ty.clone();
                                    edited = true;
                                }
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
                                if !matches!(value, ExecutableType::Unknown) {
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
                                if !matches!(value, ExecutableType::Unknown) {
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
            return Ok((program, facts));
        }
        for (id, block, index, replacement) in replacements {
            std::sync::Arc::make_mut(&mut program)
                .bodies
                .get_mut(&id)
                .unwrap()
                .blocks[block]
                .instructions[index]
                .instruction = ir::Instruction::Portable(replacement);
        }
        for (id, body) in &program.bodies {
            let evidence = crate::codegen::flow::analyze(
                &program.metadata,
                &schemas,
                &schemas[id],
                body,
                shared.write_bindings(*id),
            )?;
            facts.insert(*id, std::sync::Arc::new(evidence));
        }
    }
    Err(native_error("retained reference flow did not converge"))
}

pub(super) fn resolve_reference_results(
    instances: &[NativeInstance],
    environment: NativeIrEnvironment<'_>,
    facts: &specialization::FlowFacts,
) -> Result<HashMap<FunctionId, ir::Signature>, FosterError> {
    let declared = environment.function_types;
    let mut resolved = declared.clone();
    // A caller can forward another function's returned reference. Settle those
    // dependencies before emitting any caller; source conformance was checked
    // independently, so a contract annotation never selects a pointee layout.
    for _ in 0..=instances.len() {
        let mut updates = Vec::new();
        let environment = NativeIrEnvironment {
            function_types: &resolved,
            ..environment
        };
        for instance in instances {
            let metadata = &environment.program.functions[&instance.key.function];
            if !metadata.returns_reference {
                continue;
            }
            let source = &environment.program.bodies[&instance.key.function];
            let states = &facts[&instance.key.function];
            let body = legalize::inference_body(source, states, &instance.key, environment);
            let remote = verified_remote_calls(&body, states, &instance.key, environment)?;
            let signature = &resolved[&instance.ir_function];
            let inferred = infer_value_types(
                &body,
                &signature.parameters,
                &instance.key,
                environment,
                &remote,
            )?;
            let placeholder = declared[&instance.ir_function].result;
            let results = body
                .blocks
                .iter()
                .filter_map(|block| {
                    let ir::Terminator::Return(value) = block.terminator else {
                        return None;
                    };
                    Some(inferred.types[value.index()])
                })
                .collect::<Vec<_>>();
            let retained = results
                .iter()
                .copied()
                .find(|ty| *ty != placeholder)
                .or_else(|| results.first().copied());
            let Some(retained) = retained else {
                continue;
            };
            // Initial call results can still carry the declared contract while
            // a recursive callee is unresolved. The final IR verifier checks
            // every returned value against the settled signature.
            if results
                .iter()
                .any(|ty| *ty != retained && *ty != placeholder)
                || dereference_native_type(retained, environment)? == retained
            {
                continue;
            }
            if signature.result != retained {
                updates.push((instance.ir_function, retained));
            }
        }
        if updates.is_empty() {
            return Ok(resolved);
        }
        for (function, result) in updates {
            resolved.get_mut(&function).unwrap().result = result;
        }
    }
    Err(native_error(
        "reference result layout inference did not converge",
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn structural_return_branches_keep_original_layouts() {
        for source in [
            include_str!("../../../../tests/fixtures/programs/structural_return_branches.fos"),
            include_str!(
                "../../../../tests/fixtures/programs/structural_return_branch_cleanup.fos"
            ),
        ] {
            let compilation = crate::compile(source).unwrap();
            for optimize in [false, true] {
                assert_eq!(
                    crate::vm::run_with_options(
                        &compilation,
                        crate::vm::CompileOptions { optimize }
                    )
                    .unwrap(),
                    crate::vm::Value::Integer(42)
                );
                crate::native::compile_object(
                    &compilation,
                    crate::native::CompileOptions { optimize },
                )
                .unwrap();
            }
        }
    }

    #[test]
    fn structural_return_branches_keep_contract_visibility() {
        let source =
            include_str!("../../../../tests/fixtures/programs/structural_return_branches.fos");
        for assignment in ["left.value = 21", "first.value = 21"] {
            let hidden = source.replace(assignment, &assignment.replace("value", "extra"));
            let error = crate::compile(&hidden).unwrap_err();
            assert!(error.message.contains("extra"), "{error}");
        }
        let invalid = source.replace(
            "let first = forwarded(owner, true)",
            "let first = forwarded(owner, true)\nowner.second = Second { value: 0, tail: \"tail\" }",
        );
        let error = crate::compile(&invalid).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("E0401"), "{error}");
    }

    const OWNED: &str =
        include_str!("../../../../tests/fixtures/programs/contract_owned_results.fos");

    #[test]
    fn owned_contract_results_keep_original_items() {
        let compilation = crate::compile(OWNED).unwrap();
        assert_eq!(
            crate::vm::run(&compilation).unwrap(),
            crate::vm::Value::Integer(42)
        );
        for optimize in [false, true] {
            let options = crate::native::CompileOptions { optimize };
            let prepared = crate::native::prepare_with_options(&compilation, options).unwrap();
            prepared.compile_object(options).unwrap();
        }
    }

    #[test]
    fn owned_contract_results_keep_annotation_visibility_and_loan_checks() {
        let hidden = OWNED.replace(
            "result.value.answer() == 42",
            "result.value.extra == \"source\"",
        );
        assert!(
            crate::compile(&hidden)
                .unwrap_err()
                .message
                .contains("extra")
        );
        let invalidated = OWNED
            .replace(
                "    let number = 42",
                "    let numbers = [42]\n    let number = ref numbers[0]",
            )
            .replace(
                "    assert(result.borrowed.copy()",
                "    numbers = [0]\n    assert(result.borrowed.copy()",
            );
        let error = crate::compile(&invalidated).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("E0401"), "{error}");
    }

    const SOURCE: &str =
        include_str!("../../../../tests/fixtures/programs/contract_reference_results.fos");

    #[test]
    fn contract_reference_results_preserve_returned_storage() {
        let compilation = crate::compile(SOURCE).unwrap();
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
            crate::native::compile_object(&compilation, crate::native::CompileOptions { optimize })
                .unwrap();
        }
    }

    #[test]
    fn contract_reference_results_expose_only_the_return_contract() {
        let source = SOURCE.replace(
            "first_borrow.read() == 21",
            "first_borrow.extra == \"first\"",
        );
        let error = crate::compile(&source).unwrap_err();
        assert!(error.message.contains("extra"), "{error}");
        assert!(!error.message.contains("$reference:"));
    }

    #[test]
    fn contract_reference_results_reject_nonconforming_returns() {
        let source = r#"
type Value = { pub value: Int }
type Wrong = { pub text: String }
func invalid(item: Wrong) -> ref[item] Value { ref item }
func main() -> Int { 42 }
"#;
        let error = crate::compile(source).unwrap_err();
        assert!(error.message.contains("value"), "{error}");
    }

    #[test]
    fn contract_reference_results_reject_frame_local_storage() {
        let source = r#"
type Value = { pub value: Int }
type Item = { pub extra: Int, pub value: Int }
func invalid(item: Value) -> ref[item] Value {
    let local = Item { extra: 9, value: 42 }
    ref local
}
func main() -> Int { 42 }
"#;
        assert!(crate::compile(source).is_err());
    }
}
