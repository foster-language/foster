use std::collections::HashSet;

use super::{Function, Instruction, Slot};

pub struct Liveness {
    pub live_in: Vec<HashSet<Slot>>,
    pub live_out: Vec<HashSet<Slot>>,
}

pub fn successors(instructions: &[Instruction], index: usize) -> Vec<usize> {
    match &instructions[index] {
        Instruction::Jump { target } => vec![*target],
        Instruction::JumpIfFalse { target, .. } => {
            let mut successors = vec![*target];
            if index + 1 < instructions.len() {
                successors.push(index + 1);
            }
            successors
        }
        Instruction::Return { .. } => Vec::new(),
        _ if index + 1 < instructions.len() => vec![index + 1],
        _ => Vec::new(),
    }
}

pub fn definitions(instruction: &Instruction) -> Vec<Slot> {
    match instruction {
        Instruction::Drop {
            register: destination,
        }
        | Instruction::LoadConstant { destination, .. }
        | Instruction::Move { destination, .. }
        | Instruction::Unary { destination, .. }
        | Instruction::Binary { destination, .. }
        | Instruction::MakeList { destination, .. }
        | Instruction::Index { destination, .. }
        | Instruction::MakeRecord { destination, .. }
        | Instruction::MakeVariant { destination, .. }
        | Instruction::LoadField { destination, .. }
        | Instruction::MakeReference { destination, .. }
        | Instruction::MakeWholeReference { destination, .. }
        | Instruction::MakeFieldReference { destination, .. }
        | Instruction::MoveOut { destination, .. }
        | Instruction::Push { destination, .. }
        | Instruction::Append { destination, .. }
        | Instruction::Contains { destination, .. }
        | Instruction::Builtin { destination, .. }
        | Instruction::SpawnRemote { destination, .. }
        | Instruction::SpawnRemoteBorrow { destination, .. }
        | Instruction::RemoteCall { destination, .. }
        | Instruction::Await { destination, .. }
        | Instruction::Call { destination, .. }
        | Instruction::CallMethod { destination, .. }
        | Instruction::CallContractMethod { destination, .. }
        | Instruction::MakeClosure { destination, .. }
        | Instruction::CallValue { destination, .. }
        | Instruction::CallClosure { destination, .. } => vec![*destination],
        Instruction::MatchPattern {
            destination,
            bindings,
            ..
        } => {
            let mut definitions = Vec::with_capacity(bindings.len() + 1);
            definitions.push(*destination);
            definitions.extend(bindings);
            definitions
        }
        Instruction::KeepAlive { .. }
        | Instruction::StoreField { .. }
        | Instruction::StoreIndex { .. }
        | Instruction::Jump { .. }
        | Instruction::JumpIfFalse { .. }
        | Instruction::Assert { .. }
        | Instruction::Return { .. } => Vec::new(),
    }
}

