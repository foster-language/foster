//! Escape analysis and scalar replacement of complete plain records across SSA edges.
use super::SharedProgram;
use crate::codegen::{
    flow::{self, Site, ValueFact},
    ir::{self, Instruction as I, PortableInstruction as P, Value},
    metadata::Constant,
    types::ExecutableType as E,
};
use crate::{
    error::FosterError,
    hir::RecordId,
    types::{DEINIT_SLOT, NominalTypeId},
};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const MAX_FIELDS: usize = 32;
const MAX_FIELD_SNAPSHOTS: usize = 4096;

fn scalar(ty: &E) -> Option<ir::Type> {
    Some(match ty {
        E::Unit => ir::Type::Unit,
        E::Bool => ir::Type::Bool,
        E::Integer => ir::Type::Int,
        E::Float => ir::Type::Float,
        E::CodePoint => ir::Type::CodePoint,
        E::Byte => ir::Type::Byte,
        _ => return None,
    })
}

struct Candidate {
    record: RecordId,
    escapes: bool,
}

fn edges(terminator: &ir::Terminator) -> Vec<(ir::Block, &[Value])> {
    match terminator {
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
        _ => Vec::new(),
    }
}

/// Union aliases and phi inputs before deciding eligibility. A loop needs no
/// optimistic type fixed point: every definition in its component is checked.
struct Components(Vec<usize>);

impl Components {
    fn root(&mut self, value: usize) -> usize {
        let mut root = value;
        while self.0[root] != root {
            root = self.0[root];
        }
        let mut next = value;
        while self.0[next] != next {
            let parent = self.0[next];
            self.0[next] = root;
            next = parent;
        }
        root
    }

    fn join(&mut self, left: Value, right: Value) {
        let left = self.root(left.index());
        let right = self.root(right.index());
        self.0[left.max(right)] = left.min(right);
    }
}

/// Aliases belong to one escape component, but each SSA record value has its own
/// field snapshot during rewriting. Copy-on-write therefore preserves old copies.
struct Analysis {
    candidates: Vec<Candidate>,
    origins: HashMap<Value, usize>,
    reachable: Vec<bool>,
}

