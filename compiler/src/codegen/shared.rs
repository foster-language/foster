//! Verified shared SSA and its graph-specific analysis evidence.
#[cfg(not(foster_bootstrap))]
use super::layout::Registry;
use super::{
    flow::{FunctionFacts, FunctionSchema},
    ir,
    metadata::ProgramMetadata,
    program::Program,
};
use crate::{error::FosterError, hir::FunctionId};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub mod cleanup;
mod method_inlining;
pub(crate) mod places;
pub(crate) mod preservation;
mod projections;
mod publication;
mod scalar_replacement;
mod storage;
pub use places::{PlaceFacts, PlaceId};
pub use projections::{ProjectionFacts, ResolvedProjection, SpecializedProjections};

/// The canonical executable boundary contains no retained construction bytecode.
/// Transformations consume a boundary and publish new evidence only after verification.
#[derive(Debug, Clone)]
pub struct SharedProgram {
    pub(crate) program: Arc<Program>,
    #[cfg(not(foster_bootstrap))]
    pub(crate) layouts: Registry,
    pub(crate) drops_inserted: bool,
    pub(crate) signatures: HashMap<FunctionId, ir::Signature>,
    pub(crate) schemas: HashMap<FunctionId, FunctionSchema>,
    pub(crate) facts: HashMap<FunctionId, Arc<FunctionFacts>>,
    pub(crate) write_bindings: HashMap<FunctionId, HashMap<ir::Value, ir::Value>>,
    pub(crate) places: HashMap<FunctionId, Arc<PlaceFacts>>,
    pub(crate) projections: HashMap<FunctionId, Arc<ProjectionFacts>>,
    pub(crate) cleanup: HashMap<FunctionId, Arc<cleanup::CleanupFacts>>,
}

impl SharedProgram {
    /// Resolve storage evidence without changing source contracts or SSA place identities.
    pub(crate) fn preserve_storage(&mut self) -> Result<(), FosterError> {
        crate::compiler::profile::measure("shared.refine_storage", || storage::preserve(self))?;
        for (id, function) in &self.program.bodies {
            let places = PlaceFacts::build(
                function,
                &self.schemas[id],
                &self.facts[id],
                &self.write_bindings[id],
            )?;
            if self
                .places
                .get(id)
                .is_none_or(|previous| previous.as_ref() != &places)
            {
                self.places.insert(*id, Arc::new(places));
            }
        }
        for (id, function) in &self.program.bodies {
            let projections = ProjectionFacts::build(
                function,
                &self.program.metadata,
                &self.facts[id],
                &self.places[id],
            )?;
            if self
                .projections
                .get(id)
                .is_none_or(|previous| previous.as_ref() != &projections)
            {
                self.projections.insert(*id, Arc::new(projections));
            }
        }
        for (id, function) in &self.program.bodies {
            let cleanup = cleanup::CleanupFacts::build(
                function,
                &self.program.metadata,
                &self.facts[id],
                &self.places[id],
                &self.projections[id],
                &self.write_bindings[id],
            )?;
            if self
                .cleanup
                .get(id)
                .is_none_or(|previous| previous.as_ref() != &cleanup)
            {
                self.cleanup.insert(*id, Arc::new(cleanup));
            }
        }
        Ok(())
    }
    /// Immutable declarations and SSA bodies shared with backend preparation.
    pub fn program(&self) -> &Arc<Program> {
        &self.program
    }
    /// Logical layouts legalized and validated before backend lowering.
    #[cfg(not(foster_bootstrap))]
    pub fn layouts(&self) -> &Registry {
        &self.layouts
    }
    pub fn metadata(&self) -> &ProgramMetadata {
        &self.program.metadata
    }
    pub fn functions(&self) -> &HashMap<FunctionId, ir::Function> {
        &self.program.bodies
    }
    pub fn signatures(&self) -> &HashMap<FunctionId, ir::Signature> {
        &self.signatures
    }
    pub fn schemas(&self) -> &HashMap<FunctionId, FunctionSchema> {
        &self.schemas
    }
    pub fn facts(&self, function: FunctionId) -> &FunctionFacts {
        &self.facts[&function]
    }
    pub fn places(&self, function: FunctionId) -> &PlaceFacts {
        &self.places[&function]
    }
    pub fn projections(&self, function: FunctionId) -> &ProjectionFacts {
        &self.projections[&function]
    }
    pub fn all_projections(&self) -> &HashMap<FunctionId, Arc<ProjectionFacts>> {
        &self.projections
    }
    pub fn cleanup(&self, function: FunctionId) -> &cleanup::CleanupFacts {
        &self.cleanup[&function]
    }
    /// Flow evidence tied to this graph; backend revisions must rebuild affected entries.
    pub fn all_facts(&self) -> &HashMap<FunctionId, Arc<FunctionFacts>> {
        &self.facts
    }
    /// Original storage identities used when rebuilding flow for a backend graph revision.
    pub fn write_bindings(&self, function: FunctionId) -> &HashMap<ir::Value, ir::Value> {
        &self.write_bindings[&function]
    }