pub fn uses(instruction: &Instruction) -> Vec<Slot> {
    let mut uses = Vec::new();
    match instruction {
        Instruction::Drop { register } | Instruction::KeepAlive { register } => {
            uses.push(*register)
        }
        Instruction::Move { source, .. } => uses.push(*source),
        Instruction::Unary { operand, .. } => uses.push(*operand),
        Instruction::Binary { left, right, .. } => {
            uses.push(*left);
            uses.push(*right);
        }
        Instruction::MakeList { elements, .. } => uses.extend(elements),
        Instruction::Index { object, index, .. } => {
            uses.push(*object);
            uses.push(*index);
        }
        Instruction::MakeRecord { fields, .. } => {
            uses.extend(fields.iter().map(|(_, register)| register));
        }
        Instruction::MakeVariant { payload, .. } => uses.extend(payload),
        Instruction::LoadField { object, .. } => uses.push(*object),
        Instruction::StoreField { object, source, .. } => {
            uses.push(*object);
            uses.push(*source);
        }
        Instruction::StoreIndex {
            object,
            index,
            source,
        } => {
            uses.push(*object);
            uses.push(*index);
            uses.push(*source);
        }
        Instruction::MakeReference { object, index, .. } => {
            uses.push(*object);
            uses.push(*index);
        }
        Instruction::MakeWholeReference { object, .. } => uses.push(*object),
        Instruction::MakeFieldReference { object, .. } => uses.push(*object),
        Instruction::MoveOut { source, .. } => uses.push(*source),
        Instruction::Push { object, value, .. } | Instruction::Append { object, value, .. } => {
            uses.push(*object);
            uses.push(*value);
        }
        Instruction::Contains {
            value, candidates, ..
        } => {
            uses.push(*value);
            uses.extend(candidates);
        }
        Instruction::Builtin { arguments, .. } => uses.extend(arguments),
        Instruction::SpawnRemote { value, .. } => uses.push(*value),
        Instruction::SpawnRemoteBorrow { source, .. } => uses.push(*source),
        Instruction::RemoteCall {
            remote, arguments, ..
        } => {
            uses.push(*remote);
            uses.extend(arguments.iter().map(|(_, register)| register));
        }
        Instruction::Await { future, .. } => uses.push(*future),
        Instruction::MatchPattern { subject, .. } => uses.push(*subject),
        Instruction::JumpIfFalse { condition, .. } => uses.push(*condition),
        Instruction::Assert { condition, message } => {
            uses.push(*condition);
            uses.extend(message);
        }
        Instruction::Call { arguments, .. } => uses.extend(arguments),
        Instruction::CallMethod {
            receiver,
            arguments,
            ..
        }
        | Instruction::CallContractMethod {
            receiver,
            arguments,
            ..
        } => {
            uses.push(*receiver);
            uses.extend(arguments);
        }
        Instruction::MakeClosure { captures, .. } => {
            uses.extend(captures.iter().map(|(_, register)| register));
        }
        Instruction::CallValue {
            callee, arguments, ..
        } => {
            uses.push(*callee);
            uses.extend(arguments);
        }
        Instruction::CallClosure {
            captures,
            arguments,
            ..
        } => {
            uses.extend(captures.iter().map(|(_, register)| register));
            uses.extend(arguments);
        }
        Instruction::Return { source } => uses.push(*source),
        Instruction::LoadConstant { .. } | Instruction::Jump { .. } => {}
    }
    uses
}

pub fn liveness(function: &Function) -> Liveness {
    liveness_with_exit_uses(function, &HashSet::new())
}

pub fn liveness_with_exit_uses(function: &Function, exit_uses: &HashSet<Slot>) -> Liveness {
    liveness_with_write_bindings(function, exit_uses, &HashSet::new())
}

/// Sealing also needs the previous binding when a write may assign through a reference.
pub fn liveness_with_write_bindings(
    function: &Function,
    exit_uses: &HashSet<Slot>,
    reference_homes: &HashSet<Slot>,
) -> Liveness {
    analyze_liveness(function, exit_uses, reference_homes).into_sets()
}

/// Whether any output of each instruction is live afterwards. Consumers that
/// only test definitions need not materialize every live-in/live-out set.
pub fn live_definitions(function: &Function) -> Vec<bool> {
    let live = analyze_liveness(function, &HashSet::new(), &HashSet::new());
    function
        .instructions
        .iter()
        .enumerate()
        .map(|(index, instruction)| {
            definitions(instruction)
                .into_iter()
                .any(|slot| live.contains_out(index, slot))
        })
        .collect()
}

/// Liveness rows kept in their analysis representation, without per-row sets.
pub struct CompactLiveness(LiveRows);

pub fn compact_liveness(function: &Function) -> CompactLiveness {
    CompactLiveness(analyze_liveness(function, &HashSet::new(), &HashSet::new()))
}

impl CompactLiveness {
    /// Test a slot defined by this function without materializing its live row.
    pub fn contains_out(&self, index: usize, slot: Slot) -> bool {
        self.0.contains_out(index, slot)
    }

