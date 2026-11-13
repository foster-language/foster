//! Coalesce polls over bounded regions with no normal-path ownership work.
use super::{FailureCleanup, OwnershipEffects, abi, ir};

// Includes terminators. This bounds newly combined regions, not the execution
// time of a pre-existing large block or an arbitrary host operation.
const MAX_REGION: usize = 64;

fn is_poll(instruction: &ir::Instruction) -> bool {
    matches!(instruction, ir::Instruction::RuntimeCall { helper, .. } if *helper == abi::CANCELLATION_POINT)
}

fn scalar_value(value: ir::Value, function: &ir::Function) -> bool {
    matches!(
        function.value_type(value),
        ir::Type::Unit
            | ir::Type::Bool
            | ir::Type::Int
            | ir::Type::Float
            | ir::Type::CodePoint
            | ir::Type::Byte
    )
}

fn scalar_step(instruction: &ir::Instruction, function: &ir::Function) -> bool {
    if let ir::Instruction::RuntimeCall { helper, .. } = instruction
        && super::references::has_trivial_access(helper)
    {
        return true;
    }
    // Drop lowering itself is a no-op. The explicit resource plan below
    // decides whether this site actually releases a value or can reenter.
    if matches!(
        instruction,
        ir::Instruction::Portable(ir::PortableInstruction::Drop { .. })
    ) {
        return true;
    }
    (matches!(
        instruction,
        ir::Instruction::Constant { .. }
            | ir::Instruction::Unary { .. }
            | ir::Instruction::IntegerExtend { .. }
            | ir::Instruction::Binary { .. }
            | ir::Instruction::Portable(
                ir::PortableInstruction::Move { .. }
                    | ir::PortableInstruction::LoadConstant { .. }
                    | ir::PortableInstruction::Unary { .. }
                    | ir::PortableInstruction::Binary { .. }
            )
    ) || matches!(
        instruction,
        ir::Instruction::Portable(ir::PortableInstruction::Builtin {
            builtin: crate::intrinsics::Builtin::FromCodePoint,
            ..
        })
    )) && instruction
        .operands()
        .into_iter()
        .chain(instruction.destinations())
        .all(|v| scalar_value(v, function))
}

fn transparent_step(
    instruction: &ir::Instruction,
    function: &ir::Function,
    effects: &OwnershipEffects,
) -> bool {
    !effects.has_normal_actions() && scalar_step(instruction, function)
}

fn successors(term: &ir::Terminator) -> Vec<usize> {
    match term {
        ir::Terminator::Jump { target, .. } => vec![target.0 as usize],
        ir::Terminator::Branch {
            then_target,
            else_target,
            ..
        } => vec![then_target.0 as usize, else_target.0 as usize],
        _ => vec![],
    }
}

