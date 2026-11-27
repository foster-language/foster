use super::*;
use crate::compiler::profile::collect_counters as collect;

#[test]
fn inline_aggregates_embed_child_addresses_in_one_region() {
    let compilation = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_inline_aggregates.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let prepared = prepare_with_options(&compilation, CompileOptions { optimize }).unwrap();
        let main = prepared
            .functions
            .iter()
            .find(|f| f.ir.name == "main")
            .unwrap();
        let layouts = NativeLayouts {
            metadata: &prepared.program.metadata,
            logical: &prepared.layouts,
            physical: &prepared.physical_layouts,
        };
        let plan = super::inline_aggregates::Plan::analyze(main, layouts);
        assert_eq!(plan.clusters.len(), 1, "{}", prepared.emit_ir());
        let cluster = &plan.clusters[0];
        assert_eq!(cluster.objects.len(), 2);
        assert_eq!(cluster.objects[0].1, 0);
        assert!(cluster.objects[1].1 > 0 && cluster.objects[1].1 < cluster.size);
        let physical = prepared.physical_ir().unwrap();
        let body = physical
            .functions()
            .iter()
            .find(|f| {
                physical
                    .module
                    .declarations()
                    .get_function_decl(f.id())
                    .name
                    .as_deref()
                    == Some(
                        format!(
                            "foster_body_{}",
                            main.instance.ir_function.into_raw().into_u32()
                        )
                        .as_str(),
                    )
            })
            .unwrap();
        let mut allocations = 0;
        for (_, imported) in &body.ir().dfg.ext_funcs {
            let cranelift_codegen::ir::ExternalName::User(name) = imported.name else {
                continue;
            };
            let id = FuncId::from_u32(body.ir().params.user_named_funcs()[name].index);
            allocations += usize::from(
                physical
                    .module
                    .declarations()
                    .get_function_decl(id)
                    .name
                    .as_deref()
                    == Some(abi::ALLOC),
            );
        }
        assert_eq!(allocations, 2 * usize::from(!optimize));
        assert_eq!(
            body.ir()
                .sized_stack_slots
                .iter()
                .filter(|(_, slot)| slot.size == cluster.size)
                .count(),
            usize::from(optimize)
        );
    }
}

#[test]
fn fresh_result_storage_uses_a_private_destination_abi() {
    let compilation = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_result_storage.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let prepared = prepare_with_options(&compilation, CompileOptions { optimize }).unwrap();
        let physical = prepared.physical_ir().unwrap();
        let bodies = physical
            .functions()
            .iter()
            .filter(|f| {
                physical
                    .module
                    .declarations()
                    .get_function_decl(f.id())
                    .name
                    .as_deref()
                    .is_some_and(|n| n.starts_with("foster_result_"))
            })
            .collect::<Vec<_>>();
        assert_eq!(
            bodies.len(),
            usize::from(optimize),
            "{}",
            prepared.emit_ir()
        );
        for body in bodies {
            assert_eq!(
                body.ir().signature.params.len(),
                3,
                "argument, context, destination"
            );
            for (_, imported) in &body.ir().dfg.ext_funcs {
                let cranelift_codegen::ir::ExternalName::User(name) = imported.name else {
                    continue;
                };
                let target = FuncId::from_u32(body.ir().params.user_named_funcs()[name].index);
                assert_ne!(
                    physical
                        .module
                        .declarations()
                        .get_function_decl(target)
                        .name
                        .as_deref(),
                    Some(abi::ALLOC),
                    "placement body must not allocate"
                );
            }
        }
    }
}

#[test]
fn emitted_native_function_entries_are_sixteen_byte_aligned() {
    use cranelift_object::object::{Object, ObjectSymbol, SymbolKind};
    let compilation = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_poll_order.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let artifact = prepare_with_options(&compilation, CompileOptions { optimize })
            .unwrap()
            .compile_object(CompileOptions { optimize })
            .unwrap();
        let object = cranelift_object::object::File::parse(artifact.bytes.as_slice()).unwrap();
        let mut functions = 0;
        for symbol in object
            .symbols()
            .filter(|s| s.is_definition() && s.kind() == SymbolKind::Text)
        {
            assert_eq!(
                symbol.address() % 16,
                0,
                "unaligned function {:?}; optimized={optimize}",
                symbol.name()
            );
            functions += 1;
        }
        assert!(functions >= 2, "must inspect emitted function definitions");
    }
}

