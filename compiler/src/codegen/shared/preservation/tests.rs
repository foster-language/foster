use super::*;

const STORAGE: &str =
    include_str!("../../../../../tests/fixtures/programs/shared_contract_storage.fos");

#[test]
fn formatter_storage_facts_survive_optimization() {
    let compilation =
        crate::compile(include_str!("../../../../../tools/driver/format.fos")).unwrap();
    for optimize in [false, true] {
        let shared = compilation.shared_program(optimize).unwrap();
        assert!(
            shared
                .functions()
                .values()
                .any(|body| body.name == "expand_braces")
        );
    }
}

#[test]
fn repeated_false_constant_keeps_assertion_failure_and_unobserved_storage() {
    let compilation = crate::compile(
        r#"
func checked(flag: &Bool) -> String {
    assert(flag == false)
    println("checking")
    assert(false, "expected failure")
    "unreachable"
}
func main() -> Int {
    checked(false)
    42
}
"#,
    )
    .unwrap();
    let before = compilation.shared_program(false).unwrap();
    let (id, body) = before
        .functions()
        .iter()
        .find(|(_, body)| body.name == "checked")
        .unwrap();
    let ir::Terminator::Return(value) = body.blocks.last().unwrap().terminator else {
        panic!("checked must end with its unreachable string result");
    };
    assert!(before.facts(*id).value_types(value).is_empty());
    for optimize in [false, true] {
        let error =
            crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                .unwrap_err();
        assert!(error.message.contains("expected failure"), "{error:?}");
    }
}

fn storage_branch() -> ir::Function {
    let mut values = ir::ValueBuilder::default();
    let inputs = (0..3)
        .map(|home| values.allocate(ir::Type::Opaque, Some(home)))
        .collect::<Vec<_>>();
    let condition = values.allocate(ir::Type::Bool, None);
    let result = values.allocate(ir::Type::Opaque, Some(3));
    ir::Function {
        name: "storage_branch".into(),
        signature: ir::Signature {
            parameters: vec![ir::Type::Opaque; 3],
            result: ir::Type::Opaque,
        },
        parameters: inputs.clone(),
        captures: vec![],
        entry_seeds: vec![],
        entry: ir::Block(0),
        entry_arguments: vec![],
        values: values.finish(),
        blocks: vec![
            ir::BlockData {
                parameters: vec![],
                instructions: vec![
                    I::Portable(P::LoadConstant {
                        destination: condition,
                        constant: 0,
                    })
                    .with_span(0..0),
                ],
                terminator: ir::Terminator::Branch {
                    condition,
                    then_target: ir::Block(1),
                    then_arguments: vec![inputs[0]],
                    else_target: ir::Block(1),
                    else_arguments: vec![inputs[1]],
                },
                terminator_span: 0..0,
            },
            ir::BlockData {
                parameters: vec![result],
                instructions: vec![],
                terminator: ir::Terminator::Return(result),
                terminator_span: 0..0,
            },
        ],
    }
}

#[test]
fn branch_selection_keeps_the_selected_storage_argument() {
    let before = storage_branch();
    before.verify(&HashMap::new()).unwrap();
    let rewrite = Rewrite::for_storage(&before).unwrap();
    // Branch folding proves the condition; preservation checks either original edge,
    // including distinct arguments reaching the same block.
    for selected in 0..3 {
        let mut changed = before.clone();
        changed.blocks[0].terminator = ir::Terminator::Jump {
            target: ir::Block(1),
            arguments: vec![before.parameters[selected]],
        };
        changed.verify(&HashMap::new()).unwrap();
        let result = rewrite.verify_graph(&before, &changed);
        if selected < 2 {
            result.unwrap();
        } else {
            assert!(result.unwrap_err().message.contains("redirected storage"));
        }
    }
}

#[test]
fn preservation_compares_float_patterns_by_bits() {
    let mut before = storage_branch();
    let mut values = before.values.into_builder();
    let result = values.allocate(ir::Type::Bool, None);
    before.values = values.finish();
    before.blocks[0].instructions.push(
        I::Portable(P::MatchPattern {
            destination: result,
            subject: before.parameters[0],
            bindings: vec![],
            pattern: crate::hir::Pattern::Float(f64::from_bits(0x7ff8_0000_0000_0001)),
        })
        .with_span(0..0),
    );
    before.verify(&HashMap::new()).unwrap();
    let rewrite = Rewrite::for_storage(&before).unwrap();
    rewrite.verify_graph(&before, &before).unwrap();
    let mut changed = before.clone();
    let I::Portable(P::MatchPattern { pattern, .. }) =
        &mut changed.blocks[0].instructions[1].instruction
    else {
        unreachable!()
    };
    *pattern = crate::hir::Pattern::Float(f64::from_bits(0x7ff8_0000_0000_0002));
    assert!(rewrite.verify_graph(&before, &changed).is_err());
}

