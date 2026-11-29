//! Checked-index shape reuse across small, direct unit-mutator calls.
//! A private callee variant reports whether its entry poll took the resumed
//! path. Its verified non-poll effects cannot enable reentry or scheduling.
//! A clear result reuses the prior header and bounds proof; otherwise the
//! original loads and bounds check execute at their original sites. No load
//! is introduced on a failure path. Source-level unit results remain zero.
use super::*;
use cranelift_codegen::cursor::{Cursor, FuncCursor};

pub(super) fn run(
    function: &mut Function,
    facts: &mut Facts,
    effects: &super::super::memory_effects::Facts,
) {
    if facts.shape.is_empty() || effects.shape_tokens.is_empty() {
        return;
    }
    let Some(available) = available(function, facts, effects) else {
        return;
    };
    let canonical = |v| available.canonical[&function.dfg.resolve_aliases(v)];
    let mut shapes = HashSet::new();
    let mut headers = HashSet::new();
    for inst in &facts.shape {
        if function.layout.inst_block(*inst).is_none() {
            continue;
        }
        let InstructionData::Load { arg, offset, .. } = function.dfg.insts[*inst] else {
            continue;
        };
        let slot = Slot {
            base: canonical(arg),
            offset: offset.into(),
            ty: function.dfg.value_type(function.dfg.first_result(*inst)),
            immutable: false,
        };
        shapes.insert(slot);
        if !facts.handles.contains(inst) {
            headers.insert(slot);
        }
    }
    let mut incoming = HashMap::<ClifBlock, usize>::new();
    for block in function.layout.blocks() {
        for inst in function.layout.block_insts(block) {
            for edge in function.dfg.insts[inst]
                .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables)
            {
                *incoming
                    .entry(edge.block(&function.dfg.value_lists))
                    .or_default() += 1;
            }
        }
    }
    let frame_writes = super::super::storage_effects::frame_writes(function);
    let cfg = ControlFlowGraph::with_function(function);
    let dom = DominatorTree::with_function(function, &cfg);
    let mut plans = Vec::new();
    let mut claimed = HashSet::new();
    let calls = function
        .layout
        .blocks()
        .flat_map(|b| function.layout.block_insts(b))
        .filter(|i| effects.shape_tokens.contains_key(i))
        .collect::<Vec<_>>();
    for call in calls {
        if plans.len() >= 4 {
            break;
        }
        let Some(cache) = available.before_calls.get(&call) else {
            continue;
        };
        let mut cache = cache.clone();
        cache.retain(|slot, value| {
            shapes.contains(slot)
                && effects.guarded_shape_disjoint(
                    function,
                    call,
                    slot.base,
                    slot.offset,
                    slot.ty,
                    canonical,
                )
                && match function.dfg.value_def(*value) {
                    ValueDef::Result(def, _) => dom.dominates(def, call, &function.layout),
                    ValueDef::Param(block, _) => dom.dominates(block, call, &function.layout),
                    _ => false,
                }
        });
        if cache.is_empty() {
            continue;
        }
        let Some(next) = function.layout.next_inst(call) else {
            continue;
        };
        let block = function.layout.inst_block(call).unwrap();
        let mut pending = vec![(block, next, cache, HashMap::<ClifValue, ClifValue>::new())];
        let mut visited = HashSet::new();
        let mut budget = 128usize;
        let mut candidates = Vec::new();
        while let Some((block, start, mut cache, mut aliases)) = pending.pop() {
            if !visited.insert(block) || visited.len() > 16 {
                continue;
            }
            let root = |v, aliases: &HashMap<ClifValue, ClifValue>| {
                let v = canonical(v);
                aliases.get(&v).copied().unwrap_or(v)
            };
            let mut cursor = Some(start);
            while let Some(inst) = cursor {
                if budget == 0 || candidates.len() == 8 {
                    break;
                }
                budget -= 1;
                if facts.shape.contains(&inst) {
                    if let InstructionData::Load { arg, offset, .. } = function.dfg.insts[inst] {
                        let value = function.dfg.first_result(inst);
                        let slot = Slot {
                            base: root(arg, &aliases),
                            offset: offset.into(),
                            ty: function.dfg.value_type(value),
                            immutable: false,
                        };
                        if let Some(old) = cache.get(&slot) {
                            if !claimed.contains(&inst) {
                                candidates.push((inst, *old));
                            }
                            aliases.insert(canonical(value), canonical(*old));
                        }
                    }
                }
                match effects.effect(inst) {
                    Some(
                        super::super::memory_effects::Effect::ReferenceCount
                        | super::super::memory_effects::Effect::Observation,
                    ) => {}
                    Some(super::super::memory_effects::Effect::Call(summary))
                        if !summary.reference_barrier() => {}
                    _ if super::super::memory_effects::unknown_barrier(function, inst) => {
                        if function.dfg.insts[inst].opcode().is_call() {
                            break;
                        }
                        cache.retain(|slot, _| {
                            effects.element_writes.contains(&inst)
                                || (headers.contains(slot) && frame_writes.contains(&inst))
                                || super::super::memory_effects::disjoint_write(
                                    function,
                                    inst,
                                    slot.base,
                                    slot.offset,
                                    slot.ty,
                                    |v| root(v, &aliases),
                                )
                        });
                    }
                    _ => {}
                }
                if cache.is_empty() {
                    break;
                }
                for edge in function.dfg.insts[inst]
                    .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables)
                {
                    let target = edge.block(&function.dfg.value_lists);
                    if incoming.get(&target) != Some(&1) {
                        continue;
                    }
                    let mut mapped = aliases.clone();
                    let mut valid = true;
                    for (parameter, argument) in function
                        .dfg
                        .block_params(target)
                        .iter()
                        .zip(edge.args(&function.dfg.value_lists))
                    {
                        if let Some(value) = argument.as_value() {
                            mapped.insert(canonical(*parameter), root(value, &aliases));
                        } else {
                            valid = false;
                        }
                    }
                    if valid && let Some(first) = function.layout.first_inst(target) {
                        pending.push((target, first, cache.clone(), mapped));
                    }
                }
                cursor = function.layout.next_inst(inst);
            }
        }
        // A site is selected only if it also removes a proven bounds check.
        if !candidates.is_empty() {
            claimed.extend(candidates.iter().map(|(inst, _)| *inst));
            plans.push((call, candidates));
        }
    }
    for (call, candidates) in plans {
        // Only guard checked-index sites: the clear path saves a header load
        // and an already-proven bounds check, using the existing callee poll.
        for candidate in &candidates {
            if checked_index(
                function,
                facts,
                effects,
                call,
                std::slice::from_ref(candidate),
                &available.replacements,
                &available.canonical,
            ) {
                break;
            }
        }
    }
}

