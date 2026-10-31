//! Cleanup evidence for one sealed SSA graph. Contracts never select an item's plan.
use super::super::{PlaceFacts, ProjectionFacts};
use crate::codegen::{
    cleanup::{CleanupPlan, value_plan},
    flow::{FunctionFacts, Site},
    ir::{self, PortableInstruction as Op, Value},
    metadata::ProgramMetadata,
    projection::{Access, Meaning, Property, Selector as ProjectionSelector},
    types::ExecutableType as E,
};
use crate::{
    error::FosterError,
    hir::{CaptureMode, FunctionId},
    types::{DispatchSlot, NominalTypeId},
};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Selector {
    Field(String),
    Index(Option<i64>),
    Elements,
    Capture(usize),
}

/// Incoming and projected items keep a symbolic original plan until a call binds it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueCleanup {
    Plan(CleanupPlan),
    Transfer(Value),
}

/// Explicit cleanup relationships consumed by the call-obligation solver. These
/// use verified logical projections and SSA identities, never physical offsets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanupOperation {
    Opaque(Value),
    Create {
        destination: Value,
        item: Option<NominalTypeId>,
        fields: Vec<(Selector, Value)>,
    },
    Transfer {
        destination: Value,
        source: Value,
        previous: Option<Value>,
    },
    Borrow {
        destination: Value,
        source: Value,
    },
    Extract {
        destination: Value,
        source: Value,
    },
    Project {
        destination: Value,
        source: Value,
        selector: Selector,
        borrowed: bool,
        expected: Option<crate::hir::RecordId>,
    },
    Store {
        source: Value,
        object: Value,
        selector: Selector,
    },
    Tail {
        destination: Value,
        source: Value,
    },
    Concat {
        destination: Value,
        sources: [Value; 2],
    },
    Call {
        destination: Value,
        function: FunctionId,
        arguments: Vec<Value>,
        captures: Vec<(CaptureMode, Value)>,
    },
    Dispatch {
        destination: Value,
        receiver: Value,
        slot: DispatchSlot,
        arguments: Vec<Value>,
    },
    Closure {
        destination: Value,
        function: FunctionId,
        captures: Vec<(CaptureMode, Value)>,
    },
    Invoke {
        destination: Value,
        callee: Value,
        arguments: Vec<Value>,
    },
    Pattern {
        subject: Value,
        bindings: Vec<(Value, Vec<Selector>)>,
        borrowed: bool,
    },
    Remote {
        destination: Value,
        function: FunctionId,
        arguments: Vec<Value>,
        result: Option<NominalTypeId>,
        plan: CleanupPlan,
    },
    Await {
        destination: Value,
        source: Value,
    },
    Release(Value),
    Return(Value),
    Edge {
        target: ir::Block,
        arguments: Vec<(Value, Value)>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupEffect {
    pub site: Site,
    pub span: std::ops::Range<usize>,
    pub operation: CleanupOperation,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleanupFacts {
    values: Vec<ValueCleanup>,
    places: Vec<Option<super::super::PlaceId>>,
    effects: Vec<CleanupEffect>,
}

impl CleanupFacts {
    pub fn values(&self) -> &[ValueCleanup] {
        &self.values
    }
    pub fn effects(&self) -> &[CleanupEffect] {
        &self.effects
    }
    pub fn place(&self, value: Value) -> Option<super::super::PlaceId> {
        self.places.get(value.index()).copied().flatten()
    }

    /// Follow transfers without substituting an access contract for the original plan.
    pub fn plan(&self, mut value: Value) -> CleanupPlan {
        for _ in 0..self.values.len() {
            match self.values.get(value.index()) {
                Some(ValueCleanup::Plan(plan)) => return *plan,
                Some(ValueCleanup::Transfer(source)) => value = *source,
                None => return CleanupPlan::Original,
            }
        }
        CleanupPlan::Original
    }

    pub(crate) fn build(
        body: &ir::Function,
        metadata: &ProgramMetadata,
        flow: &FunctionFacts,
        places: &PlaceFacts,
        projections: &ProjectionFacts,
        writes: &HashMap<Value, Value>,
    ) -> Result<Self, FosterError> {
        let mut builder = Builder {
            metadata,
            flow,
            projections,
            writes,
            facts: Self {
                values: (0..body.values.len())
                    .map(|index| {
                        let types = flow.value_types(body.values.value(index).unwrap());
                        let plan = if !types.is_empty()
                            && types
                                .iter()
                                .all(|ty| value_plan(ty) == CleanupPlan::Trivial)
                        {
                            CleanupPlan::Trivial
                        } else {
                            CleanupPlan::Original
                        };
                        ValueCleanup::Plan(plan)
                    })
                    .collect(),
                effects: Vec::new(),
                places: (0..body.values.len())
                    .map(|index| places.place(body.values.value(index).unwrap()))
                    .collect(),
            },
            integers: HashMap::new(),
            parameters: body
                .blocks
                .iter()
                .flat_map(|block| block.parameters.iter().copied())
                .collect(),
        };
        for entry in body.blocks.iter().flat_map(|block| &block.instructions) {
            let integer = match entry.instruction {
                ir::Instruction::Constant {
                    destination,
                    value: ir::Constant::Integer(value),
                } => Some((destination, value)),
                ir::Instruction::Portable(Op::LoadConstant {
                    destination,
                    constant,
                }) => match metadata.constants[constant as usize] {
                    crate::codegen::metadata::Constant::Integer(value) => {
                        Some((destination, value))
                    }
                    _ => None,
                },
                _ => None,
            };
            if let Some((value, integer)) = integer {
                builder.integers.insert(value, integer);
            }
        }
        for (index, block) in body.blocks.iter().enumerate() {
            for (instruction, entry) in block.instructions.iter().enumerate() {
                let site = Site {
                    block: ir::Block(index as u32),
                    instruction,
                };
                if !flow.reachable(site) {
                    continue;
                }
                for destination in entry.instruction.destinations() {
                    if flow.value_types(destination).iter().any(|ty| {
                        matches!(
                            ty,
                            E::Unit | E::Bool | E::Integer | E::Float | E::Byte | E::CodePoint
                        )
                    }) {
                        builder.emit(site, &entry.span, CleanupOperation::Opaque(destination));
                    }
                }
                builder.instruction(site, &entry.span, &entry.instruction)?;
            }
            let site = Site {
                block: ir::Block(index as u32),
                instruction: block.instructions.len(),
            };
            if !flow.reachable(site) {
                continue;
            }
            let span = block
                .instructions
                .last()
                .map(|entry| entry.span.clone())
                .unwrap_or(0..0);
            let mut edge = |target: ir::Block, arguments: &[Value]| {
                let arguments = arguments
                    .iter()
                    .copied()
                    .zip(body.blocks[target.0 as usize].parameters.iter().copied())
                    .collect();
                builder.emit(site, &span, CleanupOperation::Edge { target, arguments });
            };
            match &block.terminator {
                ir::Terminator::Return(value) => {
                    builder.emit(site, &span, CleanupOperation::Return(*value))
                }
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
                ir::Terminator::Unreachable => {}
            }
        }
        // Entry arguments are storage relationships too, including non-input SSA seeds.
        let site = Site {
            block: body.entry,
            instruction: 0,
        };
        let arguments = body
            .entry_arguments
            .iter()
            .copied()
            .zip(
                body.blocks[body.entry.0 as usize]
                    .parameters
                    .iter()
                    .copied(),
            )
            .collect();
        builder.emit(
            site,
            &(0..0),
            CleanupOperation::Edge {
                target: body.entry,
                arguments,
            },
        );
        Ok(builder.facts)
    }

    pub fn verify(
        &self,
        body: &ir::Function,
        metadata: &ProgramMetadata,
        flow: &FunctionFacts,
        places: &PlaceFacts,
        projections: &ProjectionFacts,
        writes: &HashMap<Value, Value>,
    ) -> Result<(), FosterError> {
        projections.verify(body, metadata, flow, places)?;
        if self != &Self::build(body, metadata, flow, places, projections, writes)? {
            return Err(FosterError::runtime(format!(
                "stale shared cleanup facts in `{}`",
                body.name
            )));
        }
        Ok(())
    }
}

struct Builder<'a> {
    metadata: &'a ProgramMetadata,
    flow: &'a FunctionFacts,
    projections: &'a ProjectionFacts,
    writes: &'a HashMap<Value, Value>,
    facts: CleanupFacts,
    integers: HashMap<Value, i64>,
    parameters: HashSet<Value>,
}

impl Builder<'_> {
    fn emit(&mut self, site: Site, span: &std::ops::Range<usize>, operation: CleanupOperation) {
        use CleanupOperation as C;
        match &operation {
            C::Create {
                destination, item, ..
            } => {
                self.facts.values[destination.index()] =
                    ValueCleanup::Plan(item.map_or(CleanupPlan::Contents, |item| {
                        self.metadata.cleanup_plan(item)
                    }))
            }
            C::Transfer {
                destination,
                source,
                ..
            } if !self.parameters.contains(destination) => {
                // Block parameters can have several incoming originals. Keep their
                // symbolic plan; the edge effects bind the selected obligation.
                if *destination != *source
                    && matches!(
                        self.facts.values[destination.index()],
                        ValueCleanup::Plan(CleanupPlan::Original)
                    )
                {
                    self.facts.values[destination.index()] = ValueCleanup::Transfer(*source);
                }
            }
            C::Borrow { destination, .. }
            | C::Project {
                destination,
                borrowed: true,
                ..
            } => self.facts.values[destination.index()] = ValueCleanup::Plan(CleanupPlan::Trivial),
            C::Closure { destination, .. }
            | C::Concat { destination, .. }
            | C::Tail { destination, .. }
            | C::Remote { destination, .. }
                if self.facts.values[destination.index()]
                    == ValueCleanup::Plan(CleanupPlan::Original) =>
            {
                self.facts.values[destination.index()] = ValueCleanup::Plan(CleanupPlan::Contents)
            }
            _ => {}
        }
        self.facts.effects.push(CleanupEffect {
            site,
            span: span.clone(),
            operation,
        });
    }

    fn instruction(
        &mut self,
        site: Site,
        span: &std::ops::Range<usize>,
        instruction: &ir::Instruction,
    ) -> Result<(), FosterError> {
        use CleanupOperation as C;
        if let ir::Instruction::Portable(op) = instruction
            && let Some(plan) = self.projections.get(op)?
        {
            let (source, destination, access) = (plan.key.base, plan.key.value, plan.key.access);
            let selector = match (&plan.projected.meaning, &plan.key.selector) {
                (Meaning::Property(Property::Head), _) => Selector::Index(Some(0)),
                (Meaning::Property(Property::Rest), _) => {
                    self.emit(
                        site,
                        span,
                        C::Tail {
                            destination,
                            source,
                        },
                    );
                    return Ok(());
                }
                (Meaning::Property(_), _) => {
                    self.emit(site, span, C::Opaque(destination));
                    return Ok(());
                }
                (_, ProjectionSelector::Field(field)) => Selector::Field(field.clone()),
                (_, ProjectionSelector::Index(index)) => {
                    Selector::Index(self.integers.get(index).copied())
                }
            };
            let borrowed = access == Access::Borrow
                || self
                    .flow
                    .value_types(destination)
                    .iter()
                    .any(|ty| matches!(ty, E::Reference(_)));
            let mut receiver = &plan.receiver;
            while let E::Reference(value) = receiver {
                receiver = value;
            }
            let expected = match receiver {
                E::Record { record, .. } => Some(*record),
                _ => None,
            };
            self.emit(
                site,
                span,
                if access == Access::Write {
                    C::Store {
                        source: destination,
                        object: source,
                        selector,
                    }
                } else {
                    C::Project {
                        destination,
                        source,
                        selector,
                        borrowed,
                        expected,
                    }
                },
            );
            return Ok(());
        }
        let operation = match instruction {
            ir::Instruction::Constant { destination, .. }
            | ir::Instruction::Portable(
                Op::LoadConstant { destination, .. } | Op::Builtin { destination, .. },
            ) => C::Opaque(*destination),
            ir::Instruction::ContractView {
                destination,
                source,
            }
            | ir::Instruction::WrapCallable {
                destination,
                source,
            }
            | ir::Instruction::BoxValue {
                destination,
                source,
            }
            | ir::Instruction::UnboxValue {
                destination,
                source,
            }
            | ir::Instruction::ConvertResultError {
                destination,
                source,
            } => C::Transfer {
                destination: *destination,
                source: *source,
                previous: None,
            },
            ir::Instruction::Binary {
                destination,
                operator: crate::ast::BinaryOp::Add,
                left,
                right,
            }
            | ir::Instruction::Portable(Op::Binary {
                destination,
                operator: crate::ast::BinaryOp::Add,
                left,
                right,
            }) => {
                if self.facts.plan(*destination) == CleanupPlan::Trivial {
                    C::Opaque(*destination)
                } else {
                    C::Concat {
                        destination: *destination,
                        sources: [*left, *right],
                    }
                }
            }
            ir::Instruction::Portable(op) => match op {
                Op::MakeRecord {
                    destination,
                    record,
                    fields,
                    ..
                } => C::Create {
                    destination: *destination,
                    item: Some(NominalTypeId::Record(*record)),
                    fields: fields
                        .iter()
                        .map(|(name, value)| (Selector::Field(name.clone()), *value))
                        .collect(),
                },
                Op::MakeVariant {
                    destination,
                    variant,
                    payload,
                    ..
                } => C::Create {
                    destination: *destination,
                    item: Some(NominalTypeId::Variant(
                        self.metadata.variants[variant].parent,
                    )),
                    fields: payload
                        .iter()
                        .enumerate()
                        .map(|(index, value)| (Selector::Index(Some(index as i64)), *value))
                        .collect(),
                },
                Op::MakeList {
                    destination,
                    elements,
                    ..
                } => C::Create {
                    destination: *destination,
                    item: None,
                    fields: elements
                        .iter()
                        .enumerate()
                        .map(|(index, value)| (Selector::Index(Some(index as i64)), *value))
                        .collect(),
                },
                Op::Move {
                    destination,
                    source,
                }
                | Op::CopyOnWrite {
                    destination,
                    source,
                } => C::Transfer {
                    destination: *destination,
                    source: *source,
                    previous: self.writes.get(destination).copied(),
                },
                Op::MoveOut {
                    destination,
                    source,
                    by_reference: false,
                }
                | Op::SpawnRemote {
                    destination,
                    value: source,
                }
                | Op::SpawnRemoteBorrow {
                    destination,
                    source,
                } => C::Transfer {
                    destination: *destination,
                    source: *source,
                    previous: None,
                },
                Op::MoveOut {
                    destination,
                    source,
                    by_reference: true,
                } => C::Extract {
                    destination: *destination,
                    source: *source,
                },
                Op::MakeWholeReference {
                    destination,
                    object,
                    ..
                } => C::Borrow {
                    destination: *destination,
                    source: *object,
                },
                Op::Push {
                    destination,
                    object,
                    value,
                }
                | Op::Append {
                    destination,
                    object,
                    value,
                } => {
                    self.emit(
                        site,
                        span,
                        C::Store {
                            source: *value,
                            object: *object,
                            selector: Selector::Index(None),
                        },
                    );
                    C::Transfer {
                        destination: *destination,
                        source: *object,
                        previous: None,
                    }
                }
                Op::Call {
                    destination,
                    function,
                    arguments,
                    ..
                } => C::Call {
                    destination: *destination,
                    function: *function,
                    arguments: arguments.clone(),
                    captures: Vec::new(),
                },
                Op::CallMethod {
                    destination,
                    function,
                    receiver,
                    arguments,
                    ..
                } => C::Call {
                    destination: *destination,
                    function: *function,
                    arguments: std::iter::once(*receiver)
                        .chain(arguments.iter().copied())
                        .collect(),
                    captures: Vec::new(),
                },
                Op::CallClosure {
                    destination,
                    function,
                    arguments,
                    captures,
                    ..
                } => C::Call {
                    destination: *destination,
                    function: *function,
                    arguments: arguments.clone(),
                    captures: captures.clone(),
                },
                Op::CallContractMethod {
                    destination,
                    receiver,
                    slot,
                    arguments,
                    ..
                } => C::Dispatch {
                    destination: *destination,
                    receiver: *receiver,
                    slot: *slot,
                    arguments: arguments.clone(),
                },
                Op::MakeClosure {
                    destination,
                    function,
                    captures,
                    ..
                } => C::Closure {
                    destination: *destination,
                    function: *function,
                    captures: captures.clone(),
                },
                Op::CallValue {
                    destination,
                    callee,
                    arguments,
                } => C::Invoke {
                    destination: *destination,
                    callee: *callee,
                    arguments: arguments.clone(),
                },
                Op::MatchPattern {
                    subject,
                    pattern,
                    bindings,
                    ..
                } => {
                    let borrowed = self
                        .flow
                        .value_types(*subject)
                        .iter()
                        .any(|ty| matches!(ty, E::Reference(_)));
                    let mut paths = Vec::new();
                    pattern_paths(pattern, &mut Vec::new(), &mut paths);
                    C::Pattern {
                        subject: *subject,
                        bindings: bindings.iter().copied().zip(paths).collect(),
                        borrowed,
                    }
                }
                Op::RemoteCall {
                    destination,
                    remote,
                    function,
                    arguments,
                } => {
                    let result = self.metadata.remote_result.map(NominalTypeId::Variant);
                    C::Remote {
                        destination: *destination,
                        function: *function,
                        arguments: std::iter::once(*remote)
                            .chain(arguments.iter().map(|(_, value)| *value))
                            .collect(),
                        result,
                        plan: result.map_or(CleanupPlan::Contents, |result| {
                            self.metadata.cleanup_plan(result)
                        }),
                    }
                }
                Op::Await {
                    destination,
                    future,
                } => C::Await {
                    destination: *destination,
                    source: *future,
                },
                Op::Drop { value } => C::Release(*value),
                _ => return Ok(()),
            },
            _ => return Ok(()),
        };
        self.emit(site, span, operation);
        Ok(())
    }
}