pub(super) fn run(
    function: &mut ir::Function,
    cleanup: &mut FailureCleanup,
    ownership: &mut [Vec<OwnershipEffects>],
) {
    let count = function.blocks.len();
    let entry = function.entry.0 as usize;
    let edges: Vec<_> = function
        .blocks
        .iter()
        .map(|b| successors(&b.terminator))
        .collect();
    let polls: Vec<_> = function
        .blocks
        .iter()
        .map(|b| {
            b.instructions
                .first()
                .is_some_and(|i| is_poll(&i.instruction))
        })
        .collect();
    if !polls.iter().any(|poll| *poll) {
        return;
    }

    // Every directed cycle contains a DFS back edge. Retaining each back-edge
    // target's existing poll cuts all cycles, including irreducible loops.
    // Use an explicit stack so large generated functions cannot overflow Rust's.
    let mut color = vec![0; count];
    let mut required = vec![false; count];
    required[entry] = true;
    color[entry] = 1;
    let mut stack = vec![(entry, 0)];
    while let Some((block, next)) = stack.last_mut() {
        if *next == edges[*block].len() {
            color[*block] = 2;
            stack.pop();
            continue;
        }
        let target = edges[*block][*next];
        *next += 1;
        match color[target] {
            0 => {
                color[target] = 1;
                stack.push((target, 0));
            }
            1 => {
                // Cleanup-only blocks normally cannot be cycle headers. If a
                // future producer introduces one, retain the original polling.
                if !polls[target] {
                    return;
                }
                required[target] = true;
            }
            _ => {}
        }
    }

    let mut costs = vec![0; count];
    let mut barriers = vec![false; count];
    let addressable = super::optimization::addressable_homes(function);
    for (index, block) in function.blocks.iter().enumerate() {
        let skip = usize::from(polls[index]);
        let body = &block.instructions[skip..];
        barriers[index] = !body
            .iter()
            .zip(&ownership[index][skip..])
            .all(|(i, e)| transparent_step(&i.instruction, function, e));
        // SSA edge transfers only rename tokens; physical terminators perform
        // no retain/release. Keep addressable binding publication conservative.
        let outgoing = match &block.terminator {
            ir::Terminator::Jump { arguments, .. } => arguments.clone(),
            ir::Terminator::Branch {
                then_arguments,
                else_arguments,
                ..
            } => then_arguments
                .iter()
                .chain(else_arguments)
                .copied()
                .collect(),
            ir::Terminator::Return(value) => vec![*value],
            ir::Terminator::Unreachable => vec![],
        };
        barriers[index] |= block.parameters.iter().chain(&outgoing).any(|v| {
            function
                .values
                .hint(v.index())
                .is_some_and(|h| addressable.contains(&h))
        });
        if let ir::Terminator::Return(value) = block.terminator {
            barriers[index] |= !scalar_value(value, function);
        }
        if polls[index] {
            let poll = &block.instructions[0];
            let actions = ownership[index][0].has_normal_actions();
            barriers[index] |= actions;
            required[index] |= actions
                || poll
                    .destinations()
                    .iter()
                    .any(|v| function.values.hint(v.index()).is_some());
        }
        costs[index] = (body.len() + 1).min(MAX_REGION + 1);
        // Calls, ownership, allocation, dispatch, host operations, and future
        // waits retain their original entry poll. Do not assume a callee polls.
        required[index] |= polls[index] && barriers[index];
    }
    // Reference legalization can prepend an unpolled ABI setup block. It is
    // not the semantic function entry. Force every path through its first
    // existing poll instead of disabling coalescing for the entire function.
    if !polls[entry] {
        barriers[entry] = true;
        crate::compiler::profile::count("native.polls.synthetic_entry");
    }

    // Ignoring incoming edges at retained polls leaves a DAG. Compute maximum
    // distance over ALL predecessors, rather than selecting one branch or
    // counting a join as if it were dominated by an arbitrary predecessor.
    let mut incoming = vec![0; count];
    for (block, targets) in edges.iter().enumerate() {
        if color[block] == 0 {
            continue;
        }
        for &target in targets {
            if !required[target] {
                incoming[target] += 1;
            }
        }
    }
    let mut ready: Vec<_> = (0..count)
        .filter(|&b| color[b] != 0 && incoming[b] == 0)
        .collect();
    let mut distances = vec![0; count];
    let mut remove = vec![false; count];
    while let Some(block) = ready.pop() {
        let keep = required[block] || distances[block] + costs[block] > MAX_REGION;
        remove[block] = polls[block] && !keep;
        let before = if polls[block] && keep {
            0
        } else {
            distances[block]
        };
        let after = if barriers[block] {
            MAX_REGION + 1
        } else {
            (before + costs[block]).min(MAX_REGION + 1)
        };
        for &target in &edges[block] {
            if required[target] {
                continue;
            }
            distances[target] = distances[target].max(after);
            incoming[target] -= 1;
            if incoming[target] == 0 {
                ready.push(target);
            }
        }
    }

    // Keep IDs and failure cleanup aligned. Removed poll results have no source
    // uses, but the verifier still requires their SSA identities to be seeded.
    for (block, &discard) in remove.iter().enumerate() {
        if !discard {
            continue;
        }
        let poll = function.blocks[block].instructions.remove(0);
        ownership[block].remove(0);
        function.entry_seeds.extend(poll.destinations());
        crate::compiler::profile::count("native.polls.removed");
    }
    cleanup.values = std::mem::take(&mut cleanup.values)
        .into_iter()
        .filter_map(|((block, site), values)| {
            if !remove[block] {
                Some(((block, site), values))
            } else {
                site.checked_sub(1).map(|site| ((block, site), values))
            }
        })
        .collect();
}

#[cfg(test)]
mod tests;
