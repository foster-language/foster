//! Closed native ABI effects. These facts describe individual instructions, not
//! source group names or arbitrary callees. Missing facts always mean unknown.
use super::*;
use cranelift_codegen::ir::{Function, Inst, InstructionData};

/// The closed runtime contract shared by local observations, call summaries and
/// storage footprints. Execution-state writes are distinct from value-storage
/// writes; reclamation still invalidates references whose lifetime is unknown.
pub(super) struct RuntimeEffects {
    pub summary: super::FunctionSummary,
    pub value_writes: bool,
    pub observes_execution: bool,
}

pub(super) fn runtime_effects(name: &str) -> RuntimeEffects {
    let mut effect = RuntimeEffects {
        summary: super::FunctionSummary::default(),
        value_writes: false,
        observes_execution: false,
    };
    match name {
        abi::FAILURE_PENDING | abi::FAILURE_PENDING_IN | abi::EXECUTION_STATE_V2 => {
            effect.observes_execution = true
        }
        abi::ALLOC => {}
        abi::DEALLOC => effect.summary.destruction = true,
        abi::FAIL | abi::ASSERT => effect.summary.failure = true,
        abi::COPY_BYTES => {
            effect.summary.mutation = true;
            effect.value_writes = true;
        }
        _ => {
            effect.summary = super::FunctionSummary::UNKNOWN;
            effect.value_writes = true;
        }
    }
    effect
}

#[derive(Clone, Copy)]
pub(super) enum Effect {
    /// Private ownership counters only; no publication, destructor or reentry.
    ReferenceCount,
    /// A versioned execution-state query; cannot schedule or run user code.
    Observation,
    /// A verified language value/home write, never an execution-state write.
    ValueWrite,
    /// Transitive may-effects for an exact direct native callee.
    Call(super::FunctionSummary),
}

#[derive(Default)]
pub(super) struct Facts {
    instructions: HashMap<Inst, Effect>,
    pub call_writes: HashMap<Inst, Vec<CallWrite>>,
    /// Checked element stores target backing data, never collection headers.
    pub element_writes: HashSet<Inst>,
    pub shared_state: Option<ClifValue>,
    pub unit_result: bool,
    pub shape_tokens: HashMap<Inst, cranelift_codegen::ir::FuncRef>,
    pub guarded_shape_calls: HashMap<Inst, (ClifValue, Vec<CallWrite>)>,
    pub shape_call_writes: HashMap<Inst, Vec<CallWrite>>,
    /// Compiler-authored stores of the immutable callable release slot.
    pub callable_constructors: HashMap<Inst, (LayoutId, FuncId)>,
    /// Only environment release dispatch; invocation and opaque releases are excluded.
    pub callable_releases: HashMap<Inst, LayoutId>,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct CallWrite {
    pub base: ClifValue,
    pub offset: i64,
    pub bytes: u32,
}

impl Facts {
    pub(super) fn retain_live_cfg(&mut self, function: &Function) {
        self.instructions
            .retain(|inst, _| function.layout.inst_block(*inst).is_some());
        self.shape_tokens
            .retain(|inst, _| function.layout.inst_block(*inst).is_some());
        self.guarded_shape_calls
            .retain(|inst, _| function.layout.inst_block(*inst).is_some());
        self.element_writes
            .retain(|inst| function.layout.inst_block(*inst).is_some());
        self.shape_call_writes
            .retain(|inst, _| function.layout.inst_block(*inst).is_some());
        self.call_writes
            .retain(|inst, _| function.layout.inst_block(*inst).is_some());
        self.callable_constructors
            .retain(|inst, _| function.layout.inst_block(*inst).is_some());
        self.callable_releases
            .retain(|inst, _| function.layout.inst_block(*inst).is_some());
    }

    pub(super) fn record(&mut self, inst: Inst, effect: Effect) {
        self.instructions.insert(inst, effect);
    }

    pub(super) fn effect(&self, inst: Inst) -> Option<Effect> {
        self.instructions.get(&inst).copied()
    }

    pub(super) fn disjoint_call(
        &self,
        function: &Function,
        inst: Inst,
        base: ClifValue,
        offset: i32,
        ty: ClifType,
        canonical: impl Fn(ClifValue) -> ClifValue,
    ) -> bool {
        self.disjoint_call_kind(function, inst, base, offset, ty, canonical, false)
    }

    pub(super) fn disjoint_shape_call(
        &self,
        function: &Function,
        inst: Inst,
        base: ClifValue,
        offset: i32,
        ty: ClifType,
        canonical: impl Fn(ClifValue) -> ClifValue,
    ) -> bool {
        self.disjoint_call_kind(function, inst, base, offset, ty, canonical, true)
    }

    fn disjoint_call_kind(
        &self,
        function: &Function,
        inst: Inst,
        base: ClifValue,
        offset: i32,
        ty: ClifType,
        canonical: impl Fn(ClifValue) -> ClifValue,
        shape: bool,
    ) -> bool {
        let calls = if shape {
            &self.shape_call_writes
        } else {
            &self.call_writes
        };
        let Some(writes) = calls.get(&inst) else {
            return false;
        };
        call_writes_disjoint(function, writes, base, offset, ty, canonical)
    }