    pub fn incoming(&self, index: usize) -> impl Iterator<Item = Slot> + '_ {
        self.row(index, false, None)
    }

    pub fn outgoing(&self, index: usize) -> impl Iterator<Item = Slot> + '_ {
        self.row(index, true, None)
    }

    /// Incoming slots absent from the previous instruction's incoming row.
    pub fn newly_incoming(&self, index: usize) -> impl Iterator<Item = Slot> + '_ {
        self.row(index, false, index.checked_sub(1))
    }

    fn row(&self, index: usize, out: bool, previous: Option<usize>) -> LiveSlots<'_> {
        match &self.0 {
            LiveRows::Dense {
                words,
                incoming,
                outgoing,
                registers,
                ..
            } => {
                let rows = if out { outgoing } else { incoming };
                LiveSlots::Dense {
                    rows: &rows[index * words..(index + 1) * words],
                    excluded: previous.map(|i| &incoming[i * words..(i + 1) * words]),
                    registers,
                    word: 0,
                    bits: 0,
                }
            }
            LiveRows::Sparse(live) => LiveSlots::Sparse {
                slots: if out {
                    &live.live_out[index]
                } else {
                    &live.live_in[index]
                }
                .iter(),
                excluded: previous.map(|i| &live.live_in[i]),
            },
        }
    }
}

enum LiveSlots<'a> {
    Dense {
        rows: &'a [u64],
        excluded: Option<&'a [u64]>,
        registers: &'a [Slot],
        word: usize,
        bits: u64,
    },
    Sparse {
        slots: std::collections::hash_set::Iter<'a, Slot>,
        excluded: Option<&'a HashSet<Slot>>,
    },
}

impl Iterator for LiveSlots<'_> {
    type Item = Slot;
    fn next(&mut self) -> Option<Slot> {
        match self {
            Self::Dense {
                rows,
                excluded,
                registers,
                word,
                bits,
            } => loop {
                if *bits != 0 {
                    let bit = bits.trailing_zeros() as usize;
                    *bits &= *bits - 1;
                    return Some(registers[(*word - 1) * 64 + bit]);
                }
                let value = *rows.get(*word)?;
                *bits = value & !excluded.map_or(0, |row| row[*word]);
                *word += 1;
            },
            Self::Sparse { slots, excluded } => slots
                .find(|slot| !excluded.is_some_and(|set| set.contains(slot)))
                .copied(),
        }
    }
}

enum LiveRows {
    Dense {
        words: usize,
        incoming: Vec<u64>,
        outgoing: Vec<u64>,
        registers: Vec<Slot>,
        indices: Vec<u16>,
    },
    Sparse(Liveness),
}

impl LiveRows {
    fn contains_out(&self, index: usize, slot: Slot) -> bool {
        match self {
            Self::Dense {
                words,
                outgoing,
                registers,
                indices,
                ..
            } => {
                let compact = usize::from(indices[usize::from(slot.0)]);
                debug_assert_eq!(registers[compact], slot);
                outgoing[index * words + compact / 64] & (1 << (compact % 64)) != 0
            }
            Self::Sparse(live) => live.live_out[index].contains(&slot),
        }
    }
    fn into_sets(self) -> Liveness {
        match self {
            Self::Dense {
                words,
                incoming,
                outgoing,
                registers,
                ..
            } => Liveness {
                live_in: register_sets(&incoming, words, &registers),
                live_out: register_sets(&outgoing, words, &registers),
            },
            Self::Sparse(live) => live,
        }
    }
}