#[test]
fn call_view_refinement_cannot_change_an_independently_constructed_item() {
    let compilation = crate::compile(STORAGE).unwrap();
    let shared = compilation.shared_program(false).unwrap();
    let module = compilation.hir.module_named("main").unwrap();
    let item = compilation.hir.record_named(module, "Item").unwrap();
    let view = compilation.hir.record_named(module, "View").unwrap();
    let item_type = E::Record {
        record: item,
        arguments: vec![],
    };
    let view_type = E::Record {
        record: view,
        arguments: vec![],
    };
    let refinements = Refinements {
        pairs: vec![(item_type, view_type.clone())],
        functions: shared.functions().keys().copied().collect(),
        slots: HashSet::new(),
    };
    let (id, body, value) = shared
        .functions()
        .iter()
        .find_map(|(id, body)| {
            body.blocks
                .iter()
                .flat_map(|block| &block.instructions)
                .find_map(|entry| match entry.instruction {
                    I::Portable(P::MakeRecord {
                        destination,
                        record,
                        ..
                    }) if record == item => Some((id, body, destination)),
                    _ => None,
                })
        })
        .unwrap();
    let facts = shared.facts(*id);
    let places = shared.places(*id);
    let writes = shared.write_bindings(*id);
    let mut changed = facts.clone();
    changed.values[value.index()] = vec![view_type];
    let rewrite = Rewrite::for_storage(body).unwrap();
    assert!(
        rewrite
            .verify_facts_with(
                Evidence {
                    body,
                    facts,
                    places,
                    writes
                },
                Evidence {
                    body,
                    facts: &changed,
                    places,
                    writes
                },
                &refinements,
            )
            .unwrap_err()
            .message
            .contains("original item shape")
    );
}

#[test]
fn valid_ssa_cannot_redirect_borrows_reconstruct_items_or_remove_cleanup() {
    let compilation = crate::compile(STORAGE).unwrap();
    for optimize in [false, true] {
        let shared = compilation.shared_program(optimize).unwrap();
        let mut checked = [false; 3];
        for before in shared.functions().values() {
            let Some(rewrite) = Rewrite::for_storage(before) else {
                continue;
            };
            rewrite.verify_graph(before, before).unwrap();
            for (block, body) in before.blocks.iter().enumerate() {
                for (index, entry) in body.instructions.iter().enumerate() {
                    let mut changed = before.clone();
                    let mut test = None;
                    match &entry.instruction {
                        I::Portable(P::Drop { value }) if !scalar(before.value_type(*value)) => {
                            changed.blocks[block].instructions.remove(index);
                            test = Some(0);
                        }
                        I::Portable(P::MakeRecord { record, .. }) => {
                            let other = shared
                                .metadata()
                                .records
                                .keys()
                                .find(|id| *id != record)
                                .unwrap();
                            let I::Portable(P::MakeRecord { record, .. }) =
                                &mut changed.blocks[block].instructions[index].instruction
                            else {
                                unreachable!()
                            };
                            *record = *other;
                            test = Some(1);
                        }
                        I::Portable(
                            P::MakeWholeReference { object, .. }
                            | P::MakeFieldReference { object, .. }
                            | P::MakeReference { object, .. },
                        ) => {
                            for i in 0..before.values.len() {
                                let other = before.values.value(i).unwrap();
                                if other == *object
                                    || before.value_type(other) != before.value_type(*object)
                                {
                                    continue;
                                }
                                let I::Portable(
                                    P::MakeWholeReference { object, .. }
                                    | P::MakeFieldReference { object, .. }
                                    | P::MakeReference { object, .. },
                                ) = &mut changed.blocks[block].instructions[index].instruction
                                else {
                                    unreachable!()
                                };
                                *object = other;
                                if changed.verify(shared.signatures()).is_ok() {
                                    test = Some(2);
                                    break;
                                }
                            }
                        }
                        _ => {}
                    }
                    if let Some(test) = test {
                        changed.verify(shared.signatures()).unwrap();
                        assert!(
                            rewrite
                                .verify_graph(before, &changed)
                                .unwrap_err()
                                .message
                                .contains(
                                    "storage operation, reference origin, or cleanup obligation"
                                )
                        );
                        checked[test] = true;
                    }
                }
            }
        }
        assert!(
            checked.into_iter().all(|value| value),
            "must exercise all storage violations"
        );
    }
}

