//! Private unit-mutator variants return whether entry polling may have run user code.
//! Callers consume this token internally and canonicalize the source unit result
//! to zero. Public entry points and ordinary function/callable ABIs are unchanged.
use super::*;
use cranelift_codegen::{
    cursor::{Cursor, FuncCursor},
    dominator_tree::DominatorTree,
    flowgraph::ControlFlowGraph,
    ir::Opcode,
};

pub(super) fn prepare(
    module: &mut PhysicalModule,
    guards: &HashMap<FuncId, (usize, FunctionSummary)>,
    writes: &HashMap<FuncId, super::storage_effects::Writes>,
    summaries: &HashMap<FuncId, FunctionSummary>,
) -> Result<(), FosterError> {
    let defined = module
        .functions
        .iter()
        .map(|f| f.id)
        .collect::<HashSet<_>>();
    let mut candidates = BTreeSet::new();
    for function in &module.functions {
        let Some(facts) = module.analysis_facts.get(&function.id) else {
            continue;
        };
        if facts.references.shape.is_empty() {
            continue;
        }
        for block in function.body.layout.blocks() {
            for inst in function.body.layout.block_insts(block) {
                if let Some(target) = super::function_summaries::target(&function.body, inst) {
                    if guards
                        .get(&target)
                        .is_some_and(|(_, s)| !s.destruction && !s.reentry && !s.scheduling)
                        && writes.get(&target).is_some_and(|w| w.known())
                        && module
                            .analysis_facts
                            .get(&target)
                            .is_some_and(|f| f.memory.unit_result)
                    {
                        candidates.insert(target);
                    }
                }
            }
        }
    }
    let mut variants = HashMap::new();
    for target in candidates {
        if variants.len() == 4 {
            break;
        }
        let original = module.functions.iter().find(|f| f.id == target).unwrap();
        let facts = &module.analysis_facts[&target];
        let Some(poll) = facts.references.polls.first() else {
            continue;
        };
        let mut body = original.body.clone();
        // Leaf variants avoid recursive slow-path frame growth and keep their
        // polling contract local and bounded.
        if body
            .layout
            .blocks()
            .flat_map(|b| body.layout.block_insts(b))
            .any(|inst| {
                super::function_summaries::target(&body, inst)
                    .is_some_and(|id| defined.contains(&id))
            })
        {
            continue;
        }
        if body
            .layout
            .blocks()
            .map(|b| body.layout.block_insts(b).count())
            .sum::<usize>()
            > 256
        {
            continue;
        }
        if !once(&body, poll.join) {
            continue;
        }
        let cfg = ControlFlowGraph::with_function(&body);
        let dom = DominatorTree::with_function(&body, &cfg);
        // Exactly the first poll may precede this join. Later polls must be
        // dominated by it; a clear entry cannot gain scheduling flags through
        // any other operation in the verified guarded effect summary.
        let earlier = facts
            .references
            .poll_calls
            .iter()
            .filter(|inst| !dom.dominates(poll.join, **inst, &body.layout))
            .collect::<Vec<_>>();
        if earlier.len() != 1 || !dom.dominates(*earlier[0], poll.resumed, &body.layout) {
            continue;
        }
        let schedule = *earlier[0];
        if !private_prefix(&body, facts, schedule, poll.join) {
            continue;
        }
        let entry = body.layout.entry_block().unwrap();
        let arguments = body.dfg.block_params(entry).to_vec();
        let original_ref = module.declare_func_in_func(target, &mut body);
        let block = body.layout.inst_block(schedule).unwrap();
        let mut tail = Some(schedule);
        while let Some(inst) = tail {
            tail = body.layout.next_inst(inst);
            body.layout.remove_inst(inst);
        }
        let mut cursor = FuncCursor::new(&mut body).at_bottom(block);
        cursor.ins().call(original_ref, &arguments);
        let resumed = cursor.ins().iconst(types::I8, 1);
        cursor.ins().return_(&[resumed]);
        let signature = body.signature.clone();
        let id = module
            .declare_function(
                &format!("foster_shape_body_{}", target.as_u32()),
                Linkage::Local,
                &signature,
            )
            .map_err(|e| native_error(e.to_string()))?;
        let mut context = module.make_context();
        context.func = body;
        // The delegated slow path makes the original resumed blocks dead.
        super::physical_cfg::run(&mut context, module.inner.isa())?;
        module.plan_function(id, &mut context)?;
        module.functions.last_mut().unwrap().summary = summaries[&target];
        variants.insert(target, id);
    }
    // Import variants without changing any calls yet. Only a profitable,
    // verified checked-index site is allowed to select the private protocol.
    let count = module.functions.len();
    for index in 0..count {
        let id = module.functions[index].id;
        if !module
            .analysis_facts
            .get(&id)
            .is_some_and(|f| !f.references.shape.is_empty())
        {
            continue;
        }
        let calls = {
            let body = &module.functions[index].body;
            body.layout
                .blocks()
                .flat_map(|b| body.layout.block_insts(b))
                .filter_map(|inst| {
                    let target = super::function_summaries::target(body, inst)?;
                    variants.get(&target).map(|variant| (inst, *variant))
                })
                .collect::<Vec<_>>()
        };
        let mut body = std::mem::replace(
            &mut module.functions[index].body,
            cranelift_codegen::ir::Function::new(),
        );
        for (inst, target) in calls {
            let reference = module.declare_func_in_func(target, &mut body);
            module
                .analysis_facts
                .get_mut(&id)
                .unwrap()
                .memory
                .shape_tokens
                .insert(inst, reference);
        }
        module.functions[index].body = body;
    }
    Ok(())
}

