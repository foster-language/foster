//! A candidate graph carries no reusable analysis evidence. Publish only after
//! rebuilding its dependencies and applying the transformation's preservation proof.
use super::{SharedProgram, preservation};
use crate::{
    codegen::{flow, ir, optimizer, program::Program},
    error::FosterError,
    hir::FunctionId,
};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};

type Bindings = HashMap<ir::Value, ir::Value>;

/// Edits register their invalidated functions here, without touching old evidence.
/// Fields stay private so replacing a body cannot omit its invalidation.
pub(super) struct RewrittenGraph {
    program: Arc<Program>,
    writes: HashMap<FunctionId, Bindings>,
    changed: HashSet<FunctionId>,
}

impl RewrittenGraph {
    pub(super) fn replace_function(
        &mut self,
        id: FunctionId,
        body: ir::Function,
        writes: Bindings,
    ) {
        Arc::make_mut(&mut self.program).bodies.insert(id, body);
        self.writes.insert(id, writes);
        self.changed.insert(id);
    }

    pub(super) fn optimize(
        &mut self,
        signatures: &HashMap<FunctionId, ir::Signature>,
        selected: Option<&HashSet<FunctionId>>,
    ) -> Result<HashMap<FunctionId, preservation::Rewrite>, FosterError> {
        let original = self.program.clone();
        let program = crate::compiler::profile::measure("shared.mutable_graph", || {
            Arc::make_mut(&mut self.program)
        });
        let changes = optimizer::run_shared(program, signatures, &mut self.writes, selected)?;
        // Verify remapping before storage refinement can revise specialization
        // annotations. Fact preservation is checked after rebuilding evidence.
        for (id, rewrite) in &changes.rewrites {
            rewrite.verify_graph(&original.bodies[id], &self.program.bodies[id])?;
        }
        self.changed.extend(changes.functions);
        Ok(changes.rewrites)
    }
}

impl SharedProgram {
    /// Existing values may lose unreachable shapes, but retained storage and
    /// reference bindings must keep their identity. Passes explicitly identify
    /// eliminated values; their eligibility checks remain pass-specific.
    pub(super) fn verify_retained_storage(
        &self,
        after: &Self,
        id: FunctionId,
        eliminated: impl Fn(ir::Value) -> bool,
        pass: &str,
    ) -> Result<(), FosterError> {
        let body = &self.program.bodies[&id];
        if self.places(id).references() != after.places(id).references()
            || self.places(id).borrowed() != after.places(id).borrowed()
        {
            return Err(FosterError::runtime(format!(
                "{pass} changed retained reference bindings in {}",
                body.name
            )));
        }
        for index in 0..body.values.len() {
            let value = body.values.value(index).unwrap();
            if eliminated(value) {
                continue;
            }
            if self.places(id).place(value) != after.places(id).place(value)
                || after
                    .facts(id)
                    .value_types(value)
                    .iter()
                    .any(|ty| !self.facts(id).value_types(value).contains(ty))
            {
                return Err(FosterError::runtime(format!(
                    "{pass} changed retained storage in {}",
                    body.name
                )));
            }
        }
        Ok(())
    }

    pub(super) fn rewritten_graph(&self) -> RewrittenGraph {
        RewrittenGraph {
            program: self.program.clone(),
            writes: self.write_bindings.clone(),
            changed: HashSet::new(),
        }
    }

