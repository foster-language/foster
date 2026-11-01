//! Verify native ownership before any Cranelift graph is constructed.
use super::*;

pub(in crate::native) fn verify(
    function: &ir::Function,
    effects: &[Vec<OwnershipEffects>],
    homes: &std::collections::BTreeMap<u16, NativeType>,
    env: NativeIrEnvironment<'_>,
) -> Result<(), FosterError> {
    let layouts = NativeLayouts {
        metadata: &env.program.metadata,
        logical: env.layouts,
        physical: env.physical_layouts,
    };
    let invalid = |message: &str| {
        native_error(format!(
            "invalid native ownership in `{}`: {message}",
            function.name
        ))
    };
    if effects.len() != function.blocks.len() {
        return Err(invalid("block count differs from SSA"));
    }
    let borrowed_homes = super::borrowed_homes(function, env.layouts);
    let addressable = super::super::optimization::addressable_homes(function);
    for (block, effects) in function.blocks.iter().zip(effects) {
        if effects.len() != block.instructions.len() {
            return Err(invalid("instruction count differs from SSA"));
        }
        for (instruction, effects) in block.instructions.iter().zip(effects) {
            let managed = |value: ir::Value| {
                (value.index() < function.values.len())
                    .then(|| layouts.managed_layout(function.value_type(value)))
                    .flatten()
            };
            let borrowed = matches!(&instruction.instruction, ir::Instruction::RuntimeCall { helper, .. } if abi::lookup(helper).is_some_and(|contract| contract.result_ownership == abi::ResultOwnership::Borrowed))
                || instruction.destinations().iter().any(|value| {
                    function
                        .values
                        .hint(value.index())
                        .is_some_and(|home| borrowed_homes.contains(&home))
                });
            if effects.borrowed_result != borrowed {
                return Err(invalid("borrowed result classification mismatch"));
            }
            if effects.store != super::reference_store(&instruction.instruction, function, env)? {
                return Err(invalid(
                    "managed caller-storage assignment protocol mismatch",
                ));
            }
            let expected_transfers = super::transfers(&instruction.instruction)
                .into_iter()
                .filter(|value| managed(*value).is_some())
                .collect::<Vec<_>>();
            if effects.transfers != expected_transfers {
                return Err(invalid("call or storage ownership transfer mismatch"));
            }
            let rejected = if matches!(
                instruction.instruction,
                ir::Instruction::Portable(ir::PortableInstruction::CallContractMethod { .. })
            ) {
                expected_transfers
                    .iter()
                    .rev()
                    .map(|value| Release {
                        source: OwnershipSource::Value(*value),
                        layout: managed(*value).unwrap(),
                    })
                    .collect::<Vec<_>>()
            } else {
                Vec::new()
            };
            if effects.dispatch_failure.releases != rejected {
                return Err(invalid("missing pre-call dispatch failure releases"));
            }
            let expected_source = match instruction.instruction {
                ir::Instruction::WrapCallable { source, .. }
                | ir::Instruction::BoxValue { source, .. }
                | ir::Instruction::ContractView { source, .. } => {
                    managed(source).map(|layout| (source, layout))
                }
                _ => None,
            };
            let expected_result = match instruction.instruction {
                ir::Instruction::Portable(ir::PortableInstruction::Move {
                    destination, ..
                })
                | ir::Instruction::StringToBytes { destination, .. }
                | ir::Instruction::UnboxValue { destination, .. }
                    if !borrowed =>
                {
                    managed(destination)
                }
                _ => None,
            };
            if effects.retain_source != expected_source || effects.retain_result != expected_result
            {
                return Err(invalid("missing or unexpected ownership retain"));
            }
            let expected_replacement = match instruction.instruction {
                ir::Instruction::Portable(ir::PortableInstruction::CopyOnWrite {
                    source,
                    destination,
                }) if managed(source).is_some() && managed(destination).is_some() => Some(source),
                _ => None,
            };
            if effects.replacement != expected_replacement {
                return Err(invalid("copy-on-write ownership replacement mismatch"));
            }
            let expected_drop = match instruction.instruction {
                ir::Instruction::Portable(ir::PortableInstruction::Drop { value }) => {
                    managed(value).map(|layout| Release {
                        source: OwnershipSource::Value(value),
                        layout,
                    })
                }
                _ => None,
            };
            if effects.release != expected_drop {
                return Err(invalid("missing or unexpected ownership release"));
            }
            for path in [&effects.failure, &effects.failure_after_result] {
                let mut released = BTreeSet::new();
                for release in &path.releases {
                    let (key, expected) = match release.source {
                        OwnershipSource::Value(value) => ((0, value.index()), managed(value)),
                        OwnershipSource::Home(home) => (
                            (1, usize::from(home)),
                            homes
                                .get(&home)
                                .filter(|ty| {
                                    addressable.contains(&home)
                                        && matches!(
                                            ty,
                                            NativeType::String
                                                | NativeType::Object(_)
                                                | NativeType::Opaque
                                        )
                                })
                                .map(|_| release.layout),
                        ),
                    };
                    if expected != Some(release.layout) {
                        return Err(invalid(&format!(
                            "failure release {:?} has layout {:?}, expected {:?} at {:?}",
                            release.source, release.layout, expected, instruction.instruction
                        )));
                    }
                    if !released.insert(key) {
                        return Err(invalid("duplicate failure release"));
                    }
                    if effects
                        .release
                        .as_ref()
                        .is_some_and(|drop| drop.source == release.source)
                    {
                        return Err(invalid(
                            "failure releases an owner already dropped by this instruction",
                        ));
                    }
                }
            }
            match &instruction.instruction {
                ir::Instruction::Portable(ir::PortableInstruction::MatchPattern {
                    subject,
                    pattern,
                    bindings,
                    ..
                }) => {
                    let expected =
                        patterns::plan(pattern, function.value_type(*subject), env, false)?;
                    effects
                        .pattern
                        .as_ref()
                        .ok_or_else(|| invalid("missing pattern ownership"))?
                        .verify()
                        .map_err(|message| invalid(&message))?;
                    if effects.pattern.as_ref() != Some(&expected)
                        || expected.bindings.len() != bindings.len()
                    {
                        return Err(invalid(
                            "pattern ownership does not cover its bindings and alternatives",
                        ));
                    }
                }
                _ if effects.pattern.is_some() => {
                    return Err(invalid("pattern ownership on a non-pattern instruction"));
                }
                _ => {}
            }
            if let Some(region) = &effects.temporary {
                region.verify().map_err(|message| invalid(&message))?;
            }
            let expected = if let Some(store) = effects.store {
                Some(OwnershipRegion::reference_store(store.retain_layout))
            } else {
                match &instruction.instruction {
                    ir::Instruction::Portable(ir::PortableInstruction::Append {
                        destination,
                        ..
                    }) => managed(*destination).map(OwnershipRegion::buffer_append),
                    ir::Instruction::Portable(ir::PortableInstruction::Builtin {
                        builtin, ..
                    }) if builtin.descriptor().native
                        == crate::intrinsics::NativeIntrinsic::Host =>
                    {
                        Some(OwnershipRegion::host_response(*builtin))
                    }
                    _ => None,
                }
            };
            if effects.temporary != expected {
                return Err(invalid(
                    "temporary ownership disagrees with instruction protocol",
                ));
            }
        }
    }
    super::flow::analyze(function, effects, layouts, false)
        .map(|_| ())
        .map_err(|message| invalid(&format!("{message}\n{function}")))
}