#[test]
fn failure_exits_are_cold_while_successful_returns_stay_hot() {
    use cranelift_codegen::ir::{InstructionData, Opcode, ValueDef};
    let compilation = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_poll_order.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let prepared = prepare_with_options(&compilation, CompileOptions { optimize }).unwrap();
        let main = prepared
            .functions()
            .iter()
            .find(|f| f.ir().name == "main")
            .unwrap();
        let symbol = format!(
            "foster_body_{}",
            main.instance.ir_function.into_raw().into_u32()
        );
        let physical = prepared.physical_ir().unwrap();
        let main = physical
            .functions()
            .iter()
            .find(|f| {
                physical
                    .module
                    .declarations()
                    .get_function_decl(f.id())
                    .name
                    .as_deref()
                    == Some(symbol.as_str())
            })
            .unwrap();
        let body = main.ir();
        let (mut failures, mut successes, mut shared, mut empty, mut owned) =
            (0, 0, false, false, false);
        for block in body.layout.blocks() {
            let Some(last) = body.layout.last_inst(block) else {
                continue;
            };
            if body.dfg.insts[last].opcode() != Opcode::Return {
                continue;
            }
            let value = body.dfg.resolve_aliases(body.dfg.inst_args(last)[0]);
            let ValueDef::Result(inst, _) = body.dfg.value_def(value) else {
                continue;
            };
            let InstructionData::UnaryImm {
                opcode: Opcode::Iconst,
                imm,
            } = body.dfg.insts[inst]
            else {
                continue;
            };
            if imm.bits() == 0 {
                assert!(body.layout.is_cold(block), "failure return must be cold");
                failures += 1;
                let calls = body
                    .layout
                    .block_insts(block)
                    .filter(|i| body.dfg.insts[*i].opcode() == Opcode::Call)
                    .count();
                empty |= calls == 0;
                owned |= calls == 3;
                let predecessors = body
                    .layout
                    .blocks()
                    .filter(|predecessor| {
                        let Some(term) = body.layout.last_inst(*predecessor) else {
                            return false;
                        };
                        body.dfg.insts[term]
                            .branch_destination(&body.dfg.jump_tables, &body.dfg.exception_tables)
                            .iter()
                            .any(|edge| edge.block(&body.dfg.value_lists) == block)
                    })
                    .count();
                shared |= predecessors > 1;
            } else if imm.bits() == 42 {
                assert!(
                    !body.layout.is_cold(block),
                    "successful return must remain hot"
                );
                successes += 1;
            }
        }
        assert!(
            failures > 0 && successes > 0,
            "must inspect both paths; optimized={optimize}"
        );
        assert!(
            shared,
            "identical cleanup plans must share a failure return"
        );
        assert!(
            empty && owned,
            "empty and live-owner cleanup plans must remain distinct"
        );
    }
}

#[test]
fn fresh_preparations_preserve_failure_cfg_and_native_object_bytes() {
    let compilation = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_poll_order.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let emit = || {
            let prepared = prepare_with_options(&compilation, options).unwrap();
            let native = prepared.emit_ir();
            let physical = prepared.physical_ir().unwrap();
            let rendered = physical.emit_ir();
            let bytes = physical.emit_object().unwrap().bytes;
            (native, rendered, bytes)
        };
        let expected = emit();
        for _ in 0..8 {
            let actual = emit();
            assert!(
                actual.0 == expected.0,
                "fresh preparation changed ownership plan; optimized={optimize}"
            );
            assert!(
                actual.1 == expected.1,
                "fresh preparation changed failure CFG; optimized={optimize}"
            );
            assert!(
                actual.2 == expected.2,
                "fresh preparation changed native code; optimized={optimize}"
            );
        }
    }
}

