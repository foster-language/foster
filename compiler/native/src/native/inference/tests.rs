use super::*;

#[test]
fn implicit_callable_borrows_use_stable_storage_independent_of_inference_order() {
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/native_borrowed_callable_factory.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let prepared = crate::native::prepare_with_options(
            &compilation,
            crate::native::CompileOptions { optimize },
        )
        .unwrap();
        for instance in &prepared.instances {
            assert_inference_order(
                &prepared,
                &prepared.program.bodies[&instance.key.function],
                instance,
            );
        }
    }
}

#[test]
fn borrowed_callable_storage_is_normalized_before_reference_exposure() {
    use crate::codegen::types::ExecutableType;
    use crate::native::LayoutKind;
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/native_borrowed_effectful_callables.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let prepared = crate::native::prepare_with_options(
            &compilation,
            crate::native::CompileOptions { optimize },
        )
        .unwrap();
        let mut references = 0;
        for instance in &prepared.instances {
            let source = &prepared.program.bodies[&instance.key.function];
            assert_inference_order(&prepared, source, instance);
        }
        for function in &prepared.functions {
            for entry in function.ir.blocks.iter().flat_map(|b| &b.instructions) {
                let ir::Instruction::Portable(Instruction::MakeWholeReference { object, .. }) =
                    &entry.instruction
                else {
                    continue;
                };
                let NativeType::Object(layout) = function.ir.value_type(*object) else {
                    continue;
                };
                assert!(
                    !matches!(
                        prepared.layouts.get(layout).kind,
                        LayoutKind::Closure { .. }
                    ),
                    "a concrete closure escaped behind a callable reference"
                );
                if matches!(
                    prepared.layouts.get(layout).kind,
                    LayoutKind::Builtin {
                        ty: ExecutableType::Function { .. }
                    }
                ) {
                    references += 1;
                }
            }
        }
        assert!(references > 0);
    }
}

#[test]
fn indexed_contract_references_keep_the_element_storage_layout() {
    use crate::codegen::{layout::LayoutKind, types::ExecutableType};
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/native_indexed_contract_storage.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let prepared = crate::native::prepare_with_options(
            &compilation,
            crate::native::CompileOptions { optimize },
        )
        .unwrap();
        for instance in &prepared.instances {
            let function = &prepared.program.bodies[&instance.key.function];
            if function.name == "inspect" {
                assert_inference_order(&prepared, function, instance);
            }
            if function.name == "inspect_text" {
                let inferred = infer_value_types(
                    function,
                    &prepared.function_types[&instance.ir_function].parameters,
                    &instance.key,
                    prepared.environment(),
                    &HashMap::new(),
                )
                .unwrap();
                let mut checked = 0;
                for entry in function.blocks.iter().flat_map(|block| &block.instructions) {
                    let ir::Instruction::Portable(Instruction::MakeReference {
                        destination,
                        object,
                        ..
                    }) = &entry.instruction
                    else {
                        continue;
                    };
                    let NativeType::Object(collection) = dereference_native_type(
                        inferred.types[object.index()],
                        prepared.environment(),
                    )
                    .unwrap() else {
                        panic!("indexed collection")
                    };
                    let LayoutKind::Builtin {
                        ty: ExecutableType::List(item),
                    } = &prepared.layouts.get(collection).kind
                    else {
                        panic!("list layout")
                    };
                    let NativeType::Object(pointer) = inferred.types[destination.index()] else {
                        panic!("indexed reference")
                    };
                    assert!(
                        matches!(&prepared.layouts.get(pointer).kind, LayoutKind::Pointer { pointee, .. } if pointee == item.as_ref())
                    );
                    checked += 1;
                }
                assert_eq!(checked, 2);
            }
        }
    }
}

#[test]
fn computed_member_receivers_keep_their_value_semantics() {
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/native_computed_member_receivers.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        crate::native::prepare_with_options(
            &compilation,
            crate::native::CompileOptions { optimize },
        )
        .unwrap();
    }
}

#[test]
fn text_reborrows_keep_symbol_and_string_pointee_identities() {
    use crate::codegen::{layout::LayoutKind, types::ExecutableType};
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/symbol_reborrows.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                .unwrap(),
            crate::vm::Value::Integer(42)
        );
        let prepared = crate::native::prepare_with_options(
            &compilation,
            crate::native::CompileOptions { optimize },
        )
        .unwrap();
        let shared = compilation.shared_program(optimize).unwrap();
        let mut found = [[false; 2]; 2];
        for instance in &prepared.instances {
            let function = &shared.functions()[&instance.key.function];
            let inferred = infer_value_types(
                function,
                &prepared.function_types[&instance.ir_function].parameters,
                &instance.key,
                prepared.environment(),
                &HashMap::new(),
            )
            .unwrap();
            for entry in function.blocks.iter().flat_map(|block| &block.instructions) {
                let (destination, declared, kind) = match &entry.instruction {
                    ir::Instruction::Portable(Instruction::MakeWholeReference {
                        destination,
                        pointee_type,
                        ..
                    }) => (*destination, pointee_type, 0),
                    ir::Instruction::Portable(Instruction::MakeFieldReference {
                        destination,
                        pointee_type,
                        ..
                    }) => (*destination, pointee_type, 1),
                    _ => continue,
                };
                let declared = declared.specialize(&instance.key.substitutions);
                if function.name == "borrow_field" {
                    assert!(
                        matches!(declared, ExecutableType::Record { .. }),
                        "generic field reborrows must retain the specialized field type: {declared:?}"
                    );
                }
                let ExecutableType::Record { record, .. } = &declared else {
                    continue;
                };
                let identity = if Some(*record) == prepared.program.metadata.symbol_record {
                    0
                } else if Some(*record) == prepared.program.metadata.string_record {
                    1
                } else {
                    continue;
                };
                let NativeType::Object(layout) = inferred.types[destination.index()] else {
                    panic!("text reference must retain its pointee layout");
                };
                assert!(
                    matches!(&prepared.layouts.get(layout).kind,
                LayoutKind::Pointer { pointee, .. } if pointee == &declared),
                    "{declared:?}"
                );
                found[identity][kind] = true;
            }
        }
        assert!(
            found.into_iter().flatten().all(|found| found),
            "must cover whole and field references for Symbol and String (optimize={optimize}): {found:?}"
        );
    }
}

