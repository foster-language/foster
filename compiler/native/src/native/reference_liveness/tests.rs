use super::*;

#[test]
fn dead_snapshot_cycles_are_pruned_without_losing_owners_homes_or_reads() {
    for case in 0..8 {
        let mut values = ir::ValueBuilder::default();
        let pointer = values.allocate(NativeType::Opaque, None);
        let condition = values.allocate(NativeType::Bool, None);
        let ty = if matches!(case, 2 | 7) {
            NativeType::Int
        } else {
            NativeType::Object(LayoutId(17))
        };
        let owned = values.allocate(ty, None);
        let transport = values.allocate(NativeType::Int, None);
        let entry_dead = values.allocate(NativeType::Int, None);
        let number = values.allocate(NativeType::Int, None);
        let snapshot = values.allocate(ty, None);
        let carried = values.allocate(ty, if matches!(case, 2 | 5) { Some(9) } else { None });
        let count = values.allocate(NativeType::Int, None);
        let exit_snapshot = values.allocate(ty, None);
        let exit_count = values.allocate(NativeType::Int, None);
        let poll = values.allocate(NativeType::Bool, None);
        let home = values.allocate(NativeType::Int, Some(9));
        let reference = values.allocate(NativeType::Opaque, None);
        let entry_ops = vec![
            ir::Instruction::Constant {
                destination: number,
                value: ir::Constant::Integer(42),
            },
            ir::Instruction::Constant {
                destination: home,
                value: ir::Constant::Integer(0),
            },
            ir::Instruction::RuntimeCall {
                destination: snapshot,
                helper: if matches!(case, 2 | 7) {
                    abi::REF_LOAD_I64
                } else {
                    abi::REF_LOAD_PTR
                },
                signature: ir::Signature {
                    parameters: vec![NativeType::Opaque],
                    result: ty,
                },
                arguments: vec![pointer],
            },
        ];
        let mut body = vec![ir::Instruction::RuntimeCall {
            destination: poll,
            helper: abi::CANCELLATION_POINT,
            signature: ir::Signature {
                parameters: vec![],
                result: NativeType::Bool,
            },
            arguments: vec![],
        }];
        if case == 2 {
            // The phi writes a shared, addressable home even though its SSA name
            // has no ordinary use. Another name takes the address of that home.
            body.push(ir::Instruction::Portable(Instruction::MakeWholeReference {
                destination: reference,
                pointee_type: ExecutableType::Integer,
                object: home,
            }));
        }
        let span = |ops: Vec<ir::Instruction>| ops.into_iter().map(|i| i.with_span(0..0)).collect();
        let mut function = ir::Function {
            name: format!("snapshot_cycle_{case}"),
            signature: ir::Signature {
                parameters: vec![NativeType::Opaque, NativeType::Bool, ty, NativeType::Int],
                result: if case == 4 { ty } else { NativeType::Int },
            },
            parameters: vec![pointer, condition, owned, transport],
            captures: vec![],
            entry_seeds: if case == 2 { vec![] } else { vec![reference] },
            entry: ir::Block(0),
            entry_arguments: vec![transport],
            values: values.finish(),
            blocks: vec![
                ir::BlockData {
                    parameters: vec![entry_dead],
                    instructions: span(entry_ops),
                    terminator: if case == 3 {
                        ir::Terminator::Branch {
                            condition,
                            then_target: ir::Block(1),
                            then_arguments: vec![snapshot, number],
                            else_target: ir::Block(1),
                            else_arguments: vec![owned, number],
                        }
                    } else {
                        ir::Terminator::Jump {
                            target: ir::Block(1),
                            arguments: vec![snapshot, number],
                        }
                    },
                    terminator_span: 0..0,
                },
                ir::BlockData {
                    parameters: vec![carried, count],
                    instructions: span(body),
                    terminator: ir::Terminator::Branch {
                        condition,
                        then_target: ir::Block(1),
                        then_arguments: vec![carried, count],
                        else_target: ir::Block(2),
                        else_arguments: vec![carried, count],
                    },
                    terminator_span: 0..0,
                },
                ir::BlockData {
                    parameters: vec![exit_snapshot, exit_count],
                    instructions: span(if case == 6 {
                        vec![ir::Instruction::Portable(Instruction::Drop {
                            value: exit_snapshot,
                        })]
                    } else {
                        vec![]
                    }),
                    terminator: ir::Terminator::Return(if matches!(case, 4 | 7) {
                        exit_snapshot
                    } else {
                        exit_count
                    }),
                    terminator_span: 0..0,
                },
            ],
        };
        let mut cleanup = FailureCleanup::default();
        if case == 1 {
            cleanup.values.insert((1, 0), vec![carried]);
        }
        function.verify(&HashMap::new()).unwrap();
        run(&mut function, &mut cleanup);
        function.verify(&HashMap::new()).unwrap();
        let dead = matches!(case, 0 | 5);
        assert_eq!(
            function.blocks[1].parameters.len(),
            if dead || matches!(case, 4 | 7) { 1 } else { 2 },
            "case {case}"
        );
        assert_eq!(
            function.blocks[2].parameters.len(),
            if matches!(case, 3 | 6) { 2 } else { 1 },
            "case {case}"
        );
        assert!(function.blocks[0].parameters.is_empty());
        assert!(function.entry_arguments.is_empty());
        assert_eq!(
            function.parameters.len(),
            4,
            "the external ABI stays intact"
        );
        assert_eq!(
            function.blocks[0].instructions.len(),
            if dead { 2 } else { 3 },
            "case {case}"
        );
        assert_eq!(
            function.blocks[1].instructions.len(),
            if case == 2 { 2 } else { 1 }
        );
        if dead {
            assert!(function.entry_seeds.contains(&snapshot));
        }
        if case == 1 {
            assert_eq!(cleanup.values[&(1, 0)], vec![carried]);
        }
        if case == 5 {
            assert_eq!(function.values.hint(carried.index()), None);
        }
        let seeds = function.entry_seeds.len();
        run(&mut function, &mut cleanup);
        function.verify(&HashMap::new()).unwrap();
        assert_eq!(function.entry_seeds.len(), seeds, "idempotent pass");
    }
}

#[test]
fn a_managed_transport_cycle_needs_a_borrowed_anchor_and_no_unknown_input() {
    let mut values = ir::ValueBuilder::default();
    let ids: [ir::Value; 4] = std::array::from_fn(|_| values.allocate(NativeType::Opaque, None));
    let value = |i: usize| ids[i];
    let parameters = [true, true, false, false];
    let mut inputs = vec![vec![value(1)], vec![value(0)], vec![], vec![]];
    let reads = [false, false, true, false];
    assert_eq!(
        borrowed_transports(&parameters, &inputs, &reads),
        vec![false; 4]
    );
    inputs[0].push(value(2));
    assert_eq!(
        borrowed_transports(&parameters, &inputs, &reads),
        vec![true, true, false, false]
    );
    inputs[1].push(value(3));
    assert_eq!(
        borrowed_transports(&parameters, &inputs, &reads),
        vec![false; 4]
    );
}