fn pattern_paths(
    pattern: &crate::hir::Pattern,
    path: &mut Vec<Selector>,
    paths: &mut Vec<Vec<Selector>>,
) {
    use crate::hir::Pattern as P;
    match pattern.unspanned() {
        P::Binding(_)
        | P::IsType {
            binding: Some(_), ..
        } => paths.push(path.clone()),
        P::Record { fields } => {
            for (name, pattern) in fields {
                path.push(Selector::Field(name.clone()));
                pattern_paths(pattern, path, paths);
                path.pop();
            }
        }
        P::Variant { fields, .. } => {
            for (index, pattern) in fields.iter().enumerate() {
                path.push(Selector::Index(Some(index as i64)));
                pattern_paths(pattern, path, paths);
                path.pop();
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SOURCE: &str = include_str!("../../../../../tests/fixtures/programs/uniform_cleanup.fos");

    #[test]
    fn every_value_has_a_cleanup_plan_tied_to_its_original_storage() {
        let compilation = crate::compile(SOURCE).unwrap();
        for optimize in [false, true] {
            let shared = compilation.shared_program(optimize).unwrap();
            let mut complete = 0;
            let mut contents = 0;
            let mut deferred_result = 0;
            let mut extraction = 0;
            let mut release = 0;
            for (id, body) in shared.functions() {
                let cleanup = shared.cleanup(*id);
                assert_eq!(cleanup.values().len(), body.values.len());
                cleanup
                    .verify(
                        body,
                        shared.metadata(),
                        shared.facts(*id),
                        shared.places(*id),
                        shared.projections(*id),
                        shared.write_bindings(*id),
                    )
                    .unwrap();
                for index in 0..body.values.len() {
                    let value = body.values.value(index).unwrap();
                    assert_eq!(cleanup.place(value), shared.places(*id).place(value));
                }
                for effect in cleanup.effects() {
                    match &effect.operation {
                        CleanupOperation::Create {
                            destination,
                            item: Some(item),
                            ..
                        } => {
                            let plan = cleanup.plan(*destination);
                            assert_eq!(plan, shared.metadata().cleanup_plan(*item));
                            complete += usize::from(plan.requires_complete_item());
                            contents += usize::from(plan == CleanupPlan::Contents);
                        }
                        CleanupOperation::Call { destination, .. } => {
                            deferred_result +=
                                usize::from(cleanup.plan(*destination) == CleanupPlan::Original)
                        }
                        CleanupOperation::Extract { .. } => extraction += 1,
                        CleanupOperation::Release(_) => release += 1,
                        _ => {}
                    }
                }
            }
            assert!(
                complete > 0
                    && contents > 0
                    && deferred_result > 0
                    && extraction > 0
                    && release > 0
            );
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }

    #[test]
    fn cleanup_facts_reject_lost_callbacks_transfers_and_releases() {
        let compilation = crate::compile(SOURCE).unwrap();
        let shared = compilation.shared_program(false).unwrap();
        let mut checked = [false; 3];
        for (id, body) in shared.functions() {
            let original = shared.cleanup(*id);
            let verify = |changed: &CleanupFacts| {
                changed.verify(
                    body,
                    shared.metadata(),
                    shared.facts(*id),
                    shared.places(*id),
                    shared.projections(*id),
                    shared.write_bindings(*id),
                )
            };
            for effect in original.effects() {
                let mut changed = original.clone();
                if let CleanupOperation::Create { destination, .. } = effect.operation
                    && original.plan(destination).requires_complete_item()
                {
                    changed.values[destination.index()] = ValueCleanup::Plan(CleanupPlan::Contents);
                    assert!(
                        verify(&changed)
                            .unwrap_err()
                            .message
                            .contains("stale shared cleanup")
                    );
                    checked[0] = true;
                }
            }
            for (index, effect) in original.effects().iter().enumerate() {
                let check = match effect.operation {
                    CleanupOperation::Extract { .. } => 1,
                    CleanupOperation::Release(_) => 2,
                    _ => continue,
                };
                let mut changed = original.clone();
                changed.effects.remove(index);
                assert!(
                    verify(&changed)
                        .unwrap_err()
                        .message
                        .contains("stale shared cleanup")
                );
                checked[check] = true;
            }
        }
        assert!(checked.into_iter().all(|checked| checked));
    }
}
