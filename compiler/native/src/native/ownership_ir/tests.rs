use super::*;

#[test]
fn local_owner_cfg_rejects_leaks_double_releases_and_use_after_transfer() {
    use OwnershipOperation::*;
    let id = ResourceId(0);
    let region = OwnershipRegion::buffer_append(LayoutId(0));
    region.verify().unwrap();
    let mut broken = region.clone();
    broken.blocks[2].operations.clear();
    assert!(broken.verify().unwrap_err().contains("live owners"));
    let mut broken = region.clone();
    broken.blocks[2].operations.push(Release(id));
    assert!(broken.verify().unwrap_err().contains("twice"));
    let mut broken = region.clone();
    broken.blocks[1].operations.push(Borrow(id));
    assert!(broken.verify().unwrap_err().contains("unavailable"));
    let mut broken = region.clone();
    broken.blocks[1].terminator = OwnershipTerminator::Jump(2);
    assert!(broken.verify().unwrap_err().contains("join"));
    let mut broken = region;
    broken.blocks[0].operations.push(Acquire(id));
    assert!(broken.verify().unwrap_err().contains("twice"));
}

#[test]
fn local_owner_cfg_checks_loop_back_edges_and_invalid_successors() {
    use OwnershipOperation::*;
    use OwnershipTerminator::*;
    let id = ResourceId(0);
    let mut region = OwnershipRegion {
        resources: vec![Resource {
            kind: ResourceKind::HostResponse,
            binding: None,
        }],
        blocks: vec![
            OwnershipBlock {
                operations: vec![],
                terminator: Jump(1),
            },
            OwnershipBlock {
                operations: vec![Acquire(id)],
                terminator: Branch {
                    success: 2,
                    failure: 3,
                },
            },
            OwnershipBlock {
                operations: vec![Borrow(id), Release(id)],
                terminator: Jump(1),
            },
            OwnershipBlock {
                operations: vec![Release(id)],
                terminator: Return,
            },
        ],
    };
    region.verify().unwrap();
    region.blocks[2].operations.pop();
    assert!(region.verify().unwrap_err().contains("join"));
    region.blocks[2].terminator = Jump(99);
    assert!(region.verify().unwrap_err().contains("successor"));
}

#[test]
fn native_verifier_rejects_missing_retains_transfers_and_failure_releases() {
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/contract_owned_results.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let prepared = prepare_with_options(&compilation, CompileOptions { optimize }).unwrap();
        let mut checked = [false; 3];
        for function in prepared.functions() {
            let check = |effects: &[Vec<OwnershipEffects>]| {
                verify(
                    &function.ir,
                    effects,
                    &function.home_types,
                    prepared.environment(),
                )
            };
            check(function.ownership()).unwrap();
            for (block, entries) in function.ownership().iter().enumerate() {
                for (site, entry) in entries.iter().enumerate() {
                    if entry.retain_result.is_some() && !checked[0] {
                        let mut effects = function.ownership().to_vec();
                        effects[block][site].retain_result = None;
                        assert!(check(&effects).unwrap_err().to_string().contains("retain"));
                        checked[0] = true;
                    }
                    if !entry.transfers.is_empty() && !checked[1] {
                        let mut effects = function.ownership().to_vec();
                        effects[block][site].transfers.clear();
                        assert!(
                            check(&effects)
                                .unwrap_err()
                                .to_string()
                                .contains("transfer")
                        );
                        checked[1] = true;
                    }
                    if !entry.failure.releases.is_empty() && !checked[2] {
                        let mut effects = function.ownership().to_vec();
                        effects[block][site].failure.releases.pop();
                        assert!(
                            check(&effects)
                                .unwrap_err()
                                .to_string()
                                .contains("failure leaks")
                        );
                        let mut effects = function.ownership().to_vec();
                        effects[block][site]
                            .failure
                            .releases
                            .push(entry.failure.releases[0]);
                        assert!(
                            check(&effects)
                                .unwrap_err()
                                .to_string()
                                .contains("duplicate failure")
                        );
                        checked[2] = true;
                    }
                }
            }
        }
        assert_eq!(checked, [true; 3]);
    }
}

#[test]
fn native_verifier_rejects_extra_drops_and_leaking_normal_returns() {
    let compilation =
        crate::compile("func main() -> Int { let text = \"held\"\nassert(text == \"held\")\n42 }")
            .unwrap();
    for optimize in [false, true] {
        let prepared = prepare_with_options(&compilation, CompileOptions { optimize }).unwrap();
        let function = prepared
            .functions()
            .iter()
            .find(|f| f.source_function() == prepared.main)
            .unwrap();
        let (block, site) = function
            .ownership()
            .iter()
            .enumerate()
            .flat_map(|(block, sites)| {
                sites
                    .iter()
                    .enumerate()
                    .filter(|(_, effects)| effects.release.is_some())
                    .map(move |(site, _)| (block, site))
            })
            .next_back()
            .unwrap();
        let mut body = function.ir.clone();
        let mut effects = function.ownership().to_vec();
        let repeated = body.blocks[block].instructions[site].clone();
        body.blocks[block].instructions.insert(site + 1, repeated);
        let repeated = effects[block][site].clone();
        effects[block].insert(site + 1, repeated);
        assert!(
            verify(
                &body,
                &effects,
                &function.home_types,
                prepared.environment()
            )
            .unwrap_err()
            .to_string()
            .contains("unavailable owner")
        );
        let mut body = function.ir.clone();
        let mut effects = function.ownership().to_vec();
        body.blocks[block].instructions.remove(site);
        effects[block].remove(site);
        assert!(
            verify(
                &body,
                &effects,
                &function.home_types,
                prepared.environment()
            )
            .unwrap_err()
            .to_string()
            .contains("leaks")
        );
    }
}