fn analyze_liveness(
    function: &Function,
    exit_uses: &HashSet<Slot>,
    reference_homes: &HashSet<Slot>,
) -> LiveRows {
    let count = function.instructions.len();
    let successors = (0..count)
        .map(|index| successors(&function.instructions, index))
        .collect::<Vec<_>>();
    let loop_owners = loop_cleanup_uses(function, &successors);
    let mut predecessors = vec![Vec::new(); count];
    let mut use_sets = Vec::with_capacity(count);
    let mut def_sets = Vec::with_capacity(count);
    let mut words = 0;
    for (index, instruction) in function.instructions.iter().enumerate() {
        for &successor in &successors[index] {
            predecessors[successor].push(index);
        }
        let mut reads = uses(instruction);
        reads.extend(&loop_owners[index]);
        if matches!(instruction, Instruction::Return { .. }) {
            reads.extend(exit_uses);
        }
        let writes = definitions(instruction);
        // An assignment may write through a previously bound reference. A
        // pattern match declares a fresh binding instead: reading its previous
        // value here carries obsolete owners around loop backedges.
        if !matches!(
            instruction,
            Instruction::Drop { .. } | Instruction::MatchPattern { .. }
        ) {
            reads.extend(
                writes
                    .iter()
                    .filter(|value| reference_homes.contains(value)),
            );
        }
        for register in reads.iter().chain(&writes) {
            words = words.max(usize::from(register.0) / 64 + 1);
        }
        use_sets.push(reads);
        def_sets.push(writes);
    }
    if words == 0 {
        return LiveRows::Sparse(Liveness {
            live_in: vec![HashSet::new(); count],
            live_out: vec![HashSet::new(); count],
        });
    }
    // Number only registers actually present in this graph. SSA revisions can
    // leave large gaps in register numbers; those gaps are not liveness state.
    let mut occupied = vec![0u64; words];
    for operands in use_sets.iter().chain(&def_sets) {
        for slot in operands {
            occupied[usize::from(slot.0) / 64] |= 1 << (slot.0 % 64);
        }
    }
    let mut registers = Vec::new();
    for (word, mut bits) in occupied.into_iter().enumerate() {
        while bits != 0 {
            registers.push(Slot((word * 64 + bits.trailing_zeros() as usize) as u16));
            bits &= bits - 1;
        }
    }
    let words = registers.len().div_ceil(64);
    // Cap the four dense matrices at 32 MiB. Very large, sparse functions
    // retain sparse sets, but still use cached operands and a worklist.
    if count.saturating_mul(words) > 1 << 20 {
        return LiveRows::Sparse(sparse_liveness(
            &successors,
            &predecessors,
            use_sets,
            def_sets,
        ));
    }
    let mut indices = vec![0u16; usize::from(registers.last().unwrap().0) + 1];
    for (index, slot) in registers.iter().enumerate() {
        indices[usize::from(slot.0)] = index as u16;
    }
    let mut use_bits = vec![0u64; count * words];
    let mut def_bits = vec![0u64; count * words];
    for index in 0..count {
        for register in &use_sets[index] {
            let compact = usize::from(indices[usize::from(register.0)]);
            use_bits[index * words + compact / 64] |= 1 << (compact % 64);
        }
        for register in &def_sets[index] {
            let compact = usize::from(indices[usize::from(register.0)]);
            def_bits[index * words + compact / 64] |= 1 << (compact % 64);
        }
    }
    drop(use_sets);
    drop(def_sets);
    // Dense rows eliminate allocation/hashing in the fixed-point loop. Start
    // with every instruction so unreachable components retain the old semantics.
    let mut live_in = vec![0u64; count * words];
    let mut live_out = vec![0u64; count * words];
    let mut pending = (0..count).rev().collect::<std::collections::VecDeque<_>>();
    let mut queued = vec![true; count];
    while let Some(index) = pending.pop_front() {
        queued[index] = false;
        let mut changed = false;
        for word in 0..words {
            let row = index * words + word;
            let outgoing = successors[index].iter().fold(0, |bits, successor| {
                bits | live_in[successor * words + word]
            });
            let incoming = use_bits[row] | (outgoing & !def_bits[row]);
            live_out[row] = outgoing;
            changed |= live_in[row] != incoming;
            live_in[row] = incoming;
        }
        if changed {
            for &predecessor in &predecessors[index] {
                if !queued[predecessor] {
                    queued[predecessor] = true;
                    pending.push_back(predecessor);
                }
            }
        }
    }
    LiveRows::Dense {
        words,
        incoming: live_in,
        outgoing: live_out,
        registers,
        indices,
    }
}