#[test]
fn native_lowering_uses_shared_places_independently_of_allocation_hints() {
    for source in [
        include_str!("../../../../tests/fixtures/programs/shared_contract_storage.fos"),
        include_str!("../../../../tests/fixtures/programs/symbol_reborrows.fos"),
        include_str!("../../../../tests/fixtures/programs/native_pattern_ownership.fos"),
        include_str!("../../../../tests/fixtures/programs/contract_reference_parameters.fos"),
    ] {
        let compilation = crate::compile(source).unwrap();
        for optimize in [false, true] {
            let shared = compilation.shared_program(optimize).unwrap();
            let prepared = prepare_with_options(&compilation, CompileOptions { optimize }).unwrap();
            for instance in &prepared.instances {
                let id = instance.key.function;
                let body = &shared.functions()[&id];
                let signature = &prepared.function_types[&instance.ir_function];
                let lower = |function: &ir::Function| {
                    let representations = legalize::plan_function(
                        function,
                        shared.facts(id),
                        signature,
                        &instance.key,
                        prepared.environment(),
                    )
                    .unwrap();
                    let (lowered, _, _) = lower_shared_to_native_ir(
                        representations,
                        &prepared.program.functions[&id],
                        shared.places(id),
                        signature,
                        &instance.key,
                        prepared.environment(),
                    )
                    .unwrap();
                    lowered.verify(&prepared.function_types).unwrap();
                    format!("{lowered:?}")
                };
                let expected = lower(body);
                for hint in [None, Some(u16::MAX)] {
                    let mut changed = body.clone();
                    let mut values = changed.values.into_builder();
                    for index in 0..body.values.len() {
                        values.set_storage_hint(body.values.value(index).unwrap(), hint);
                    }
                    changed.values = values.finish();
                    for entry in changed
                        .blocks
                        .iter_mut()
                        .flat_map(|block| &mut block.instructions)
                    {
                        if let ir::Instruction::Portable(
                            ir::PortableInstruction::MakeFieldReference { pointee_type, .. }
                            | ir::PortableInstruction::MakeReference { pointee_type, .. },
                        ) = &mut entry.instruction
                        {
                            *pointee_type = ExecutableType::Unknown;
                        }
                    }
                    assert_eq!(
                        lower(&changed),
                        expected,
                        "{} optimize={optimize}",
                        body.name
                    );
                }
            }
        }
    }
}

#[test]
fn generated_static_calls_forward_the_incoming_context_parameter() {
    use cranelift_codegen::ir::{ExternalName, InstructionData};
    let compilation = crate::compile("func recurse(depth: &Int) -> Int { return 1 if depth == 0\nrecurse(depth - 1) + 1 }\nfunc main() -> Int { recurse(32) }").unwrap();
    for optimize in [false, true] {
        let physical = prepare_with_options(&compilation, CompileOptions { optimize })
            .unwrap()
            .physical_ir()
            .unwrap();
        let name = |id| {
            physical
                .module
                .declarations()
                .get_function_decl(id)
                .name
                .as_deref()
                .unwrap()
        };
        let mut forwarded = 0;
        for function in physical.functions() {
            let body = function.ir();
            if !name(function.id()).starts_with("foster_body_") {
                continue;
            }
            let entry = body.layout.entry_block().unwrap();
            let incoming = *body.dfg.block_params(entry).last().unwrap();
            assert_eq!(
                body.dfg.value_type(incoming),
                physical.module.target_config().pointer_type()
            );
            for inst in body
                .layout
                .blocks()
                .flat_map(|b| body.layout.block_insts(b))
            {
                let InstructionData::Call { func_ref, .. } = body.dfg.insts[inst] else {
                    continue;
                };
                let ExternalName::User(reference) = body.dfg.ext_funcs[func_ref].name else {
                    continue;
                };
                let target = name(FuncId::from_u32(
                    body.params.user_named_funcs()[reference].index,
                ));
                assert_ne!(
                    target,
                    abi::EXECUTION_STATE_V2,
                    "generated body must use its parameter"
                );
                if target.starts_with("foster_body_") {
                    assert_eq!(body.dfg.inst_args(inst).last(), Some(&incoming));
                    forwarded += 1;
                }
            }
        }
        assert!(
            forwarded >= 2,
            "main and recursive edge must forward the context"
        );
    }
}

