//! Verified storage identities. A place ID names a logical binding, not a stack offset.
use crate::codegen::{flow::FunctionFacts, flow::FunctionSchema, ir, types::ExecutableType};
use crate::error::FosterError;
use std::collections::{BTreeSet, HashMap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PlaceId(u16);

impl PlaceId {
    /// A backend may use this stable identity as its initial storage allocation hint.
    pub fn storage_hint(self) -> u16 {
        self.0
    }
}

/// Published with one sealed graph; instruction operands describe field/index projections.
/// Backend-created ABI temporaries have no shared place.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlaceFacts {
    homes: Vec<Option<PlaceId>>,
    reference_inputs: Vec<(ir::Value, ExecutableType)>,
    references: HashMap<PlaceId, ir::Value>,
    borrowed: BTreeSet<PlaceId>,
    pattern_bindings: Vec<(PlaceId, ir::Value, Vec<ExecutableType>)>,
}

impl PlaceFacts {
    pub fn place(&self, value: ir::Value) -> Option<PlaceId> {
        self.homes.get(value.index()).copied().flatten()
    }

    pub fn reference_inputs(&self) -> &[(ir::Value, ExecutableType)] {
        &self.reference_inputs
    }

    pub fn references(&self) -> &HashMap<PlaceId, ir::Value> {
        &self.references
    }

    pub fn borrowed(&self) -> &BTreeSet<PlaceId> {
        &self.borrowed
    }

    /// Pattern borrowing is decided from logical types, including generic substitution.
    /// Physical pointer representations do not establish a reference relationship.
    pub fn assignment_references(
        &self,
        substitutions: &crate::codegen::types::Specialization,
    ) -> HashMap<PlaceId, ir::Value> {
        let mut references = self.references.clone();
        for (place, value, types) in &self.pattern_bindings {
            if types
                .iter()
                .any(|ty| matches!(ty.specialize(substitutions), ExecutableType::Reference(_)))
            {
                references.insert(*place, *value);
            }
        }
        references
    }

    pub(super) fn build(
        function: &ir::Function,
        schema: &FunctionSchema,
        facts: &FunctionFacts,
        writes: &HashMap<ir::Value, ir::Value>,
    ) -> Result<Self, FosterError> {
        validate_bindings(function, writes)?;
        if facts.values.len() != function.values.len()
            || facts.points.len() != function.blocks.len()
            || facts
                .points
                .iter()
                .zip(&function.blocks)
                .any(|(points, block)| points.len() != block.instructions.len() + 1)
        {
            return Err(invalid(
                function,
                "place facts require current logical flow evidence",
            ));
        }
        let mut result = Self {
            homes: function
                .values
                .hints()
                .map(|home| home.map(PlaceId))
                .collect(),
            reference_inputs: Vec::new(),
            references: HashMap::new(),
            borrowed: BTreeSet::new(),
            pattern_bindings: Vec::new(),
        };
        if function.captures.len() != schema.captures.len()
            || function.parameters.len() != schema.parameters.len()
        {
            return Err(invalid(
                function,
                "input storage metadata has the wrong arity",
            ));
        }
        let inputs = function
            .captures
            .iter()
            .map(|c| c.value)
            .chain(function.parameters.iter().copied());
        let types = schema
            .captures
            .iter()
            .chain(schema.parameters.iter().map(|p| &p.ty));
        for (value, ty) in inputs.zip(types) {
            if let ExecutableType::Reference(pointee) = ty {
                result.reference_inputs.push((value, (**pointee).clone()));
                if let Some(place) = result.place(value) {
                    if result.references.insert(place, value).is_some() {
                        return Err(invalid(
                            function,
                            "distinct reference inputs share a storage root",
                        ));
                    }
                    result.borrowed.insert(place);
                }
            }
        }
        for (value, parameter) in function.parameters.iter().zip(&schema.parameters) {
            if parameter.mode == crate::ast::ParameterMode::Borrow
                && let Some(place) = result.place(*value)
            {
                result.borrowed.insert(place);
            }
        }
        for block in &function.blocks {
            for entry in &block.instructions {
                if let ir::Instruction::Portable(ir::PortableInstruction::MatchPattern {
                    bindings,
                    ..
                }) = &entry.instruction
                {
                    for binding in bindings {
                        if let Some(place) = result.place(*binding) {
                            result.pattern_bindings.push((
                                place,
                                *binding,
                                facts.value_types(*binding).to_vec(),
                            ));
                        }
                    }
                }
            }
        }
        for (destination, previous) in writes {
            if facts
                .value_types(*previous)
                .iter()
                .any(|ty| matches!(ty, ExecutableType::Reference(_)))
                && (result.place(*destination).is_none()
                    || result.place(*destination) != result.place(*previous))
            {
                return Err(invalid(
                    function,
                    "reference assignment changes its storage root",
                ));
            }
        }
        Ok(result)
    }

