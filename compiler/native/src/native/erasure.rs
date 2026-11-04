//! Verify representation erasure before physical lowering can read or allocate a box.
use super::*;

pub(super) fn verify(
    function: &ir::Function,
    environment: NativeIrEnvironment<'_>,
) -> Result<(), FosterError> {
    for entry in function.blocks.iter().flat_map(|block| &block.instructions) {
        let (source, destination, explicit) = match entry.instruction {
            ir::Instruction::BoxValue {
                source,
                destination,
            } => (source, destination, Some(ErasedConversion::Box)),
            ir::Instruction::UnboxValue {
                source,
                destination,
            } => (source, destination, Some(ErasedConversion::Unbox)),
            ir::Instruction::ContractView {
                source,
                destination,
            }
            | ir::Instruction::Portable(Instruction::Move {
                source,
                destination,
            })
            | ir::Instruction::Portable(Instruction::MoveOut {
                source,
                destination,
                ..
            })
            | ir::Instruction::Portable(Instruction::CopyOnWrite {
                source,
                destination,
            }) => (source, destination, None),
            _ => continue,
        };
        let actual = function.value_type(source);
        let expected = function.value_type(destination);
        if let Some(explicit) = explicit {
            if erased_conversion(actual, expected, environment.layouts) != Some(explicit) {
                return Err(native_error(format!(
                    "invalid explicit erasure in `{}`: {explicit:?} from {actual:?} to {expected:?}",
                    function.name
                )));
            }
        } else if actual != expected {
            // Reading an already-erased item through its reference is not new erasure.
            // Compare the value representation after following the original storage.
            // A reference destination retains the handle, not its pointee. Only
            // a value destination reads through the source reference.
            let reference_destination = matches!(expected, NativeType::Object(layout)
                if matches!(environment.layouts.get(layout).kind, LayoutKind::Pointer { .. }));
            let actual = if reference_destination {
                actual
            } else {
                dereference_native_type(actual, environment)?
            };
            if erased_conversion(actual, expected, environment.layouts).is_some() {
                return Err(native_error(format!(
                    "implicit erasure in `{}`: {actual:?} to {expected:?} requires BoxValue or UnboxValue",
                    function.name
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_erasure_requires_valid_explicit_conversions() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/contract_owned_results.fos"
        ))
        .unwrap();
        for optimize in [false, true] {
            let prepared = prepare_with_options(&compilation, CompileOptions { optimize }).unwrap();
            let environment = prepared.environment();
            let mut conversions = 0;
            for native in &prepared.functions {
                verify(&native.ir, environment).unwrap();
                for (block_index, block) in native.ir.blocks.iter().enumerate() {
                    for (index, entry) in block.instructions.iter().enumerate() {
                        let (source, destination) = match entry.instruction {
                            ir::Instruction::BoxValue {
                                source,
                                destination,
                            }
                            | ir::Instruction::UnboxValue {
                                source,
                                destination,
                            } => (source, destination),
                            _ => continue,
                        };
                        conversions += 1;
                        let mut changed = native.ir.clone();
                        changed.blocks[block_index].instructions[index].instruction =
                            ir::Instruction::Portable(Instruction::Move {
                                source,
                                destination,
                            });
                        // The ordinary SSA verifier cannot distinguish pointer layouts here.
                        changed.verify(&prepared.function_types).unwrap();
                        assert!(
                            verify(&changed, environment)
                                .unwrap_err()
                                .message
                                .contains("implicit erasure")
                        );
                        // A box cannot be replaced by an unbox, even for pointer operands.
                        changed.blocks[block_index].instructions[index].instruction =
                            match entry.instruction {
                                ir::Instruction::BoxValue { .. } => ir::Instruction::UnboxValue {
                                    source,
                                    destination,
                                },
                                _ => ir::Instruction::BoxValue {
                                    source,
                                    destination,
                                },
                            };
                        assert!(
                            verify(&changed, environment)
                                .unwrap_err()
                                .message
                                .contains("invalid explicit erasure")
                        );
                    }
                }
            }
            assert!(conversions > 0, "fixture must exercise erased storage");
            assert!(
                concrete_native_type(
                    &compilation,
                    &mut prepared.layouts.clone(),
                    &ExecutableType::Unknown,
                    "missing"
                )
                .is_err()
            );
            assert!(
                native_verification_type(
                    &prepared.program.metadata,
                    &prepared.layouts,
                    &ExecutableType::Unknown,
                    None
                )
                .is_err()
            );
        }
    }

    #[test]
    fn reading_erased_storage_does_not_unbox_its_reference_handle() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/shared_contract_storage.fos"
        ))
        .unwrap();
        let prepared = prepare(&compilation).unwrap();
        let mut layouts = prepared.layouts.clone();
        let reference = ExecutableType::Reference(Box::new(ExecutableType::Erased));
        layouts.instantiate_type(&reference).unwrap();
        let reference_type = NativeType::Object(
            layouts
                .pointer(
                    &ExecutableType::Erased,
                    crate::codegen::layout::Ownership::Borrowed,
                )
                .unwrap(),
        );
        let erased_type = NativeType::Object(layouts.opaque());
        let view = *prepared
            .program
            .metadata
            .records
            .iter()
            .find(|(_, record)| record.name == "View")
            .unwrap()
            .0;
        let view_type = ExecutableType::Record {
            record: view,
            arguments: vec![],
        };
        layouts
            .instantiate_type(&ExecutableType::Reference(Box::new(view_type.clone())))
            .unwrap();
        let view_reference = NativeType::Object(
            layouts
                .pointer(&view_type, crate::codegen::layout::Ownership::Borrowed)
                .unwrap(),
        );
        let item = *prepared
            .program
            .metadata
            .records
            .iter()
            .find(|(_, record)| record.name == "Item")
            .unwrap()
            .0;
        let item_type = ExecutableType::Record {
            record: item,
            arguments: vec![],
        };
        layouts
            .instantiate_type(&ExecutableType::Reference(Box::new(item_type.clone())))
            .unwrap();
        let item_reference = NativeType::Object(
            layouts
                .pointer(&item_type, crate::codegen::layout::Ownership::Borrowed)
                .unwrap(),
        );
        let environment = NativeIrEnvironment {
            layouts: &layouts,
            ..prepared.environment()
        };
        let mut values = ir::ValueBuilder::default();
        let source = values.allocate(reference_type, None);
        let destination = values.allocate(erased_type, None);
        let mut function = ir::Function {
            name: "read_erased_reference".into(),
            signature: ir::Signature {
                parameters: vec![reference_type],
                result: erased_type,
            },
            parameters: vec![source],
            captures: vec![],
            entry_seeds: vec![],
            entry: ir::Block(0),
            entry_arguments: vec![],
            values: values.finish(),
            blocks: vec![ir::BlockData {
                parameters: vec![],
                instructions: vec![ir::SpannedInstruction {
                    instruction: ir::Instruction::Portable(Instruction::Move {
                        source,
                        destination,
                    }),
                    span: 0..0,
                }],
                terminator: ir::Terminator::Return(destination),
                terminator_span: 0..0,
            }],
        };
        function.verify(&HashMap::new()).unwrap();
        verify(&function, environment).unwrap();
        function.blocks[0].instructions[0].instruction = ir::Instruction::UnboxValue {
            source,
            destination,
        };
        function.verify(&HashMap::new()).unwrap();
        assert!(
            verify(&function, environment)
                .unwrap_err()
                .message
                .contains("invalid explicit erasure")
        );
        // Copying the reference into an interface reference preserves the handle.
        let mut values = ir::ValueBuilder::default();
        values.allocate(item_reference, None);
        values.allocate(view_reference, None);
        function.values = values.finish();
        function.signature.result = view_reference;
        function.signature.parameters = vec![item_reference];
        function.blocks[0].instructions[0].instruction =
            ir::Instruction::Portable(Instruction::Move {
                source,
                destination,
            });
        function.verify(&HashMap::new()).unwrap();
        verify(&function, environment).unwrap();

        // A boxed value cannot silently become a reference handle.
        let mut values = ir::ValueBuilder::default();
        values.allocate(erased_type, None);
        values.allocate(view_reference, None);
        function.values = values.finish();
        function.signature.parameters = vec![erased_type];
        assert!(
            verify(&function, environment)
                .unwrap_err()
                .message
                .contains("implicit erasure")
        );
    }
}