#[test]
fn physical_native_ir_owns_complete_failure_cfgs_before_emission() {
    use cranelift_codegen::ir::{ExternalName, InstructionData, Opcode};
    for optimize in [false, true] {
        // Keep the physical artifact after dropping all source and planning state.
        let physical = {
            let compilation = crate::compile(include_str!(
                "../../../../tests/fixtures/programs/typed_buffer_read_cleanup.fos"
            ))
            .unwrap();
            prepare_with_options(&compilation, CompileOptions { optimize })
                .unwrap()
                .physical_ir()
                .unwrap()
        };
        let mut cleanup_returns = 0;
        for function in physical.functions() {
            cranelift_codegen::verify_function(function.ir(), physical.module.isa()).unwrap();
            let body = function.ir();
            for block in body.layout.blocks() {
                let Some(last) = body.layout.last_inst(block) else {
                    continue;
                };
                if body.dfg.insts[last].opcode() != Opcode::Return {
                    continue;
                }
                let releases = body
                    .layout
                    .block_insts(block)
                    .filter(|inst| {
                        let InstructionData::Call { func_ref, .. } = body.dfg.insts[*inst] else {
                            return false;
                        };
                        let ExternalName::User(name) = body.dfg.ext_funcs[func_ref].name else {
                            return false;
                        };
                        let name = &body.params.user_named_funcs()[name];
                        physical
                            .module
                            .declarations()
                            .get_function_decl(FuncId::from_u32(name.index))
                            .name
                            .as_deref()
                            .is_some_and(|name| name.starts_with("foster_release_l"))
                    })
                    .count();
                let branched_to = body.layout.blocks().any(|predecessor| {
                    let Some(terminator) = body.layout.last_inst(predecessor) else {
                        return false;
                    };
                    body.dfg.insts[terminator].opcode() == Opcode::Brif
                        && body.dfg.insts[terminator]
                            .branch_destination(&body.dfg.jump_tables, &body.dfg.exception_tables)
                            .iter()
                            .any(|edge| edge.block(&body.dfg.value_lists) == block)
                });
                cleanup_returns += usize::from(releases > 0 && branched_to);
            }
        }
        assert!(
            cleanup_returns > 0,
            "failure CFG must contain cleanup calls before frame return"
        );
        let rendered = physical.emit_ir();
        assert!(rendered.contains("brif"));
        assert!(rendered.contains("return"));
        assert!(!physical.emit_object().unwrap().bytes.is_empty());
    }
}

#[test]
fn ownership_effects_are_prepared_and_survive_repeated_emission() {
    let compilation = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/contract_reference_parameters.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let prepared = prepare_with_options(&compilation, options).unwrap();
        let snapshot = || {
            prepared
                .functions()
                .iter()
                .map(|f| format!("{:?}", f.ownership()))
                .collect::<Vec<_>>()
        };
        let before = snapshot();
        let mut releases = 0;
        for function in prepared.functions() {
            assert_eq!(function.ir().blocks.len(), function.ownership().len());
            for (block, effects) in function.ir().blocks.iter().zip(function.ownership()) {
                assert_eq!(block.instructions.len(), effects.len());
                for effects in effects {
                    releases += effects.failure.releases.len();
                    for release in &effects.failure.releases {
                        if let OwnershipSource::Home(home) = release.source {
                            assert!(function.home_types.contains_key(&home));
                        }
                    }
                }
            }
        }
        assert!(releases > 0, "fixture must exercise failure cleanup");
        prepared.compile_object(options).unwrap();
        prepared.compile_object(options).unwrap();
        assert_eq!(before, snapshot());
    }
}