    /// Reject evidence from another graph revision, including changed roots or input modes.
    pub fn verify(
        &self,
        function: &ir::Function,
        schema: &FunctionSchema,
        facts: &FunctionFacts,
        writes: &HashMap<ir::Value, ir::Value>,
    ) -> Result<(), FosterError> {
        if self != &Self::build(function, schema, facts, writes)? {
            return Err(invalid(function, "stale place facts for this graph"));
        }
        Ok(())
    }
}

pub(crate) fn validate_bindings(
    function: &ir::Function,
    writes: &HashMap<ir::Value, ir::Value>,
) -> Result<(), FosterError> {
    for (destination, previous) in writes {
        if destination == previous
            || function.values.get(destination.index()).is_none()
            || function.values.get(previous.index()).is_none()
        {
            return Err(invalid(
                function,
                "invalid previous binding for a storage write",
            ));
        }
    }
    Ok(())
}

fn invalid(function: &ir::Function, reason: &str) -> FosterError {
    FosterError::runtime(format!(
        "invalid shared places in `{}`: {reason}",
        function.name
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sealed_and_optimized_places_preserve_borrowed_storage() {
        let mut saw_pattern_reference = false;
        for source in [
            include_str!("../../../../tests/fixtures/programs/shared_contract_storage.fos"),
            include_str!("../../../../tests/fixtures/programs/symbol_reborrows.fos"),
            include_str!("../../../../tests/fixtures/programs/native_pattern_ownership.fos"),
            include_str!("../../../../tests/fixtures/programs/branch_coverage.fos"),
        ] {
            let compilation = crate::compile(source).unwrap();
            for optimize in [false, true] {
                let shared = compilation.shared_program(optimize).unwrap();
                for (id, function) in shared.functions() {
                    let places = shared.places(*id);
                    places
                        .verify(
                            function,
                            &shared.schemas()[id],
                            shared.facts(*id),
                            shared.write_bindings(*id),
                        )
                        .unwrap();
                    for (reference, _) in places.reference_inputs() {
                        if let Some(place) = places.place(*reference) {
                            assert_eq!(places.references()[&place], *reference);
                            assert!(places.borrowed().contains(&place));
                        }
                    }
                    saw_pattern_reference |=
                        places.assignment_references(&Default::default()).len()
                            > places.references().len();
                }
            }
        }
        assert!(
            saw_pattern_reference,
            "must cover borrowed pattern assignment targets"
        );
    }

    #[test]
    fn place_verification_rejects_stale_facts_and_invalid_reference_writes() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/symbol_reborrows.fos"
        ))
        .unwrap();
        let shared = compilation.shared_program(false).unwrap();
        let (id, function) = shared
            .functions()
            .iter()
            .find(|(_, body)| body.name == "replace")
            .unwrap();
        let schema = &shared.schemas()[id];
        let facts = shared.facts(*id);
        let writes = shared.write_bindings(*id);
        let mut stale = shared.places(*id).clone();
        stale.references.clear();
        assert!(
            stale
                .verify(function, schema, facts, writes)
                .unwrap_err()
                .to_string()
                .contains("stale place facts")
        );
        let (destination, _) = writes
            .iter()
            .find(|(_, previous)| {
                facts
                    .value_types(**previous)
                    .iter()
                    .any(|ty| matches!(ty, ExecutableType::Reference(_)))
            })
            .expect("reference assignment");
        let mut changed = function.clone();
        let mut values = changed.values.into_builder();
        values.set_storage_hint(*destination, Some(u16::MAX));
        changed.values = values.finish();
        assert!(
            PlaceFacts::build(&changed, schema, facts, writes)
                .unwrap_err()
                .to_string()
                .contains("reference assignment changes its storage root")
        );
        let mut invalid = writes.clone();
        invalid.insert(*destination, *destination);
        assert!(
            PlaceFacts::build(function, schema, facts, &invalid)
                .unwrap_err()
                .to_string()
                .contains("invalid previous binding")
        );
    }
}