    /// All shared semantic passes run here, before either backend lowers SSA.
    pub fn optimized(self) -> Result<Self, FosterError> {
        self.optimize_selected(None)
    }

    /// Schedule source bodies and their explicit dependencies. Every other body
    /// remains sealed and available to dynamic dispatch and library export.
    pub(crate) fn optimized_for(self, roots: HashSet<FunctionId>) -> Result<Self, FosterError> {
        let selected = self.optimization_dependencies(roots);
        for id in self.program.bodies.keys() {
            crate::compiler::profile::count(if selected.contains(id) {
                "shared.optimization.scheduled"
            } else {
                "shared.optimization.deferred"
            });
        }
        self.optimize_selected(Some(&selected))
    }

    fn optimization_dependencies(&self, mut selected: HashSet<FunctionId>) -> HashSet<FunctionId> {
        use ir::{Instruction as I, PortableInstruction as P};
        let mut pending = selected.iter().copied().collect::<Vec<_>>();
        while let Some(id) = pending.pop() {
            let Some(body) = self.program.bodies.get(&id) else {
                continue;
            };
            for entry in body.blocks.iter().flat_map(|b| &b.instructions) {
                let mut targets = Vec::new();
                match &entry.instruction {
                    I::Call { function, .. }
                    | I::Portable(
                        P::Call { function, .. }
                        | P::CallMethod { function, .. }
                        | P::CallClosure { function, .. }
                        | P::MakeClosure { function, .. }
                        | P::RemoteCall { function, .. },
                    ) => targets.push(*function),
                    I::Portable(P::CallContractMethod { slot, receiver, .. }) => {
                        // Scalar Copy uses builtin operations rather than every
                        // nominal Copy implementation. Other scalar dispatch
                        // keeps its sealed fallback if a body is needed.
                        if !matches!(
                            body.value_type(*receiver),
                            ir::Type::Unit
                                | ir::Type::Bool
                                | ir::Type::Int
                                | ir::Type::Float
                                | ir::Type::Byte
                                | ir::Type::CodePoint
                        ) {
                            targets.extend(
                                self.program
                                    .metadata
                                    .dispatch
                                    .iter()
                                    .filter(|((_, candidate), _)| candidate == slot)
                                    .map(|(_, target)| *target),
                            );
                        }
                    }
                    _ => {}
                }
                for target in targets {
                    if selected.insert(target) {
                        pending.push(target);
                    }
                }
            }
        }
        selected
    }

    fn optimize_selected(
        self,
        selected: Option<&HashSet<FunctionId>>,
    ) -> Result<Self, FosterError> {
        crate::compiler::profile::measure("shared.optimize", || {
            scalar_replacement::run_selected(
                method_inlining::run_selected(self, selected)?,
                selected,
            )?
            .optimize_inner(selected)
        })
    }