// A loop may revisit the first poll after a callback clears its own probe.
// Such a function must not return a token for only the last iteration.
fn once(body: &cranelift_codegen::ir::Function, join: ClifBlock) -> bool {
    let mut pending = vec![join];
    let mut seen = HashSet::new();
    while let Some(block) = pending.pop() {
        if !seen.insert(block) {
            continue;
        }
        for inst in body.layout.block_insts(block) {
            for edge in body.dfg.insts[inst]
                .branch_destination(&body.dfg.jump_tables, &body.dfg.exception_tables)
            {
                let target = edge.block(&body.dfg.value_lists);
                if target == join {
                    return false;
                }
                pending.push(target);
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn collection_shape_poll_token_rejects_revisited_entry_joins() {
        let mut body = cranelift_codegen::ir::Function::new();
        let join = body.dfg.make_block();
        let tail = body.dfg.make_block();
        body.layout.append_block(join);
        body.layout.append_block(tail);
        FuncCursor::new(&mut body)
            .at_bottom(join)
            .ins()
            .jump(tail, &[]);
        let end = FuncCursor::new(&mut body)
            .at_bottom(tail)
            .ins()
            .return_(&[]);
        assert!(once(&body, join));
        body.layout.remove_inst(end);
        FuncCursor::new(&mut body)
            .at_bottom(tail)
            .ins()
            .jump(join, &[]);
        assert!(!once(&body, join));
    }
}

// Only ABI-local setup may be repeated by the delegated slow invocation.
fn private_prefix(
    body: &cranelift_codegen::ir::Function,
    facts: &super::function_summaries::Facts,
    schedule: cranelift_codegen::ir::Inst,
    join: ClifBlock,
) -> bool {
    let frames = super::storage_effects::frame_writes(body);
    let mut pending = vec![body.layout.entry_block().unwrap()];
    let mut seen = HashSet::new();
    while let Some(block) = pending.pop() {
        if block == join || !seen.insert(block) {
            continue;
        }
        for inst in body.layout.block_insts(block) {
            if inst == schedule {
                break;
            }
            let op = body.dfg.insts[inst].opcode();
            if op.is_call()
                || (op.can_store() && !frames.contains(&inst))
                || matches!(op, Opcode::AtomicLoad | Opcode::Fence)
                || matches!(
                    facts.memory.effect(inst),
                    Some(super::memory_effects::Effect::ReferenceCount)
                )
            {
                return false;
            }
            for edge in body.dfg.insts[inst]
                .branch_destination(&body.dfg.jump_tables, &body.dfg.exception_tables)
            {
                pending.push(edge.block(&body.dfg.value_lists));
            }
        }
    }
    true
}
