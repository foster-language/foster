//! Check rewritten SSA against the original item's shape, storage, and cleanup obligations.
use super::PlaceFacts;
use crate::codegen::{
    flow::{FunctionFacts, FunctionSchema},
    ir::{self, Instruction as I, PortableInstruction as P, Value},
    metadata::{Constant, ProgramMetadata},
    optimizer,
    program::Program,
    types::ExecutableType as E,
};
use crate::{error::FosterError, hir::FunctionId};
use std::collections::{HashMap, HashSet};

/// Original identities survive compaction. New storage requires an explicit preservation proof;
/// the scalar CFG inliner never rewrites a function containing storage values. The earlier
/// borrowed-method and temporary-record passes separately check retained shapes and roots
/// before this baseline.
pub(crate) struct Rewrite {
    values: Vec<Option<Value>>,
    blocks: Vec<Option<ir::Block>>,
    protected: Vec<bool>,
}

pub(crate) struct Evidence<'a> {
    pub body: &'a ir::Function,
    pub facts: &'a FunctionFacts,
    pub places: &'a PlaceFacts,
    pub writes: &'a HashMap<Value, Value>,
}

struct Edge<'a> {
    body: &'a ir::Function,
    arguments: &'a [Value],
    target: ir::Block,
}

fn scalar(ty: ir::Type) -> bool {
    matches!(
        ty,
        ir::Type::Unit
            | ir::Type::Bool
            | ir::Type::Int
            | ir::Type::Float
            | ir::Type::Byte
            | ir::Type::CodePoint
    )
}

impl Rewrite {
    pub(crate) fn for_storage(function: &ir::Function) -> Option<Self> {
        if function.values.iter().all(|ty| scalar(*ty)) {
            return None;
        }
        let exposed = optimizer::exposed_homes(function);
        Some(Self {
            values: (0..function.values.len())
                .map(|i| function.values.value(i))
                .collect(),
            blocks: (0..function.blocks.len())
                .map(|i| Some(ir::Block(i as u32)))
                .collect(),
            protected: function
                .values
                .iter()
                .enumerate()
                .map(|(i, ty)| {
                    !scalar(*ty)
                        || function
                            .values
                            .hint(i)
                            .is_some_and(|home| exposed.contains(&home))
                })
                .collect(),
        })
    }

    pub(crate) fn protects(&self, value: Value) -> bool {
        self.values
            .get(value.index())
            .copied()
            .flatten()
            .is_none_or(|original| self.protected[original.index()])
    }

    pub(crate) fn remap_values(&mut self, map: &HashMap<Value, Value>) {
        let mut values = vec![None; map.len()];
        for (old, new) in map {
            values[new.index()] = self.values.get(old.index()).copied().flatten();
        }
        self.values = values;
    }

    pub(crate) fn remap_blocks(&mut self, map: &HashMap<ir::Block, ir::Block>) {
        let mut blocks = vec![None; map.len()];
        for (old, new) in map {
            blocks[new.0 as usize] = self.blocks.get(old.0 as usize).copied().flatten();
        }
        self.blocks = blocks;
    }

    fn original(&self, value: Value, function: &ir::Function) -> Result<Value, FosterError> {
        self.values
            .get(value.index())
            .copied()
            .flatten()
            .ok_or_else(|| {
                invalid(
                    function,
                    "a rewritten storage value has no original identity",
                )
            })
    }

    fn block(&self, block: ir::Block, function: &ir::Function) -> Result<ir::Block, FosterError> {
        self.blocks
            .get(block.0 as usize)
            .copied()
            .flatten()
            .ok_or_else(|| {
                invalid(
                    function,
                    "a rewritten storage block has no original identity",
                )
            })
    }

    fn operand(&self, original: Value, before: &ir::Function) -> Operand {
        if self.protected[original.index()] {
            Operand::Storage(original)
        } else {
            Operand::Scalar(before.value_type(original))
        }
    }

