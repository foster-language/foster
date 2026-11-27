//! May-initialized homes at CFG entries. Unavailable homes need no SSA parameter.
use crate::codegen::storage::{Instruction, Slot, analysis};
use std::collections::VecDeque;

pub(super) struct Availability {
    entries: Vec<u64>,
    reachable: Vec<bool>,
    words: usize,
}
impl Availability {
    pub(super) fn contains(&self, block: usize, slot: Slot) -> bool {
        // Preserve unexecuted construction blocks without inventing reachability.
        !self.reachable[block]
            || self.entries[block * self.words + usize::from(slot.0) / 64] & (1 << (slot.0 % 64))
                != 0
    }
}
pub(super) fn analyze(
    instructions: &[Instruction],
    incoming: usize,
    slots: usize,
    leaders: &[usize],
) -> Option<Availability> {
    let words = slots.div_ceil(64);
    let cells = leaders.len().checked_mul(words)?;
    // Three dense matrices total at most 24 MiB. Above this budget retain the
    // old conservative SSA parameters; no availability proof is assumed.
    if cells > 1 << 20 {
        return None;
    }
    let mut generate = vec![0u64; cells];
    let mut kill = vec![0u64; cells];
    let mut successors = Vec::with_capacity(leaders.len());
    for (block, &start) in leaders.iter().enumerate() {
        let end = leaders
            .get(block + 1)
            .copied()
            .unwrap_or(instructions.len());
        for instruction in &instructions[start..end] {
            for slot in analysis::definitions(instruction) {
                let cell = block * words + usize::from(slot.0) / 64;
                let bit = 1 << (slot.0 % 64);
                if matches!(instruction, Instruction::Drop { .. }) {
                    generate[cell] &= !bit;
                    kill[cell] |= bit;
                } else {
                    generate[cell] |= bit;
                    kill[cell] &= !bit;
                }
            }
        }
        successors.push(
            analysis::successors(instructions, end - 1)
                .into_iter()
                .map(|index| leaders.partition_point(|&start| start <= index) - 1)
                .collect::<Vec<_>>(),
        );
    }
    let mut entries = vec![0u64; cells];
    for slot in 0..incoming {
        entries[slot / 64] |= 1 << (slot % 64);
    }
    let mut reachable = vec![false; leaders.len()];
    reachable[0] = true;
    let mut pending = VecDeque::from([0]);
    let mut queued = vec![false; leaders.len()];
    queued[0] = true;
    while let Some(block) = pending.pop_front() {
        queued[block] = false;
        for &target in &successors[block] {
            let mut changed = !reachable[target];
            reachable[target] = true;
            for word in 0..words {
                let source = block * words + word;
                let destination = target * words + word;
                let value = (entries[source] & !kill[source]) | generate[source];
                let merged = entries[destination] | value;
                changed |= merged != entries[destination];
                entries[destination] = merged;
            }
            if changed && !queued[target] {
                queued[target] = true;
                pending.push_back(target);
            }
        }
    }
    Some(Availability {
        entries,
        reachable,
        words,
    })
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    fn load(slot: u16) -> Instruction {
        Instruction::LoadConstant {
            destination: Slot(slot),
            constant: 0,
        }
    }
    #[test]
    fn first_writes_do_not_read_uninitialized_homes() {
        let result = analyze(
            &[load(1), Instruction::Return { source: Slot(1) }],
            1,
            2,
            &[0],
        )
        .unwrap();
        assert!(result.contains(0, Slot(0)));
        assert!(!result.contains(0, Slot(1)));
    }
    #[test]
    fn loop_carried_bindings_remain_but_dropped_temporaries_are_fresh() {
        for dropped in [false, true] {
            let mut instructions = vec![load(1)];
            if dropped {
                instructions.push(Instruction::Drop { register: Slot(1) });
            }
            instructions.push(Instruction::Jump { target: 0 });
            let result = analyze(&instructions, 1, 2, &[0]).unwrap();
            assert!(result.contains(0, Slot(0)));
            assert_eq!(result.contains(0, Slot(1)), !dropped);
        }
    }
    #[test]
    fn one_surviving_path_keeps_previous_bindings_at_the_join() {
        let instructions = vec![
            load(1),
            Instruction::JumpIfFalse {
                condition: Slot(0),
                target: 3,
            },
            Instruction::Drop { register: Slot(1) },
            Instruction::Jump { target: 0 },
        ];
        let result = analyze(&instructions, 1, 2, &[0, 2, 3]).unwrap();
        assert!(result.contains(0, Slot(1)));
        assert!(result.contains(2, Slot(1)));
    }
    #[test]
    fn block_availability_matches_instruction_path_fixed_point() {
        let mut random = 42u64;
        for _ in 0..96 {
            let mut instructions = Vec::new();
            for _ in 0..12 {
                random = random.wrapping_mul(6364136223846793005).wrapping_add(1);
                let slot = Slot(1 + ((random >> 16) % 3) as u16);
                instructions.push(match (random >> 32) % 4 {
                    0 => load(slot.0),
                    1 => Instruction::Drop { register: slot },
                    2 => Instruction::Jump {
                        target: ((random >> 40) % 13) as usize,
                    },
                    _ => Instruction::JumpIfFalse {
                        condition: Slot(0),
                        target: ((random >> 40) % 13) as usize,
                    },
                });
            }
            instructions.push(Instruction::Return { source: Slot(0) });
            let mut leaders = vec![0];
            for (index, instruction) in instructions.iter().enumerate() {
                if let Instruction::Jump { target } | Instruction::JumpIfFalse { target, .. } =
                    instruction
                {
                    leaders.push(*target);
                    if index + 1 < instructions.len() {
                        leaders.push(index + 1);
                    }
                }
            }
            leaders.sort_unstable();
            leaders.dedup();
            let actual = analyze(&instructions, 1, 4, &leaders).unwrap();
            let mut entries = vec![None::<HashSet<Slot>>; instructions.len()];
            entries[0] = Some(HashSet::from([Slot(0)]));
            loop {
                let mut changed = false;
                for (index, instruction) in instructions.iter().enumerate() {
                    let Some(mut outgoing) = entries[index].clone() else {
                        continue;
                    };
                    if let Instruction::Drop { register } = instruction {
                        outgoing.remove(register);
                    } else {
                        outgoing.extend(analysis::definitions(instruction));
                    }
                    for next in analysis::successors(&instructions, index) {
                        if let Some(previous) = &mut entries[next] {
                            let before = previous.len();
                            previous.extend(&outgoing);
                            changed |= before != previous.len();
                        } else {
                            entries[next] = Some(outgoing.clone());
                            changed = true;
                        }
                    }
                }
                if !changed {
                    break;
                }
            }
            for (block, &leader) in leaders.iter().enumerate() {
                for slot in 0..4 {
                    assert_eq!(
                        actual.contains(block, Slot(slot)),
                        entries[leader]
                            .as_ref()
                            .is_none_or(|set| set.contains(&Slot(slot)))
                    );
                }
            }
        }
    }

    #[test]
    fn oversized_availability_keeps_conservative_parameters() {
        let instructions = vec![load(1); 1025];
        let leaders = (0..instructions.len()).collect::<Vec<_>>();
        assert!(analyze(&instructions, 1, 65536, &leaders).is_none());
    }
    #[test]
    fn cleanup_does_not_clear_shared_empty_sentinels() {
        use crate::codegen::{ir, metadata::Constant, storage, types::ExecutableType};
        let instructions = vec![
            Instruction::Jump { target: 1 },
            Instruction::Drop { register: Slot(1) },
            Instruction::Jump { target: 3 },
            Instruction::Drop { register: Slot(1) },
            load(0),
            Instruction::Return { source: Slot(0) },
        ];
        let function = storage::Function {
            name: "empty_cleanup".into(),
            intrinsic_stub: false,
            parameters: vec![],
            returns_reference: false,
            captures: 0,
            capture_types: vec![],
            result_type: ExecutableType::Integer,
            registers: 2,
            body: storage::InstructionBody::try_from_parts(
                instructions.clone(),
                vec![0..0; instructions.len()],
            )
            .unwrap(),
        };
        let (sealed, _) = super::super::seal_function_with_evidence(
            &[Constant::Integer(42)],
            &Default::default(),
            &function,
        )
        .unwrap();
        assert!(!sealed.entry_seeds.is_empty());
        for block in &sealed.blocks {
            for instruction in &block.instructions {
                if let ir::Instruction::Portable(ir::PortableInstruction::Drop { value }) =
                    &instruction.instruction
                {
                    assert!(!sealed.entry_seeds.contains(value));
                }
            }
        }
    }
    #[test]
    fn fresh_branch_temporaries_keep_ssa_size_linear() {
        let branches = 80;
        let mut source = "func main() -> Int {\nlet flag = true\n".to_owned();
        for _ in 0..branches {
            source.push_str("if flag { let part = \"a\" + \"b\"\nassert(part == \"ab\") }\n");
        }
        source.push_str("42\n}\n");
        let compilation = crate::compile(&source).unwrap();
        let shared = compilation.shared_program(false).unwrap();
        let main = shared
            .functions()
            .values()
            .find(|f| f.name == "main")
            .unwrap();
        assert!(
            main.values.len() < branches * 32,
            "{} values for {branches} independent branches",
            main.values.len()
        );
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }
}
