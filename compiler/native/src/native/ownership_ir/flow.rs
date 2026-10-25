//! Linear owner flow through native SSA and its failure edges.
use super::*;

#[derive(Clone, Default, PartialEq, Eq)]
struct State {
    owned: BTreeSet<ir::Value>,
    borrowed: BTreeSet<ir::Value>,
}

#[derive(Clone, Default)]
pub(super) struct SitePlan {
    before: Vec<Release>,
    after: Vec<Release>,
    overwrites: Vec<Release>,
}

pub(super) fn analyze(
    function: &ir::Function,
    effects: &[Vec<OwnershipEffects>],
    layouts: NativeLayouts<'_>,
    complete: bool,
) -> Result<Vec<Vec<SitePlan>>, String> {
    let addressable = super::super::optimization::addressable_homes(function);
    let mut completed = if complete {
        effects
            .iter()
            .map(|block| {
                block
                    .iter()
                    .map(|site| SitePlan {
                        before: site.failure.releases.clone(),
                        after: site.failure_after_result.releases.clone(),
                        overwrites: site.overwrites.clone(),
                    })
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    } else {
        Vec::new()
    };
    let managed = |value| layouts.managed_layout(function.value_type(value)).is_some();
    let empty = empty_values(function);
    let take = |state: &mut State, value: ir::Value| {
        if state.owned.remove(&value) || empty.contains(&value) {
            Ok(())
        } else {
            Err(format!(
                "release/transfer of unavailable owner %{}",
                value.index()
            ))
        }
    };
    let mut entry = State::default();
    entry.owned.extend(
        function
            .parameters
            .iter()
            .copied()
            .filter(|value| managed(*value)),
    );
    let edge =
        |mut state: State, target: ir::Block, arguments: &[ir::Value]| -> Result<State, String> {
            let mut owned = Vec::new();
            let mut borrowed = Vec::new();
            for (argument, parameter) in arguments
                .iter()
                .zip(&function.blocks[target.0 as usize].parameters)
            {
                if !managed(*parameter) || empty.contains(parameter) {
                    continue;
                }
                if state.borrowed.contains(argument) {
                    borrowed.push(*parameter);
                } else {
                    take(&mut state, *argument)?;
                    owned.push(*parameter);
                }
            }
            state.owned.extend(owned);
            // Borrowed SSA aliases carry no release obligation; they remain
            // available as dominating operands as well as edge parameters.
            state.borrowed.extend(borrowed);
            Ok(state)
        };
    entry = edge(entry, function.entry, &function.entry_arguments)?;
    let mut incoming = vec![None; function.blocks.len()];
    incoming[function.entry.0 as usize] = Some(entry);
    let mut pending = std::collections::VecDeque::from([function.entry.0 as usize]);
    while let Some(index) = pending.pop_front() {
        let mut state = incoming[index].clone().unwrap();
        let body = &function.blocks[index];
        for (site, instruction) in body.instructions.iter().enumerate() {
            let effects = &effects[index][site];
            for operand in instruction
                .operands()
                .into_iter()
                .filter(|value| managed(*value))
            {
                if !state.owned.contains(&operand)
                    && !state.borrowed.contains(&operand)
                    && !empty.contains(&operand)
                {
                    return Err(format!(
                        "use of unavailable owner %{} at b{index}:{site}",
                        operand.index()
                    ));
                }
            }
            for value in &effects.transfers {
                take(&mut state, *value)?;
            }
            if let Some(Release {
                source: OwnershipSource::Value(value),
                ..
            }) = effects.release
            {
                take(&mut state, value)?;
            }
            // A callee or destructor accepts its input before failure is observed.
            let before = if complete {
                release_path(
                    &state.owned,
                    &effects.failure.releases,
                    function,
                    &addressable,
                    layouts,
                )
            } else {
                effects.failure.releases.clone()
            };
            verify_path(&state.owned, &before, function, layouts)?;
            if let Some(source) = effects.replacement {
                take(&mut state, source)?;
            }
            let mut overwrites = Vec::new();
            for value in instruction.destinations() {
                if !effects.borrowed_result
                    && let Some(home) = function.values.hint(value.index())
                {
                    let previous = state
                        .owned
                        .iter()
                        .copied()
                        .filter(|owner| function.values.hint(owner.index()) == Some(home))
                        .collect::<Vec<_>>();
                    for previous in previous {
                        state.owned.remove(&previous);
                        overwrites.push(release(previous, function, &addressable, layouts));
                    }
                }
                if managed(value) && !empty.contains(&value) {
                    if effects.borrowed_result {
                        state.borrowed.insert(value);
                    } else if !state.owned.insert(value) {
                        return Err("owner defined twice".into());
                    }
                }
            }
            if !complete && effects.overwrites != overwrites {
                return Err("missing or unexpected storage replacement release".into());
            }
            let after = if overwrites.is_empty() {
                Vec::new()
            } else if complete {
                release_path(
                    &state.owned,
                    &effects.failure_after_result.releases,
                    function,
                    &addressable,
                    layouts,
                )
            } else {
                effects.failure_after_result.releases.clone()
            };
            if !overwrites.is_empty() {
                verify_path(&state.owned, &after, function, layouts)?;
            } else if !complete && !effects.failure_after_result.releases.is_empty() {
                return Err("unexpected post-result failure path".into());
            }
            if complete {
                completed[index][site] = SitePlan {
                    before,
                    after,
                    overwrites,
                };
            }
        }
        let successors = match &body.terminator {
            ir::Terminator::Jump { target, arguments } => vec![(*target, arguments)],
            ir::Terminator::Branch {
                then_target,
                then_arguments,
                else_target,
                else_arguments,
                ..
            } => vec![
                (*then_target, then_arguments),
                (*else_target, else_arguments),
            ],
            ir::Terminator::Return(value) => {
                if managed(*value) {
                    take(&mut state, *value)?;
                }
                if !state.owned.is_empty() {
                    return Err(format!(
                        "return leaks owners in b{index}: {:?}",
                        state.owned
                    ));
                }
                Vec::new()
            }
            ir::Terminator::Unreachable => Vec::new(),
        };
        for (target, arguments) in successors {
            let next = edge(state.clone(), target, arguments)?;
            let previous = &mut incoming[target.0 as usize];
            match previous {
                Some(previous) => {
                    if previous.owned != next.owned {
                        return Err(format!(
                            "ownership differs at b{} join: {:?} versus {:?}",
                            target.0, previous.owned, next.owned
                        ));
                    }
                    let before = previous.borrowed.len();
                    previous.borrowed.extend(next.borrowed);
                    if previous.borrowed.len() != before {
                        pending.push_back(target.0 as usize);
                    }
                }
                None => {
                    *previous = Some(next);
                    pending.push_back(target.0 as usize);
                }
            }
        }
    }
    Ok(completed)
}

fn release(
    value: ir::Value,
    function: &ir::Function,
    addressable: &HashSet<u16>,
    layouts: NativeLayouts<'_>,
) -> Release {
    Release {
        source: function
            .values
            .hint(value.index())
            .filter(|home| addressable.contains(home))
            .map_or(OwnershipSource::Value(value), OwnershipSource::Home),
        layout: layouts.managed_layout(function.value_type(value)).unwrap(),
    }
}

fn release_path(
    owned: &BTreeSet<ir::Value>,
    preferred: &[Release],
    function: &ir::Function,
    addressable: &HashSet<u16>,
    layouts: NativeLayouts<'_>,
) -> Vec<Release> {
    let mut remaining = owned.clone();
    let mut releases = Vec::new();
    for previous in preferred {
        if let Some(value) = remaining
            .iter()
            .find(|value| {
                release(**value, function, addressable, layouts).source == previous.source
            })
            .copied()
        {
            remaining.remove(&value);
            releases.push(release(value, function, addressable, layouts));
        }
    }
    releases.extend(
        remaining
            .into_iter()
            .rev()
            .map(|value| release(value, function, addressable, layouts)),
    );
    releases
}

fn verify_path(
    owned: &BTreeSet<ir::Value>,
    releases: &[Release],
    function: &ir::Function,
    layouts: NativeLayouts<'_>,
) -> Result<(), String> {
    let mut released = BTreeSet::new();
    for release in releases {
        let owner = match release.source {
            OwnershipSource::Value(value) => value,
            OwnershipSource::Home(home) => *owned
                .iter()
                .find(|value| function.values.hint(value.index()) == Some(home))
                .ok_or("failure releases an unowned home")?,
        };
        if !owned.contains(&owner) {
            return Err(format!("failure releases unowned %{}", owner.index()));
        }
        if layouts.managed_layout(function.value_type(owner)) != Some(release.layout) {
            return Err("failure release layout differs from its current owner".into());
        }
        if !released.insert(owner) {
            return Err("failure releases the same owner twice through aliases".into());
        }
    }
    if owned != &released {
        return Err("failure leaks live owners".into());
    }
    Ok(())
}

/// Null ownership tokens may circulate around loops without ever acquiring a
/// reference. Keep them distinct from an owner that is nullable on just one edge.
fn empty_values(function: &ir::Function) -> BTreeSet<ir::Value> {
    let mut empty = function
        .entry_seeds
        .iter()
        .copied()
        .chain(
            function
                .blocks
                .iter()
                .flat_map(|block| block.parameters.iter().copied()),
        )
        .collect::<BTreeSet<_>>();
    let copies = function
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
        .filter_map(|entry| match entry.instruction {
            ir::Instruction::Portable(
                ir::PortableInstruction::Move {
                    destination,
                    source,
                }
                | ir::PortableInstruction::MoveOut {
                    destination,
                    source,
                    by_reference: false,
                },
            )
            | ir::Instruction::ContractView {
                destination,
                source,
            } => Some((source, destination)),
            _ => None,
        })
        .collect::<Vec<_>>();
    empty.extend(copies.iter().map(|(_, destination)| *destination));
    let mut edges = vec![(function.entry, &function.entry_arguments)];
    for block in &function.blocks {
        match &block.terminator {
            ir::Terminator::Jump { target, arguments } => edges.push((*target, arguments)),
            ir::Terminator::Branch {
                then_target,
                then_arguments,
                else_target,
                else_arguments,
                ..
            } => {
                edges.push((*then_target, then_arguments));
                edges.push((*else_target, else_arguments));
            }
            _ => {}
        }
    }
    let mut dependents = HashMap::<ir::Value, Vec<ir::Value>>::new();
    for (target, arguments) in edges {
        for (argument, parameter) in arguments
            .iter()
            .zip(&function.blocks[target.0 as usize].parameters)
        {
            dependents.entry(*argument).or_default().push(*parameter);
        }
    }
    for (source, destination) in copies {
        dependents.entry(source).or_default().push(destination);
    }
    let mut pending = dependents
        .keys()
        .copied()
        .filter(|value| !empty.contains(value))
        .collect::<std::collections::VecDeque<_>>();
    while let Some(value) = pending.pop_front() {
        for dependent in dependents.get(&value).into_iter().flatten() {
            if empty.remove(dependent) {
                pending.push_back(*dependent);
            }
        }
    }
    empty
}

pub(super) fn complete_failure_paths(
    function: &ir::Function,
    effects: &mut [Vec<OwnershipEffects>],
    layouts: NativeLayouts<'_>,
) -> Result<(), FosterError> {
    let completed = analyze(function, effects, layouts, true).map_err(|message| {
        native_error(format!(
            "cannot plan native ownership in `{}`: {message}\n{function}",
            function.name
        ))
    })?;
    for (block, sites) in effects.iter_mut().zip(completed) {
        for (effects, site) in block.iter_mut().zip(sites) {
            effects.failure.releases = site.before;
            effects.failure_after_result.releases = site.after;
            effects.overwrites = site.overwrites;
        }
    }
    Ok(())
}