/// An explicit drop is a cleanup obligation, even if a divergent loop makes
/// that lexical exit unreachable. Carry active obligations around backedges so
/// last-use disposal cannot move observable destruction before the loop, and
/// SSA sealing retains the owners needed by cancellation/failure cleanup.
fn loop_cleanup_uses(function: &Function, successors: &[Vec<usize>]) -> Vec<Vec<Slot>> {
    let count = function.instructions.len();
    let mut uses = vec![Vec::new(); count];
    if !successors
        .iter()
        .enumerate()
        .any(|(index, targets)| targets.iter().any(|target| *target <= index))
    {
        return uses;
    }
    let scoped = function
        .instructions
        .iter()
        .filter_map(|instruction| match instruction {
            Instruction::Drop { register } => Some(*register),
            _ => None,
        })
        .collect::<HashSet<_>>();
    let prefix = function.captures.saturating_add(function.parameter_count());
    let mut incoming = vec![None::<HashSet<Slot>>; count];
    incoming[0] = Some(
        (0..prefix)
            .map(Slot)
            .filter(|slot| scoped.contains(slot))
            .collect(),
    );
    let mut pending = std::collections::VecDeque::from([0]);
    let mut queued = vec![false; count];
    queued[0] = true;
    while let Some(index) = pending.pop_front() {
        queued[index] = false;
        let mut active = incoming[index].clone().unwrap();
        match &function.instructions[index] {
            Instruction::Drop { register } => {
                active.remove(register);
            }
            instruction => active.extend(
                definitions(instruction)
                    .into_iter()
                    .filter(|slot| scoped.contains(slot)),
            ),
        }
        if successors[index].iter().any(|target| *target <= index) {
            uses[index] = active.iter().copied().collect();
        }
        for &target in &successors[index] {
            let changed = match &mut incoming[target] {
                Some(previous) => {
                    let before = previous.len();
                    previous.extend(&active);
                    previous.len() != before
                }
                entry @ None => {
                    *entry = Some(active.clone());
                    true
                }
            };
            if changed && !queued[target] {
                pending.push_back(target);
                queued[target] = true;
            }
        }
    }
    uses
}

fn sparse_liveness(
    successors: &[Vec<usize>],
    predecessors: &[Vec<usize>],
    uses: Vec<Vec<Slot>>,
    definitions: Vec<Vec<Slot>>,
) -> Liveness {
    let count = successors.len();
    let uses = uses
        .into_iter()
        .map(|values| values.into_iter().collect::<HashSet<_>>())
        .collect::<Vec<_>>();
    let definitions = definitions
        .into_iter()
        .map(|values| values.into_iter().collect::<HashSet<_>>())
        .collect::<Vec<_>>();
    let mut live_in = vec![HashSet::new(); count];
    let mut live_out = vec![HashSet::new(); count];
    let mut pending = (0..count).rev().collect::<std::collections::VecDeque<_>>();
    let mut queued = vec![true; count];
    while let Some(index) = pending.pop_front() {
        queued[index] = false;
        let outgoing = successors[index]
            .iter()
            .flat_map(|&next| live_in[next].iter().copied())
            .collect::<HashSet<_>>();
        let mut incoming = uses[index].clone();
        incoming.extend(outgoing.difference(&definitions[index]).copied());
        live_out[index] = outgoing;
        if incoming != live_in[index] {
            live_in[index] = incoming;
            for &previous in &predecessors[index] {
                if !queued[previous] {
                    queued[previous] = true;
                    pending.push_back(previous);
                }
            }
        }
    }
    Liveness { live_in, live_out }
}

