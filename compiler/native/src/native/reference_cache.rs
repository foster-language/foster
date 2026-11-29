//! SSA caches for explicit reference accesses and immutable Bytes header reads.
//! Mutable slots use write-through stores and explicit native memory effects.
//! Unknown calls, overlapping writes and reentry remain barriers.
mod index_ranges;
mod shape_calls;

#[cfg(test)]
pub(super) fn without_index_ranges<T>(action: impl FnOnce() -> T) -> T {
    index_ranges::without(action)
}
use super::*;
use cranelift_codegen::{
    dominator_tree::DominatorTree,
    flowgraph::ControlFlowGraph,
    ir::{Function, Inst, InstructionData, ValueDef},
};

#[derive(Default)]
pub(super) struct Facts {
    pub loads: HashSet<Inst>,
    pub stores: HashSet<Inst>,
    pub immutable: HashSet<Inst>,
    pub shape: HashSet<Inst>,
    pub handles: HashSet<Inst>,
    pub polls: Vec<PollJoin>,
    pub poll_calls: HashSet<Inst>,
    seeds: HashMap<ClifBlock, Cache>,
    verified_seeds: HashMap<ClifBlock, Cache>,
    stack_prepared: bool,
    pub disable_merges: bool,
    #[cfg(test)]
    pub disable_reclamation_reuse: bool,
    /// Verified primitive borrowed parameters: storage is valid for the call.
    pub stable_borrows: HashMap<ClifValue, ClifType>,
    /// Fresh local record lineages with no borrowed or published aliases.
    /// Used only for scalar cache entries; no managed pointer is cached here.
    pub private_records: HashSet<ClifValue>,
    private_homes: HashSet<ClifValue>,
}

pub(super) struct PollJoin {
    pub join: ClifBlock,
    pub fast: ClifBlock,
    pub resumed: ClifBlock,
}

impl Facts {
    pub(super) fn retain_live_cfg(&mut self, function: &Function) {
        for set in [
            &mut self.loads,
            &mut self.stores,
            &mut self.immutable,
            &mut self.shape,
            &mut self.handles,
            &mut self.poll_calls,
        ] {
            set.retain(|inst| function.layout.inst_block(*inst).is_some());
        }
        self.polls.retain(|poll| {
            [poll.join, poll.fast, poll.resumed]
                .iter()
                .all(|b| function.layout.is_block_inserted(*b))
        });
        let live = |v| super::physical_cfg::live_value(function, v);
        self.stable_borrows.retain(|v, _| live(*v));
        self.private_records.retain(|v| live(*v));
        self.private_homes.retain(|v| live(*v));
        self.verified_seeds.retain(|block, cache| {
            cache.retain(|slot, value| live(slot.base) && live(*value));
            function.layout.is_block_inserted(*block)
        });
        self.seeds.retain(|block, cache| {
            cache.retain(|slot, value| live(slot.base) && live(*value));
            function.layout.is_block_inserted(*block)
        });
    }
}

pub(super) fn mutable_load(
    builder: &mut FunctionBuilder<'_>,
    ty: ClifType,
    object: ClifValue,
    offset: u32,
) -> ClifValue {
    let value = builder
        .ins()
        .load(ty, MemFlagsData::trusted(), object, offset as i32);
    let ValueDef::Result(inst, _) = builder.func.dfg.value_def(value) else {
        unreachable!()
    };
    builder.reference_facts.loads.insert(inst);
    value
}

/// Only private, owned collection headers qualify; element values remain mutable.
pub(super) fn shape_load(
    builder: &mut FunctionBuilder<'_>,
    ty: ClifType,
    object: ClifValue,
    offset: u32,
) -> ClifValue {
    let value = mutable_load(builder, ty, object, offset);
    let ValueDef::Result(inst, _) = builder.func.dfg.value_def(value) else {
        unreachable!()
    };
    builder.reference_facts.shape.insert(inst);
    value
}

pub(super) fn shape_handle_load(
    builder: &mut FunctionBuilder<'_>,
    ty: ClifType,
    object: ClifValue,
    offset: u32,
) -> ClifValue {
    let value = shape_load(builder, ty, object, offset);
    let ValueDef::Result(inst, _) = builder.func.dfg.value_def(value) else {
        unreachable!()
    };
    builder.reference_facts.handles.insert(inst);
    value
}

