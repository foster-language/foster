use std::collections::{HashMap, HashSet};

use super::super::{BytecodeFunction, Instruction, Program, Register};
#[cfg(test)]
use super::analysis::liveness;
use super::analysis::{compact_liveness, definitions, uses};
use super::storage::pinned;

pub(super) fn eliminate_dead_writes(program: &mut Program) -> bool {
    let mut changed = false;
    for function in program.functions.values_mut() {
        // Removed writes are unpinned, so they cannot disconnect a pinned move
        // component or remove a storage-exposing operation.
        let pinned = pinned(function);
        loop {
            let live = super::analysis::live_definitions(function);
            let keep = function
                .instructions
                .iter()
                .enumerate()
                .map(|(index, instruction)| match instruction {
                    Instruction::LoadConstant { destination, .. } => {
                        live[index] || pinned.contains(destination)
                    }
                    Instruction::Move { destination, .. } => {
                        live[index] || pinned.contains(destination)
                    }
                    _ => true,
                })
                .collect::<Vec<_>>();
            if keep.iter().all(|keep| *keep) {
                break;
            }
            changed = true;
            retain_without_jumps(function, keep);
        }
    }
    changed
}

pub(super) fn compact(program: &mut Program) -> bool {
    let mut changed = false;
    for function in program.functions.values_mut() {
        let prefix = function.captures.saturating_add(function.parameter_count());
        let live = compact_liveness(function);
        let pinned = pinned(function);
        let mut registers = (0..prefix).map(Register).collect::<HashSet<_>>();
        for instruction in &function.instructions {
            instruction.visit_registers(|register| {
                registers.insert(register);
            });
        }
        let mut interference = registers
            .iter()
            .copied()
            .map(|register| (register, HashSet::new()))
            .collect::<HashMap<_, _>>();
        // Pinned slots receive dedicated colors below. Their interference is
        // implicit; repeatedly materializing their edges in every live clique
        // makes large scope-owner sets needlessly quadratic in memory and time.
        let colorable = |register: &Register| !pinned.contains(register);
        for (index, instruction) in function.instructions.iter().enumerate() {
            // The preceding live-in set is already a clique in this graph.
            // Only newly live registers can introduce missing edges. This is
            // independent of CFG adjacency: interference edges only accumulate.
            for left in live.newly_incoming(index).filter(&colorable) {
                for right in live.incoming(index).filter(&colorable) {
                    add_edge(&mut interference, left, right);
                }
            }
            let definitions = definitions(instruction)
                .into_iter()
                .filter(&colorable)
                .collect::<Vec<_>>();
            add_clique(&mut interference, &definitions);
            add_clique(
                &mut interference,
                &uses(instruction)
                    .into_iter()
                    .filter(&colorable)
                    .collect::<Vec<_>>(),
            );
            if let Instruction::LoadField {
                destination,
                object,
                ..
            } = instruction
            {
                if colorable(destination) && colorable(object) {
                    add_edge(&mut interference, *destination, *object);
                }
            }
            for definition in definitions {
                for live in live.outgoing(index).filter(&colorable) {
                    add_edge(&mut interference, definition, live);
                }
            }
        }

        #[cfg(test)]
        assert_reference_interference(function, &pinned, &registers, &interference);

        let mut mapping = (0..prefix)
            .map(|register| (Register(register), Register(register)))
            .collect::<HashMap<_, _>>();
        let mut next_color = prefix;
        let mut pinned_tail = pinned
            .iter()
            .filter(|register| register.0 >= prefix)
            .copied()
            .collect::<Vec<_>>();
        pinned_tail.sort_by_key(|register| register.0);
        for register in pinned_tail {
            mapping.insert(register, Register(next_color));
            next_color += 1;
        }
        let first_colorable = next_color;
        let mut remaining = registers
            .into_iter()
            .filter(|register| !mapping.contains_key(register))
            .collect::<Vec<_>>();
        remaining
            .sort_by_key(|register| (std::cmp::Reverse(interference[register].len()), register.0));
        for register in remaining {
            let neighbor_colors = interference[&register]
                .iter()
                .filter_map(|neighbor| mapping.get(neighbor))
                .map(|register| register.0)
                .collect::<HashSet<_>>();
            let color = (first_colorable..next_color)
                .find(|color| !neighbor_colors.contains(color))
                .unwrap_or_else(|| {
                    let color = next_color;
                    next_color += 1;
                    color
                });
            mapping.insert(register, Register(color));
        }
        changed |= function.registers != next_color
            || mapping.iter().any(|(before, after)| before != after);
        for instruction in function.body.instructions_mut() {
            rewrite_registers(instruction, &mapping);
        }
        function.registers = next_color;
    }
    changed
}

