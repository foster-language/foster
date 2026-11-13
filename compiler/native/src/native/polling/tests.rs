use super::*;
use crate::native::HashMap;

fn graph(edges: &[&[usize]], costs: &[usize], barriers: &[usize]) -> ir::Function {
    let mut values = ir::ValueBuilder::default();
    let flag = values.allocate(ir::Type::Bool, None);
    let blocks = edges
        .iter()
        .enumerate()
        .map(|(block, targets)| {
            let poll = values.allocate(ir::Type::Bool, None);
            let mut instructions = vec![
                ir::Instruction::RuntimeCall {
                    destination: poll,
                    helper: abi::CANCELLATION_POINT,
                    signature: ir::Signature {
                        parameters: vec![],
                        result: ir::Type::Bool,
                    },
                    arguments: vec![],
                }
                .with_span(block * 1000..block * 1000 + 1),
            ];
            for site in 1..costs[block] {
                let destination = values.allocate(ir::Type::Bool, None);
                instructions.push(
                    ir::Instruction::Constant {
                        destination,
                        value: ir::Constant::Bool(true),
                    }
                    .with_span(block * 1000 + site..block * 1000 + site + 1),
                );
            }
            if barriers.contains(&block) {
                let destination = values.allocate(ir::Type::Bool, None);
                instructions.push(
                    ir::Instruction::RuntimeCall {
                        destination,
                        helper: abi::FAILURE_PENDING,
                        signature: ir::Signature {
                            parameters: vec![],
                            result: ir::Type::Bool,
                        },
                        arguments: vec![],
                    }
                    .with_span(block * 1000 + costs[block]..block * 1000 + costs[block] + 1),
                );
            }
            let terminator = match *targets {
                [] => ir::Terminator::Return(flag),
                [target] => ir::Terminator::Jump {
                    target: ir::Block(*target as u32),
                    arguments: vec![],
                },
                [left, right] => ir::Terminator::Branch {
                    condition: flag,
                    then_target: ir::Block(*left as u32),
                    then_arguments: vec![],
                    else_target: ir::Block(*right as u32),
                    else_arguments: vec![],
                },
                _ => unreachable!(),
            };
            ir::BlockData {
                parameters: vec![],
                instructions,
                terminator,
                terminator_span: 0..0,
            }
        })
        .collect();
    ir::Function {
        name: "polling".into(),
        signature: ir::Signature {
            parameters: vec![ir::Type::Bool],
            result: ir::Type::Bool,
        },
        parameters: vec![flag],
        captures: vec![],
        entry_seeds: vec![],
        entry: ir::Block(0),
        entry_arguments: vec![],
        values: values.finish(),
        blocks,
    }
}

fn check(mut function: ir::Function, kept: &[usize]) -> ir::Function {
    function.verify(&HashMap::new()).unwrap();
    let mut cleanup = FailureCleanup::default();
    let mut original = HashMap::new();
    for (block, body) in function.blocks.iter().enumerate() {
        for (site, instruction) in body.instructions.iter().enumerate() {
            cleanup
                .values
                .insert((block, site), instruction.destinations());
            original.insert(instruction.span.start, instruction.destinations());
        }
    }
    let mut ownership = no_actions(&function);
    run(&mut function, &mut cleanup, &mut ownership);
    function.verify(&HashMap::new()).unwrap();
    let retained: Vec<_> = function
        .blocks
        .iter()
        .enumerate()
        .filter_map(|(b, body)| {
            body.instructions
                .first()
                .is_some_and(|i| is_poll(&i.instruction))
                .then_some(b)
        })
        .collect();
    assert_eq!(retained, kept);
    for (block, body) in function.blocks.iter().enumerate() {
        for (site, instruction) in body.instructions.iter().enumerate() {
            assert_eq!(
                cleanup.values[&(block, site)],
                original[&instruction.span.start]
            );
        }
    }
    assert_eq!(
        cleanup.values.len(),
        function
            .blocks
            .iter()
            .map(|b| b.instructions.len())
            .sum::<usize>()
    );
    function
}

#[test]
fn diamonds_and_joins_share_the_entry_poll() {
    check(graph(&[&[1, 2], &[3], &[3], &[]], &[1, 2, 3, 2], &[]), &[0]);
}

#[test]
fn maximum_path_budget_not_shortest_or_sum_controls_joins() {
    // The longer arm exactly fills the budget. The join must poll even though
    // the other predecessor is close to entry. Equal short arms do not add up.
    check(
        graph(&[&[1, 2], &[3], &[3], &[]], &[1, 63, 1, 1], &[]),
        &[0, 3],
    );
    check(
        graph(&[&[1, 2], &[3], &[3], &[]], &[1, 32, 32, 1], &[]),
        &[0],
    );
}