fn register_sets(rows: &[u64], words: usize, slots: &[Slot]) -> Vec<HashSet<Slot>> {
    rows.chunks_exact(words)
        .map(|row| {
            let mut registers =
                HashSet::with_capacity(row.iter().map(|word| word.count_ones() as usize).sum());
            for (index, &word) in row.iter().enumerate() {
                let mut remaining = word;
                while remaining != 0 {
                    registers.insert(slots[index * 64 + remaining.trailing_zeros() as usize]);
                    remaining &= remaining - 1;
                }
            }
            registers
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    fn reference(function: &Function, exit_uses: &HashSet<Slot>) -> Liveness {
        let count = function.instructions.len();
        let edges = (0..count)
            .map(|index| successors(&function.instructions, index))
            .collect::<Vec<_>>();
        let loop_owners = loop_cleanup_uses(function, &edges);
        let mut live_in = vec![HashSet::new(); count];
        let mut live_out = vec![HashSet::new(); count];
        loop {
            let mut changed = false;
            for index in (0..count).rev() {
                let next_out = successors(&function.instructions, index)
                    .into_iter()
                    .flat_map(|successor| live_in[successor].iter().copied())
                    .collect::<HashSet<_>>();
                let definitions = definitions(&function.instructions[index])
                    .into_iter()
                    .collect::<HashSet<_>>();
                let mut next_in = uses(&function.instructions[index])
                    .into_iter()
                    .collect::<HashSet<_>>();
                next_in.extend(&loop_owners[index]);
                if matches!(function.instructions[index], Instruction::Return { .. }) {
                    next_in.extend(exit_uses.iter().copied());
                }
                next_in.extend(
                    next_out
                        .iter()
                        .filter(|register| !definitions.contains(register))
                        .copied(),
                );
                changed |= next_out != live_out[index] || next_in != live_in[index];
                live_out[index] = next_out;
                live_in[index] = next_in;
            }
            if !changed {
                return Liveness { live_in, live_out };
            }
        }
    }

    fn assert_definition_queries(function: &Function) {
        let expected = reference(function, &HashSet::new());
        let compact = compact_liveness(function);
        for index in 0..function.instructions.len() {
            for slot in definitions(&function.instructions[index]) {
                assert_eq!(
                    compact.contains_out(index, slot),
                    expected.live_out[index].contains(&slot)
                );
            }
            assert_eq!(
                compact.incoming(index).collect::<HashSet<_>>(),
                expected.live_in[index]
            );
            assert_eq!(
                compact.outgoing(index).collect::<HashSet<_>>(),
                expected.live_out[index]
            );
            let mut new = expected.live_in[index].clone();
            if let Some(previous) = index.checked_sub(1) {
                new.retain(|slot| !expected.live_in[previous].contains(slot));
            }
            assert_eq!(compact.newly_incoming(index).collect::<HashSet<_>>(), new);
        }
        let expected = function
            .instructions
            .iter()
            .enumerate()
            .map(|(index, instruction)| {
                definitions(instruction)
                    .iter()
                    .any(|slot| expected.live_out[index].contains(slot))
            })
            .collect::<Vec<_>>();
        assert_eq!(live_definitions(function), expected);
    }

    #[test]
    fn unreachable_scope_exit_keeps_owner_live_in_a_closed_loop() {
        let compilation = foster_compiler::compile("func main() -> Int { 0 }").unwrap();
        let program = crate::test_support::import(
            foster_compiler::vm::compile_library(&compilation).unwrap(),
        );
        let mut function = program
            .functions
            .values()
            .find(|f| f.name == "main")
            .unwrap()
            .clone();
        for dropped_before_loop in [false, true] {
            let mut instructions = vec![Instruction::LoadConstant {
                destination: Slot(1),
                constant: 0,
            }];
            if dropped_before_loop {
                instructions.push(Instruction::Drop { register: Slot(1) });
            }
            let header = instructions.len();
            instructions.extend([
                Instruction::Jump { target: header },
                Instruction::Drop { register: Slot(1) },
                Instruction::Return { source: Slot(0) },
            ]);
            function.body =
                super::super::InstructionBody::new(instructions.into_iter().map(|i| (i, 0..0)));
            assert_definition_queries(&function);
            let actual = liveness(&function);
            assert_eq!(
                actual.live_in[header].contains(&Slot(1)),
                !dropped_before_loop
            );
            assert_eq!(
                actual.live_out[header].contains(&Slot(1)),
                !dropped_before_loop
            );
        }
    }

    #[test]
    fn bitset_worklist_matches_reference_on_loops_joins_and_unreachable_code() {
        let compilation = foster_compiler::compile("func main() -> Int { 0 }").unwrap();
        let program = crate::test_support::import(
            foster_compiler::vm::compile_library(&compilation).unwrap(),
        );
        let template = program
            .functions
            .values()
            .find(|f| f.name == "main")
            .unwrap();
        let mut seed = 7u32;
        for case in 0..32 {
            let mut next = || {
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                seed
            };
            let mut function = template.clone();
            function.body = crate::codegen::storage::InstructionBody::new(
                ((0..64)
                    .map(|_| {
                        let opcode = next() % 7;
                        let destination = Slot((next() % 128) as u16);
                        let source = Slot((next() % 128) as u16);
                        let target = next() as usize % 64;
                        match opcode {
                            0 => Instruction::LoadConstant {
                                destination,
                                constant: 0,
                            },
                            1 => Instruction::Move {
                                destination,
                                source,
                            },
                            2 => Instruction::Binary {
                                destination,
                                operator: crate::ast::BinaryOp::Add,
                                left: source,
                                right: Slot(64),
                            },
                            3 => Instruction::JumpIfFalse {
                                condition: source,
                                target,
                            },
                            4 => Instruction::Jump { target },
                            5 => Instruction::Return { source },
                            _ => Instruction::Drop { register: source },
                        }
                    })
                    .collect::<Vec<_>>())
                .into_iter()
                .map(|i| (i, 0..0)),
            );
            let exits = HashSet::from([Slot(0), Slot(63), Slot(127)]);
            assert_definition_queries(&function);
            let actual = liveness_with_exit_uses(&function, &exits);
            let expected = reference(&function, &exits);
            assert_eq!(
                actual.live_in, expected.live_in,
                "incoming facts in case {case}"
            );
            assert_eq!(
                actual.live_out, expected.live_out,
                "outgoing facts in case {case}"
            );
        }
    }

    #[test]
    fn handles_empty_functions_and_sparse_high_registers() {
        let compilation = foster_compiler::compile("func main() -> Int { 0 }").unwrap();
        let program = crate::test_support::import(
            foster_compiler::vm::compile_library(&compilation).unwrap(),
        );
        let mut function = program
            .functions
            .values()
            .find(|f| f.name == "main")
            .unwrap()
            .clone();
        function.body = Default::default();
        assert_definition_queries(&function);
        assert!(liveness(&function).live_in.is_empty());
        function.body = crate::codegen::storage::InstructionBody::new(
            (vec![Instruction::Jump { target: 0 }])
                .into_iter()
                .map(|i| (i, 0..0)),
        );
        assert_eq!(liveness(&function).live_in, vec![HashSet::new()]);
        function.body = crate::codegen::storage::InstructionBody::new(
            (vec![Instruction::Return {
                source: Slot(65534),
            }])
            .into_iter()
            .map(|i| (i, 0..0)),
        );
        let exits = HashSet::from([Slot(65535)]);
        assert_definition_queries(&function);
        let actual = liveness_with_exit_uses(&function, &exits);
        assert_eq!(actual.live_in, reference(&function, &exits).live_in);
        assert_eq!(actual.live_out, vec![HashSet::new()]);
    }
    #[test]
    fn packed_and_sparse_liveness_match_reference_for_large_register_layouts() {
        let compilation = foster_compiler::compile("func main() -> Int { 0 }").unwrap();
        let program = crate::test_support::import(
            foster_compiler::vm::compile_library(&compilation).unwrap(),
        );
        let mut function = program
            .functions
            .values()
            .find(|f| f.name == "main")
            .unwrap()
            .clone();
        function.body = crate::codegen::storage::InstructionBody::new(
            (vec![
                Instruction::Move {
                    destination: Slot(65534),
                    source: Slot(65533)
                };
                2048
            ])
            .into_iter()
            .map(|i| (i, 0..0)),
        );
        function.body.push(
            Instruction::Return {
                source: Slot(65534),
            },
            0..0,
        );
        assert!(matches!(
            analyze_liveness(&function, &HashSet::new(), &HashSet::new()),
            LiveRows::Dense { words: 1, .. }
        ));
        assert_definition_queries(&function);
        let actual = liveness(&function);
        let expected = reference(&function, &HashSet::new());
        assert_eq!(actual.live_in, expected.live_in);
        assert_eq!(actual.live_out, expected.live_out);
        let mut instructions = function.instructions.to_vec();
        instructions.insert(
            0,
            Instruction::MakeList {
                destination: Slot(0),
                element_type: crate::codegen::types::ExecutableType::Integer,
                elements: (0..65535).map(Slot).collect(),
            },
        );
        function.body = crate::codegen::storage::InstructionBody::new(
            instructions.into_iter().map(|i| (i, 0..0)),
        );
        assert!(matches!(
            analyze_liveness(&function, &HashSet::new(), &HashSet::new()),
            LiveRows::Sparse(_)
        ));
        assert_definition_queries(&function);
        let actual = liveness(&function);
        let expected = reference(&function, &HashSet::new());
        assert_eq!(actual.live_in, expected.live_in);
        assert_eq!(actual.live_out, expected.live_out);
    }
}