// Independently retain the former set-based graph construction as a test oracle.
#[cfg(test)]
fn assert_reference_interference(
    function: &BytecodeFunction,
    pinned: &HashSet<Register>,
    registers: &HashSet<Register>,
    actual: &HashMap<Register, HashSet<Register>>,
) {
    let live = liveness(function);
    let mut expected = registers.iter().map(|r| (*r, HashSet::new())).collect();
    let colorable = |r: &Register| !pinned.contains(r);
    for (index, instruction) in function.instructions.iter().enumerate() {
        for left in live.live_in[index].iter().filter(|r| colorable(r)) {
            for right in live.live_in[index].iter().filter(|r| colorable(r)) {
                add_edge(&mut expected, *left, *right);
            }
        }
        let defs = definitions(instruction)
            .into_iter()
            .filter(&colorable)
            .collect::<Vec<_>>();
        add_clique(&mut expected, &defs);
        add_clique(
            &mut expected,
            &uses(instruction)
                .into_iter()
                .filter(&colorable)
                .collect::<Vec<_>>(),
        );
        if let Instruction::LoadField {
            destination,
            object,
            ..
        } = instruction
        {
            if colorable(destination) && colorable(object) {
                add_edge(&mut expected, *destination, *object);
            }
        }
        for definition in defs {
            for output in live.live_out[index].iter().filter(|r| colorable(r)) {
                add_edge(&mut expected, definition, *output);
            }
        }
    }
    assert_eq!(*actual, expected, "interference for {}", function.name);
}

fn add_clique(graph: &mut HashMap<Register, HashSet<Register>>, registers: &[Register]) {
    for (index, left) in registers.iter().enumerate() {
        for right in &registers[index + 1..] {
            add_edge(graph, *left, *right);
        }
    }
}

#[cfg(test)]
fn add_live_clique(
    graph: &mut HashMap<Register, HashSet<Register>>,
    current: &HashSet<Register>,
    previous: Option<&HashSet<Register>>,
    pinned: &HashSet<Register>,
) {
    for left in current {
        if pinned.contains(left) || previous.is_some_and(|set| set.contains(left)) {
            continue;
        }
        for right in current {
            if !pinned.contains(right) {
                add_edge(graph, *left, *right);
            }
        }
    }
}

fn add_edge(graph: &mut HashMap<Register, HashSet<Register>>, left: Register, right: Register) {
    if left == right {
        return;
    }
    graph.entry(left).or_default().insert(right);
    graph.entry(right).or_default().insert(left);
}

fn retain_without_jumps(function: &mut BytecodeFunction, keep: Vec<bool>) {
    if keep.iter().all(|keep| *keep) {
        return;
    }
    let mut old_to_new = vec![0; keep.len() + 1];
    let mut removed = 0;
    for (index, keep) in keep.iter().copied().enumerate() {
        old_to_new[index] = index - removed;
        if !keep {
            removed += 1;
        }
    }
    old_to_new[keep.len()] = keep.len() - removed;
    for instruction in function.body.instructions_mut() {
        if let Instruction::Jump { target } | Instruction::JumpIfFalse { target, .. } = instruction
        {
            *target = old_to_new[*target];
        }
    }
    let mut index = 0;
    function.body.retain(|_| {
        let retained = keep[index];
        index += 1;
        retained
    });
}