    pub(super) fn guarded_shape_disjoint(
        &self,
        function: &Function,
        inst: Inst,
        base: ClifValue,
        offset: i32,
        ty: ClifType,
        canonical: impl Fn(ClifValue) -> ClifValue,
    ) -> bool {
        self.guarded_shape_calls
            .get(&inst)
            .is_some_and(|(_, writes)| {
                call_writes_disjoint(function, writes, base, offset, ty, canonical)
            })
    }

    pub(super) fn invalidates_failure(&self, function: &Function, inst: Inst) -> bool {
        match self.effect(inst) {
            Some(Effect::Call(summary)) => summary.failure_barrier(),
            Some(_) => false,
            None => unknown_barrier(function, inst),
        }
    }
}

fn call_writes_disjoint(
    function: &Function,
    writes: &[CallWrite],
    base: ClifValue,
    offset: i32,
    ty: ClifType,
    canonical: impl Fn(ClifValue) -> ClifValue,
) -> bool {
    writes.iter().all(|write| {
        let other = canonical(write.base);
        if canonical(base) == other {
            let Some(end) = write.offset.checked_add(i64::from(write.bytes)) else {
                return false;
            };
            i64::from(offset) + i64::from(ty.bytes()) <= write.offset || end <= i64::from(offset)
        } else {
            disjoint_roots(function, canonical(base), other)
        }
    })
}

pub(super) fn unknown_barrier(function: &Function, inst: Inst) -> bool {
    let opcode = function.dfg.insts[inst].opcode();
    opcode.is_call()
        || opcode.can_store()
        // Unclassified synchronization must also invalidate ordinary reads.
        || matches!(opcode, cranelift_codegen::ir::Opcode::AtomicLoad | cranelift_codegen::ir::Opcode::Fence)
}

/// Only a common SSA base plus nonoverlapping byte intervals proves disjointness.
/// Different pointer parameters may alias, even when their groups differ.
pub(super) fn disjoint_write(
    function: &Function,
    inst: Inst,
    base: ClifValue,
    offset: i32,
    ty: ClifType,
    canonical: impl Fn(ClifValue) -> ClifValue,
) -> bool {
    let InstructionData::Store {
        args,
        offset: write_offset,
        ..
    } = function.dfg.insts[inst]
    else {
        return false;
    };
    if canonical(args[1]) != base {
        return disjoint_stack_write(function, inst, base, canonical);
    }
    let start = i64::from(offset);
    let end = start + i64::from(ty.bytes());
    let write_start = i64::from(i32::from(write_offset));
    let write_end = write_start + i64::from(function.dfg.value_type(args[0]).bytes());
    end <= write_start || write_end <= start
}

/// A callee's explicit stack allocations cannot overlap an incoming argument's
/// storage or a different explicit stack slot. Arbitrary derived pointers still
/// may alias; group names and different SSA values alone prove nothing.
pub(super) fn disjoint_stack_write(
    function: &Function,
    inst: Inst,
    base: ClifValue,
    canonical: impl Fn(ClifValue) -> ClifValue,
) -> bool {
    let InstructionData::Store { args, .. } = function.dfg.insts[inst] else {
        return false;
    };
    disjoint_roots(function, canonical(base), canonical(args[1]))
}

fn disjoint_roots(function: &Function, base: ClifValue, other: ClifValue) -> bool {
    fn stack(function: &Function, value: ClifValue) -> Option<StackSlot> {
        let cranelift_codegen::ir::ValueDef::Result(inst, _) =
            function.dfg.value_def(function.dfg.resolve_aliases(value))
        else {
            return None;
        };
        match function.dfg.insts[inst] {
            InstructionData::StackAddr { stack_slot, .. } => Some(stack_slot),
            _ => None,
        }
    }
    fn incoming(function: &Function, value: ClifValue) -> bool {
        matches!(function.dfg.value_def(function.dfg.resolve_aliases(value)), cranelift_codegen::ir::ValueDef::Param(block, _) if Some(block)==function.layout.entry_block())
    }
    match (stack(function, base), stack(function, other)) {
        (Some(a), Some(b)) => a != b,
        (Some(_), None) => incoming(function, other),
        (None, Some(_)) => incoming(function, base),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runtime_contract_separates_value_storage_failure_and_reclamation() {
        let free = runtime_effects(abi::DEALLOC);
        assert!(free.summary.only_reclaims_memory());
        assert!(!free.value_writes && !free.observes_execution);
        let fail = runtime_effects(abi::FAIL);
        assert!(fail.summary.failure && !fail.value_writes);
        let copy = runtime_effects(abi::COPY_BYTES);
        assert!(copy.summary.mutation && copy.value_writes);
        for name in [
            abi::FAILURE_PENDING,
            abi::FAILURE_PENDING_IN,
            abi::EXECUTION_STATE_V2,
        ] {
            let query = runtime_effects(name);
            assert!(query.observes_execution && !query.value_writes);
            assert_eq!(query.summary, FunctionSummary::default());
        }
        for name in [
            "foster_rt_v4_dealloc",
            "foster_rt_v5_dealloc_extra",
            "user_pure",
        ] {
            let unknown = runtime_effects(name);
            assert_eq!(unknown.summary, FunctionSummary::UNKNOWN);
            assert!(unknown.value_writes && !unknown.observes_execution);
        }
    }
}