    /// The original remains intact on every error, including a failed pass-specific
    /// proof. Storage refinement also rebuilds callers of changed result schemas.
    pub(super) fn publish_rewrite(
        &self,
        graph: RewrittenGraph,
        verify: impl FnOnce(&Self, &Self) -> Result<(), FosterError>,
    ) -> Result<Self, FosterError> {
        preservation::verify_metadata(&self.program, &graph.program)?;
        if graph.program.bodies.len() != self.program.bodies.len()
            || graph
                .program
                .bodies
                .keys()
                .any(|id| !self.program.bodies.contains_key(id))
        {
            return Err(FosterError::runtime(
                "shared transformation changed the function set",
            ));
        }
        if graph.changed.is_empty() {
            verify(self, self)?;
            return Ok(self.clone());
        }
        let mut candidate = self.clone();
        candidate.program = graph.program;
        candidate.write_bindings = graph.writes;
        let mut changed = graph.changed.iter().copied().collect::<Vec<_>>();
        changed.sort();
        // Remove all invalidated evidence before analyzing any rewritten body.
        for id in &changed {
            candidate.facts.remove(id);
            candidate.places.remove(id);
            candidate.projections.remove(id);
            candidate.cleanup.remove(id);
        }
        for id in changed {
            let body = &candidate.program.bodies[&id];
            if body.signature != candidate.signatures[&id] {
                return Err(FosterError::runtime(format!(
                    "shared transformation changed the signature of {}",
                    body.name
                )));
            }
            body.verify(&candidate.signatures).map_err(|error| {
                FosterError::runtime(format!("invalid rewritten SSA in {}: {error}", body.name))
            })?;
            super::places::validate_bindings(body, &candidate.write_bindings[&id])?;
            let facts = crate::compiler::profile::measure("shared.rebuild_flow", || {
                crate::compiler::profile::count("shared.flow_analysis");
                flow::analyze(
                    &candidate.program.metadata,
                    &candidate.schemas,
                    &candidate.schemas[&id],
                    body,
                    &candidate.write_bindings[&id],
                )
            })?;
            candidate.facts.insert(id, Arc::new(facts));
        }
        candidate.preserve_storage()?;
        preservation::verify_metadata(&self.program, &candidate.program)?;
        // Result refinement can invalidate callers that the pass did not edit.
        // Their original storage operations still require the ordinary identity proof.
        let refinements = preservation::Refinements::between(
            &self
                .schemas
                .iter()
                .map(|(id, schema)| (*id, schema.result_type.clone()))
                .collect(),
            &candidate.schemas,
            &candidate.program.metadata,
        );
        for (id, facts) in &candidate.facts {
            if graph.changed.contains(id)
                || (Arc::ptr_eq(facts, &self.facts[id])
                    && Arc::ptr_eq(&candidate.places[id], &self.places[id])
                    && candidate.write_bindings[id] == self.write_bindings[id])
            {
                continue;
            }
            if let Some(rewrite) = preservation::Rewrite::for_storage(&self.program.bodies[id]) {
                rewrite.verify_facts_with(
                    preservation::Evidence {
                        body: &self.program.bodies[id],
                        facts: &self.facts[id],
                        places: &self.places[id],
                        writes: &self.write_bindings[id],
                    },
                    preservation::Evidence {
                        body: &candidate.program.bodies[id],
                        facts,
                        places: &candidate.places[id],
                        writes: &candidate.write_bindings[id],
                    },
                    &refinements,
                )?;
            }
        }
        verify(self, &candidate)?;
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::{
        ir::{Instruction as I, PortableInstruction as P},
        metadata::Constant,
    };
    use std::cell::Cell;

    fn baseline() -> SharedProgram {
        crate::compile("func untouched() -> Int { 7 }\nfunc main() -> Int { 20 + 22 }")
            .unwrap()
            .shared_program(false)
            .unwrap()
            .as_ref()
            .clone()
    }

    fn inserted_scalar(before: &SharedProgram) -> RewrittenGraph {
        let id = before.metadata().main.unwrap();
        let mut body = before.functions()[&id].clone();
        let mut values = body.values.clone().into_builder();
        let destination = values.allocate(ir::Type::Unit, None);
        body.values = values.finish();
        let constant = before
            .metadata()
            .constants
            .iter()
            .position(|c| matches!(c, Constant::Unit))
            .unwrap() as u16;
        body.blocks[body.entry.0 as usize].instructions.insert(
            0,
            I::Portable(P::LoadConstant {
                destination,
                constant,
            })
            .with_span(0..0),
        );
        let mut graph = before.rewritten_graph();
        graph.replace_function(id, body, before.write_bindings(id).clone());
        graph
    }

    fn current_evidence(shared: &SharedProgram) {
        for (id, body) in shared.functions() {
            body.verify(shared.signatures()).unwrap();
            let facts = flow::analyze(
                shared.metadata(),
                shared.schemas(),
                &shared.schemas[id],
                body,
                shared.write_bindings(*id),
            )
            .unwrap();
            assert_eq!(facts.values, shared.facts(*id).values);
            assert_eq!(facts.points.len(), body.blocks.len());
            for (points, block) in shared.facts(*id).points.iter().zip(&body.blocks) {
                assert_eq!(points.len(), block.instructions.len() + 1);
            }
            let places = super::super::PlaceFacts::build(
                body,
                &shared.schemas[id],
                &facts,
                shared.write_bindings(*id),
            )
            .unwrap();
            let projections =
                super::super::ProjectionFacts::build(body, shared.metadata(), &facts, &places)
                    .unwrap();
            let cleanup = super::super::cleanup::CleanupFacts::build(
                body,
                shared.metadata(),
                &facts,
                &places,
                &projections,
                shared.write_bindings(*id),
            )
            .unwrap();
            assert_eq!(&places, shared.places(*id));
            assert_eq!(&projections, shared.projections(*id));
            assert_eq!(&cleanup, shared.cleanup(*id));
        }
    }

    #[test]
    fn no_op_publication_reuses_graph_and_all_evidence() {
        let before = baseline();
        let called = Cell::new(false);
        let after = before
            .publish_rewrite(before.rewritten_graph(), |_, _| {
                called.set(true);
                Ok(())
            })
            .unwrap();
        assert!(called.get());
        assert!(Arc::ptr_eq(before.program(), after.program()));
        for id in before.functions().keys() {
            assert!(Arc::ptr_eq(&before.facts[id], &after.facts[id]));
            assert!(Arc::ptr_eq(&before.places[id], &after.places[id]));
            assert!(Arc::ptr_eq(&before.projections[id], &after.projections[id]));
            assert!(Arc::ptr_eq(&before.cleanup[id], &after.cleanup[id]));
        }
    }

    #[test]
    fn retained_storage_allows_narrowing_but_rejects_new_shapes() {
        use crate::codegen::types::ExecutableType;
        let before = baseline();
        let id = before.metadata().main.unwrap();
        let value = before.functions()[&id].values.value(0).unwrap();
        let mut after = before.clone();
        // A removed failure/branch path may remove possible shapes.
        Arc::make_mut(after.facts.get_mut(&id).unwrap()).values[value.index()].clear();
        before
            .verify_retained_storage(&after, id, |_| false, "test")
            .unwrap();
        Arc::make_mut(after.facts.get_mut(&id).unwrap()).values[value.index()]
            .push(ExecutableType::Unknown);
        assert!(
            before
                .verify_retained_storage(&after, id, |_| false, "test")
                .is_err()
        );
        // Only an explicitly eliminated value is exempt from shape preservation.
        before
            .verify_retained_storage(&after, id, |v| v == value, "test")
            .unwrap();
        before
            .verify_retained_storage(&before, id, |_| false, "test")
            .unwrap();
    }

    #[test]
    fn publication_rebuilds_changed_sites_and_reuses_unaffected_evidence() {
        let before = baseline();
        let id = before.metadata().main.unwrap();
        let after = before
            .publish_rewrite(inserted_scalar(&before), |_, after| {
                current_evidence(after);
                assert_eq!(
                    after.facts(id).values.len(),
                    before.facts(id).values.len() + 1
                );
                Ok(())
            })
            .unwrap();
        assert!(!Arc::ptr_eq(&before.facts[&id], &after.facts[&id]));
        for other in before.functions().keys().filter(|other| **other != id) {
            assert!(Arc::ptr_eq(&before.facts[other], &after.facts[other]));
            assert!(Arc::ptr_eq(&before.places[other], &after.places[other]));
            assert!(Arc::ptr_eq(
                &before.projections[other],
                &after.projections[other]
            ));
            assert!(Arc::ptr_eq(&before.cleanup[other], &after.cleanup[other]));
        }
        current_evidence(&before);
    }

    #[test]
    fn failed_graph_binding_and_policy_checks_leave_original_usable() {
        let before = baseline();
        let id = before.metadata().main.unwrap();
        let program = before.program.clone();
        let facts = before.facts[&id].clone();
        for invalid in ["graph", "binding", "signature"] {
            let mut graph = before.rewritten_graph();
            let mut body = before.functions()[&id].clone();
            let mut writes = before.write_bindings(id).clone();
            if invalid == "graph" {
                body.blocks[body.entry.0 as usize].terminator = ir::Terminator::Jump {
                    target: ir::Block(u32::MAX),
                    arguments: vec![],
                };
            } else if invalid == "signature" {
                body.signature.result = ir::Type::Bool;
            } else {
                let value = body.values.value(0).unwrap();
                writes.insert(value, value);
            }
            graph.replace_function(id, body, writes);
            let called = Cell::new(false);
            assert!(
                before
                    .publish_rewrite(graph, |_, _| {
                        called.set(true);
                        Ok(())
                    })
                    .is_err()
            );
            assert!(!called.get());
        }
        let error = before
            .publish_rewrite(inserted_scalar(&before), |_, after| {
                current_evidence(after);
                Err(FosterError::runtime("rejected preservation proof"))
            })
            .unwrap_err();
        assert!(error.message.contains("rejected preservation proof"));
        assert!(Arc::ptr_eq(&program, before.program()));
        assert!(Arc::ptr_eq(&facts, &before.facts[&id]));
        current_evidence(&before);
        before.clone().optimized().unwrap();
    }

    #[test]
    fn metadata_changes_cannot_bypass_publication_with_an_empty_change_set() {
        let before = baseline();
        let id = before.metadata().main.unwrap();
        let mut graph = before.rewritten_graph();
        Arc::make_mut(&mut graph.program)
            .functions
            .get_mut(&id)
            .unwrap()
            .returns_reference = true;
        assert!(
            before
                .publish_rewrite(graph, |_, _| panic!(
                    "invalid metadata reached preservation policy"
                ))
                .is_err()
        );
    }

    #[test]
    fn refining_a_result_rebuilds_unedited_callers_and_their_dependencies() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/constant_contract_branches.fos"
        ))
        .unwrap();
        let before = compilation.shared_program(false).unwrap();
        let choose = *before
            .functions()
            .iter()
            .find(|(_, body)| body.name == "choose")
            .unwrap()
            .0;
        let forwarded = *before
            .functions()
            .iter()
            .find(|(_, body)| body.name == "forwarded")
            .unwrap()
            .0;
        let mut optimized = before.rewritten_graph();
        optimized.optimize(before.signatures(), None).unwrap();
        // Publish only the callee rewrite: callers are invalidated by dependency,
        // rather than by the optimizer's changed-function bookkeeping.
        let mut graph = before.rewritten_graph();
        Arc::make_mut(&mut graph.program).metadata.constants =
            optimized.program.metadata.constants.clone();
        graph.replace_function(
            choose,
            optimized.program.bodies[&choose].clone(),
            optimized.writes[&choose].clone(),
        );
        let after = before
            .publish_rewrite(graph, |_, after| {
                current_evidence(after);
                Ok(())
            })
            .unwrap();
        assert_ne!(
            before.schemas[&choose].result_type,
            after.schemas[&choose].result_type
        );
        assert_ne!(
            before.schemas[&forwarded].result_type,
            after.schemas[&forwarded].result_type
        );
        assert!(!Arc::ptr_eq(
            &before.facts[&forwarded],
            &after.facts[&forwarded]
        ));
        current_evidence(&before);
    }
}