    fn optimize_inner(self, selected: Option<&HashSet<FunctionId>>) -> Result<Self, FosterError> {
        let mut graph = self.rewritten_graph();
        let rewrites = graph.optimize(&self.signatures, selected)?;
        self.publish_rewrite(graph, |before, after| {
            let refinements = preservation::Refinements::between(
                &before
                    .schemas
                    .iter()
                    .map(|(id, schema)| (*id, schema.result_type.clone()))
                    .collect(),
                &after.schemas,
                &after.program.metadata,
            );
            for (id, facts) in &after.facts {
                if Arc::ptr_eq(facts, &before.facts[id])
                    && Arc::ptr_eq(&after.places[id], &before.places[id])
                    && after.write_bindings[id] == before.write_bindings[id]
                {
                    continue;
                }
                let identity;
                let rewrite = if let Some(rewrite) = rewrites.get(id) {
                    rewrite
                } else if let Some(rewrite) =
                    preservation::Rewrite::for_storage(&before.program.bodies[id])
                {
                    identity = rewrite;
                    &identity
                } else {
                    continue;
                };
                rewrite.verify_facts_with(
                    preservation::Evidence {
                        body: &before.program.bodies[id],
                        facts: &before.facts[id],
                        places: &before.places[id],
                        writes: &before.write_bindings[id],
                    },
                    preservation::Evidence {
                        body: &after.program.bodies[id],
                        facts,
                        places: &after.places[id],
                        writes: &after.write_bindings[id],
                    },
                    &refinements,
                )?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scheduling_keeps_all_bodies_and_untouched_evidence() {
        let c = crate::compile("func first() -> Int { 20 + 22 }\nfunc second() -> Int { 6 * 7 }\nfunc main() -> Int { first() }").unwrap();
        let shared = c.shared_program(false).unwrap();
        let first = *shared
            .functions()
            .iter()
            .find(|(_, f)| f.name == "first")
            .unwrap()
            .0;
        let second = *shared
            .functions()
            .iter()
            .find(|(_, f)| f.name == "second")
            .unwrap()
            .0;
        let selected =
            shared.optimization_dependencies(HashSet::from([shared.metadata().main.unwrap()]));
        assert!(selected.contains(&first));
        assert!(!selected.contains(&second));
        assert!(selected.len() < shared.functions().len());
        let after = shared
            .as_ref()
            .clone()
            .optimized_for(HashSet::from([shared.metadata().main.unwrap()]))
            .unwrap();
        assert_eq!(shared.functions().len(), after.functions().len());
        assert!(Arc::ptr_eq(&shared.facts[&second], &after.facts[&second]));
        assert!(Arc::ptr_eq(&shared.places[&second], &after.places[&second]));
        assert_eq!(
            format!("{:?}", shared.functions()[&second]),
            format!("{:?}", after.functions()[&second])
        );
        for (id, body) in after.functions() {
            body.verify(after.signatures()).unwrap();
            assert!(after.all_facts().contains_key(id));
        }
        assert_eq!(crate::vm::run(&c).unwrap(), crate::vm::Value::Integer(42));
    }

    #[test]
    fn scheduling_follows_closures_and_contract_dispatch() {
        let c = crate::compile(
            r#"
interface Value { func get() -> Int [read self] }
pub type Item { value: Int }
impl Item { pub func get() -> Int { self.value } }
func read_value(item: &Value) -> Int { item.get() }
func hidden() -> Int { 1 }
func main() -> Int {
    let item = Item { value: 40 }
    let action = () -> hidden()
    read_value(item) + action() + 1
}
"#,
        )
        .unwrap();
        let shared = c.shared_program(false).unwrap();
        let selected =
            shared.optimization_dependencies(HashSet::from([shared.metadata().main.unwrap()]));
        for name in ["read_value", "hidden", "get"] {
            assert!(
                shared.functions().iter().any(|(id, f)| (f.name == name
                    || f.name.ends_with(&format!(".{name}")))
                    && selected.contains(id)),
                "missing {name}"
            );
        }
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&c, crate::vm::CompileOptions { optimize }).unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }

    #[test]
    fn contract_results_retain_original_storage_evidence() {
        use crate::codegen::{ir::PortableInstruction as Op, types::ExecutableType};
        let compilation = crate::compile(include_str!(
            "../../../tests/fixtures/programs/shared_contract_storage.fos"
        ))
        .unwrap();
        for optimize in [false, true] {
            let shared = compilation.shared_program(optimize).unwrap();
            let (id, body) = shared
                .functions()
                .iter()
                .find(|(_, body)| body.name == "owned")
                .unwrap();
            let actual = body
                .blocks
                .iter()
                .flat_map(|block| &block.instructions)
                .find_map(|entry| {
                    let ir::Instruction::Portable(Op::MakeRecord {
                        record,
                        fields,
                        type_arguments,
                        ..
                    }) = &entry.instruction
                    else {
                        return None;
                    };
                    if !fields.iter().any(|(name, _)| name == "prefix") {
                        return None;
                    }
                    Some(ExecutableType::Record {
                        record: *record,
                        arguments: type_arguments.clone(),
                    })
                })
                .unwrap();
            assert_ne!(
                shared.program.functions[id].result_type, actual,
                "the public result remains a contract"
            );
            assert_eq!(
                shared.schemas[id].result_type, actual,
                "shared flow must retain the original item"
            );
            let main = &shared.functions()[&shared.metadata().main.unwrap()];
            let mut checked = [false; 3];
            for entry in main.blocks.iter().flat_map(|block| &block.instructions) {
                let ir::Instruction::Portable(instruction) = &entry.instruction else {
                    continue;
                };
                match instruction {
                    Op::Call {
                        destination,
                        function,
                        ..
                    } if function == id => {
                        assert_eq!(
                            shared
                                .facts(shared.metadata().main.unwrap())
                                .value_types(*destination),
                            std::slice::from_ref(&actual)
                        );
                        checked[0] = true;
                    }
                    Op::Call {
                        destination,
                        function,
                        ..
                    } if shared.program.functions[function].name == "forwarded" => {
                        assert_eq!(
                            shared
                                .facts(shared.metadata().main.unwrap())
                                .value_types(*destination),
                            &[ExecutableType::Reference(Box::new(actual.clone()))]
                        );
                        checked[1] = true;
                    }
                    Op::MakeReference { pointee_type, .. }
                    | Op::MakeFieldReference { pointee_type, .. } => {
                        assert!(!matches!(pointee_type, ExecutableType::Unknown));
                        checked[2] = true;
                    }
                    _ => {}
                }
            }
            if !optimize {
                assert!(checked.into_iter().all(|checked| checked));
            }
            for (id, function) in shared.functions() {
                function.verify(shared.signatures()).unwrap();
                let rebuilt = super::super::flow::analyze(
                    shared.metadata(),
                    shared.schemas(),
                    &shared.schemas[id],
                    function,
                    shared.write_bindings(*id),
                )
                .unwrap();
                assert_eq!(shared.facts(*id).values, rebuilt.values);
            }
            let mut repeated = shared.as_ref().clone();
            repeated.preserve_storage().unwrap();
            assert!(Arc::ptr_eq(&shared.program, &repeated.program));
            for id in shared.functions().keys() {
                assert!(Arc::ptr_eq(&shared.facts[id], &repeated.facts[id]));
                assert!(Arc::ptr_eq(&shared.places[id], &repeated.places[id]));
                assert!(Arc::ptr_eq(
                    &shared.projections[id],
                    &repeated.projections[id]
                ));
            }
        }
    }

    #[test]
    fn contract_branches_preserve_each_original_item() {
        use crate::codegen::flow::{Site, ValueFact};
        use crate::codegen::types::ExecutableType;
        let compilation = crate::compile(include_str!(
            "../../../tests/fixtures/programs/structural_return_branches.fos"
        ))
        .unwrap();
        for optimize in [false, true] {
            let shared = compilation.shared_program(optimize).unwrap();
            let (id, body) = shared
                .functions()
                .iter()
                .find(|(_, body)| body.name == "choose_owned")
                .unwrap();
            let mut records = std::collections::BTreeSet::new();
            for (index, block) in body.blocks.iter().enumerate() {
                let ir::Terminator::Return(value) = block.terminator else {
                    continue;
                };
                if let ValueFact::Known(ty) = shared.facts(*id).at(
                    Site {
                        block: ir::Block(index as u32),
                        instruction: block.instructions.len(),
                    },
                    value,
                ) {
                    match ty {
                        ExecutableType::Record { record, .. } => {
                            records.insert(*record);
                        }
                        ExecutableType::Alternatives(types) => {
                            for ty in types {
                                if let ExecutableType::Record { record, .. } = ty {
                                    records.insert(*record);
                                }
                            }
                        }
                        _ => panic!("original return shapes missing: {ty:?}"),
                    }
                }
            }
            assert_eq!(records.len(), 2);
        }
    }

    #[test]
    fn forwarded_results_do_not_choose_one_of_multiple_item_layouts() {
        let compilation = crate::compile(
            "interface View { func value() -> Int [read self] }\ntype Middle implements View { pub value: Int, pub tail: Int }\ntype Item implements View { pub prefix: Int, pub value: Int, pub tail: Int }\nimpl Middle { func value() -> Int { self.value } }\nimpl Item { func value() -> Int { self.value } }\nfunc leaf() -> View { Item { prefix: 7, value: 20, tail: 9 } }\nfunc choose(first: &Bool) -> View { branch {\nfirst -> leaf()\n_ -> Middle { value: 22, tail: 9 }\n} }\nfunc main() -> Int { choose(true).value() + choose(false).value() }",
        )
        .unwrap();
        for optimize in [false, true] {
            let shared = compilation.shared_program(optimize).unwrap();
            let (id, _) = shared
                .functions()
                .iter()
                .find(|(_, body)| body.name == "choose")
                .unwrap();
            assert_eq!(
                shared.schemas[id].result_type, shared.program.functions[id].result_type,
                "different original layouts need the declared contract summary"
            );
        }
    }

    #[test]
    fn scalar_operands_are_read_before_later_mutations() {
        let compilation = crate::compile(
            "func update(number: &Int) -> Int { number = 40\n2 }\nfunc calculate(number: &Int) -> Int { number + update(number) }\nfunc saved(number: &Int) -> Int { let before = number\nbefore + update(number) }\nfunc main() -> Int { let number = 1\nassert(calculate(number) == 3)\nnumber = 1\nassert(saved(number) == 3)\n42 }",
        )
        .unwrap();
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }

    #[test]
    fn checked_compilation_reuses_each_verified_optimization_mode() {
        let compilation = crate::compile("func main() -> Int { 20 + 22 }").unwrap();
        let baseline = compilation.shared_program(false).unwrap();
        let optimized = compilation.shared_program(true).unwrap();
        assert!(Arc::ptr_eq(
            &baseline,
            &compilation.shared_program(false).unwrap()
        ));
        assert!(Arc::ptr_eq(
            &optimized,
            &compilation.shared_program(true).unwrap()
        ));
        assert!(!Arc::ptr_eq(&baseline, &optimized));
        let before = format!("{:?}", baseline.functions());
        for optimize in [true, false, true] {
            crate::vm::compile_with_options(&compilation, crate::vm::CompileOptions { optimize })
                .unwrap();
        }
        assert_eq!(before, format!("{:?}", baseline.functions()));
    }

    #[test]
    fn scalar_folding_preserves_nan_and_signed_zero_semantics() {
        for (expression, expected) in [
            ("(0.0 / 0.0) == (0.0 / 0.0)", false),
            ("(1.0 / -0.0) < 0.0", true),
        ] {
            let compilation =
                crate::compile(&format!("func main() -> Bool {{ {expression} }}")).unwrap();
            for optimize in [false, true] {
                let program = crate::vm::compile_with_options(
                    &compilation,
                    crate::vm::CompileOptions { optimize },
                )
                .unwrap();
                assert_eq!(
                    crate::vm::Machine::new(&program.clone().into_verified().unwrap())
                        .run_main()
                        .unwrap(),
                    crate::vm::Value::Bool(expected)
                );
            }
        }
    }

    #[test]
    fn optimization_rebuilds_sites_and_values_after_inlining_and_branch_pruning() {
        let compilation = crate::compile("func choose(flag: &Bool) -> Int { return 20 + 22 if flag\n 7 }\nfunc main() -> Int { choose(true) }").unwrap();
        let baseline = crate::vm::compile_shared(&compilation).unwrap();
        let id = baseline.metadata().main.unwrap();
        let optimized = baseline.clone().optimized().unwrap();
        let body = &optimized.functions()[&id];
        body.verify(optimized.signatures()).unwrap();
        assert!(
            !body
                .blocks
                .iter()
                .flat_map(|block| &block.instructions)
                .any(|entry| matches!(
                    entry.instruction,
                    ir::Instruction::Portable(ir::PortableInstruction::Call { .. })
                ))
        );
        for (id, body) in optimized.functions() {
            if Arc::ptr_eq(&baseline.facts[id], &optimized.facts[id]) {
                assert_eq!(body.to_string(), baseline.functions()[id].to_string());
            }
            let facts = optimized.facts(*id);
            assert_eq!(facts.values.len(), body.values.len());
            assert_eq!(facts.points.len(), body.blocks.len());
            for (block, points) in body.blocks.iter().zip(&facts.points) {
                assert_eq!(points.len(), block.instructions.len() + 1);
            }
            let rebuilt = super::super::flow::analyze(
                optimized.metadata(),
                optimized.schemas(),
                &optimized.schemas()[id],
                body,
                &optimized.write_bindings[id],
            )
            .unwrap();
            assert_eq!(facts.values, rebuilt.values);
        }
        for shared in [baseline, optimized] {
            let program = crate::codegen::vm::lower_shared_program(shared).unwrap();
            crate::vm::verify(&program).unwrap();
            assert_eq!(
                crate::vm::Machine::new(&program.clone().into_verified().unwrap())
                    .run_main()
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }

    #[test]
    fn branch_pruning_removes_unreachable_traps_but_retains_reachable_traps() {
        for (flag, succeeds) in [(true, true), (false, false)] {
            let source = format!("func main() -> Int {{ branch {{ {flag} -> 42 _ -> 1 / 0 }} }}");
            let compilation = crate::compile(&source).unwrap();
            let shared = crate::vm::compile_shared(&compilation)
                .unwrap()
                .optimized()
                .unwrap();
            let body = &shared.functions()[&shared.metadata().main.unwrap()];
            assert!(
                !body
                    .blocks
                    .iter()
                    .any(|block| matches!(block.terminator, ir::Terminator::Branch { .. }))
            );
            let program = crate::codegen::vm::lower_shared_program(shared).unwrap();
            assert_eq!(
                crate::vm::Machine::new(&program.clone().into_verified().unwrap())
                    .run_main()
                    .is_ok(),
                succeeds
            );
        }
    }
}