#[test]
fn native_and_vm_reuse_the_same_immutable_shared_programs() {
    let compilation = crate::compile("func main() -> Int { 20 + 22 }").unwrap();
    let baseline = compilation.shared_program(false).unwrap();
    let optimized = compilation.shared_program(true).unwrap();
    let before = format!("{:?}", baseline.functions());
    for optimize in [true, false, true] {
        crate::vm::compile_with_options(&compilation, crate::vm::CompileOptions { optimize })
            .unwrap();
        let _prepared = prepare_with_options(&compilation, CompileOptions { optimize }).unwrap();
        assert!(std::sync::Arc::ptr_eq(
            &baseline,
            &compilation.shared_program(false).unwrap()
        ));
        assert!(std::sync::Arc::ptr_eq(
            &optimized,
            &compilation.shared_program(true).unwrap()
        ));
    }
    assert_eq!(before, format!("{:?}", baseline.functions()));
}

#[test]
fn shared_scalar_pass_folds_native_ir_without_moving_sites() {
    let compilation = crate::compile("func main() -> Int { (20 + 22) * 2 }").unwrap();
    let prepared = prepare(&compilation).unwrap();
    let mut function = prepared.functions()[0].ir().clone();
    let sites = |function: &ir::Function| {
        function
            .blocks
            .iter()
            .map(|block| {
                block
                    .instructions
                    .iter()
                    .map(|entry| entry.span.clone())
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let before = sites(&function);
    assert!(
        crate::codegen::backend::fold_scalars(
            &mut function,
            &HashMap::new(),
            &prepared.program.metadata.constants,
        )
        .unwrap()
            > 0
    );
    assert_eq!(sites(&function), before);
}

#[test]
fn native_reference_parameter_contracts_preserve_storage_and_dispatch() {
    const SOURCE: &str =
        include_str!("../../../../tests/fixtures/programs/contract_reference_parameters.fos");
    let check = |source: &str| {
        let compilation = crate::compile(source).unwrap();
        for optimize in [false, true] {
            compile_object(&compilation, CompileOptions { optimize }).unwrap();
        }
    };
    for source in [
        SOURCE,
        include_str!("../../../../tests/fixtures/programs/implicit_parameter_contracts.fos"),
        include_str!("../../../../tests/fixtures/programs/cursor_dispatch.fos"),
        include_str!("../../../../tests/fixtures/programs/structural_reference_fields.fos"),
    ] {
        check(source);
    }
    for (declaration, annotation, conformance) in [
        ("type Alias = Replace", "Alias", "Replace"),
        ("interface More implements Replace {}", "More", "More"),
        ("interface Marker {}", "Replace & Marker", "Replace, Marker"),
    ] {
        let source = format!("{SOURCE}")
            .replace(": &Replace", &format!(": &{annotation}"))
            .replace(
                "implements Replace {",
                &format!("implements {conformance} {{"),
            );
        check(&format!("{source}\n{declaration}"));
    }
    let required = SOURCE.replace("interface Replace {", "pub interface Replace {").replace("func main() -> Int", r#"
pub interface Updater { pub func apply(item: &Replace) -> () [reshape item] }
pub type Implementation implements Updater {}
impl Implementation {
    pub func apply(item: &Replace) -> () [reshape item] { update(item) }
}
func invoke(updater: &Updater, item: &Replace) -> () [reshape item] {
    updater.apply(item)
}
func main() -> Int"#).replace("pair(holder.first, holder.second)", "let updater = Implementation {}\ninvoke(updater, holder.first)\ninvoke(updater, holder.second)");
    check(&required);
}

#[test]
fn native_preparation_analyzes_each_body_once_across_specializations() {
    let compilation = crate::compile("func identity<T>(value: T) -> T { value }\nfunc main() -> Int { assert(identity(true))\nassert(identity(1.5) == 1.5)\nidentity(42) }").unwrap();
    let (prepared, report) = collect(|| crate::native::prepare(&compilation));
    let prepared = prepared.unwrap();
    let bodies = prepared
        .functions()
        .iter()
        .map(|function| function.source_function())
        .collect::<std::collections::HashSet<_>>();
    assert!(prepared.functions().len() > bodies.len());
    assert!(!report.contains_key("native.flow_analysis"));
    let shared = crate::vm::compile_shared(&compilation).unwrap();
    assert_eq!(report["shared.flow_analysis"], shared.functions().len());
}
