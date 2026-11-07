//! Block-local escape analysis and scalar replacement of complete plain records.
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
    block: usize,
    escapes: bool,
}

/// Aliases belong to one escape component, but each SSA record value has its own
/// field snapshot during rewriting. Copy-on-write therefore preserves old copies.
struct Analysis {
    candidates: Vec<Candidate>,
    origins: HashMap<Value, usize>,
}

fn analyze(shared: &SharedProgram, id: crate::hir::FunctionId) -> Analysis {
    let body = &shared.program.bodies[&id];
    let metadata = &shared.program.metadata;
    let facts = shared.facts(id);
    let mut result = Analysis {
        candidates: Vec::new(),
        origins: HashMap::new(),
    };
    for (block_index, block) in body.blocks.iter().enumerate() {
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
            result.origins.insert(*destination, result.candidates.len());
            result.candidates.push(Candidate {
                record: *record,
                block: block_index,
                escapes: false,
            });
        }
    }
    if result.candidates.is_empty() {
        return result;
    }
    // SSA definitions within a block are already in dominance order. Cross-block
    // uses are rejected below, so no alias fixed point is needed.
    for block in &body.blocks {
        for entry in &block.instructions {
            if let I::Portable(
                P::Move {
                    destination,
                    source,
                }
                | P::CopyOnWrite {
                    destination,
                    source,
                },
            ) = &entry.instruction
                && let Some(origin) = result.origins.get(source).copied()
            {
                result.origins.insert(*destination, origin);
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
                    I::Portable(P::Drop { .. } | P::Move { .. } | P::CopyOnWrite { .. }) => true,
                    I::Portable(P::LoadField { object, field, by_reference: false, .. }) if *object == value =>
                        metadata.records[&candidate.record].fields().iter().any(|f| f.name == *field),
                    I::Portable(P::StoreField { object, field, source }) if *object == value =>
                        metadata.records[&candidate.record].fields().iter().any(|f| f.name == *field
                            && matches!(facts.at(site, *source), ValueFact::Known(ty) if ty == &f.ty)),
                    _ => false,
                };
                if !allowed || candidate.block != block_index {
                    result.candidates[origin].escapes = true;
                }
            }
        }
        let mut terminator = block.terminator.clone();
        terminator.rewrite_values(|value| {
            if let Some(origin) = result.origins.get(&value) {
                result.candidates[*origin].escapes = true;
            }
            value
        });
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
        .sum();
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
        for block in &mut body.blocks {
            let mut states: HashMap<Value, HashMap<String, Value>> = HashMap::new();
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