fn analyze(shared: &SharedProgram, id: crate::hir::FunctionId) -> Analysis {
    let body = &shared.program.bodies[&id];
    let metadata = &shared.program.metadata;
    let facts = shared.facts(id);
    let mut result = Analysis {
        candidates: Vec::new(),
        origins: HashMap::new(),
        reachable: vec![false; body.blocks.len()],
    };
    if !body
        .blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .any(|entry| matches!(entry.instruction, I::Portable(P::MakeRecord { .. })))
    {
        return result;
    }
    let mut pending = vec![body.entry];
    while let Some(block) = pending.pop() {
        if std::mem::replace(&mut result.reachable[block.0 as usize], true) {
            continue;
        }
        pending.extend(
            edges(&body.blocks[block.0 as usize].terminator)
                .into_iter()
                .map(|(target, _)| target),
        );
    }
    let mut components = Components((0..body.values.len()).collect());
    let mut incoming = vec![false; body.blocks.len()];
    incoming[body.entry.0 as usize] = true;
    for (parameter, argument) in body.blocks[body.entry.0 as usize]
        .parameters
        .iter()
        .zip(&body.entry_arguments)
    {
        components.join(*parameter, *argument);
    }
    for (index, block) in body.blocks.iter().enumerate() {
        if !result.reachable[index] {
            continue;
        }
        for entry in &block.instructions {
            if let I::Portable(
                P::Move {
                    destination,
                    source,
                }
                | P::CopyOnWrite {
                    destination,
                    source,
                }
                | P::MoveOut {
                    destination,
                    source,
                    by_reference: false,
                },
            ) = &entry.instruction
            {
                components.join(*destination, *source);
            }
        }
        for (target, arguments) in edges(&block.terminator) {
            incoming[target.0 as usize] = true;
            for (parameter, argument) in body.blocks[target.0 as usize]
                .parameters
                .iter()
                .zip(arguments)
            {
                components.join(*parameter, *argument);
            }
        }
    }
    let mut roots = HashMap::new();
    let mut constructors = HashSet::new();
    for (block_index, block) in body.blocks.iter().enumerate() {
        if !result.reachable[block_index] {
            continue;
        }
        for (index, entry) in block.instructions.iter().enumerate() {
            let I::Portable(P::MakeRecord {
                destination,
                record,
                type_arguments,
                fields,
            }) = &entry.instruction
            else {
                continue;
            };
            let layout = &metadata.records[record];
            let site = Site {
                block: ir::Block(block_index as u32),
                instruction: index,
            };
            if layout.interface || !layout.parameters.is_empty() || !type_arguments.is_empty()
                || metadata.dispatch.contains_key(&(NominalTypeId::Record(*record), DEINIT_SLOT))
                || fields.len() != layout.fields().len()
                || fields.len() > MAX_FIELDS
                || !layout.fields().iter().all(|field| {
                    scalar(&field.ty).is_some() && fields.iter().any(|(name, value)| {
                        name == &field.name && matches!(facts.at(site, *value), ValueFact::Known(ty) if ty == &field.ty)
                    })
                })
            { continue; }
            constructors.insert(*destination);
            let root = components.root(destination.index());
            let origin = *roots.entry(root).or_insert_with(|| {
                let origin = result.candidates.len();
                result.candidates.push(Candidate {
                    record: *record,
                    escapes: false,
                });
                origin
            });
            if result.candidates[origin].record != *record {
                result.candidates[origin].escapes = true;
            }
        }
    }
    if result.candidates.is_empty() {
        return result;
    }
    for index in 0..body.values.len() {
        if let Some(origin) = roots.get(&components.root(index)) {
            result
                .origins
                .insert(body.values.value(index).unwrap(), *origin);
        }
    }
    let mut definitions = HashMap::new();
    // Caller-supplied, uninitialized, incomplete, and unknown incoming values
    // poison the entire connected component, including every branch constructor.
    let mut reject = |value: Value| {
        if let Some(origin) = result.origins.get(&value) {
            result.candidates[*origin].escapes = true;
        }
    };
    for value in body
        .parameters
        .iter()
        .chain(&body.entry_seeds)
        .copied()
        .chain(body.captures.iter().map(|c| c.value))
    {
        reject(value);
    }
    for (index, block) in body.blocks.iter().enumerate() {
        for parameter in &block.parameters {
            definitions.insert(*parameter, index);
            if !incoming[index] {
                reject(*parameter);
            }
        }
        for entry in &block.instructions {
            for destination in entry.destinations() {
                definitions.insert(destination, index);
                if !constructors.contains(&destination)
                    && !matches!(
                        &entry.instruction,
                        I::Portable(
                            P::Move { .. }
                                | P::CopyOnWrite { .. }
                                | P::MoveOut {
                                    by_reference: false,
                                    ..
                                }
                        )
                    )
                {
                    reject(destination);
                }
            }
        }
    }
    let mut exposed = body
        .parameters
        .iter()
        .copied()
        .chain(body.captures.iter().map(|c| c.value))
        .filter_map(|v| body.values.hint(v.index()))
        .collect::<HashSet<_>>();
    for index in 0..body.values.len() {
        let value = body.values.value(index).unwrap();
        if facts
            .value_types(value)
            .iter()
            .any(|ty| matches!(ty, E::Reference(_)))
            && let Some(home) = body.values.hint(index)
        {
            exposed.insert(home);
        }
    }
    for (value, origin) in &result.origins {
        if body.values.hint(value.index()).is_some_and(|home| exposed.contains(&home))
            || facts.value_types(*value).iter().any(|ty| !matches!(ty,
                E::Record { record, arguments } if *record == result.candidates[*origin].record && arguments.is_empty()))
        { result.candidates[*origin].escapes = true; }
    }
    for (block_index, block) in body.blocks.iter().enumerate() {
        for (index, entry) in block.instructions.iter().enumerate() {
            let site = Site {
                block: ir::Block(block_index as u32),
                instruction: index,
            };
            for value in entry.operands() {
                let Some(origin) = result.origins.get(&value).copied() else {
                    continue;
                };
                let candidate = &result.candidates[origin];
                let allowed = match &entry.instruction {
                    I::Portable(P::Drop { .. } | P::Move { .. } | P::CopyOnWrite { .. } | P::MoveOut { by_reference: false, .. }) => true,
                    I::Portable(P::LoadField { object, field, by_reference: false, .. }) if *object == value =>
                        metadata.records[&candidate.record].fields().iter().any(|f| f.name == *field),
                    I::Portable(P::StoreField { object, field, source }) if *object == value =>
                        metadata.records[&candidate.record].fields().iter().any(|f| f.name == *field
                            && matches!(facts.at(site, *source), ValueFact::Known(ty) if ty == &f.ty)),
                    _ => false,
                };
                // Canonical SSA carries mutable record state explicitly through
                // edges. Keep unusual direct dominated uses conservative.
                if !allowed || definitions.get(&value) != Some(&block_index) {
                    result.candidates[origin].escapes = true;
                }
            }
        }
        for (_, arguments) in edges(&block.terminator) {
            for value in arguments {
                if definitions.get(value) != Some(&block_index)
                    && let Some(origin) = result.origins.get(value)
                {
                    result.candidates[*origin].escapes = true;
                }
            }
        }
        if let ir::Terminator::Return(value)
        | ir::Terminator::Branch {
            condition: value, ..
        } = &block.terminator
            && let Some(origin) = result.origins.get(value)
        {
            result.candidates[*origin].escapes = true;
        }
    }
    let mut members = vec![0usize; result.candidates.len()];
    for origin in result.origins.values() {
        members[*origin] += 1;
    }
    let mut budget = MAX_FIELD_SNAPSHOTS;
    for (index, candidate) in result.candidates.iter_mut().enumerate() {
        if candidate.escapes {
            continue;
        }
        let cost = members[index]
            .saturating_mul(metadata.records[&candidate.record].fields().len().max(1));
        if cost > budget {
            candidate.escapes = true;
        } else {
            budget -= cost;
        }
    }
    result
        .origins
        .retain(|_, origin| !result.candidates[*origin].escapes);
    // Shared optimization must also fit the VM's register space. Count an upper
    // bound before dead-value removal; large functions can retain their records.
    let snapshots: usize = body
        .blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .map(|entry| match &entry.instruction {
            I::Portable(P::MakeRecord {
                destination,
                fields,
                ..
            }) if result.origins.contains_key(destination) => fields.len(),
            I::Portable(P::StoreField { object, .. }) if result.origins.contains_key(object) => 1,
            _ => 0,
        })
        .sum::<usize>()
        + body
            .blocks
            .iter()
            .flat_map(|b| &b.parameters)
            .filter_map(|v| result.origins.get(v))
            .map(|origin| {
                metadata.records[&result.candidates[*origin].record]
                    .fields()
                    .len()
            })
            .sum::<usize>();
    let homes = body
        .values
        .hints()
        .flatten()
        .copied()
        .max()
        .map_or(0, |home| usize::from(home) + 1);
    let unhinted = body.values.hints().filter(|hint| hint.is_none()).count();
    if homes
        .saturating_add(unhinted)
        .saturating_add(snapshots)
        .saturating_add(result.origins.len())
        > usize::from(u16::MAX)
    {
        result.origins.clear();
    }
    result
}