pub(super) fn rewrite_registers(
    instruction: &mut Instruction,
    mapping: &HashMap<Register, Register>,
) {
    instruction.visit_registers_mut(|register| *register = mapping[register]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dead_writes_match_repeated_set_analysis_with_pinned_storage_and_cycles() {
        use crate::codegen::types::ExecutableType;
        let id = crate::hir::FunctionId::from_raw(la_arena::RawIdx::from_u32(0));
        let mut seed = 17u32;
        for case in 0..96 {
            let mut next = || {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed
            };
            let mut instructions = Vec::new();
            for index in 0..64 {
                let destination = Register(((next() >> 16) % 8) as u16);
                let source = Register(((next() >> 16) % 8) as u16);
                let target = (next() >> 16) as usize % 64;
                instructions.push(match (next() >> 16) % 8 {
                    0 => Instruction::LoadConstant {
                        destination,
                        constant: 0,
                    },
                    1 | 2 => Instruction::Move {
                        destination,
                        source,
                    },
                    3 => Instruction::JumpIfFalse {
                        condition: source,
                        target,
                    },
                    4 => Instruction::Jump { target },
                    5 => Instruction::Drop { register: source },
                    6 if case % 2 == 0 => Instruction::MakeWholeReference {
                        destination,
                        object: source,
                        pointee_type: ExecutableType::Integer,
                    },
                    _ if index == 63 => Instruction::Return { source },
                    _ => Instruction::KeepAlive { register: source },
                });
            }
            instructions[63] = Instruction::Return {
                source: Register(0),
            };
            if case == 0 {
                instructions = vec![Instruction::LoadConstant {
                    destination: Register(0),
                    constant: 0,
                }];
                instructions.extend((1..64).map(|i| Instruction::Move {
                    destination: Register(i),
                    source: Register(i - 1),
                }));
                instructions.push(Instruction::Return {
                    source: Register(0),
                });
            }
            let mut actual = Program::default();
            actual.functions.insert(
                id,
                BytecodeFunction {
                    name: "fixture".into(),
                    intrinsic_stub: false,
                    parameters: vec![],
                    returns_reference: false,
                    captures: 0,
                    capture_types: vec![],
                    result_type: ExecutableType::Integer,
                    registers: 128,
                    body: crate::codegen::storage::InstructionBody::new(
                        instructions.into_iter().map(|i| (i, 0..0)),
                    ),
                },
            );
            let mut allocation = actual.clone();
            compact(&mut allocation);
            let mut expected = actual.clone();
            let function = expected.functions.get_mut(&id).unwrap();
            loop {
                let live = liveness(function);
                let protected = pinned(function);
                let keep = function
                    .instructions
                    .iter()
                    .enumerate()
                    .map(|(i, instruction)| match instruction {
                        Instruction::LoadConstant { destination, .. }
                        | Instruction::Move { destination, .. } => {
                            live.live_out[i].contains(destination)
                                || protected.contains(destination)
                        }
                        _ => true,
                    })
                    .collect::<Vec<_>>();
                if keep.iter().all(|keep| *keep) {
                    break;
                }
                retain_without_jumps(function, keep);
            }
            eliminate_dead_writes(&mut actual);
            assert_eq!(
                actual.functions[&id], expected.functions[&id],
                "case {case}"
            );
        }
    }

    fn full_clique(
        graph: &mut HashMap<Register, HashSet<Register>>,
        live: &HashSet<Register>,
        pinned: &HashSet<Register>,
    ) {
        for left in live.difference(pinned) {
            for right in live.difference(pinned) {
                add_edge(graph, *left, *right);
            }
        }
    }

    #[test]
    fn incremental_live_cliques_match_every_small_set_transition() {
        let set = |mask: u8| {
            (0..6)
                .filter(|bit| mask & (1 << bit) != 0)
                .map(Register)
                .collect::<HashSet<_>>()
        };
        for pinned in [set(0), set(1), set(0b101010), set(63)] {
            for before in 0..64 {
                let previous = set(before);
                let mut initial = HashMap::new();
                full_clique(&mut initial, &previous, &pinned);
                for after in 0..64 {
                    let current = set(after);
                    let mut expected = initial.clone();
                    full_clique(&mut expected, &current, &pinned);
                    let mut actual = initial.clone();
                    add_live_clique(&mut actual, &current, Some(&previous), &pinned);
                    assert_eq!(actual, expected, "live sets {before} -> {after}");
                }
            }
        }
    }

    #[test]
    fn incremental_live_cliques_match_disconnected_and_repeated_sequences() {
        let pinned = HashSet::from([Register(0), Register(u16::MAX)]);
        let mut actual = HashMap::new();
        let mut expected = HashMap::new();
        let mut previous = None;
        for step in 0..512 {
            // Repeat large sets, then shrink, grow, and replace them entirely.
            // Register numbering and linear instruction order carry no CFG proof.
            let live = (0..40)
                .filter(|index| (index + step / 4) % 7 < step % 5)
                .map(|index| Register(index * 997))
                .chain([Register(0), Register(u16::MAX)])
                .collect();
            full_clique(&mut expected, &live, &pinned);
            add_live_clique(&mut actual, &live, previous.as_ref(), &pinned);
            assert_eq!(actual, expected, "sequence step {step}");
            previous = Some(live);
        }
    }
}