#[test]
fn long_acyclic_paths_and_large_blocks_keep_bounded_regions() {
    check(
        graph(&[&[1], &[2], &[3], &[4], &[]], &[32, 32, 32, 32, 1], &[]),
        &[0, 2, 4],
    );
    check(graph(&[&[1], &[2], &[]], &[1, 65, 1], &[]), &[0, 1, 2]);
}

#[test]
fn loops_nested_loops_and_irreducible_cycles_keep_polls() {
    check(graph(&[&[1], &[2, 3], &[1], &[]], &[1; 4], &[]), &[0, 1]);
    check(
        graph(&[&[1], &[2, 4], &[3, 1], &[2], &[]], &[1; 5], &[]),
        &[0, 1, 2],
    );
    check(graph(&[&[1, 2], &[2], &[1, 3], &[]], &[1; 4], &[]), &[0, 1]);
    check(graph(&[&[0]], &[1], &[]), &[0]);
}

#[test]
fn opaque_operations_and_the_following_block_keep_polls() {
    check(graph(&[&[1], &[2], &[3], &[]], &[1; 4], &[1]), &[0, 1, 2]);
}

#[test]
fn unreachable_blocks_and_cycles_without_header_polls_are_conservative() {
    check(graph(&[&[], &[1]], &[1; 2], &[]), &[0, 1]);
    let mut function = graph(&[&[1], &[2], &[1]], &[1; 3], &[]);
    let removed = function.blocks[1].instructions.remove(0);
    function.entry_seeds.extend(removed.destinations());
    check(function, &[0, 2]);
}

#[test]
fn managed_operands_are_not_scalar_even_when_result_is_bool() {
    let mut function = graph(&[&[1], &[2], &[]], &[1; 3], &[]);
    let mut values = function.values.into_builder();
    let text = values.allocate(ir::Type::String, None);
    let result = values.allocate(ir::Type::Bool, None);
    function.entry_seeds.push(text);
    function.values = values.finish();
    let instruction = ir::Instruction::Binary {
        destination: result,
        operator: crate::native::BinaryOp::Equal,
        left: text,
        right: text,
    };
    assert!(!scalar_step(&instruction, &function));
    function.blocks[1]
        .instructions
        .push(instruction.with_span(1001..1002));
    check(function, &[0, 1, 2]);
}

#[test]
fn nonaddressable_managed_ssa_transports_do_not_execute_resource_actions() {
    let mut function = graph(&[&[1], &[2], &[]], &[1; 3], &[]);
    let mut values = function.values.into_builder();
    let text = values.allocate(ir::Type::String, None);
    let parameter = values.allocate(ir::Type::String, None);
    function.entry_seeds.push(text);
    function.values = values.finish();
    function.blocks[1].parameters.push(parameter);
    let ir::Terminator::Jump { arguments, .. } = &mut function.blocks[0].terminator else {
        unreachable!()
    };
    arguments.push(text);
    check(function, &[0]);
}

#[test]
fn exhaustive_small_graph_paths_have_bounded_work_and_no_poll_free_cycles() {
    let options: [&[usize]; 7] = [&[], &[0], &[1], &[2], &[0, 1], &[0, 2], &[1, 2]];
    let costs = [1, 31, 34];
    for a in options {
        for b in options {
            for c in options {
                let edges = [a, b, c];
                let mut function = graph(&edges, &costs, &[]);
                let mut ownership = no_actions(&function);
                run(
                    &mut function,
                    &mut FailureCleanup::default(),
                    &mut ownership,
                );
                function.verify(&HashMap::new()).unwrap();
                let has_poll = |b: usize| {
                    function.blocks[b]
                        .instructions
                        .first()
                        .is_some_and(|i| is_poll(&i.instruction))
                };
                assert!(has_poll(0));
                let mut reachable = [false; 3];
                let mut pending = vec![0];
                while let Some(block) = pending.pop() {
                    if !reachable[block] {
                        reachable[block] = true;
                        pending.extend(edges[block]);
                    }
                }
                for start in 0..3 {
                    if !reachable[start] || !has_poll(start) {
                        continue;
                    }
                    // Independently enumerate paths until the next retained poll. A
                    // poll-free cycle eventually exceeds the positive work bound too.
                    let mut paths: Vec<_> =
                        edges[start].iter().map(|&b| (b, costs[start])).collect();
                    while let Some((block, before)) = paths.pop() {
                        if has_poll(block) {
                            continue;
                        }
                        let distance = before + costs[block];
                        assert!(distance <= MAX_REGION, "unbounded route: {edges:?}");
                        paths.extend(edges[block].iter().map(|&b| (b, distance)));
                    }
                }
            }
        }
    }
}

