//! One backwards liveness walk for reference reads and their SSA transports.
//! Ownership-bearing values, failure owners and addressable homes remain roots.
use super::*;

fn mark(value: ir::Value, live: &mut [bool], work: &mut Vec<ir::Value>) {
    if !std::mem::replace(&mut live[value.index()], true) {
        work.push(value)
    }
}

fn edge_inputs(function: &ir::Function) -> (Vec<bool>, Vec<Vec<ir::Value>>) {
    let mut parameters = vec![false; function.values.len()];
    let mut inputs = vec![Vec::new(); function.values.len()];
    for block in &function.blocks {
        for parameter in &block.parameters {
            parameters[parameter.index()] = true
        }
    }
    let mut add = |target: ir::Block, arguments: &[ir::Value]| {
        for (parameter, argument) in function.blocks[target.0 as usize]
            .parameters
            .iter()
            .zip(arguments)
        {
            inputs[parameter.index()].push(*argument);
        }
    };
    add(function.entry, &function.entry_arguments);
    for block in &function.blocks {
        match &block.terminator {
            ir::Terminator::Jump { target, arguments } => add(*target, arguments),
            ir::Terminator::Branch {
                then_target,
                then_arguments,
                else_target,
                else_arguments,
                ..
            } => {
                add(*then_target, then_arguments);
                add(*else_target, else_arguments);
            }
            _ => {}
        }
    }
    (parameters, inputs)
}

/// A managed phi may be discarded only if every origin is an ABI-borrowed read.
/// An unanchored cycle is not a proof; an owned or unknown input poisons its users.
fn borrowed_transports(
    parameters: &[bool],
    inputs: &[Vec<ir::Value>],
    reads: &[bool],
) -> Vec<bool> {
    let mut users = vec![Vec::new(); parameters.len()];
    let mut good = vec![false; parameters.len()];
    let mut bad = vec![false; parameters.len()];
    let mut good_work = Vec::new();
    let mut bad_work = Vec::new();
    for (parameter, is_parameter) in parameters.iter().enumerate() {
        if !is_parameter {
            continue;
        }
        bad[parameter] = inputs[parameter].is_empty();
        for source in &inputs[parameter] {
            if reads[source.index()] {
                good[parameter] = true
            } else if parameters[source.index()] {
                users[source.index()].push(parameter)
            } else {
                bad[parameter] = true
            }
        }
        if good[parameter] {
            good_work.push(parameter)
        }
        if bad[parameter] {
            bad_work.push(parameter)
        }
    }
    for (state, work) in [(&mut good, &mut good_work), (&mut bad, &mut bad_work)] {
        while let Some(source) = work.pop() {
            for &user in &users[source] {
                if !std::mem::replace(&mut state[user], true) {
                    work.push(user)
                }
            }
        }
    }
    good.into_iter()
        .zip(bad)
        .map(|(good, bad)| good && !bad)
        .collect()
}

pub(super) fn run(function: &mut ir::Function, cleanup: &mut FailureCleanup) {
    let (parameters, mut dependencies) = edge_inputs(function);
    let mut removable = vec![false; function.values.len()];
    let mut borrowed_reads = vec![false; function.values.len()];
    let mut live = vec![false; function.values.len()];
    let mut work = Vec::new();
    let addressable = super::optimization::addressable_homes(function);
    for value in function
        .parameters
        .iter()
        .chain(function.captures.iter().map(|c| &c.value))
    {
        mark(*value, &mut live, &mut work);
    }
    for value in cleanup.values.values().flatten() {
        mark(*value, &mut live, &mut work)
    }
    for block in &function.blocks {
        for entry in &block.instructions {
            if let ir::Instruction::RuntimeCall {
                destination,
                helper,
                signature,
                arguments,
            } = &entry.instruction
                && super::references::is_load(helper)
                && abi::verify_call(helper, signature).is_ok()
            {
                borrowed_reads[destination.index()] = abi::lookup(helper)
                    .is_some_and(|c| c.result_ownership == abi::ResultOwnership::Borrowed);
                if function.values.hint(destination.index()).is_none() {
                    removable[destination.index()] = true;
                    dependencies[destination.index()] = arguments.clone();
                    continue;
                }
            }
            // No calls, stores, ownership operations, or trapping computations
            // are deleted by this pass, even if their results are unused.
            for value in entry.operands() {
                mark(value, &mut live, &mut work)
            }
        }
        match block.terminator {
            ir::Terminator::Branch { condition, .. } => mark(condition, &mut live, &mut work),
            ir::Terminator::Return(value) => mark(value, &mut live, &mut work),
            _ => {}
        }
    }
    let borrowed = borrowed_transports(&parameters, &dependencies, &borrowed_reads);
    for (index, is_parameter) in parameters.iter().enumerate() {
        if !is_parameter {
            continue;
        }
        let value = function.values.value(index).unwrap();
        let managed = matches!(
            function.value_type(value),
            NativeType::Object(_) | NativeType::String
        );
        if (managed && !borrowed[index])
            || function
                .values
                .hint(index)
                .is_some_and(|h| addressable.contains(&h))
        {
            mark(value, &mut live, &mut work);
        }
    }
    while let Some(value) = work.pop() {
        for source in &dependencies[value.index()] {
            mark(*source, &mut live, &mut work)
        }
    }

    let masks = function
        .blocks
        .iter()
        .map(|block| {
            block
                .parameters
                .iter()
                .map(|v| live[v.index()])
                .collect::<Vec<_>>()
        })
        .collect::<Vec<_>>();
    let mut removed = Vec::new();
    let filter = |arguments: &mut Vec<ir::Value>, mask: &[bool]| {
        let mut index = 0;
        arguments.retain(|_| {
            let keep = mask[index];
            index += 1;
            keep
        });
    };
    filter(
        &mut function.entry_arguments,
        &masks[function.entry.0 as usize],
    );
    let mut sites = HashMap::new();
    for (block_index, block) in function.blocks.iter_mut().enumerate() {
        block.parameters.retain(|v| {
            if live[v.index()] {
                true
            } else {
                removed.push(*v);
                false
            }
        });
        match &mut block.terminator {
            ir::Terminator::Jump { target, arguments } => {
                filter(arguments, &masks[target.0 as usize])
            }
            ir::Terminator::Branch {
                then_target,
                then_arguments,
                else_target,
                else_arguments,
                ..
            } => {
                filter(then_arguments, &masks[then_target.0 as usize]);
                filter(else_arguments, &masks[else_target.0 as usize]);
            }
            _ => {}
        }
        let mut kept = Vec::with_capacity(block.instructions.len());
        for (index, entry) in std::mem::take(&mut block.instructions)
            .into_iter()
            .enumerate()
        {
            if entry
                .destinations()
                .iter()
                .any(|v| removable[v.index()] && !live[v.index()])
            {
                removed.extend(entry.destinations());
                continue;
            }
            if let Some(owners) = cleanup.values.get(&(block_index, index)) {
                sites.insert((block_index, kept.len()), owners.clone());
            }
            kept.push(entry);
        }
        block.instructions = kept;
    }
    cleanup.values = sites;
    let mut values = std::mem::take(&mut function.values).into_builder();
    for value in &removed {
        values.set_storage_hint(*value, None)
    }
    function.values = values.finish();
    function.entry_seeds.extend(removed);
}

#[cfg(test)]
mod tests;