/// Keep eliminated record IDs as unowned Unit placeholders until the ordinary
/// scalar optimizer compacts them. This leaves all surviving SSA identities stable.
pub(super) fn run(mut shared: SharedProgram) -> Result<SharedProgram, FosterError> {
    let Some(unit) = shared
        .metadata()
        .constants
        .iter()
        .position(|c| matches!(c, Constant::Unit))
        .and_then(|index| u16::try_from(index).ok())
    else {
        return Ok(shared);
    };
    let before = shared.clone();
    let mut changed = Vec::new();
    let mut ids = shared.program.bodies.keys().copied().collect::<Vec<_>>();
    ids.sort();
    for id in ids {
        let analysis = analyze(&before, id);
        if analysis.origins.is_empty() {
            continue;
        }
        let eliminated = analysis.origins.keys().copied().collect::<HashSet<_>>();
        let original = &before.program.bodies[&id];
        let mut body = original.clone();
        let mut values = body.values.clone().into_builder();
        for value in &eliminated {
            values[value.index()] = ir::Type::Unit;
            values.set_storage_hint(*value, None);
        }
        // Allocate all phi fields before visiting instructions. This makes loop
        // backedges and arbitrary block ordering ordinary edge rewrites.
        let mut phi_states = Vec::new();
        for block in &mut body.blocks {
            let mut state = HashMap::new();
            let mut parameters = Vec::new();
            for parameter in &block.parameters {
                if let Some(origin) = analysis.origins.get(parameter) {
                    let mut fields = HashMap::new();
                    for field in
                        before.metadata().records[&analysis.candidates[*origin].record].fields()
                    {
                        let value = values.allocate(scalar(&field.ty).unwrap(), None);
                        parameters.push(value);
                        fields.insert(field.name.clone(), value);
                    }
                    state.insert(*parameter, fields);
                }
            }
            block.parameters.extend(parameters);
            phi_states.push(state);
        }
        for (block_index, block) in body.blocks.iter_mut().enumerate() {
            // Dead continuations after returns can still feed syntactic joins.
            // They contribute no runtime state and must not supply fake fields.
            if !analysis.reachable[block_index] {
                block.terminator = ir::Terminator::Unreachable;
                continue;
            }
            let mut states: HashMap<Value, HashMap<String, Value>> =
                std::mem::take(&mut phi_states[block_index]);
            let mut rewritten = Vec::new();
            for mut entry in std::mem::take(&mut block.instructions) {
                match &entry.instruction {
                    I::Portable(P::MakeRecord {
                        destination,
                        fields,
                        ..
                    }) if eliminated.contains(destination) => {
                        let mut state = HashMap::new();
                        let record = analysis.candidates[analysis.origins[destination]].record;
                        for (field, source) in fields {
                            let ty = before.metadata().records[&record]
                                .fields()
                                .iter()
                                .find(|f| f.name == *field)
                                .unwrap();
                            let snapshot = values.allocate(scalar(&ty.ty).unwrap(), None);
                            rewritten.push(
                                I::Portable(P::Move {
                                    destination: snapshot,
                                    source: *source,
                                })
                                .with_span(entry.span.clone()),
                            );
                            state.insert(field.clone(), snapshot);
                        }
                        states.insert(*destination, state);
                        entry.instruction = I::Portable(P::LoadConstant {
                            destination: *destination,
                            constant: unit,
                        });
                    }
                    I::Portable(
                        P::Move {
                            destination,
                            source,
                        }
                        | P::CopyOnWrite {
                            destination,
                            source,
                        }
                        | P::MoveOut {
                            destination,
                            source,
                            by_reference: false,
                        },
                    ) if eliminated.contains(destination) => {
                        states.insert(*destination, states[source].clone());
                        entry.instruction = I::Portable(P::LoadConstant {
                            destination: *destination,
                            constant: unit,
                        });
                    }
                    I::Portable(P::LoadField {
                        destination,
                        object,
                        field,
                        ..
                    }) if eliminated.contains(object) => {
                        let source = states[object][field];
                        values[destination.index()] = values[source.index()];
                        entry.instruction = I::Portable(P::Move {
                            destination: *destination,
                            source,
                        });
                    }
                    I::Portable(P::StoreField {
                        object,
                        field,
                        source,
                    }) if eliminated.contains(object) => {
                        let previous = states[object][field];
                        let snapshot = values.allocate(values[previous.index()], None);
                        rewritten.push(
                            I::Portable(P::Move {
                                destination: snapshot,
                                source: *source,
                            })
                            .with_span(entry.span),
                        );
                        states
                            .get_mut(object)
                            .unwrap()
                            .insert(field.clone(), snapshot);
                        continue;
                    }
                    I::Portable(P::Drop { value }) if eliminated.contains(value) => continue,
                    _ => {}
                }
                rewritten.push(entry);
            }
            block.instructions = rewritten;
            let expand = |target: ir::Block, arguments: &mut Vec<Value>| {
                let mut fields = Vec::new();
                for (parameter, argument) in original.blocks[target.0 as usize]
                    .parameters
                    .iter()
                    .zip(arguments.iter())
                {
                    if let Some(origin) = analysis.origins.get(parameter) {
                        for field in
                            before.metadata().records[&analysis.candidates[*origin].record].fields()
                        {
                            fields.push(states[argument][&field.name]);
                        }
                    }
                }
                arguments.extend(fields);
            };
            match &mut block.terminator {
                ir::Terminator::Jump { target, arguments } => expand(*target, arguments),
                ir::Terminator::Branch {
                    then_target,
                    then_arguments,
                    else_target,
                    else_arguments,
                    ..
                } => {
                    expand(*then_target, then_arguments);
                    expand(*else_target, else_arguments);
                }
                _ => {}
            }
        }
        body.values = values.finish();
        let mut writes = shared.write_bindings[&id].clone();
        writes.retain(|destination, source| {
            !eliminated.contains(destination) && !eliminated.contains(source)
        });
        body.verify(&shared.signatures).map_err(|e| {
            FosterError::runtime(format!("invalid scalar replacement in {}: {e}", body.name))
        })?;
        let facts = flow::analyze(
            before.metadata(),
            &shared.schemas,
            &shared.schemas[&id],
            &body,
            &writes,
        )?;
        for index in original.values.len()..body.values.len() {
            if body.values.hint(index).is_some()
                || facts.values[index].iter().any(|ty| scalar(ty).is_none())
            {
                return Err(FosterError::runtime(
                    "scalar replacement introduced managed storage",
                ));
            }
        }
        Arc::make_mut(&mut shared.program).bodies.insert(id, body);
        shared.facts.insert(id, Arc::new(facts));
        shared.write_bindings.insert(id, writes);
        changed.push((id, eliminated));
    }
    if changed.is_empty() {
        return Ok(before);
    }
    shared.preserve_storage()?;
    for (id, eliminated) in changed {
        if before.places(id).references() != shared.places(id).references()
            || before.places(id).borrowed() != shared.places(id).borrowed()
        {
            return Err(FosterError::runtime(
                "scalar replacement changed a retained reference binding",
            ));
        }
        let original = &before.program.bodies[&id];
        for index in 0..original.values.len() {
            let value = original.values.value(index).unwrap();
            if eliminated.contains(&value) {
                continue;
            }
            if before.places(id).place(value) != shared.places(id).place(value)
                || shared
                    .facts(id)
                    .value_types(value)
                    .iter()
                    .any(|ty| !before.facts(id).value_types(value).contains(ty))
            {
                return Err(FosterError::runtime(format!(
                    "scalar replacement changed retained storage in {}",
                    original.name
                )));
            }
        }
    }
    Ok(shared)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cfg_replacement_does_not_depend_on_block_numbering() {
        let compilation = crate::compile("type Pair { value: Int }\nfunc main() -> Int { let pair = Pair { value: 40 }\nlet i = 0\nwhile i < 2 { pair.value = pair.value + 1\ni = i + 1 }\npair.value }").unwrap();
        let mut shared = compilation.shared_program(false).unwrap().as_ref().clone();
        let id = shared.metadata().main.unwrap();
        let mut body = shared.program.bodies[&id].clone();
        let remap = |block: ir::Block| ir::Block(body.blocks.len() as u32 - 1 - block.0);
        let count = body.blocks.len() as u32;
        body.entry = remap(body.entry);
        body.blocks.reverse();
        for block in &mut body.blocks {
            let remap = |target: &mut ir::Block| target.0 = count - 1 - target.0;
            match &mut block.terminator {
                ir::Terminator::Jump { target, .. } => remap(target),
                ir::Terminator::Branch {
                    then_target,
                    else_target,
                    ..
                } => {
                    remap(then_target);
                    remap(else_target);
                }
                _ => {}
            }
        }
        body.verify(&shared.signatures).unwrap();
        let facts = flow::analyze(
            shared.metadata(),
            &shared.schemas,
            &shared.schemas[&id],
            &body,
            &shared.write_bindings[&id],
        )
        .unwrap();
        Arc::make_mut(&mut shared.program).bodies.insert(id, body);
        shared.facts.insert(id, Arc::new(facts));
        shared.preserve_storage().unwrap();
        let transformed = run(shared).unwrap();
        assert!(
            !transformed.program.bodies[&id]
                .blocks
                .iter()
                .flat_map(|b| &b.instructions)
                .any(|entry| matches!(entry.instruction, I::Portable(P::MakeRecord { .. })))
        );
    }

    #[test]
    fn near_register_limit_keeps_the_record_instead_of_adding_temporaries() {
        let compilation = crate::compile("type Pair { value: Int }\nfunc main() -> Int { let pair = Pair { value: 42 }\npair.value }").unwrap();
        let mut shared = compilation.shared_program(false).unwrap().as_ref().clone();
        let id = shared.metadata().main.unwrap();
        assert!(!analyze(&shared, id).origins.is_empty());
        let body = Arc::make_mut(&mut shared.program)
            .bodies
            .get_mut(&id)
            .unwrap();
        let source = body
            .blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .find_map(|entry| {
                if let I::Portable(P::MakeRecord { fields, .. }) = &entry.instruction {
                    Some(fields[0].1)
                } else {
                    None
                }
            })
            .unwrap();
        let mut values = body.values.clone().into_builder();
        values.set_storage_hint(source, Some(u16::MAX - 1));
        body.values = values.finish();
        shared.preserve_storage().unwrap();
        let original = shared.program.clone();
        let transformed = run(shared).unwrap();
        assert!(Arc::ptr_eq(&original, &transformed.program));
    }
}