#[test]
fn pattern_owners_are_keyed_by_binding_and_verified_before_lowering() {
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/native_pattern_ownership.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let prepared = prepare_with_options(&compilation, CompileOptions { optimize }).unwrap();
        let mut checked = false;
        for function in prepared.functions() {
            for (block, sites) in function.ownership().iter().enumerate() {
                for (site, entry) in sites.iter().enumerate() {
                    let Some(pattern) = &entry.pattern else {
                        continue;
                    };
                    pattern.verify().unwrap();
                    if pattern
                        .bindings
                        .iter()
                        .any(|binding| binding.layout.is_some())
                    {
                        let mut effects = function.ownership().to_vec();
                        effects[block][site].pattern.as_mut().unwrap().bindings[0].acquired ^= true;
                        assert!(
                            verify(
                                &function.ir,
                                &effects,
                                &function.home_types,
                                prepared.environment()
                            )
                            .is_err()
                        );
                        checked = true;
                    }
                }
            }
        }
        assert!(checked, "fixture must exercise managed pattern bindings");
    }
}

#[test]
fn native_verifier_requires_caller_store_and_rejected_dispatch_owners() {
    for source in [
        include_str!("../../../../../tests/fixtures/programs/contract_reference_parameters.fos"),
        include_str!("../../../../../tests/fixtures/programs/native_dispatch_ownership.fos"),
    ] {
        let compilation = crate::compile(source).unwrap();
        for optimize in [false, true] {
            let prepared = prepare_with_options(&compilation, CompileOptions { optimize }).unwrap();
            let mut checked = false;
            for function in prepared.functions() {
                for (block, sites) in function.ownership().iter().enumerate() {
                    for (site, entry) in sites.iter().enumerate() {
                        if entry.store.is_some() || !entry.dispatch_failure.releases.is_empty() {
                            let mut effects = function.ownership().to_vec();
                            effects[block][site].store = None;
                            effects[block][site].dispatch_failure.releases.clear();
                            assert!(
                                verify(
                                    &function.ir,
                                    &effects,
                                    &function.home_types,
                                    prepared.environment()
                                )
                                .is_err()
                            );
                            checked = true;
                        }
                    }
                }
            }
            assert!(checked);
        }
    }
}

#[test]
fn ownership_flow_handles_addressable_locals_across_branch_coverage() {
    let compilation = crate::compile(include_str!(
        "../../../../../tests/fixtures/programs/branch_coverage.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let prepared = prepare_with_options(&compilation, CompileOptions { optimize }).unwrap();
        let mut checked = false;
        for function in prepared.functions() {
            // Source lowering now releases owned bindings before replacement.
            // Exercise native IR's replacement protocol by removing only a
            // release whose addressable home is written again in the same block.
            let mut body = function.ir.clone();
            let addressable = super::super::optimization::addressable_homes(&body);
            for block in &mut body.blocks {
                let removed = block
                    .instructions
                    .iter()
                    .enumerate()
                    .filter_map(|(site, entry)| {
                        let ir::Instruction::Portable(ir::PortableInstruction::Drop { value }) =
                            entry.instruction
                        else {
                            return None;
                        };
                        let home = body
                            .values
                            .hint(value.index())
                            .filter(|home| addressable.contains(home))?;
                        block.instructions[site + 1..]
                            .iter()
                            .any(|later| {
                                later
                                    .destinations()
                                    .iter()
                                    .any(|value| body.values.hint(value.index()) == Some(home))
                            })
                            .then_some(site)
                    })
                    .collect::<Vec<_>>();
                for site in removed.into_iter().rev() {
                    block.instructions.remove(site);
                }
            }
            let ownership =
                plan(&body, &FailureCleanup::default(), prepared.environment()).unwrap();
            for (block, sites) in ownership.iter().enumerate() {
                for (site, entry) in sites.iter().enumerate() {
                    if !entry.overwrites.is_empty() {
                        let mut effects = ownership.clone();
                        effects[block][site].overwrites.clear();
                        assert!(
                            verify(
                                &body,
                                &effects,
                                &function.home_types,
                                prepared.environment()
                            )
                            .unwrap_err()
                            .to_string()
                            .contains("storage replacement")
                        );
                        let mut effects = ownership.clone();
                        effects[block][site].failure_after_result.releases.clear();
                        assert!(
                            verify(
                                &body,
                                &effects,
                                &function.home_types,
                                prepared.environment()
                            )
                            .unwrap_err()
                            .to_string()
                            .contains("failure leaks")
                        );
                        checked = true;
                    }
                }
            }
        }
        assert!(checked);
    }
}