pub(super) fn immutable_load(
    builder: &mut FunctionBuilder<'_>,
    ty: ClifType,
    object: ClifValue,
    offset: u32,
) -> ClifValue {
    let value = builder
        .ins()
        .load(ty, MemFlagsData::trusted(), object, offset as i32);
    let ValueDef::Result(inst, _) = builder.func.dfg.value_def(value) else {
        unreachable!()
    };
    builder.reference_facts.immutable.insert(inst);
    value
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Slot {
    base: ClifValue,
    offset: i32,
    ty: ClifType,
    immutable: bool,
}
type Cache = HashMap<Slot, ClifValue>;

struct Available {
    outgoing: HashMap<ClifBlock, Cache>,
    replacements: HashMap<Inst, ClifValue>,
    canonical: HashMap<ClifValue, ClifValue>,
    before_calls: HashMap<Inst, Cache>,
}

fn available(
    function: &Function,
    facts: &Facts,
    effects: &super::memory_effects::Facts,
) -> Option<Available> {
    #[cfg(test)]
    let reclamation_reuse = !facts.disable_reclamation_reuse;
    #[cfg(not(test))]
    let reclamation_reuse = true;
    if facts.loads.is_empty() && facts.immutable.is_empty() {
        return None;
    }
    let blocks = function.layout.blocks().collect::<Vec<_>>();
    let mut parents = HashMap::<ClifBlock, Vec<ClifBlock>>::new();
    let mut inputs = HashMap::<ClifValue, Vec<ClifValue>>::new();
    for block in &blocks {
        for inst in function.layout.block_insts(*block) {
            for edge in function.dfg.insts[inst]
                .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables)
            {
                let target = edge.block(&function.dfg.value_lists);
                parents.entry(target).or_default().push(*block);
                for (parameter, argument) in function
                    .dfg
                    .block_params(target)
                    .iter()
                    .zip(edge.args(&function.dfg.value_lists))
                {
                    if let Some(value) = argument.as_value() {
                        inputs.entry(*parameter).or_default().push(value);
                    }
                }
            }
        }
    }
    // Congruence only: forwarded phi values must name the same SSA definition.
    // This never proves two different reference arguments disjoint.
    let mut roots = function
        .dfg
        .values()
        .map(|v| (v, Some(Some(v))))
        .collect::<HashMap<_, _>>();
    for value in inputs.keys() {
        roots.insert(*value, None);
    }
    loop {
        let mut changed = false;
        for (value, sources) in &inputs {
            let root = sources
                .iter()
                .filter_map(|v| roots[&function.dfg.resolve_aliases(*v)])
                .reduce(|a, b| if a == b { a } else { None });
            if roots[value] != root {
                roots.insert(*value, root);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let canonical = |v| {
        roots
            .get(&function.dfg.resolve_aliases(v))
            .copied()
            .flatten()
            .flatten()
            .unwrap_or(v)
    };
    let private_records = facts
        .private_records
        .iter()
        .map(|v| canonical(*v))
        .collect::<HashSet<_>>();
    // A fresh nonescaping owner cannot be reached by an unrelated call, even
    // when it schedules or runs callbacks. Passing ANY private record keeps
    // the normal barrier; this includes outlined updaters and destruction.
    // Stores remain write-through and retain all their existing alias barriers.
    let private_call = |inst: Inst, slot: &Slot| {
        private_records.contains(&slot.base)
            && function.dfg.insts[inst].opcode().is_call()
            && function
                .dfg
                .inst_args(inst)
                .iter()
                .all(|v| !private_records.contains(&canonical(*v)))
    };
    let shape_slots = facts
        .shape
        .iter()
        .filter_map(|inst| {
            if function.layout.inst_block(*inst).is_none() {
                return None;
            }
            let InstructionData::Load { arg, offset, .. } = function.dfg.insts[*inst] else {
                return None;
            };
            Some(Slot {
                base: canonical(arg),
                offset: offset.into(),
                ty: function.dfg.value_type(function.dfg.first_result(*inst)),
                immutable: false,
            })
        })
        .collect::<HashSet<_>>();
    let header_slots = facts
        .shape
        .difference(&facts.handles)
        .filter_map(|inst| {
            if function.layout.inst_block(*inst).is_none() {
                return None;
            }
            let InstructionData::Load { arg, offset, .. } = function.dfg.insts[*inst] else {
                return None;
            };
            Some(Slot {
                base: canonical(arg),
                offset: offset.into(),
                ty: function.dfg.value_type(function.dfg.first_result(*inst)),
                immutable: false,
            })
        })
        .collect::<HashSet<_>>();
    let frame_writes = if shape_slots.is_empty() {
        HashSet::new()
    } else {
        super::storage_effects::frame_writes(function)
    };
    let mut before_calls = HashMap::new();
    let cfg = ControlFlowGraph::with_function(function);
    let dom = DominatorTree::with_function(function, &cfg);
    let dominates = |value, inst| match function.dfg.value_def(value) {
        ValueDef::Result(before, _) => {
            before != inst && dom.dominates(before, inst, &function.layout)
        }
        ValueDef::Param(block, _) => dom.dominates(block, inst, &function.layout),
        _ => false,
    };
    let mut outgoing = HashMap::<ClifBlock, Cache>::new();
    let incoming = |block: ClifBlock, outgoing: &HashMap<ClifBlock, Cache>| {
        let Some(predecessors) = parents.get(&block) else {
            return Cache::new();
        };
        let Some(first) = predecessors.first().and_then(|b| outgoing.get(b)) else {
            return Cache::new();
        };
        let mut result = first
            .iter()
            .filter(|(slot, value)| {
                predecessors.iter().all(|parent| {
                    outgoing.get(parent).and_then(|cache| cache.get(slot)) == Some(value)
                })
            })
            .map(|(k, v)| (*k, *v))
            .collect::<Cache>();
        if let Some(seeds) = facts.seeds.get(&block) {
            // Earlier replacements may make two address SSA names congruent.
            // Pick a stable representative when their equivalent seeds meet.
            let mut seeds = seeds.iter().collect::<Vec<_>>();
            seeds.sort_by_key(|(s, v)| {
                (
                    s.base.as_u32(),
                    s.offset,
                    s.ty.to_string(),
                    s.immutable,
                    v.as_u32(),
                )
            });
            for (slot, value) in seeds {
                result.insert(
                    Slot {
                        base: canonical(slot.base),
                        ..*slot
                    },
                    *value,
                );
            }
        }
        result
    };
    let mut replacements = HashMap::new();
    let mut converged = false;
    for _ in 0..blocks.len().saturating_mul(4).clamp(4, 256) {
        let mut changed = false;
        replacements.clear();
        for block in &blocks {
            let mut cache = incoming(*block, &outgoing);
            for parameter in function.dfg.block_params(*block) {
                if canonical(*parameter) == *parameter {
                    cache.retain(|slot, _| slot.base != *parameter);
                }
            }
            if let Some(seeds) = facts.verified_seeds.get(block) {
                for (slot, value) in seeds {
                    cache.insert(
                        Slot {
                            base: canonical(slot.base),
                            ..*slot
                        },
                        *value,
                    );
                }
            }
            for inst in function.layout.block_insts(*block) {
                for result in function.dfg.inst_results(inst) {
                    cache.retain(|slot, _| slot.base != *result);
                }
                if effects.shape_tokens.contains_key(&inst) {
                    before_calls.insert(inst, cache.clone());
                }
                match effects.effect(inst) {
                    Some(
                        super::memory_effects::Effect::ReferenceCount
                        | super::memory_effects::Effect::Observation,
                    ) => {}
                    Some(super::memory_effects::Effect::ValueWrite) => {
                        cache.retain(|slot, _| {
                            slot.immutable
                                || (shape_slots.contains(slot)
                                    && effects.element_writes.contains(&inst))
                                || (header_slots.contains(slot) && frame_writes.contains(&inst))
                                || private_write_is_disjoint(function, inst, slot, facts, canonical)
                                || super::memory_effects::disjoint_write(
                                    function,
                                    inst,
                                    slot.base,
                                    slot.offset,
                                    slot.ty,
                                    canonical,
                                )
                        });
                    }
                    Some(super::memory_effects::Effect::Call(summary)) => {
                        if summary.reference_barrier() {
                            cache.retain(|slot, _| {
                                slot.immutable
                                    || private_call(inst, slot)
                                    || (!facts.poll_calls.contains(&inst)
                                        && facts.private_homes.contains(&slot.base))
                                    // A primitive borrow keeps this exact storage
                                    // live for the entire call. Freeing unrelated
                                    // backing memory cannot change its contents.
                                    || (reclamation_reuse && summary.only_reclaims_memory()
                                        && slot.offset == 0
                                        && facts.stable_borrows.get(&slot.base) == Some(&slot.ty))
                                    || (!summary.destruction
                                        && !summary.reentry
                                        && !summary.scheduling
                                        && (effects.disjoint_call(function, inst, slot.base,
                                            slot.offset, slot.ty, canonical)
                                            || (shape_slots.contains(slot) && effects.disjoint_shape_call(
                                                function, inst, slot.base, slot.offset, slot.ty, canonical))))
                            });
                        }
                    }
                    None if super::memory_effects::unknown_barrier(function, inst) => {
                        cache.retain(|slot, _| {
                            slot.immutable
                                || private_call(inst, slot)
                                || (header_slots.contains(slot) && frame_writes.contains(&inst))
                                || (!facts.poll_calls.contains(&inst)
                                    && private_write_is_disjoint(
                                        function, inst, slot, facts, canonical,
                                    ))
                                || super::memory_effects::disjoint_stack_write(
                                    function, inst, slot.base, canonical,
                                )
                        });
                    }
                    None => {}
                }
                if facts.stores.contains(&inst) {
                    if let InstructionData::Store { args, offset, .. } = function.dfg.insts[inst] {
                        cache.insert(
                            Slot {
                                base: canonical(args[1]),
                                offset: offset.into(),
                                ty: function.dfg.value_type(args[0]),
                                immutable: false,
                            },
                            args[0],
                        );
                    }
                }
                if facts.loads.contains(&inst) || facts.immutable.contains(&inst) {
                    if let InstructionData::Load { arg, offset, .. } = function.dfg.insts[inst] {
                        let value = function.dfg.first_result(inst);
                        let slot = Slot {
                            base: canonical(arg),
                            offset: offset.into(),
                            ty: function.dfg.value_type(value),
                            immutable: facts.immutable.contains(&inst),
                        };
                        if let Some(previous) = cache.get(&slot).filter(|v| dominates(**v, inst)) {
                            replacements.insert(inst, *previous);
                        } else {
                            cache.insert(slot, value);
                        }
                    }
                }
            }
            if outgoing.get(block) != Some(&cache) {
                outgoing.insert(*block, cache);
                changed = true;
            }
        }
        if !changed {
            converged = true;
            break;
        }
    }
    if !converged {
        return None;
    }
    Some(Available {
        outgoing,
        before_calls,
        replacements,
        canonical: function.dfg.values().map(|v| (v, canonical(v))).collect(),
    })
}

pub(super) fn run(
    function: &mut Function,
    facts: &mut Facts,
    effects: &super::memory_effects::Facts,
) {
    if !facts.stack_prepared {
        prepare_stack_homes(function, facts);
        facts.stack_prepared = true;
    }
    // Bounded SSA construction: common incoming values become block parameters.
    // Poll repair adds a read only on the successful resumed edge, for a read
    // guaranteed to execute immediately after the join. Stores are never moved.
    for _ in 0..32 {
        if facts.disable_merges {
            break;
        }
        let Some(values) = available(function, facts, effects) else {
            return;
        };
        if !merge_values(function, facts, &values) {
            break;
        }
    }
    refine(function, facts, effects);
}

/// Consume stronger effects without growing the cache's SSA interface again.
/// Lowering has already chosen loop-carried values and poll repairs. Additional
/// late phis can keep cold-path values live through a hot loop and spill its state.
/// Existing cache seeds still participate in ordinary, effect-aware load reuse.
pub(super) fn refine(
    function: &mut Function,
    facts: &mut Facts,
    effects: &super::memory_effects::Facts,
) {
    if !facts.stack_prepared {
        prepare_stack_homes(function, facts);
        facts.stack_prepared = true;
    }
    refine_loads(function, facts, effects);
    if !effects.shape_tokens.is_empty() {
        shape_calls::run(function, facts, effects);
        refine_loads(function, facts, effects);
    }
}

fn refine_loads(
    function: &mut Function,
    facts: &mut Facts,
    effects: &super::memory_effects::Facts,
) {
    // One dereference canonicalization can expose its header base. A second
    // bounded refinement reuses that proof without constructing new cache phis.
    for pass in 0..2 {
        let Some(values) = available(function, facts, effects) else {
            break;
        };
        let shape_replacement = values
            .replacements
            .keys()
            .any(|inst| facts.shape.contains(inst));
        // Resolve replacements before detaching definitions. Repair reads are on
        // successful resumed edges; stores retain their original positions.
        let instructions = function
            .layout
            .blocks()
            .flat_map(|b| function.layout.block_insts(b))
            .collect::<Vec<_>>();
        for inst in instructions {
            if let Some(value) = values.replacements.get(&inst) {
                let result = function.dfg.first_result(inst);
                let value = function.dfg.resolve_aliases(*value);
                if result == value {
                    continue;
                }
                function.dfg.clear_results(inst);
                function.dfg.change_to_alias(result, value);
                function.layout.remove_inst(inst);
            }
        }
        if pass == 1 || !shape_replacement {
            break;
        }
    }
}

fn prepare_stack_homes(function: &mut Function, facts: &mut Facts) {
    use cranelift_codegen::cursor::{Cursor, FuncCursor};
    let Some(entry) = function.layout.entry_block() else {
        return;
    };
    let Some(first) = function.layout.first_inst(entry) else {
        return;
    };
    let instructions = function
        .layout
        .blocks()
        .flat_map(|b| function.layout.block_insts(b))
        .collect::<Vec<_>>();
    let mut homes = HashMap::new();
    for inst in &instructions {
        if let InstructionData::StackAddr {
            stack_slot, offset, ..
        } = function.dfg.insts[*inst]
        {
            if i32::from(offset) != 0 || homes.contains_key(&stack_slot) {
                continue;
            }
            let ty = function.dfg.value_type(function.dfg.first_result(*inst));
            let address = FuncCursor::new(function)
                .at_inst(first)
                .ins()
                .stack_addr(ty, stack_slot, 0);
            homes.insert(stack_slot, address);
        }
    }
    for inst in &instructions {
        if let InstructionData::StackAddr {
            stack_slot, offset, ..
        } = function.dfg.insts[*inst]
        {
            if i32::from(offset) != 0 {
                continue;
            }
            let result = function.dfg.first_result(*inst);
            let address = homes[&stack_slot];
            function.dfg.clear_results(*inst);
            function.dfg.change_to_alias(result, address);
            function.layout.remove_inst(*inst);
        }
    }
    let addresses = homes.values().copied().collect::<HashSet<_>>();
    for inst in instructions {
        let (address, offset, ty, load) = match function.dfg.insts[inst] {
            InstructionData::Load { arg, offset, .. } => (
                arg,
                offset,
                function.dfg.value_type(function.dfg.first_result(inst)),
                true,
            ),
            InstructionData::Store { args, offset, .. } => {
                (args[1], offset, function.dfg.value_type(args[0]), false)
            }
            _ => continue,
        };
        let address = function.dfg.resolve_aliases(address);
        if i32::from(offset) != 0 || !addresses.contains(&address) {
            continue;
        }
        let ValueDef::Result(def, _) = function.dfg.value_def(address) else {
            continue;
        };
        let InstructionData::StackAddr { stack_slot, .. } = function.dfg.insts[def] else {
            continue;
        };
        if function.sized_stack_slots[stack_slot].size != ty.bytes() {
            continue;
        }
        if load {
            facts.loads.insert(inst);
        } else {
            facts.stores.insert(inst);
        }
    }
    // Audit the whole function, including nonzero-offset addresses of the same
    // slot. Any use other than a load/store address is conservatively escaping.
    let mut escaped = HashSet::new();
    for block in function.layout.blocks() {
        for inst in function.layout.block_insts(block) {
            for (index, value) in function.dfg.inst_args(inst).iter().enumerate() {
                if let Some(slot) = stack_origin(function, *value) {
                    let address_only = matches!(function.dfg.insts[inst], InstructionData::Load { .. } if index==0)
                        || matches!(function.dfg.insts[inst], InstructionData::Store { .. } if index==1);
                    if !address_only {
                        escaped.insert(slot);
                    }
                }
            }
            for edge in function.dfg.insts[inst]
                .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables)
            {
                for value in edge
                    .args(&function.dfg.value_lists)
                    .filter_map(|arg| arg.as_value())
                {
                    if let Some(slot) = stack_origin(function, value) {
                        escaped.insert(slot);
                    }
                }
            }
        }
    }
    facts.private_homes.extend(
        homes
            .into_iter()
            .filter(|(slot, _)| !escaped.contains(slot))
            .map(|(_, address)| address),
    );
}

fn stack_origin(function: &Function, value: ClifValue) -> Option<StackSlot> {
    let ValueDef::Result(inst, _) = function.dfg.value_def(function.dfg.resolve_aliases(value))
    else {
        return None;
    };
    match function.dfg.insts[inst] {
        InstructionData::StackAddr { stack_slot, .. } => Some(stack_slot),
        _ => None,
    }
}

fn private_write_is_disjoint(
    function: &Function,
    inst: Inst,
    slot: &Slot,
    facts: &Facts,
    canonical: impl Fn(ClifValue) -> ClifValue,
) -> bool {
    if !facts.private_homes.contains(&slot.base) {
        return false;
    }
    match function.dfg.insts[inst] {
        InstructionData::Store { args, .. } => canonical(args[1]) != slot.base,
        _ => true,
    }
}

fn merge_values(function: &mut Function, facts: &mut Facts, available: &Available) -> bool {
    use cranelift_codegen::cursor::{Cursor, FuncCursor};
    const MAX_MERGES: usize = 128;
    if facts.seeds.values().map(|s| s.len()).sum::<usize>() >= MAX_MERGES {
        return false;
    }
    let cfg = ControlFlowGraph::with_function(function);
    let dom = DominatorTree::with_function(function, &cfg);
    let mut parents = HashMap::<ClifBlock, Vec<ClifBlock>>::new();
    for block in function.layout.blocks() {
        for inst in function.layout.block_insts(block) {
            for edge in function.dfg.insts[inst]
                .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables)
            {
                let p = parents
                    .entry(edge.block(&function.dfg.value_lists))
                    .or_default();
                if !p.contains(&block) {
                    p.push(block);
                }
            }
        }
    }
    let dominates = |f: &Function, value, inst| match f.dfg.value_def(f.dfg.resolve_aliases(value))
    {
        ValueDef::Result(def, _) => def != inst && dom.dominates(def, inst, &f.layout),
        ValueDef::Param(block, _) => dom.dominates(block, inst, &f.layout),
        _ => false,
    };
    let mut changed = false;
    for block in function.layout.blocks().collect::<Vec<_>>() {
        let Some(incoming) = parents.get(&block).filter(|p| p.len() >= 2) else {
            continue;
        };
        let mut candidates = available
            .outgoing
            .get(&incoming[0])
            .into_iter()
            .flat_map(|c| c.keys())
            .copied()
            .filter(|slot| {
                incoming.iter().all(|p| {
                    available
                        .outgoing
                        .get(p)
                        .is_some_and(|c| c.contains_key(slot))
                })
            })
            .collect::<Vec<_>>();
        let poll = facts.polls.iter().find(|p| {
            p.join == block
                && incoming.len() == 2
                && incoming.contains(&p.fast)
                && incoming.contains(&p.resumed)
        });
        // Repair only mandatory, nontrapping reads in the join's straight-line
        // read/pure-operation prefix. Writes, calls and control transfers end
        // the prefix. Failed polls never reach this edge; generic joins do not
        // introduce reads. All stores remain published before possible reentry.
        let mut repairs = HashMap::new();
        if let Some(poll) = poll {
            // A fixed-size primitive borrow is valid for the entire invocation.
            // Its nontrapping slot read can be repaired after any successful
            // resume, including consecutive polls before the next source read.
            for (slot, _) in available
                .outgoing
                .get(&poll.fast)
                .into_iter()
                .flat_map(|c| c.iter())
            {
                if slot.offset == 0
                    && (facts.stable_borrows.get(&slot.base) == Some(&slot.ty)
                        || word_home(function, *slot))
                {
                    if !candidates.contains(slot) {
                        candidates.push(*slot);
                    }
                    repairs.insert(*slot, (poll.resumed, MemFlagsData::trusted()));
                }
            }
            for inst in function.layout.block_insts(block) {
                if facts.loads.contains(&inst) {
                    if let InstructionData::Load {
                        arg, offset, flags, ..
                    } = function.dfg.insts[inst]
                    {
                        if !function.dfg.mem_flags[flags].notrap() {
                            break;
                        }
                        let slot = Slot {
                            base: available.canonical[&function.dfg.resolve_aliases(arg)],
                            offset: offset.into(),
                            ty: function.dfg.value_type(function.dfg.first_result(inst)),
                            immutable: false,
                        };
                        if available
                            .outgoing
                            .get(&poll.fast)
                            .is_some_and(|c| c.contains_key(&slot))
                        {
                            if !candidates.contains(&slot) {
                                candidates.push(slot);
                            }
                            repairs.insert(slot, (poll.resumed, function.dfg.mem_flags[flags]));
                        }
                    }
                    continue;
                }
                if facts.immutable.contains(&inst) {
                    continue;
                }
                let op = function.dfg.insts[inst].opcode();
                if op.can_load()
                    || op.can_store()
                    || op.is_call()
                    || op.is_branch()
                    || op.is_terminator()
                    || op.can_trap()
                {
                    break;
                }
            }
        }
        candidates.sort_by_key(|s| (s.base.as_u32(), s.offset, s.ty.to_string(), s.immutable));
        for slot in candidates {
            if facts.seeds.get(&block).is_some_and(|c| {
                c.keys().any(|old| {
                    Slot {
                        base: available.canonical[&function.dfg.resolve_aliases(old.base)],
                        ..*old
                    } == slot
                })
            }) {
                continue;
            }
            if facts.seeds.values().map(|s| s.len()).sum::<usize>() >= MAX_MERGES {
                return changed;
            }
            if !incoming.iter().all(|p| {
                function
                    .layout
                    .last_inst(*p)
                    .is_some_and(|term| dominates(function, slot.base, term))
            }) {
                continue;
            }
            let values = incoming
                .iter()
                .map(|p| {
                    available
                        .outgoing
                        .get(p)
                        .and_then(|c| c.get(&slot))
                        .copied()
                })
                .collect::<Vec<_>>();
            if !incoming.iter().zip(&values).all(|(parent, value)| {
                value.is_none_or(|v| {
                    dominates(function, v, function.layout.last_inst(*parent).unwrap())
                })
            }) {
                continue;
            }
            if values.iter().all(|v| *v == values[0]) {
                continue;
            }
            let mut operands = Vec::new();
            for (parent, value) in incoming.iter().zip(values) {
                let value = if let Some(value) = value {
                    value
                } else {
                    let Some((resumed, flags)) = repairs.get(&slot) else {
                        unreachable!();
                    };
                    assert_eq!(parent, resumed);
                    let term = function.layout.last_inst(*parent).unwrap();
                    let load = FuncCursor::new(function).at_inst(term).ins().load(
                        slot.ty,
                        *flags,
                        slot.base,
                        slot.offset,
                    );
                    let ValueDef::Result(inst, _) = function.dfg.value_def(load) else {
                        unreachable!();
                    };
                    facts.loads.insert(inst);
                    load
                };
                operands.push((*parent, value));
            }
            let parameter = function.dfg.append_block_param(block, slot.ty);
            for (parent, value) in operands {
                let term = function.layout.last_inst(parent).unwrap();
                let dfg = &mut function.dfg;
                for edge in dfg.insts[term]
                    .branch_destination_mut(&mut dfg.jump_tables, &mut dfg.exception_tables)
                {
                    if edge.block(&dfg.value_lists) == block {
                        edge.append_argument(value, &mut dfg.value_lists);
                    }
                }
            }
            facts
                .seeds
                .entry(block)
                .or_default()
                .insert(slot, parameter);
            changed = true;
        }
    }
    changed
}

fn word_home(function: &Function, slot: Slot) -> bool {
    let ValueDef::Result(inst, _) = function.dfg.value_def(slot.base) else {
        return false;
    };
    let InstructionData::StackAddr {
        stack_slot, offset, ..
    } = function.dfg.insts[inst]
    else {
        return false;
    };
    function.dfg.insts[inst].opcode() == cranelift_codegen::ir::Opcode::StackAddr
        && offset == 0.into()
        && function.sized_stack_slots[stack_slot].kind
            == cranelift_codegen::ir::StackSlotKind::ExplicitSlot
        && function.sized_stack_slots[stack_slot].size == slot.ty.bytes()
}

#[cfg(test)]
mod tests {
    use super::*;
    use cranelift_codegen::isa::CallConv;

    #[test]
    fn poll_values_merge_fast_registers_with_successful_reloads_only() {
        for case in 0..7 {
            let mut function = Function::new();
            function.signature = ClifSignature::new(CallConv::SystemV);
            function.signature.params = vec![
                AbiParam::new(types::I64),
                AbiParam::new(types::I8),
                AbiParam::new(types::I64),
            ];
            function.signature.returns.push(AbiParam::new(types::I64));
            let mut frontend = FunctionBuilderContext::new();
            let mut facts = Facts::default();
            let mut effects = super::super::memory_effects::Facts::default();
            let (fast, resumed, failed, join, read, store);
            {
                let mut b = cranelift_frontend::FunctionBuilder::new(&mut function, &mut frontend);
                let entry = b.create_block();
                fast = b.create_block();
                let slow = b.create_block();
                resumed = b.create_block();
                failed = b.create_block();
                join = b.create_block();
                b.append_block_params_for_function_params(entry);
                b.switch_to_block(entry);
                let mut p = b.block_params(entry).to_vec();
                if case == 6 {
                    let home =
                        b.create_sized_stack_slot(cranelift_codegen::ir::StackSlotData::new(
                            cranelift_codegen::ir::StackSlotKind::ExplicitSlot,
                            8,
                            3,
                        ));
                    p[0] = b.ins().stack_addr(types::I64, home, 0);
                }
                if case == 4 {
                    facts.stable_borrows.insert(p[0], types::I64);
                }
                let published = b.ins().iconst(types::I64, 77);
                store = b.ins().store(MemFlagsData::trusted(), published, p[0], 0);
                facts.stores.insert(store);
                if case == 3 {
                    effects.record(store, super::super::memory_effects::Effect::ValueWrite);
                    let second = b.ins().iconst(types::I64, 88);
                    let write = b.ins().store(MemFlagsData::trusted(), second, p[0], 8);
                    facts.stores.insert(write);
                    effects.record(write, super::super::memory_effects::Effect::ValueWrite);
                }
                b.ins().brif(p[1], slow, &[], fast, &[]);
                b.switch_to_block(fast);
                b.ins().jump(join, &[]);
                b.switch_to_block(slow);
                let mut sig = ClifSignature::new(CallConv::SystemV);
                sig.params.push(AbiParam::new(types::I64));
                sig.returns.push(AbiParam::new(types::I8));
                let sig = b.import_signature(sig);
                let call = b.ins().call_indirect(sig, p[2], &[p[0]]);
                if case == 6 {
                    facts.poll_calls.insert(call);
                }
                let pending = b.inst_results(call)[0];
                b.ins().brif(pending, failed, &[], resumed, &[]);
                b.switch_to_block(failed);
                let sentinel = b.ins().iconst(types::I64, -1);
                b.ins().return_(&[sentinel]);
                b.switch_to_block(resumed);
                b.ins().jump(join, &[]);
                b.switch_to_block(join);
                if case >= 4 {
                    let read_block = b.create_block();
                    let early = b.create_block();
                    b.ins().brif(p[1], early, &[], read_block, &[]);
                    b.switch_to_block(early);
                    let zero = b.ins().iconst(types::I64, 0);
                    b.ins().return_(&[zero]);
                    b.switch_to_block(read_block);
                }
                if case == 2 {
                    b.ins().call_indirect(sig, p[2], &[p[0]]);
                }
                read = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 0);
                let ValueDef::Result(inst, _) = b.func.dfg.value_def(read) else {
                    unreachable!();
                };
                facts.loads.insert(inst);
                let result = if case == 3 {
                    let extra = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 8);
                    let ValueDef::Result(inst, _) = b.func.dfg.value_def(extra) else {
                        unreachable!();
                    };
                    facts.loads.insert(inst);
                    b.ins().iadd(read, extra)
                } else {
                    read
                };
                b.ins().return_(&[result]);
                b.seal_all_blocks();
                let isa = cranelift_native::builder()
                    .unwrap()
                    .finish(settings::Flags::new(settings::builder()))
                    .unwrap();
                b.finalize(isa.frontend_config());
            }
            if case != 1 {
                facts.polls.push(PollJoin {
                    join,
                    fast,
                    resumed,
                });
            }
            run(&mut function, &mut facts, &effects);
            let loads = |block| {
                function
                    .layout
                    .block_insts(block)
                    .filter(|i| function.dfg.insts[*i].opcode().can_load())
                    .count()
            };
            assert_eq!(loads(fast), 0);
            assert_eq!(loads(failed), 0);
            assert_eq!(
                loads(resumed),
                if case == 3 {
                    2
                } else {
                    usize::from(matches!(case, 0 | 4 | 6))
                }
            );
            assert_eq!(
                function.dfg.resolve_aliases(read) != read,
                matches!(case, 0 | 3 | 4 | 6)
            );
            assert!(
                function.layout.inst_block(store).is_some(),
                "publication must remain"
            );
            let isa = cranelift_native::builder()
                .unwrap()
                .finish(settings::Flags::new(settings::builder()))
                .unwrap();
            cranelift_codegen::verify_function(&function, isa.as_ref()).unwrap();
        }
    }

    #[test]
    fn loop_carried_reference_and_local_home_use_ssa_without_removing_stores() {
        for escape in 0..4 {
            let mut function = Function::new();
            function.signature = ClifSignature::new(CallConv::SystemV);
            function.signature.params = vec![AbiParam::new(types::I64); 3];
            function.signature.returns.push(AbiParam::new(types::I64));
            let mut frontend = FunctionBuilderContext::new();
            let mut facts = Facts::default();
            let (end, count, writes);
            {
                let mut b = cranelift_frontend::FunctionBuilder::new(&mut function, &mut frontend);
                let entry = b.create_block();
                let header = b.create_block();
                let body = b.create_block();
                let exit = b.create_block();
                b.append_block_params_for_function_params(entry);
                b.switch_to_block(entry);
                let p = b.block_params(entry).to_vec();
                let slot = b.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = b.ins().iconst(types::I64, 0);
                b.ins().stack_store(types::I64, zero, slot, 0);
                let init = b.ins().store(MemFlagsData::trusted(), zero, p[0], 0);
                facts.stores.insert(init);
                b.ins().jump(header, &[]);
                b.switch_to_block(header);
                count = b.ins().stack_load(types::I64, types::I64, slot, 0);
                end = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 0);
                let ValueDef::Result(inst, _) = b.func.dfg.value_def(end) else {
                    unreachable!();
                };
                facts.loads.insert(inst);
                let less = b.ins().icmp(IntCC::SignedLessThan, count, p[1]);
                b.ins().brif(less, body, &[], exit, &[]);
                b.switch_to_block(body);
                let next = b.ins().iadd_imm_s(end, 1);
                let update = b.ins().store(MemFlagsData::trusted(), next, p[0], 0);
                facts.stores.insert(update);
                let next = b.ins().iadd_imm_s(count, 1);
                b.ins().stack_store(types::I64, next, slot, 0);
                if escape > 0 {
                    let mut signature = ClifSignature::new(CallConv::SystemV);
                    if escape > 1 {
                        signature.params.push(AbiParam::new(types::I64));
                    }
                    let signature = b.import_signature(signature);
                    let args = if escape > 1 {
                        vec![
                            b.ins()
                                .stack_addr(types::I64, slot, if escape == 3 { 4 } else { 0 }),
                        ]
                    } else {
                        Vec::new()
                    };
                    b.ins().call_indirect(signature, p[2], &args);
                }
                b.ins().jump(header, &[]);
                b.switch_to_block(exit);
                b.ins().return_(&[end]);
                b.seal_all_blocks();
                let isa = cranelift_native::builder()
                    .unwrap()
                    .finish(settings::Flags::new(settings::builder()))
                    .unwrap();
                b.finalize(isa.frontend_config());
                writes = function
                    .layout
                    .blocks()
                    .flat_map(|b| function.layout.block_insts(b))
                    .filter(|i| function.dfg.insts[*i].opcode().can_store())
                    .count();
            }
            run(&mut function, &mut facts, &Default::default());
            assert_eq!(function.dfg.resolve_aliases(end) != end, escape == 0);
            assert_eq!(function.dfg.resolve_aliases(count) != count, escape <= 1);
            assert_eq!(
                function
                    .layout
                    .blocks()
                    .flat_map(|b| function.layout.block_insts(b))
                    .filter(|i| function.dfg.insts[*i].opcode().can_store())
                    .count(),
                writes
            );
            let isa = cranelift_native::builder()
                .unwrap()
                .finish(settings::Flags::new(settings::builder()))
                .unwrap();
            cranelift_codegen::verify_function(&function, isa.as_ref()).unwrap();
        }
    }

    #[test]
    fn indexed_access_observes_storage_changes_across_calls() {
        let source = r#"
import core.list.List
func grow(a: &List<Int>) {
    for i in 0.range(128) { a.push(i) }
    a[0] = 9
}
func peek(a: &List<Int>, i: Int) -> Int { a[i] }
func empty(a: &List<Int>) { a.clear() }
func main() -> Int {
    let a = [3]
    let first = a[0]
    let second = peek(a,0)
    grow(a)
    assert(first == 3 && second == 3 && a[0] == 9 && a[128] == 127)
    END
}
"#;
        let tmp = TemporaryDirectory::create().unwrap();
        for (ending, success) in [("0", true), ("empty(a)\n    a[0]", false)] {
            let c = crate::compile(&source.replace("END", ending)).unwrap();
            let run = |optimize| {
                let exe = tmp
                    .path
                    .join(format!("header-{optimize}{}", std::env::consts::EXE_SUFFIX));
                build_executable(&c, &exe, CompileOptions { optimize }).unwrap();
                Command::new(exe).output().unwrap()
            };
            let baseline = run(false);
            let optimized = run(true);
            assert_eq!(optimized.status.success(), success);
            assert_eq!(optimized.status, baseline.status);
            assert_eq!(optimized.stdout, baseline.stdout);
            assert_eq!(optimized.stderr, baseline.stderr);
        }
    }

    #[test]
    fn effect_aware_cache_distinguishes_metadata_disjoint_writes_and_reentry() {
        use super::super::memory_effects::{Effect, Facts as Effects};
        for case in 0..21 {
            let mut function = Function::new();
            function.signature = ClifSignature::new(CallConv::SystemV);
            function.signature.params = vec![AbiParam::new(types::I64); 3];
            function.signature.returns.push(AbiParam::new(types::I64));
            let mut frontend = FunctionBuilderContext::new();
            let mut facts = Facts::default();
            let mut effects = Effects::default();
            let (first, second);
            {
                let mut b = cranelift_frontend::FunctionBuilder::new(&mut function, &mut frontend);
                let entry = b.create_block();
                b.append_block_params_for_function_params(entry);
                b.switch_to_block(entry);
                let p = b.block_params(entry).to_vec();
                if matches!(case, 17 | 19 | 20) {
                    facts.stable_borrows.insert(p[0], types::I64);
                }
                first = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 0);
                let ValueDef::Result(inst, _) = b.func.dfg.value_def(first) else {
                    unreachable!()
                };
                facts.loads.insert(inst);
                match case {
                    0 | 8 | 10 => {
                        let v = b.ins().atomic_rmw(
                            types::I64,
                            MemFlagsData::trusted(),
                            cranelift_codegen::ir::AtomicRmwOp::Add,
                            p[1],
                            p[2],
                        );
                        let ValueDef::Result(inst, _) = b.func.dfg.value_def(v) else {
                            unreachable!()
                        };
                        if case != 8 {
                            effects.record(inst, Effect::ReferenceCount);
                        }
                    }
                    1 | 6 => {
                        let signature = b.import_signature(ClifSignature::new(CallConv::SystemV));
                        let call = b.ins().call_indirect(signature, p[1], &[]);
                        if case == 1 {
                            effects.record(call, Effect::Observation);
                        }
                    }
                    7 => {
                        b.ins().fence();
                    }
                    11..=20 => {
                        let signature = b.import_signature(ClifSignature::new(CallConv::SystemV));
                        let call = b.ins().call_indirect(signature, p[1], &[]);
                        let mut summary = FunctionSummary::default();
                        match case {
                            12 => summary.mutation = true,
                            13 => summary.failure = true,
                            14 => summary.destruction = true,
                            15 => summary.reentry = true,
                            16 => summary.scheduling = true,
                            17..=20 => {
                                summary.destruction = true;
                                summary.mutation = case == 19;
                                summary.reentry = case == 20;
                            }
                            _ => {}
                        }
                        effects.record(call, Effect::Call(summary));
                    }
                    _ => {
                        let address = if case == 4 { p[1] } else { p[0] };
                        let offset = match case {
                            3 => 4,
                            9 => 0,
                            _ => 8,
                        };
                        let inst = b
                            .ins()
                            .store(MemFlagsData::trusted(), p[2], address, offset);
                        if case != 5 {
                            effects.record(inst, Effect::ValueWrite);
                        }
                    }
                }
                if case == 10 {
                    // A last release can destroy/reenter: metadata on the counter
                    // instruction must never cover its following destructor call.
                    let signature = b.import_signature(ClifSignature::new(CallConv::SystemV));
                    b.ins().call_indirect(signature, p[1], &[]);
                }
                second = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 0);
                let ValueDef::Result(inst, _) = b.func.dfg.value_def(second) else {
                    unreachable!()
                };
                facts.loads.insert(inst);
                b.ins().return_(&[second]);
                b.seal_all_blocks();
                let isa = cranelift_native::builder()
                    .unwrap()
                    .finish(settings::Flags::new(settings::builder()))
                    .unwrap();
                b.finalize(isa.frontend_config());
            }
            run(&mut function, &mut facts, &effects);
            assert_eq!(
                function.dfg.resolve_aliases(first) == function.dfg.resolve_aliases(second),
                case <= 2 || matches!(case, 11 | 13 | 17),
                "case {case}"
            );
        }
    }

    #[test]
    fn cache_preserves_alias_and_call_barriers_but_shares_immutable_header_reads() {
        let mut function = Function::new();
        function.signature = ClifSignature::new(CallConv::SystemV);
        function.signature.params = vec![AbiParam::new(types::I64); 3];
        function.signature.returns.push(AbiParam::new(types::I64));
        let mut frontend = FunctionBuilderContext::new();
        let mut facts = Facts::default();
        let reads;
        let input;
        {
            let mut b = cranelift_frontend::FunctionBuilder::new(&mut function, &mut frontend);
            let entry = b.create_block();
            b.append_block_params_for_function_params(entry);
            b.switch_to_block(entry);
            let p = b.block_params(entry).to_vec();
            input = p[2];
            let mut load = |b: &mut cranelift_frontend::FunctionBuilder<'_>, immutable, offset| {
                let value = b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), p[0], offset);
                let ValueDef::Result(inst, _) = b.func.dfg.value_def(value) else {
                    unreachable!()
                };
                if immutable {
                    facts.immutable.insert(inst);
                } else {
                    facts.loads.insert(inst);
                }
                value
            };
            let first = load(&mut b, false, 0);
            let same = load(&mut b, false, 0);
            let header = load(&mut b, true, 24);
            let signature = b.import_signature(ClifSignature::new(CallConv::SystemV));
            b.ins().call_indirect(signature, p[1], &[]);
            let after_call = load(&mut b, false, 0);
            b.ins().store(MemFlagsData::trusted(), p[2], p[1], 0); // may alias p[0]
            let after_alias = load(&mut b, false, 0);
            let same_header = load(&mut b, true, 24);
            drop(load);
            let store = b.ins().store(MemFlagsData::trusted(), p[2], p[0], 0);
            facts.stores.insert(store);
            let forwarded = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 0);
            let ValueDef::Result(inst, _) = b.func.dfg.value_def(forwarded) else {
                unreachable!()
            };
            facts.loads.insert(inst);
            reads = [
                first,
                same,
                header,
                after_call,
                after_alias,
                same_header,
                forwarded,
            ];
            b.ins().return_(&[forwarded]);
            b.seal_all_blocks();
            let isa = cranelift_native::builder()
                .unwrap()
                .finish(settings::Flags::new(settings::builder()))
                .unwrap();
            b.finalize(isa.frontend_config());
        }
        run(&mut function, &mut facts, &Default::default());
        let resolved = reads.map(|v| function.dfg.resolve_aliases(v));
        assert_eq!(resolved[0], resolved[1]);
        assert_ne!(resolved[0], resolved[3]);
        assert_ne!(resolved[3], resolved[4]);
        assert_eq!(resolved[2], resolved[5]);
        assert_eq!(resolved[6], input);
    }
    #[test]
    fn collection_shape_cache_requires_exact_header_and_call_proofs() {
        use super::super::memory_effects::{CallWrite, Effect, Facts as Effects};
        for case in 0..11 {
            let mut function = Function::new();
            function.signature = ClifSignature::new(CallConv::SystemV);
            function.signature.params = vec![AbiParam::new(types::I64); 2];
            function.signature.returns.push(AbiParam::new(types::I64));
            let mut frontend = FunctionBuilderContext::new();
            let mut facts = Facts::default();
            let mut effects = Effects::default();
            let (first, second);
            {
                let mut b = cranelift_frontend::FunctionBuilder::new(&mut function, &mut frontend);
                let entry = b.create_block();
                b.append_block_params_for_function_params(entry);
                b.switch_to_block(entry);
                let p = b.block_params(entry).to_vec();
                first = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 0);
                let ValueDef::Result(first_inst, _) = b.func.dfg.value_def(first) else {
                    unreachable!()
                };
                facts.loads.insert(first_inst);
                if case != 1 {
                    facts.shape.insert(first_inst);
                }
                let signature = b.import_signature(ClifSignature::new(CallConv::SystemV));
                let call = b.ins().call_indirect(signature, p[1], &[]);
                let mut summary = FunctionSummary::default();
                summary.mutation = true;
                summary.reentry = case == 6;
                summary.destruction = case == 7;
                summary.scheduling = case == 8;
                summary.failure = case == 10;
                if case != 5 {
                    effects.record(call, Effect::Call(summary));
                }
                if case != 9 {
                    let writes = match case {
                        2..=4 => vec![CallWrite {
                            base: if case == 4 { p[1] } else { p[0] },
                            offset: if case == 2 { 0 } else { 8 },
                            bytes: 8,
                        }],
                        _ => vec![],
                    };
                    effects.shape_call_writes.insert(call, writes);
                }
                second = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 0);
                let ValueDef::Result(second_inst, _) = b.func.dfg.value_def(second) else {
                    unreachable!()
                };
                facts.loads.insert(second_inst);
                if case != 1 {
                    facts.shape.insert(second_inst);
                }
                b.ins().return_(&[second]);
                b.seal_all_blocks();
                let isa = cranelift_native::builder()
                    .unwrap()
                    .finish(settings::Flags::new(settings::builder()))
                    .unwrap();
                b.finalize(isa.frontend_config());
            }
            run(&mut function, &mut facts, &effects);
            assert_eq!(
                function.dfg.resolve_aliases(first) == function.dfg.resolve_aliases(second),
                matches!(case, 0 | 3 | 10),
                "case {case}"
            );
        }
    }
}