    fn operation(
        &self,
        entry: &ir::SpannedInstruction,
        before: &ir::Function,
        mut original: impl FnMut(Value) -> Result<Value, FosterError>,
    ) -> Result<Option<Operation>, FosterError> {
        let values = entry
            .destinations()
            .into_iter()
            .chain(entry.operands())
            .map(&mut original)
            .collect::<Result<Vec<_>, _>>()?;
        if (optimizer::scalar_instruction(&entry.instruction)
            || matches!(entry.instruction, I::Portable(P::Drop { .. })))
            && values
                .iter()
                .all(|v| !self.protected[v.index()] && scalar(before.value_type(*v)))
        {
            return Ok(None);
        }
        let mut instruction = entry.instruction.clone();
        let mut operands = Vec::new();
        let mut failure = None;
        let dummy = before.values.value(0).unwrap();
        instruction.rewrite_values(|value| {
            match original(value) {
                Ok(value) => operands.push(self.operand(value, before)),
                Err(error) => failure = Some(error),
            }
            dummy
        });
        if let Some(error) = failure {
            return Err(error);
        }
        let I::Portable(mut instruction) = instruction else {
            return Err(invalid(
                before,
                "backend operations cannot establish shared preservation",
            ));
        };
        let mut float_patterns = Vec::new();
        if let P::MatchPattern { pattern, .. } = &mut instruction {
            pattern_bits(pattern, &mut float_patterns);
        }
        Ok(Some(Operation {
            instruction,
            operands,
            float_patterns,
        }))
    }

    pub(crate) fn verify_graph(
        &self,
        before: &ir::Function,
        after: &ir::Function,
    ) -> Result<(), FosterError> {
        if self.values.len() != after.values.len() || self.blocks.len() != after.blocks.len() {
            return Err(invalid(
                after,
                "SSA remapping does not describe the rewritten graph",
            ));
        }
        let mut seen = HashSet::new();
        for original in self.values.iter().flatten() {
            if original.index() >= before.values.len() || !seen.insert(*original) {
                return Err(invalid(
                    after,
                    "rewriting merged distinct original storage identities",
                ));
            }
        }
        let inputs = |f: &ir::Function| {
            f.captures
                .iter()
                .map(|c| c.value)
                .chain(f.parameters.iter().copied())
                .collect::<Vec<_>>()
        };
        if inputs(after)
            .into_iter()
            .map(|v| self.original(v, after))
            .collect::<Result<Vec<_>, _>>()?
            != inputs(before)
            || self.block(after.entry, after)? != before.entry
        {
            return Err(invalid(
                after,
                "rewriting changed incoming storage identities",
            ));
        }
        let edge = |a: &[Value], at, b: &[Value], bt| {
            self.edge(
                Edge {
                    body: before,
                    arguments: a,
                    target: at,
                },
                Edge {
                    body: after,
                    arguments: b,
                    target: bt,
                },
            )
        };
        edge(
            &before.entry_arguments,
            before.entry,
            &after.entry_arguments,
            after.entry,
        )?;
        let mut seen = HashSet::new();
        for (i, block) in after.blocks.iter().enumerate() {
            let original = self.block(ir::Block(i as u32), after)?;
            if original.0 as usize >= before.blocks.len() || !seen.insert(original) {
                return Err(invalid(
                    after,
                    "rewriting merged distinct original storage blocks",
                ));
            }
            let old = &before.blocks[original.0 as usize];
            if block
                .parameters
                .iter()
                .map(|v| self.original(*v, after))
                .collect::<Result<Vec<_>, _>>()?
                != old.parameters
            {
                return Err(invalid(after, "rewriting changed block storage parameters"));
            }
            let expected = old
                .instructions
                .iter()
                .map(|entry| self.operation(entry, before, Ok))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            let actual = block
                .instructions
                .iter()
                .map(|entry| self.operation(entry, before, |v| self.original(v, after)))
                .collect::<Result<Vec<_>, _>>()?
                .into_iter()
                .flatten()
                .collect::<Vec<_>>();
            if expected != actual {
                let difference = expected
                    .iter()
                    .zip(&actual)
                    .position(|(a, b)| a != b)
                    .unwrap_or(expected.len().min(actual.len()));
                return Err(invalid(
                    after,
                    &format!(
                        "block b{} changed a storage operation, reference origin, or cleanup obligation: before {:?}; after {:?}",
                        original.0,
                        expected.get(difference),
                        actual.get(difference)
                    ),
                ));
            }
            match (&old.terminator, &block.terminator) {
                (ir::Terminator::Unreachable, ir::Terminator::Unreachable) => {}
                (ir::Terminator::Return(a), ir::Terminator::Return(b))
                    if self.operand(*a, before)
                        == self.operand(self.original(*b, after)?, before) => {}
                (
                    ir::Terminator::Jump {
                        target: a,
                        arguments: aa,
                    },
                    ir::Terminator::Jump {
                        target: b,
                        arguments: ba,
                    },
                ) => edge(aa, *a, ba, *b)?,
                (
                    ir::Terminator::Branch {
                        then_target: a,
                        then_arguments: aa,
                        else_target: b,
                        else_arguments: ba,
                        ..
                    },
                    ir::Terminator::Jump { target, arguments },
                ) => {
                    edge(aa, *a, arguments, *target)
                        .or_else(|_| edge(ba, *b, arguments, *target))?;
                }
                (
                    ir::Terminator::Branch {
                        condition: ac,
                        then_target: a,
                        then_arguments: aa,
                        else_target: b,
                        else_arguments: ba,
                    },
                    ir::Terminator::Branch {
                        condition: bc,
                        then_target: c,
                        then_arguments: ca,
                        else_target: d,
                        else_arguments: da,
                    },
                ) => {
                    if self.operand(*ac, before) != self.operand(self.original(*bc, after)?, before)
                    {
                        return Err(invalid(
                            after,
                            "rewriting changed a storage-backed branch condition",
                        ));
                    }
                    edge(aa, *a, ca, *c)?;
                    edge(ba, *b, da, *d)?;
                }
                _ => {
                    return Err(invalid(
                        after,
                        "rewriting changed a return or cleanup control-flow edge",
                    ));
                }
            }
        }
        Ok(())
    }