fn equal_index(function: &Function, a: ClifValue, b: ClifValue) -> bool {
    let a = function.dfg.resolve_aliases(a);
    let b = function.dfg.resolve_aliases(b);
    if a == b {
        return true;
    }
    match (function.dfg.value_def(a), function.dfg.value_def(b)) {
        (ValueDef::Result(ai, _), ValueDef::Result(bi, _)) => {
            match (function.dfg.insts[ai], function.dfg.insts[bi]) {
                (
                    InstructionData::UnaryImm {
                        opcode: aop,
                        imm: av,
                    },
                    InstructionData::UnaryImm {
                        opcode: bop,
                        imm: bv,
                    },
                ) => {
                    aop == cranelift_codegen::ir::Opcode::Iconst
                        && bop == aop
                        && av == bv
                        && function.dfg.value_type(a) == function.dfg.value_type(b)
                }
                _ => false,
            }
        }
        _ => false,
    }
}

fn checked_index(
    function: &mut Function,
    facts: &mut Facts,
    effects: &super::super::memory_effects::Facts,
    call: Inst,
    pair: &[(Inst, ClifValue)],
    replacements: &HashMap<Inst, ClifValue>,
    roots: &HashMap<ClifValue, ClifValue>,
) -> bool {
    let Some(&variant) = effects.shape_tokens.get(&call) else {
        return false;
    };
    if !matches!(function.dfg.insts[call], InstructionData::Call { .. }) {
        return false;
    }
    let (length, old_length) = pair[0];
    if facts.handles.contains(&length) {
        return false;
    }
    let Some(compare) = function.layout.next_inst(length) else {
        return false;
    };
    let InstructionData::IntCompare {
        cond: IntCC::UnsignedGreaterThanOrEqual,
        args,
        ..
    } = function.dfg.insts[compare]
    else {
        return false;
    };
    let count = function.dfg.first_result(length);
    if function.dfg.resolve_aliases(args[1]) != count {
        return false;
    }
    let index = args[0];
    let Some(branch) = function.layout.next_inst(compare) else {
        return false;
    };
    if function.layout.next_inst(branch).is_some() {
        return false;
    }
    let InstructionData::Brif { arg, blocks, .. } = function.dfg.insts[branch] else {
        return false;
    };
    if function.dfg.resolve_aliases(arg) != function.dfg.first_result(compare) {
        return false;
    }
    let success = blocks[1].block(&function.dfg.value_lists);
    let failure = blocks[0].block(&function.dfg.value_lists);
    if failure == success {
        return false;
    }
    let success_args = blocks[1]
        .args(&function.dfg.value_lists)
        .collect::<Vec<_>>();
    let cfg = ControlFlowGraph::with_function(function);
    let dom = DominatorTree::with_function(function, &cfg);
    let private_failure =
        Some(failure) != function.layout.entry_block() && cfg.pred_iter(failure).count() == 1;
    let old_dominates = match function
        .dfg
        .value_def(function.dfg.resolve_aliases(old_length))
    {
        ValueDef::Result(def, _) => dom.dominates(def, call, &function.layout),
        ValueDef::Param(block, _) => dom.dominates(block, call, &function.layout),
        _ => false,
    };
    if !old_dominates {
        return false;
    }
    // Do not extend the cached length's register lifetime across a call. On
    // hot loops, the resulting spill can cost more than the eliminated load.
    let mut already_live = false;
    for block in function.layout.blocks() {
        for inst in function.layout.block_insts(block) {
            if inst == call || !dom.dominates(call, inst, &function.layout) {
                continue;
            }
            let matches = |mut v| {
                // The cache has already proved repeated pre-call header loads
                // equal, but normal load replacement runs after this pass.
                for _ in 0..16 {
                    v = function.dfg.resolve_aliases(v);
                    if v == function.dfg.resolve_aliases(old_length) {
                        return true;
                    }
                    let ValueDef::Result(def, _) = function.dfg.value_def(v) else {
                        break;
                    };
                    let Some(next) = replacements.get(&def) else {
                        break;
                    };
                    v = *next;
                }
                false
            };
            already_live |= function.dfg.inst_args(inst).iter().any(|v| matches(*v));
            for edge in function.dfg.insts[inst]
                .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables)
            {
                already_live |= edge
                    .args(&function.dfg.value_lists)
                    .any(|arg| arg.as_value().is_some_and(matches));
            }
        }
    }
    // A range-only fast edge needs no length phi when the slow load is used
    // only by this comparison and its private cold error message. The latter
    // remains dominated by the slow load. Keep spill avoidance for live lengths.
    let range_only = !already_live
        && super::index_ranges::enabled()
        && function
            .layout
            .blocks()
            .flat_map(|b| function.layout.block_insts(b))
            .all(|inst| {
                inst == compare
                    || (private_failure && function.layout.inst_block(inst) == Some(failure))
                    || !function
                        .dfg
                        .inst_values(inst)
                        .any(|v| function.dfg.resolve_aliases(v) == count)
            })
        && ![&facts.seeds, &facts.verified_seeds].iter().any(|caches| {
            caches.values().any(|cache| {
                cache
                    .values()
                    .any(|v| function.dfg.resolve_aliases(*v) == count)
            })
        });
    if !already_live && !range_only {
        return false;
    }
    let mut ranges = None;
    let mut range_attempts = 0;
    let mut prior_bounds = false;
    'bounds: for block in function.layout.blocks() {
        for inst in function.layout.block_insts(block) {
            let InstructionData::IntCompare {
                cond: IntCC::UnsignedGreaterThanOrEqual,
                args,
                ..
            } = function.dfg.insts[inst]
            else {
                continue;
            };
            if function.dfg.resolve_aliases(args[1]) != function.dfg.resolve_aliases(old_length) {
                continue;
            }
            let Some(test) = function.layout.next_inst(inst) else {
                continue;
            };
            let InstructionData::Brif { arg, blocks, .. } = function.dfg.insts[test] else {
                continue;
            };
            if function.dfg.resolve_aliases(arg) == function.dfg.first_result(inst)
                && dom.dominates(inst, call, &function.layout)
                && Some(blocks[1].block(&function.dfg.value_lists)) != function.layout.entry_block()
                && blocks[0].block(&function.dfg.value_lists)
                    != blocks[1].block(&function.dfg.value_lists)
                && dom.dominates(
                    blocks[1].block(&function.dfg.value_lists),
                    call,
                    &function.layout,
                )
            {
                let same = equal_index(function, args[0], index);
                let contained = if !same && super::index_ranges::enabled() && range_attempts < 16 {
                    range_attempts += 1;
                    ranges
                        .get_or_insert_with(|| {
                            super::index_ranges::Proofs::new(function, &dom, call, roots)
                        })
                        .contains(function, index, args[0], roots)
                } else {
                    false
                };
                prior_bounds |= same || contained;
                if prior_bounds {
                    break 'bounds;
                }
            }
        }
    }
    if !prior_bounds {
        return false;
    }
    let all = function
        .layout
        .blocks()
        .flat_map(|b| function.layout.block_insts(b))
        .collect::<Vec<_>>();
    // Do not introduce a new predecessor if a group definition escapes through
    // an unstructured join. Ordinary block-argument edges remain supported.
    let boundary = function.layout.inst_block(length).unwrap();
    if boundary == success {
        return false;
    }
    let mut reachable = HashSet::new();
    let mut pending = vec![success];
    while let Some(block) = pending.pop() {
        // Returning to the definition block starts a new loop iteration; the
        // original slow load or the verified fast phi defines that iteration.
        if block == boundary {
            continue;
        }
        if !reachable.insert(block) {
            continue;
        }
        if reachable.len() > 256 {
            return false;
        }
        for inst in function.layout.block_insts(block) {
            for edge in function.dfg.insts[inst]
                .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables)
            {
                pending.push(edge.block(&function.dfg.value_lists));
            }
        }
    }
    let old = if range_only { Vec::new() } else { vec![count] };
    let aliases = function
        .dfg
        .values()
        .filter_map(|v| {
            old.iter()
                .position(|o| function.dfg.resolve_aliases(v) == *o)
                .map(|i| (v, i))
        })
        .collect::<HashMap<_, _>>();
    let mut invalid = false;
    let comparison = function.dfg.first_result(compare);
    for &inst in &all {
        let block = function.layout.inst_block(inst).unwrap();
        let outside =
            reachable.contains(&block) && !dom.dominates(success, block, &function.layout);
        function.dfg.map_inst_values(inst, |v| {
            if outside && aliases.contains_key(&v) {
                invalid = true;
            }
            if v == comparison && inst != branch {
                invalid = true;
            }
            v
        });
    }
    for caches in [&facts.seeds, &facts.verified_seeds] {
        for (block, cache) in caches {
            if reachable.contains(block)
                && !dom.dominates(success, *block, &function.layout)
                && cache.values().any(|v| aliases.contains_key(v))
            {
                invalid = true;
            }
        }
    }
    if invalid {
        return false;
    }
    let dominated = all
        .iter()
        .copied()
        .filter(|inst| {
            dom.dominates(
                success,
                function.layout.inst_block(*inst).unwrap(),
                &function.layout,
            )
        })
        .collect::<Vec<_>>();
    let token = function.dfg.first_result(call);
    let unit_aliases = function
        .dfg
        .values()
        .filter(|v| function.dfg.resolve_aliases(*v) == token)
        .collect::<HashSet<_>>();
    let zero = FuncCursor::new(function)
        .at_inst(call)
        .ins()
        .iconst(types::I8, 0);
    for &inst in &all {
        function
            .dfg
            .map_inst_values(inst, |v| if unit_aliases.contains(&v) { zero } else { v });
    }
    for caches in [&mut facts.seeds, &mut facts.verified_seeds] {
        for cache in caches.values_mut() {
            for value in cache.values_mut() {
                if unit_aliases.contains(value) {
                    *value = zero;
                }
            }
        }
    }
    let InstructionData::Call { func_ref, .. } = &mut function.dfg.insts[call] else {
        unreachable!()
    };
    *func_ref = variant;
    let before = function.layout.inst_block(length).unwrap();
    let slow = function.dfg.make_block();
    function.layout.split_block(slow, length);
    let merged = old
        .iter()
        .map(|&v| {
            let ty = function.dfg.value_type(v);
            function.dfg.append_block_param(success, ty)
        })
        .collect::<Vec<_>>();
    let dfg = &mut function.dfg;
    for &inst in &all {
        for edge in
            dfg.insts[inst].branch_destination_mut(&mut dfg.jump_tables, &mut dfg.exception_tables)
        {
            if edge.block(&dfg.value_lists) == success {
                for &value in &old {
                    edge.append_argument(value, &mut dfg.value_lists);
                }
            }
        }
    }
    for inst in dominated {
        function
            .dfg
            .map_inst_values(inst, |v| aliases.get(&v).map_or(v, |i| merged[*i]));
    }
    let cached = if range_only {
        Vec::new()
    } else {
        vec![old_length]
    };
    let mut arguments = success_args
        .into_iter()
        .map(|a| a.map_value(|v| aliases.get(&v).map_or(v, |i| cached[*i])))
        .collect::<Vec<_>>();
    arguments.extend(
        cached
            .iter()
            .copied()
            .map(cranelift_codegen::ir::BlockArg::from),
    );
    let mut cursor = FuncCursor::new(function);
    cursor.goto_bottom(before);
    cursor.ins().brif(token, slow, &[], success, &arguments);
    let mut seeds = Cache::new();
    for ((inst, _), &value) in pair.iter().zip(&merged) {
        let InstructionData::Load { arg, offset, .. } = cursor.func.dfg.insts[*inst] else {
            unreachable!()
        };
        let base = aliases.get(&arg).map_or(arg, |i| merged[*i]);
        seeds.insert(
            Slot {
                base,
                offset: offset.into(),
                ty: cursor.func.dfg.value_type(value),
                immutable: false,
            },
            value,
        );
    }
    facts
        .verified_seeds
        .entry(success)
        .or_default()
        .extend(seeds);
    true
}