fn no_actions(function: &ir::Function) -> Vec<Vec<OwnershipEffects>> {
    function
        .blocks
        .iter()
        .map(|b| vec![OwnershipEffects::default(); b.instructions.len()])
        .collect()
}

#[test]
fn primitive_reference_work_and_checked_code_points_share_a_bounded_poll_region() {
    for case in 0..5 {
        let mut function = graph(&[&[1], &[2], &[]], &[1; 3], &[]);
        let mut values = function.values.into_builder();
        let pointer = values.allocate(ir::Type::Opaque, None);
        let number = values.allocate(ir::Type::Int, None);
        let result = values.allocate(
            if case == 0 {
                ir::Type::Int
            } else if case == 4 {
                ir::Type::CodePoint
            } else if case == 1 || case == 3 {
                ir::Type::Unit
            } else {
                ir::Type::Opaque
            },
            None,
        );
        function.parameters.push(pointer);
        function.signature.parameters.push(ir::Type::Opaque);
        function.entry_seeds.push(number);
        function.values = values.finish();
        let op = if case == 4 {
            ir::Instruction::Portable(ir::PortableInstruction::Builtin {
                destination: result,
                builtin: crate::intrinsics::Builtin::FromCodePoint,
                arguments: vec![number],
            })
        } else {
            let (helper, args) = match case {
                0 => (abi::REF_LOAD_I64, vec![pointer]),
                1 => (abi::REF_STORE_I64, vec![pointer, number]),
                2 => (abi::REF_LOAD_PTR, vec![pointer]),
                _ => (abi::REF_STORE_PTR, vec![pointer, pointer]),
            };
            ir::Instruction::RuntimeCall {
                destination: result,
                helper,
                signature: ir::Signature {
                    parameters: args.iter().map(|v| function.value_type(*v)).collect(),
                    result: function.value_type(result),
                },
                arguments: args,
            }
        };
        function.blocks[1]
            .instructions
            .push(op.with_span(1001..1002));
        check(function, if case == 3 { &[0, 1, 2] } else { &[0] });
    }
}

#[test]
fn unpolled_abi_prologues_preserve_each_first_poll_without_disabling_coalescing() {
    for (edges, kept) in [
        (vec![vec![1], vec![2], vec![]], vec![1]),
        (vec![vec![1, 2], vec![3], vec![3], vec![]], vec![1, 2]),
    ] {
        let refs = edges.iter().map(|e| e.as_slice()).collect::<Vec<_>>();
        let mut function = graph(&refs, &vec![1; edges.len()], &[]);
        let poll = function.blocks[0].instructions.remove(0);
        function.entry_seeds.extend(poll.destinations());
        check(function, &kept);
    }
}

#[test]
fn explicit_ownership_actions_and_addressable_edge_homes_keep_both_boundaries() {
    let mut function = graph(&[&[1], &[2], &[]], &[1, 2, 1], &[]);
    let mut effects = no_actions(&function);
    effects[1][1].overwrites.push(crate::native::Release {
        source: crate::native::OwnershipSource::Value(function.parameters[0]),
        layout: crate::native::LayoutId(0),
    });
    run(&mut function, &mut FailureCleanup::default(), &mut effects);
    assert!(
        function
            .blocks
            .iter()
            .all(|b| is_poll(&b.instructions[0].instruction))
    );

    let mut function = graph(&[&[1], &[2], &[], &[]], &[1; 4], &[]);
    let mut values = function.values.into_builder();
    let source = values.allocate(ir::Type::Int, Some(9));
    let parameter = values.allocate(ir::Type::Int, Some(9));
    let reference = values.allocate(ir::Type::Opaque, None);
    function.entry_seeds.push(source);
    function.values = values.finish();
    function.blocks[1].parameters.push(parameter);
    let ir::Terminator::Jump { arguments, .. } = &mut function.blocks[0].terminator else {
        unreachable!()
    };
    arguments.push(source);
    function.blocks[3].instructions.push(
        ir::Instruction::Portable(ir::PortableInstruction::MakeWholeReference {
            destination: reference,
            pointee_type: crate::codegen::types::ExecutableType::Integer,
            object: source,
        })
        .with_span(3001..3002),
    );
    check(function, &[0, 1, 2, 3]);
}