#[test]
fn unavailable_arguments_in_unreachable_blocks_use_the_callee_abi() {
    let compilation = crate::compile(
        "func identity(value: List<Int>) -> List<Int> { value }\nfunc main() -> List<Int> { identity([42]) }",
    )
    .unwrap();
    let prepared = crate::native::prepare(&compilation).unwrap();
    let source_program = crate::vm::compile_shared(&compilation)
        .unwrap()
        .program()
        .clone();
    let instance = prepared
        .instances
        .iter()
        .find(|instance| instance.key.function == prepared.main)
        .unwrap();
    let mut function = source_program.bodies[&prepared.main].clone();
    let callee = function
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .find_map(|instruction| {
            if let ir::Instruction::Portable(Instruction::Call { function, .. }) =
                &instruction.instruction
            {
                Some(*function)
            } else {
                None
            }
        })
        .unwrap();
    let mut values = function.values.clone().into_builder();
    let empty = values.allocate(ir::Type::Opaque, None);
    let result = values.allocate(ir::Type::Opaque, None);
    function.values = values.finish();
    function.blocks.push(ir::BlockData {
        parameters: vec![empty],
        instructions: vec![
            ir::Instruction::Portable(Instruction::Call {
                destination: result,
                function: callee,
                specialization: Default::default(),
                arguments: vec![empty],
            })
            .with_span(0..0),
        ],
        terminator: ir::Terminator::Return(result),
        terminator_span: 0..0,
    });
    function
        .verify(
            &source_program
                .bodies
                .iter()
                .map(|(id, function)| (*id, function.signature.clone()))
                .collect(),
        )
        .unwrap();
    let inferred = infer_value_types(
        &function,
        &[],
        &instance.key,
        prepared.environment(),
        &HashMap::new(),
    )
    .unwrap();
    assert!(inferred.empty.contains(&empty));
    let expected = prepared.function_types[&instance.ir_function].result;
    assert!(matches!(expected, NativeType::Object(_)));
    assert_eq!(inferred.types[empty.index()], expected);
    assert_eq!(inferred.types[result.index()], expected);
}

#[test]
fn inference_is_independent_of_storage_hints_and_block_order() {
    let compilation = crate::compile(
        r#"
func first(value: &Int) -> Int { value + 1 }
func second(value: &Int) -> Int { value + 2 }
func main() -> Int {
    let count = 0
    loop { count = count + 1
        break if count == 3 }
    let callback = branch count == 3 { true -> first
        _ -> second }
    callback(40)
}
"#,
    )
    .unwrap();
    let prepared = crate::native::prepare(&compilation).unwrap();
    let source_program = crate::vm::compile_shared(&compilation)
        .unwrap()
        .program()
        .clone();
    let instance = &prepared
        .instances
        .iter()
        .find(|instance| instance.key.function == prepared.main)
        .unwrap();
    assert_inference_order(&prepared, &source_program.bodies[&prepared.main], instance);
}

#[test]
fn structural_return_joins_are_independent_of_storage_hints_and_block_order() {
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/structural_return_branches.fos"
    ))
    .unwrap();
    let prepared = crate::native::prepare(&compilation).unwrap();
    let mut checked = 0;
    for instance in &prepared.instances {
        let function = &prepared.program.bodies[&instance.key.function];
        if matches!(function.name.as_str(), "choose_owned" | "choose_borrowed") {
            assert_inference_order(&prepared, function, instance);
            checked += 1;
        }
    }
    assert!(checked >= 2);
}

fn assert_inference_order(
    prepared: &crate::native::NativeProgram<'_>,
    source: &ir::Function,
    instance: &crate::native::NativeInstance,
) {
    let mut function = source.clone();
    let infer = |function: &ir::Function| {
        infer_value_types(
            function,
            &prepared.function_types[&instance.ir_function].parameters,
            &instance.key,
            prepared.environment(),
            &HashMap::new(),
        )
        .unwrap()
    };
    let expected = infer(&function);
    for hint in [None, Some(0)] {
        let mut values = function.values.clone().into_builder();
        for index in 0..values.len() {
            values.set_storage_hint(values.value(index).unwrap(), hint);
        }
        function.values = values.finish();
        assert_eq!(infer(&function), expected);
    }
    let count = function.blocks.len() as u32;
    let remap = |block: &mut ir::Block| block.0 = count - 1 - block.0;
    function.blocks.reverse();
    remap(&mut function.entry);
    for block in &mut function.blocks {
        match &mut block.terminator {
            ir::Terminator::Jump { target, .. } => remap(target),
            ir::Terminator::Branch {
                then_target,
                else_target,
                ..
            } => {
                remap(then_target);
                remap(else_target);
            }
            ir::Terminator::Unreachable | ir::Terminator::Return(_) => {}
        }
    }
    assert_eq!(infer(&function), expected);
}