    fn edge(&self, before: Edge<'_>, after: Edge<'_>) -> Result<(), FosterError> {
        if self.block(after.target, after.body)? != before.target
            || before.arguments.len() != after.arguments.len()
            || before.arguments.iter().zip(after.arguments).any(|(a, b)| {
                self.original(*b, after.body).map_or(true, |b| {
                    self.operand(*a, before.body) != self.operand(b, before.body)
                })
            })
        {
            return Err(invalid(
                after.body,
                "rewriting redirected storage on a control-flow edge",
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    fn verify_facts(&self, old: Evidence<'_>, new: Evidence<'_>) -> Result<(), FosterError> {
        self.verify_facts_with(old, new, &Refinements::default())
    }

    pub(crate) fn verify_facts_with(
        &self,
        old: Evidence<'_>,
        new: Evidence<'_>,
        refinements: &Refinements,
    ) -> Result<(), FosterError> {
        let before = old.body;
        let after = new.body;
        let views = refinements.views(after);
        for (i, can_refine) in views.iter().copied().enumerate() {
            let value = after.values.value(i).unwrap();
            let original = self.original(value, after)?;
            if before.value_type(original) != after.value_type(value) {
                return Err(invalid(
                    after,
                    "rewriting changed a retained value's representation",
                ));
            }
            if self.protected[original.index()] {
                let expected = old.places.place(original);
                if expected != new.places.place(value) {
                    return Err(invalid(after, "rewriting changed an original storage root"));
                }
                let previous = new
                    .writes
                    .get(&value)
                    .map(|v| self.original(*v, after).map(|v| self.operand(v, before)))
                    .transpose()?;
                let expected_previous = old.writes.get(&original).map(|v| self.operand(*v, before));
                if previous != expected_previous {
                    return Err(invalid(
                        after,
                        "rewriting changed the previous binding of a storage write",
                    ));
                }
                let expected = old.facts.value_types(original);
                // Reusing a scalar can make flow less precise about an assertion's
                // failure edge. A previously unobserved value has no shape to lose;
                // graph verification still preserves its item, storage and cleanup.
                if !expected.is_empty()
                    && new.facts.value_types(value).iter().any(|ty| {
                        !expected.iter().any(|previous| {
                            refines_with(ty, previous, &|a, b| {
                                can_refine && refinements.allows(a, b)
                            })
                        })
                    })
                {
                    return Err(invalid(
                        after,
                        &format!(
                            "v{} lost its original item shape or reference relationship (before {expected:?}; after {:?})",
                            original.index(),
                            new.facts.value_types(value)
                        ),
                    ));
                }
            }
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq)]
enum Operand {
    Storage(Value),
    Scalar(ir::Type),
}
#[derive(Debug, PartialEq)]
struct Operation {
    instruction: P,
    operands: Vec<Operand>,
    float_patterns: Vec<u64>,
}

// Structural equality must also preserve NaN payloads and signed zero in imported patterns.
fn pattern_bits(pattern: &mut crate::hir::Pattern, bits: &mut Vec<u64>) {
    use crate::hir::Pattern;
    match pattern {
        Pattern::Float(value) => {
            bits.push(value.to_bits());
            *value = 0.0;
        }
        Pattern::Record { fields } => {
            for (_, field) in fields {
                pattern_bits(field, bits);
            }
        }
        Pattern::Variant { fields, .. } => {
            for field in fields {
                pattern_bits(field, bits);
            }
        }
        Pattern::Spanned { pattern, .. } => pattern_bits(pattern, bits),
        _ => {}
    }
}

/// A call's old result can be a view rather than the original item's shape. Once verified
/// branch pruning selects an original return, propagate that result-schema refinement to callers.
/// Containers and reference wrappers still match recursively; they cannot be cast away.
#[derive(Default)]
pub(crate) struct Refinements {
    pairs: Vec<(E, E)>,
    functions: HashSet<FunctionId>,
    slots: HashSet<crate::types::DispatchSlot>,
}

impl Refinements {
    pub(crate) fn between(
        before: &HashMap<FunctionId, E>,
        after: &HashMap<FunctionId, FunctionSchema>,
        metadata: &ProgramMetadata,
    ) -> Self {
        fn collect(old: &E, new: &E, pairs: &mut Vec<(E, E)>) {
            if old == new {
                return;
            }
            match (old, new) {
                (
                    E::Record {
                        record: a,
                        arguments: aa,
                    },
                    E::Record {
                        record: b,
                        arguments: ba,
                    },
                ) => {
                    if a != b {
                        pairs.push((old.clone(), new.clone()));
                    } else {
                        for (a, b) in aa.iter().zip(ba) {
                            collect(a, b, pairs);
                        }
                    }
                }
                (
                    E::Variant {
                        variant: a,
                        arguments: aa,
                    },
                    E::Variant {
                        variant: b,
                        arguments: ba,
                    },
                ) => {
                    if a != b {
                        pairs.push((old.clone(), new.clone()));
                    } else {
                        for (a, b) in aa.iter().zip(ba) {
                            collect(a, b, pairs);
                        }
                    }
                }
                (
                    E::Function {
                        parameters: a,
                        result: ar,
                    },
                    E::Function {
                        parameters: b,
                        result: br,
                    },
                ) => {
                    pairs.push((old.clone(), new.clone()));
                    for (a, b) in a.iter().zip(b) {
                        collect(&a.ty, &b.ty, pairs);
                    }
                    collect(ar, br, pairs);
                }
                (E::Reference(a), E::Reference(b))
                | (E::List(a), E::List(b))
                | (E::Future(a), E::Future(b))
                | (E::Remote(a), E::Remote(b)) => collect(a, b, pairs),
                _ => {}
            }
        }
        let mut pairs = Vec::new();
        for (id, old) in before {
            collect(old, &after[id].result_type, &mut pairs);
        }
        // A refined receiver can expose more precise stored field types as well.
        let mut seen = HashSet::new();
        let mut index = 0;
        while index < pairs.len() {
            let (view, item) = pairs[index].clone();
            index += 1;
            if !seen.insert((view.clone(), item.clone())) {
                continue;
            }
            if view.depth() >= crate::codegen::backend::MAX_TYPE_DEPTH
                || item.depth() >= crate::codegen::backend::MAX_TYPE_DEPTH
            {
                continue;
            }
            if let (
                E::Record {
                    record: a,
                    arguments: aa,
                },
                E::Record {
                    record: b,
                    arguments: ba,
                },
            ) = (&view, &item)
                && let (Some(a), Some(b)) = (metadata.records.get(a), metadata.records.get(b))
            {
                let a_args = a
                    .parameters
                    .iter()
                    .cloned()
                    .zip(aa.iter().cloned())
                    .collect();
                let b_args = b
                    .parameters
                    .iter()
                    .cloned()
                    .zip(ba.iter().cloned())
                    .collect();
                for field in a.fields() {
                    if let Some(actual) = b.fields().iter().find(|actual| actual.name == field.name)
                    {
                        collect(
                            &field.ty.substitute(&a_args),
                            &actual.ty.substitute(&b_args),
                            &mut pairs,
                        );
                    }
                }
            }
        }
        let mut pairs = seen.into_iter().collect::<Vec<_>>();
        pairs.sort();
        let functions = before
            .iter()
            .filter_map(|(id, old)| (*old != after[id].result_type).then_some(*id))
            .collect::<HashSet<_>>();
        let slots = metadata
            .dispatch
            .iter()
            .filter_map(|((_, slot), target)| functions.contains(target).then_some(*slot))
            .collect();
        Self {
            pairs,
            functions,
            slots,
        }
    }

    /// Propagate result-view refinements only from affected calls, through aliases/projections
    /// and parallel edges. Record/list/variant constructors retain their own known item shapes.
    fn views(&self, body: &ir::Function) -> Vec<bool> {
        if self.functions.is_empty() && self.slots.is_empty() {
            return vec![false; body.values.len()];
        }
        let mut dependents = vec![Vec::new(); body.values.len()];
        let mut queue = std::collections::VecDeque::new();
        for block in &body.blocks {
            for entry in &block.instructions {
                match &entry.instruction {
                    I::Portable(
                        P::MakeRecord { .. } | P::MakeVariant { .. } | P::MakeList { .. },
                    ) => continue,
                    I::Portable(
                        P::Call { function, .. }
                        | P::CallMethod { function, .. }
                        | P::CallClosure { function, .. }
                        | P::MakeClosure { function, .. }
                        | P::RemoteCall { function, .. },
                    ) if self.functions.contains(function) => queue.extend(entry.destinations()),
                    I::Portable(P::CallContractMethod { slot, .. })
                        if self.slots.contains(slot) =>
                    {
                        queue.extend(entry.destinations())
                    }
                    _ => {}
                }
                for source in entry.operands() {
                    dependents[source.index()].extend(entry.destinations());
                }
            }
            let mut edge = |target: ir::Block, args: &[Value]| {
                for (source, target) in args.iter().zip(&body.blocks[target.0 as usize].parameters)
                {
                    dependents[source.index()].push(*target);
                }
            };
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
        let mut views = vec![false; body.values.len()];
        while let Some(value) = queue.pop_front() {
            if !views[value.index()] {
                views[value.index()] = true;
                queue.extend(&dependents[value.index()]);
            }
        }
        views
    }

    fn allows(&self, actual: &E, expected: &E) -> bool {
        self.pairs.iter().any(|(view, item)| {
            let same_view = match (view, expected) {
                (E::Record { record: a, .. }, E::Record { record: b, .. }) => a == b,
                (E::Variant { variant: a, .. }, E::Variant { variant: b, .. }) => a == b,
                (E::Function { .. }, E::Function { .. }) => true,
                _ => false,
            };
            if !same_view {
                return false;
            }
            let mut bindings = std::collections::BTreeMap::new();
            view.infer_specialization(expected, &mut bindings);
            item.infer_specialization(actual, &mut bindings);
            let bindings = bindings.into();
            view.specialize(&bindings) == *expected && refines(actual, &item.specialize(&bindings))
        })
    }
}

/// Possible results may narrow, but a contract cannot replace a known item's identity.
fn refines(actual: &E, expected: &E) -> bool {
    refines_with(actual, expected, &|_, _| false)
}

fn refines_with(actual: &E, expected: &E, extra: &impl Fn(&E, &E) -> bool) -> bool {
    if actual == expected || matches!(expected, E::Unknown | E::Erased) || extra(actual, expected) {
        return true;
    }
    match (actual, expected) {
        (E::Alternatives(values), expected) => {
            values.iter().all(|v| refines_with(v, expected, extra))
        }
        (actual, E::Alternatives(values)) => values.iter().any(|v| refines_with(actual, v, extra)),
        (E::Reference(a), E::Reference(b))
        | (E::List(a), E::List(b))
        | (E::Future(a), E::Future(b))
        | (E::Remote(a), E::Remote(b)) => refines_with(a, b, extra),
        (
            E::Record {
                record: a,
                arguments: aa,
            },
            E::Record {
                record: b,
                arguments: ba,
            },
        ) if a == b => arguments_refine(aa, ba, extra),
        (
            E::Variant {
                variant: a,
                arguments: aa,
            },
            E::Variant {
                variant: b,
                arguments: ba,
            },
        ) if a == b => arguments_refine(aa, ba, extra),
        (
            E::Function {
                parameters: a,
                result: ar,
            },
            E::Function {
                parameters: b,
                result: br,
            },
        ) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| a.mode == b.mode && refines_with(&a.ty, &b.ty, extra))
                && refines_with(ar, br, extra)
        }
        _ => false,
    }
}
fn arguments_refine(actual: &[E], expected: &[E], extra: &impl Fn(&E, &E) -> bool) -> bool {
    actual.len() == expected.len()
        && actual
            .iter()
            .zip(expected)
            .all(|(a, b)| refines_with(a, b, extra))
}

pub(crate) fn verify_metadata(before: &Program, after: &Program) -> Result<(), FosterError> {
    let a = &before.metadata;
    let b = &after.metadata;
    if before.functions != after.functions
        || a.records != b.records
        || a.variants != b.variants
        || a.dispatch != b.dispatch
        || a.symbols != b.symbols
        || (
            a.main,
            a.main_arguments,
            a.string_record,
            a.symbol_record,
            a.list_record,
            a.bytes_record,
            a.byte_buffer_record,
            a.remote_result,
            a.remote_error,
        ) != (
            b.main,
            b.main_arguments,
            b.string_record,
            b.symbol_record,
            b.list_record,
            b.bytes_record,
            b.byte_buffer_record,
            b.remote_result,
            b.remote_error,
        )
        || b.constants.len() < a.constants.len()
        || a.constants
            .iter()
            .zip(&b.constants)
            .any(|(a, b)| match (a, b) {
                (Constant::Float(a), Constant::Float(b)) => a.to_bits() != b.to_bits(),
                _ => a != b,
            })
    {
        return Err(FosterError::runtime(
            "shared transformation changed a source contract, item descriptor, or cleanup implementation",
        ));
    }
    Ok(())
}

fn invalid(function: &ir::Function, reason: &str) -> FosterError {
    FosterError::runtime(format!(
        "invalid shared transformation in `{}`: {reason}",
        function.name
    ))
}

#[cfg(test)]
mod tests;