#[test]
fn rebuilt_facts_cannot_erase_item_shapes_reference_relationships_or_roots() {
    let compilation = crate::compile(STORAGE).unwrap();
    let shared = compilation.shared_program(false).unwrap();
    let mut checked = [false; 3];
    for (id, body) in shared.functions() {
        let Some(rewrite) = Rewrite::for_storage(body) else {
            continue;
        };
        let facts = shared.facts(*id);
        let places = shared.places(*id);
        let writes = shared.write_bindings(*id);
        let evidence = || Evidence {
            body,
            facts,
            places,
            writes,
        };
        for (i, types) in facts.values.iter().enumerate() {
            let [ty] = types.as_slice() else {
                continue;
            };
            let test = match ty {
                E::Record { .. } => 0,
                E::Reference(_) => 1,
                _ => continue,
            };
            let value = body.values.value(i).unwrap();
            let mut changed = facts.clone();
            changed.values[i] = vec![match ty {
                E::Reference(value) => (**value).clone(),
                _ => E::Erased,
            }];
            assert!(
                rewrite
                    .verify_facts(
                        evidence(),
                        Evidence {
                            facts: &changed,
                            ..evidence()
                        }
                    )
                    .unwrap_err()
                    .message
                    .contains("original item shape or reference relationship")
            );
            checked[test] = true;
            if test == 0 && places.place(value).is_some() {
                let mut changed = body.clone();
                let mut values = changed.values.into_builder();
                values.set_storage_hint(value, Some(u16::MAX));
                changed.values = values.finish();
                let new_places =
                    PlaceFacts::build(&changed, &shared.schemas()[id], facts, writes).unwrap();
                changed.verify(shared.signatures()).unwrap();
                rewrite.verify_graph(body, &changed).unwrap();
                assert!(
                    rewrite
                        .verify_facts(
                            evidence(),
                            Evidence {
                                body: &changed,
                                places: &new_places,
                                ..evidence()
                            }
                        )
                        .unwrap_err()
                        .message
                        .contains("original storage root")
                );
                checked[2] = true;
            }
        }
    }
    assert!(checked.into_iter().all(|value| value));
}

#[test]
fn rewriting_keeps_previous_reference_bindings_and_cleanup_implementations() {
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/symbol_reborrows.fos"
    ))
    .unwrap();
    let shared = compilation.shared_program(false).unwrap();
    let mut checked = false;
    for (id, body) in shared.functions() {
        let Some(rewrite) = Rewrite::for_storage(body) else {
            continue;
        };
        let writes = shared.write_bindings(*id);
        for destination in writes.keys() {
            if !rewrite.protected[destination.index()] {
                continue;
            }
            let facts = shared.facts(*id);
            let places = shared.places(*id);
            let mut changed = writes.clone();
            changed.remove(destination);
            let new_places =
                PlaceFacts::build(body, &shared.schemas()[id], facts, &changed).unwrap();
            rewrite
                .verify_facts(
                    Evidence {
                        body,
                        facts,
                        places,
                        writes,
                    },
                    Evidence {
                        body,
                        facts,
                        places: &new_places,
                        writes: &changed,
                    },
                )
                .unwrap_err();
            checked = true;
        }
    }
    assert!(checked, "must exercise a retained previous binding");

    let compilation = crate::compile(STORAGE).unwrap();
    let shared = compilation.shared_program(false).unwrap();
    let mut changed = shared.program().as_ref().clone();
    let key = *changed
        .metadata
        .dispatch
        .keys()
        .find(|(_, slot)| *slot == crate::types::DEINIT_SLOT)
        .unwrap();
    changed.metadata.dispatch.remove(&key);
    assert!(
        verify_metadata(shared.program(), &changed)
            .unwrap_err()
            .message
            .contains("cleanup implementation")
    );
}

#[test]
fn optimization_preserves_original_items_and_reference_results() {
    for source in [
        STORAGE,
        include_str!("../../../../../tests/fixtures/programs/structural_return_branches.fos"),
        include_str!("../../../../../tests/fixtures/programs/contract_reference_results.fos"),
        include_str!("../../../../../tests/fixtures/programs/constant_contract_branches.fos"),
    ] {
        let compilation = crate::compile(source).unwrap();
        for optimize in [false, true] {
            let shared = compilation.shared_program(optimize).unwrap();
            assert!(
                shared
                    .functions()
                    .values()
                    .any(|body| Rewrite::for_storage(body).is_some())
            );
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }
}
