//! Worklist orchestration for shared logical flow analysis.
use super::FunctionSchema;
use crate::codegen::{ir::Value, metadata::ProgramMetadata};
use crate::error::FosterError;
use crate::hir::FunctionId;
use std::collections::{HashMap, VecDeque};
mod calls;
mod operations;
mod state;
mod transfer;
mod types;
pub use operations::Instruction;
use state::merge_state;
pub use state::{FlowBindings, FlowState};
use transfer::transfer;
#[cfg(test)]
pub use types::compatible;
use types::invalid_instruction;
pub struct Program<'a> {
    pub metadata: &'a ProgramMetadata,
    pub functions: &'a HashMap<FunctionId, FunctionSchema>,
}
/// Slot consumption checks ownership availability; SSA consumption preserves immutable type evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoragePolicy {
    ConsumingSlots,
    ImmutableValues,
}
pub struct Body<'a> {
    pub schema: &'a FunctionSchema,
    pub instructions: Vec<Instruction>,
    pub value_count: usize,
    pub entry_values: Vec<Value>,
    pub write_bindings: &'a HashMap<Value, Value>,
    pub storage_policy: StoragePolicy,
}
impl std::ops::Deref for Body<'_> {
    type Target = FunctionSchema;
    fn deref(&self) -> &Self::Target {
        self.schema
    }
}
pub fn analyze_function_flow(
    program: &Program,
    function: &Body,
) -> Result<Vec<Option<FlowState>>, FosterError> {
    if function.intrinsic_stub {
        return Ok(vec![None; function.instructions.len()]);
    }
    let mut entry = FlowState {
        bindings: FlowBindings::empty(function.value_count),
        pending_pattern: None,
        boolean_constants: HashMap::new(),
        excluded_variants: HashMap::new(),
    };
    for (index, ty) in function
        .captures
        .iter()
        .chain(function.parameters.iter().map(|p| &p.ty))
        .enumerate()
    {
        entry.bindings[function
            .entry_values
            .get(index)
            .map_or(index, |v| v.index())] = Some(ty.clone());
    }

    let mut states = vec![None; function.instructions.len()];
    states[0] = Some(entry);
    let mut pending = VecDeque::from([0usize]);
    // Incoming states are merged immediately. A queued transfer always reads
    // the latest merged state, so multiple predecessors need only one visit.
    let mut queued = vec![false; function.instructions.len()];
    queued[0] = true;
    while let Some(index) = pending.pop_front() {
        queued[index] = false;
        let state = states[index]
            .clone()
            .expect("queued bytecode instruction has an entry state");
        let successors = transfer(program, function, index, state)?;
        for (successor, incoming) in successors {
            if successor >= function.instructions.len() {
                return invalid_instruction(
                    function,
                    index,
                    "reachable control flow falls off the end",
                );
            }
            match &mut states[successor] {
                Some(current) => {
                    if merge_state(function, successor, current, &incoming)? && !queued[successor] {
                        queued[successor] = true;
                        pending.push_back(successor);
                    }
                }
                slot @ None => {
                    *slot = Some(incoming);
                    queued[successor] = true;
                    pending.push_back(successor);
                }
            }
        }
    }
    Ok(states)
}

#[cfg(test)]
mod worklist_tests {
    use super::*;
    use crate::ast::ParameterMode;
    use crate::codegen::types::ExecutableType as T;
    use crate::types::Parameter;

    #[test]
    fn delayed_predecessor_and_loop_keep_unavailable_bindings_unavailable() {
        let schema = FunctionSchema {
            name: "join_loop".into(),
            parameters: vec![T::Bool, T::Bool, T::Integer, T::Integer]
                .into_iter()
                .map(|ty| Parameter {
                    ty,
                    mode: ParameterMode::Consume,
                })
                .collect(),
            captures: vec![],
            result_type: T::Integer,
            returns_reference: false,
            intrinsic_stub: false,
        };
        let program = Program {
            metadata: &ProgramMetadata::default(),
            functions: &HashMap::new(),
        };
        let mut body = Body {
            schema: &schema,
            value_count: 4,
            entry_values: vec![Value(0), Value(1), Value(2), Value(3)],
            write_bindings: &HashMap::new(),
            storage_policy: StoragePolicy::ConsumingSlots,
            instructions: vec![
                Instruction::JumpIfFalse {
                    condition: Value(0),
                    target: 4,
                },
                Instruction::KeepAlive,
                Instruction::KeepAlive,
                Instruction::Jump { target: 6 },
                Instruction::Drop { register: Value(2) },
                Instruction::Jump { target: 6 },
                Instruction::JumpIfFalse {
                    condition: Value(1),
                    target: 9,
                },
                Instruction::KeepAlive,
                Instruction::Jump { target: 6 },
                Instruction::Return { source: Value(3) },
            ],
        };
        let states = analyze_function_flow(&program, &body).unwrap();
        assert_eq!(states[6].as_ref().unwrap().bindings[2], None);
        assert_eq!(states[9].as_ref().unwrap().bindings[2], None);
        body.instructions[9] = Instruction::Return { source: Value(2) };
        assert!(
            analyze_function_flow(&program, &body).is_err(),
            "a late merge must not resurrect a consumed binding"
        );
    }
}
