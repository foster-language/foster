//! One checked meaning for each field/index use, independent of physical offsets.
use super::{PlaceFacts, PlaceId};
use crate::codegen::{
    flow::{FunctionFacts, Site, ValueFact},
    ir,
    metadata::ProgramMetadata,
    projection::{self, Access, ProjectionKey, ProjectionType, Selector},
    types::{ExecutableType, Specialization},
};
use crate::error::FosterError;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProjection {
    pub key: ProjectionKey,
    pub place: Option<PlaceId>,
    pub receiver: ExecutableType,
    pub projected: ProjectionType,
}

impl ResolvedProjection {
    /// Emission consumes the verified operands/access, rather than reinterpreting raw flags.
    pub fn instruction(&self) -> ir::PortableInstruction {
        use ir::PortableInstruction as Op;
        let key = &self.key;
        match (&key.selector, key.access) {
            (Selector::Field(field), Access::Read) => Op::LoadField {
                destination: key.value,
                object: key.base,
                field: field.clone(),
                by_reference: false,
            },
            (Selector::Field(field), Access::Borrow) => Op::MakeFieldReference {
                destination: key.value,
                object: key.base,
                field: field.clone(),
                pointee_type: self.projected.item.clone(),
            },
            (Selector::Field(field), Access::Write) => Op::StoreField {
                object: key.base,
                field: field.clone(),
                source: key.value,
            },
            (Selector::Index(index), Access::Read) => Op::Index {
                destination: key.value,
                object: key.base,
                index: *index,
            },
            (Selector::Index(index), Access::Borrow) => Op::MakeReference {
                destination: key.value,
                object: key.base,
                index: *index,
                pointee_type: self.projected.item.clone(),
            },
            (Selector::Index(index), Access::Write) => Op::StoreIndex {
                object: key.base,
                index: *index,
                source: key.value,
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codegen::projection::Meaning;

    #[test]
    fn generic_projection_chains_specialize_from_shared_logical_operands() {
        let compilation = crate::compile("type Holder<T> = { items: List<T> }\nfunc count<T>(holder: Holder<T>) -> Int { let items = holder.items\nitems.length }\nfunc main() -> Int { count(Holder { items: [42] }) + 41 }").unwrap();
        let module = compilation.hir.module_named("main").unwrap();
        let function = compilation.hir.function_named(module, "count").unwrap();
        for optimize in [false, true] {
            let shared = compilation.shared_program(optimize).unwrap();
            let (id, body) = shared.functions().get_key_value(&function).unwrap();
            let main = &shared.functions()[&shared.metadata().main.unwrap()];
            let substitutions = main
                .blocks
                .iter()
                .flat_map(|block| &block.instructions)
                .find_map(|entry| match &entry.instruction {
                    ir::Instruction::Portable(ir::PortableInstruction::Call {
                        function,
                        specialization,
                        ..
                    }) if function == id => Some(specialization),
                    _ => None,
                })
                .unwrap();
            let specialized = shared
                .projections(*id)
                .specialize_for(body, shared.metadata(), substitutions)
                .unwrap();
            assert!(
                specialized
                    .iter()
                    .any(|plan| plan.projected.meaning == Meaning::StoredField
                        && plan.projected.item
                            == ExecutableType::List(Box::new(ExecutableType::Integer)))
            );
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }

    #[test]
    fn all_access_modes_share_resolved_projection_meanings_and_storage() {
        let mut meanings = [false; 3];
        let mut access = [false; 3];
        for source in [
            include_str!("../../../../tests/fixtures/programs/shared_contract_storage.fos"),
            include_str!(
                "../../../../tests/fixtures/programs/native_computed_member_receivers.fos"
            ),
            include_str!("../../../../tests/fixtures/programs/symbol_reborrows.fos"),
        ] {
            let compilation = crate::compile(source).unwrap();
            for optimize in [false, true] {
                let shared = compilation.shared_program(optimize).unwrap();
                for (id, body) in shared.functions() {
                    let plans = shared.projections(*id);
                    plans
                        .verify(
                            body,
                            shared.metadata(),
                            shared.facts(*id),
                            shared.places(*id),
                        )
                        .unwrap();
                    for plan in plans.iter() {
                        assert_eq!(plan.place, shared.places(*id).place(plan.key.base));
                        assert_eq!(
                            ProjectionKey::of(&plan.instruction()).as_ref(),
                            Some(&plan.key)
                        );
                        match plan.projected.meaning {
                            Meaning::StoredField => meanings[0] = true,
                            Meaning::Property(_) => meanings[1] = true,
                            Meaning::Elements(_) => meanings[2] = true,
                            Meaning::Dynamic => {}
                        }
                        access[match plan.key.access {
                            Access::Read => 0,
                            Access::Borrow => 1,
                            Access::Write => 2,
                        }] = true;
                    }
                }
            }
        }
        assert!(
            meanings.into_iter().all(|found| found),
            "stored, computed, and indexed projections must be covered"
        );
        assert!(
            access.into_iter().all(|found| found),
            "reads, stores, and borrows must be covered"
        );
    }

    #[test]
    fn projections_reject_stale_operands_and_borrowing_computed_properties() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/shared_contract_storage.fos"
        ))
        .unwrap();
        let shared = compilation.shared_program(false).unwrap();
        let id = shared.metadata().main.unwrap();
        let plans = shared.projections(id);
        let mut constants = shared.metadata().constants.clone();
        assert!(
            crate::codegen::vm::lower_function(
                &shared.functions()[&id],
                shared.signatures(),
                &mut constants,
                crate::codegen::vm::FunctionMetadata::default()
            )
            .unwrap_err()
            .to_string()
            .contains("verified shared projection facts")
        );
        for plan in plans.iter() {
            let mut op = plan.instruction();
            match &mut op {
                ir::PortableInstruction::LoadField { by_reference, .. } => *by_reference = true,
                ir::PortableInstruction::MakeReference { index, .. }
                | ir::PortableInstruction::Index { index, .. } => {
                    *index = shared.functions()[&id]
                        .values
                        .value((index.index() + 1) % shared.functions()[&id].values.len())
                        .unwrap();
                }
                _ => continue,
            }
            assert!(
                plans.get(&op).is_err(),
                "a changed projection cannot reuse the old meaning"
            );
        }
        let mut stale = plans.clone();
        stale.projections.clear();
        assert!(
            stale
                .verify(
                    &shared.functions()[&id],
                    shared.metadata(),
                    shared.facts(id),
                    shared.places(id)
                )
                .unwrap_err()
                .to_string()
                .contains("stale shared projection")
        );
        let list = ExecutableType::List(Box::new(ExecutableType::Integer));
        let selector = Selector::Field("head".into());
        assert!(projection::resolve(shared.metadata(), &list, &selector, Access::Read).is_ok());
        for access in [Access::Borrow, Access::Write] {
            assert!(
                projection::resolve(shared.metadata(), &list, &selector, access)
                    .unwrap_err()
                    .contains("computed properties")
            );
        }
        let data = crate::compile("type Data = { head: Int }\nfunc main() -> Int { let data = Data { head: 42 }\ndata.head }").unwrap();
        let data = data.shared_program(false).unwrap();
        let stored = data
            .projections(data.metadata().main.unwrap())
            .iter()
            .find(|plan| plan.key.selector == selector)
            .unwrap();
        assert_eq!(stored.projected.meaning, Meaning::StoredField);
        assert!(
            projection::resolve(data.metadata(), &stored.receiver, &selector, Access::Borrow)
                .is_ok()
        );
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectionFacts {
    projections: HashMap<ProjectionKey, ResolvedProjection>,
    receivers: HashMap<ir::Value, ExecutableType>,
    sources: HashMap<ir::Value, Vec<(ir::Value, bool)>>,
    definitions: HashMap<ir::Value, ProjectionKey>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpecializedProjections(HashMap<ProjectionKey, ResolvedProjection>);

impl SpecializedProjections {
    pub fn get(
        &self,
        op: &ir::PortableInstruction,
    ) -> Result<Option<&ResolvedProjection>, FosterError> {
        lookup(&self.0, op)
    }
    pub fn iter(&self) -> impl Iterator<Item = &ResolvedProjection> {
        self.0.values()
    }
}

fn lookup<'a>(
    projections: &'a HashMap<ProjectionKey, ResolvedProjection>,
    op: &ir::PortableInstruction,
) -> Result<Option<&'a ResolvedProjection>, FosterError> {
    let Some(key) = ProjectionKey::of(op) else {
        return Ok(None);
    };
    projections
        .get(&key)
        .map(Some)
        .ok_or_else(|| FosterError::runtime("projection has no verified shared meaning"))
}

impl ProjectionFacts {
    pub fn get(
        &self,
        op: &ir::PortableInstruction,
    ) -> Result<Option<&ResolvedProjection>, FosterError> {
        lookup(&self.projections, op)
    }

    pub fn iter(&self) -> impl Iterator<Item = &ResolvedProjection> {
        self.projections.values()
    }

    /// Instantiate only uses retained in this specialized CFG. Resolve generic
    /// projection chains from logical SSA definitions, never from native pointers.
    pub fn specialize_for(
        &self,
        function: &ir::Function,
        metadata: &ProgramMetadata,
        substitutions: &Specialization,
    ) -> Result<SpecializedProjections, FosterError> {
        let mut resolved = HashMap::new();
        let mut visiting = std::collections::HashSet::new();
        for entry in function.blocks.iter().flat_map(|block| &block.instructions) {
            if let ir::Instruction::Portable(op) = &entry.instruction
                && let Some(plan) = self.get(op)?
            {
                self.resolve_plan(
                    &plan.key,
                    metadata,
                    substitutions,
                    &mut resolved,
                    &mut visiting,
                )?;
            }
        }
        Ok(SpecializedProjections(resolved))
    }

    fn resolve_plan(
        &self,
        key: &ProjectionKey,
        metadata: &ProgramMetadata,
        substitutions: &Specialization,
        resolved: &mut HashMap<ProjectionKey, ResolvedProjection>,
        visiting: &mut std::collections::HashSet<ir::Value>,
    ) -> Result<ResolvedProjection, FosterError> {
        if let Some(plan) = resolved.get(key)
            && (!matches!(plan.projected.meaning, projection::Meaning::Dynamic)
                || !unknown_receiver(&plan.receiver))
        {
            return Ok(plan.clone());
        }
        let mut plan = self.projections[key].clone();
        let mut receiver = plan.receiver.specialize(substitutions);
        if unknown_receiver(&receiver) {
            receiver = self.resolve_value(key.base, metadata, substitutions, resolved, visiting)?;
        }
        plan.projected = if matches!(plan.projected.meaning, projection::Meaning::Dynamic) {
            projection::resolve(metadata, &receiver, &key.selector, key.access)
                .map_err(FosterError::runtime)?
        } else {
            ProjectionType {
                meaning: plan.projected.meaning.clone(),
                item: plan.projected.item.specialize(substitutions),
            }
        };
        if matches!(
            plan.projected.item,
            ExecutableType::Unknown | ExecutableType::Erased
        ) {
            plan.projected.item = self.projections[key]
                .projected
                .item
                .specialize(substitutions);
        }
        plan.receiver = receiver;
        resolved.insert(key.clone(), plan.clone());
        Ok(plan)
    }

    fn resolve_value(
        &self,
        value: ir::Value,
        metadata: &ProgramMetadata,
        substitutions: &Specialization,
        resolved: &mut HashMap<ProjectionKey, ResolvedProjection>,
        visiting: &mut std::collections::HashSet<ir::Value>,
    ) -> Result<ExecutableType, FosterError> {
        let ty = self
            .receivers
            .get(&value)
            .cloned()
            .unwrap_or(ExecutableType::Unknown)
            .specialize(substitutions);
        if !unknown_receiver(&ty) || !visiting.insert(value) {
            return Ok(ty);
        }
        let result = if let Some(key) = self.definitions.get(&value) {
            let plan = self.resolve_plan(key, metadata, substitutions, resolved, visiting)?;
            if key.access == Access::Borrow {
                ExecutableType::Reference(Box::new(plan.projected.item))
            } else {
                plan.projected.item
            }
        } else {
            let mut types = Vec::new();
            for (source, dereference) in self.sources.get(&value).into_iter().flatten() {
                let ty =
                    self.resolve_value(*source, metadata, substitutions, resolved, visiting)?;
                let ty = if *dereference {
                    match ty {
                        ExecutableType::Reference(item) => *item,
                        ty => ty,
                    }
                } else {
                    ty
                };
                if !unknown_receiver(&ty) {
                    types.push(ty);
                }
            }
            if types.is_empty() {
                ty
            } else {
                ExecutableType::alternatives(types)
            }
        };
        visiting.remove(&value);
        Ok(result)
    }

    pub(super) fn build(
        function: &ir::Function,
        metadata: &ProgramMetadata,
        facts: &FunctionFacts,
        places: &PlaceFacts,
    ) -> Result<Self, FosterError> {
        let mut result = Self::default();
        for (index, types) in facts.values.iter().enumerate() {
            result.receivers.insert(
                function.values.value(index).unwrap(),
                ExecutableType::alternatives(types.clone()),
            );
        }
        for entry in function.blocks.iter().flat_map(|block| &block.instructions) {
            if let ir::Instruction::Portable(op) = &entry.instruction {
                match op {
                    ir::PortableInstruction::Move {
                        destination,
                        source,
                    }
                    | ir::PortableInstruction::CopyOnWrite {
                        destination,
                        source,
                    } => {
                        result.sources.insert(*destination, vec![(*source, false)]);
                    }
                    ir::PortableInstruction::MoveOut {
                        destination,
                        source,
                        by_reference,
                    } => {
                        result
                            .sources
                            .insert(*destination, vec![(*source, *by_reference)]);
                    }
                    ir::PortableInstruction::MatchPattern {
                        pattern, bindings, ..
                    } => {
                        if let crate::hir::Pattern::IsType {
                            target,
                            binding: Some(_),
                            ..
                        } = pattern.unspanned()
                            && let [binding] = bindings.as_slice()
                            && result.receivers.get(binding).is_some_and(unknown_receiver)
                        {
                            result.receivers.insert(*binding, target.clone());
                        }
                    }
                    _ => {}
                }
            }
        }
        let mut edge = |target: ir::Block, arguments: &[ir::Value]| {
            for (argument, parameter) in arguments
                .iter()
                .zip(&function.blocks[target.0 as usize].parameters)
            {
                result
                    .sources
                    .entry(*parameter)
                    .or_default()
                    .push((*argument, false));
            }
        };
        edge(function.entry, &function.entry_arguments);
        for block in &function.blocks {
            match &block.terminator {
                ir::Terminator::Jump { target, arguments } => edge(*target, arguments),
                ir::Terminator::Branch {
                    then_target,
                    then_arguments,
                    else_target,
                    else_arguments,
                    ..
                } => {
                    edge(*then_target, then_arguments);
                    edge(*else_target, else_arguments);
                }
                _ => {}
            }
        }
        for (block, body) in function.blocks.iter().enumerate() {
            for (instruction, entry) in body.instructions.iter().enumerate() {
                let ir::Instruction::Portable(op) = &entry.instruction else {
                    continue;
                };
                let Some(key) = ProjectionKey::of(op) else {
                    continue;
                };
                let site = Site {
                    block: ir::Block(block as u32),
                    instruction,
                };
                let receiver = match facts.at(site, key.base) {
                    ValueFact::Known(ty) => ty.clone(),
                    ValueFact::Unreachable => ExecutableType::Unknown,
                    _ => {
                        return Err(FosterError::runtime(format!(
                            "projection reads unavailable storage in `{}`",
                            function.name
                        )));
                    }
                };
                let mut projected =
                    projection::resolve(metadata, &receiver, &key.selector, key.access).map_err(
                        |reason| {
                            FosterError::runtime(format!(
                                "invalid shared projection in `{}`: {reason}",
                                function.name
                            ))
                        },
                    )?;
                if matches!(
                    projected.item,
                    ExecutableType::Unknown | ExecutableType::Erased
                ) && let ir::PortableInstruction::MakeFieldReference { pointee_type, .. }
                | ir::PortableInstruction::MakeReference { pointee_type, .. } = op
                {
                    projected.item = pointee_type.clone();
                }
                let plan = ResolvedProjection {
                    place: places.place(key.base),
                    receiver,
                    projected,
                    key: key.clone(),
                };
                if key.access != Access::Write {
                    result.definitions.insert(key.value, key.clone());
                }
                if let Some(previous) = result.projections.insert(key, plan.clone())
                    && previous != plan
                {
                    return Err(FosterError::runtime(
                        "one SSA projection has conflicting shared meanings",
                    ));
                }
            }
        }
        Ok(result)
    }

    pub fn verify(
        &self,
        function: &ir::Function,
        metadata: &ProgramMetadata,
        facts: &FunctionFacts,
        places: &PlaceFacts,
    ) -> Result<(), FosterError> {
        if self != &Self::build(function, metadata, facts, places)? {
            return Err(FosterError::runtime("stale shared projection facts"));
        }
        Ok(())
    }
}

fn unknown_receiver(ty: &ExecutableType) -> bool {
    match ty {
        ExecutableType::Unknown | ExecutableType::Erased => true,
        ExecutableType::Reference(value) => unknown_receiver(value),
        _ => false,
    }
}
