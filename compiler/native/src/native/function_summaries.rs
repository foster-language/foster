//! May-effects over the completed physical call graph, including implicit cleanup.
//! Union reaches a least fixed point even for recursive components. Missing bodies
//! and indirect calls are top; a source-level read contract is not a purity proof.
use super::*;
use cranelift_codegen::ir::{ExternalName, Function, Inst, InstructionData, Opcode};

#[cfg(test)]
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum RewriteOrder {
    ReferenceFirst,
    FailureFirst,
    PruneBeforeReferences,
    NoNewMerges,
    NoReclamationReuse,
    NoShapeReuse,
}

#[cfg(test)]
thread_local! {
    static REWRITES: std::cell::Cell<(bool, bool, RewriteOrder)> = const {
        std::cell::Cell::new((true, true, RewriteOrder::NoNewMerges))
    };
}

/// Test-only ablation; the summaries and their pre-rewrite graph are unchanged.
#[cfg(test)]
pub(super) fn with_rewrites<T>(
    references: bool,
    failures: bool,
    order: RewriteOrder,
    action: impl FnOnce() -> T,
) -> T {
    struct Restore((bool, bool, RewriteOrder));
    impl Drop for Restore {
        fn drop(&mut self) {
            REWRITES.set(self.0);
        }
    }
    let _restore = Restore(REWRITES.replace((references, failures, order)));
    action()
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
/// Conservative possibilities across a complete physical body and its callees.
/// A false flag is a proof of absence; a true flag does not predict a particular call.
pub struct FunctionSummary {
    pub mutation: bool,
    pub destruction: bool,
    pub reentry: bool,
    pub failure: bool,
    pub scheduling: bool,
}

impl FunctionSummary {
    pub(super) const UNKNOWN: Self = Self {
        mutation: true,
        destruction: true,
        reentry: true,
        failure: true,
        scheduling: true,
    };

    fn union(self, other: Self) -> Self {
        Self {
            mutation: self.mutation || other.mutation,
            destruction: self.destruction || other.destruction,
            reentry: self.reentry || other.reentry,
            failure: self.failure || other.failure,
            scheduling: self.scheduling || other.scheduling,
        }
    }

    pub(super) fn reference_barrier(self) -> bool {
        self.mutation || self.destruction || self.reentry || self.scheduling
    }

    pub(super) fn failure_barrier(self) -> bool {
        // Reclaiming memory does not change execution failure state. User
        // cleanup, runtime handles and opaque releases contribute their actual
        // transitive effects (or UNKNOWN), independently of destruction.
        self.failure || self.reentry || self.scheduling
    }

    /// Reclamation without language-visible writes, callbacks, failure or scheduling.
    /// This does not authorize reading storage that the call might have freed.
    pub fn only_reclaims_memory(self) -> bool {
        self.destruction && !self.mutation && !self.reentry && !self.failure && !self.scheduling
    }
}

#[derive(Default)]
pub(super) struct Facts {
    pub references: super::reference_cache::Facts,
    pub checks: super::check_elimination::FailureFacts,
    pub memory: super::memory_effects::Facts,
}

impl Facts {
    pub(super) fn retain_live_cfg(&mut self, function: &Function) {
        self.references.retain_live_cfg(function);
        self.memory.retain_live_cfg(function);
        self.checks.observations.retain(|inst, context| {
            function.layout.inst_block(*inst).is_some()
                && super::physical_cfg::live_value(function, *context)
        });
        self.checks.clear.retain(|block, context| {
            function.layout.is_block_inserted(*block)
                && super::physical_cfg::live_value(function, *context)
        });
    }
}

pub(super) fn target(function: &Function, inst: Inst) -> Option<FuncId> {
    let InstructionData::Call { func_ref, .. } = function.dfg.insts[inst] else {
        return None;
    };
    let ExternalName::User(name) = function.dfg.ext_funcs[func_ref].name else {
        return None;
    };
    let name = &function.params.user_named_funcs()[name];
    (name.namespace == 0).then(|| FuncId::from_u32(name.index))
}

// Closed, versioned runtime implementations only. In particular, scheduling,
// host services and callback dispatch remain top, even on a usually inactive path.
fn imported(name: &str) -> FunctionSummary {
    super::memory_effects::runtime_effects(name).summary
}

#[derive(Default)]
struct Node {
    local: FunctionSummary,
    calls: HashSet<FuncId>,
}

fn solve(nodes: &HashMap<FuncId, Node>) -> HashMap<FuncId, FunctionSummary> {
    use std::collections::VecDeque;
    let mut result = nodes
        .iter()
        .map(|(&id, n)| (id, n.local))
        .collect::<HashMap<_, _>>();
    let mut callers = HashMap::<FuncId, Vec<FuncId>>::new();
    for (&id, node) in nodes {
        for callee in &node.calls {
            callers.entry(*callee).or_default().push(id);
        }
    }
    let mut queue = nodes.keys().copied().collect::<VecDeque<_>>();
    let mut queued = nodes.keys().copied().collect::<HashSet<_>>();
    while let Some(id) = queue.pop_front() {
        queued.remove(&id);
        let node = &nodes[&id];
        let summary = node.calls.iter().fold(node.local, |s, callee| {
            s.union(
                result
                    .get(callee)
                    .copied()
                    .unwrap_or(FunctionSummary::UNKNOWN),
            )
        });
        if summary != result[&id] {
            result.insert(id, summary);
            for caller in callers.get(&id).into_iter().flatten() {
                if queued.insert(*caller) {
                    queue.push_back(*caller);
                }
            }
        }
    }
    result
}

pub(super) fn run(module: &mut PhysicalModule) -> Result<(), FosterError> {
    use super::memory_effects::Effect;
    let defined = module
        .functions
        .iter()
        .map(|f| f.id)
        .collect::<HashSet<_>>();
    let callable_targets = module.callable_cleanup.targets(module);
    let has_shapes = module
        .analysis_facts
        .values()
        .any(|f| !f.references.shape.is_empty());
    let mut summary_kinds = Vec::new();
    for ignore_polls in [false, true]
        .into_iter()
        .take(if has_shapes { 2 } else { 1 })
    {
        let mut nodes = HashMap::new();
        for function in &module.functions {
            let mut node = Node::default();
            // Destruction itself is an effect even for a destructor with no user body.
            node.local.destruction = module.destructor_functions.contains(&function.id);
            let facts = module.analysis_facts.get(&function.id);
            for block in function.body.layout.blocks() {
                for inst in function.body.layout.block_insts(block) {
                    if ignore_polls
                        && facts.is_some_and(|f| f.references.poll_calls.contains(&inst))
                    {
                        continue;
                    }
                    let opcode = function.body.dfg.insts[inst].opcode();
                    let effect = facts.and_then(|f| f.memory.effect(inst));
                    let local = match effect {
                        Some(Effect::ReferenceCount | Effect::Observation) => {
                            FunctionSummary::default()
                        }
                        Some(Effect::ValueWrite) => FunctionSummary {
                            mutation: true,
                            ..Default::default()
                        },
                        Some(Effect::Call(s)) => s,
                        None if opcode.is_call() => {
                            if let Some(targets) = facts
                                .and_then(|f| f.memory.callable_releases.get(&inst))
                                .and_then(|layout| callable_targets.get(layout))
                            {
                                node.calls.extend(targets);
                                FunctionSummary::default()
                            } else if let Some(callee) = target(&function.body, inst) {
                                if defined.contains(&callee) {
                                    node.calls.insert(callee);
                                    FunctionSummary::default()
                                } else {
                                    imported(
                                        module
                                            .declarations()
                                            .get_function_decl(callee)
                                            .name
                                            .as_deref()
                                            .unwrap_or(""),
                                    )
                                }
                            } else {
                                FunctionSummary::UNKNOWN
                            }
                        }
                        None if matches!(
                            opcode,
                            Opcode::AtomicLoad
                                | Opcode::AtomicRmw
                                | Opcode::AtomicCas
                                | Opcode::AtomicStore
                                | Opcode::Fence
                        ) =>
                        {
                            FunctionSummary::UNKNOWN
                        }
                        // Unknown addresses may include internal failure state.
                        None if opcode.can_store() => FunctionSummary {
                            mutation: true,
                            failure: true,
                            ..Default::default()
                        },
                        None => FunctionSummary::default(),
                    };
                    node.local = node.local.union(local);
                }
            }
            nodes.insert(function.id, node);
        }
        summary_kinds.push(solve(&nodes));
    }
    let summaries = &summary_kinds[0];
    let guards = if has_shapes {
        module
            .functions
            .iter()
            .filter_map(|f| {
                let state = module.analysis_facts.get(&f.id)?.memory.shared_state?;
                let index = f
                    .body
                    .dfg
                    .block_params(f.body.layout.entry_block()?)
                    .iter()
                    .position(|v| *v == state)?;
                Some((f.id, (index, summary_kinds[1][&f.id])))
            })
            .collect::<HashMap<_, _>>()
    } else {
        HashMap::new()
    };
    // Compute footprints from the same completed, pre-rewrite call graph.
    let writes = super::storage_effects::analyze(module);
    let shape_writes = if has_shapes {
        super::storage_effects::analyze_shapes(module)
    } else {
        HashMap::new()
    };
    let guarded_writes = if has_shapes {
        super::storage_effects::analyze_guarded_shapes(module)
    } else {
        HashMap::new()
    };
    super::shape_variants::prepare(module, &guards, &guarded_writes, summaries)?;
    for function in &mut module.functions {
        function.summary = summaries
            .get(&function.id)
            .copied()
            .unwrap_or(function.summary);
        let Some(facts) = module.analysis_facts.get_mut(&function.id) else {
            continue;
        };
        for block in function.body.layout.blocks() {
            for inst in function.body.layout.block_insts(block) {
                if function.body.dfg.insts[inst].opcode().is_call()
                    && facts.memory.effect(inst).is_none()
                {
                    if let Some(targets) = facts
                        .memory
                        .callable_releases
                        .get(&inst)
                        .and_then(|layout| callable_targets.get(layout))
                    {
                        let summary =
                            targets
                                .iter()
                                .fold(FunctionSummary::default(), |s, callee| {
                                    s.union(
                                        summaries
                                            .get(callee)
                                            .copied()
                                            .unwrap_or(FunctionSummary::UNKNOWN),
                                    )
                                });
                        facts.memory.record(inst, Effect::Call(summary));
                    } else if let Some(callee) = target(&function.body, inst) {
                        let summary = summaries.get(&callee).copied().unwrap_or_else(|| {
                            imported(
                                module
                                    .inner
                                    .declarations()
                                    .get_function_decl(callee)
                                    .name
                                    .as_deref()
                                    .unwrap_or(""),
                            )
                        });
                        facts.memory.record(inst, Effect::Call(summary));
                    }
                }
            }
        }
        super::storage_effects::record(&function.body, &writes, &mut facts.memory);
        super::storage_effects::record_shapes(&function.body, &shape_writes, &mut facts.memory);
        super::storage_effects::record_guarded_shapes(
            &function.body,
            &guarded_writes,
            &guards,
            &mut facts.memory,
        );
        rewrite_function(
            &mut function.body,
            facts,
            module.inner.isa(),
            module.prune_cfg,
        )?;
        cranelift_codegen::verify_function(&function.body, module.inner.isa()).map_err(|e| {
            native_error(format!("invalid physical IR after function summaries: {e}"))
        })?;
    }
    // Summaries are conservative pre-rewrite facts, never refined using facts
    // obtained from the optimization they authorize. No fixed-point optimism.
    Ok(())
}

fn rewrite_function(
    body: &mut Function,
    facts: &mut Facts,
    _isa: &dyn cranelift_codegen::isa::TargetIsa,
    _prune_cfg: bool,
) -> Result<(), FosterError> {
    #[cfg(test)]
    if REWRITES.get() != (true, true, RewriteOrder::NoNewMerges) {
        return diagnostic_rewrites(body, facts, _isa, _prune_cfg);
    }
    // Phi construction and poll repair belong to lowering. Stronger call-graph
    // facts refine load reuse, without expanding loop live ranges a second time.
    super::reference_cache::refine(body, &mut facts.references, &facts.memory);
    super::check_elimination::failures(body, &facts.checks, &facts.memory);
    Ok(())
}

#[cfg(test)]
fn diagnostic_rewrites(
    body: &mut Function,
    facts: &mut Facts,
    isa: &dyn cranelift_codegen::isa::TargetIsa,
    prune_cfg: bool,
) -> Result<(), FosterError> {
    let (references, failures, mut order) = REWRITES.get();
    if order == RewriteOrder::NoShapeReuse {
        facts.memory.shape_call_writes.clear();
        facts.memory.guarded_shape_calls.clear();
        facts.memory.shape_tokens.clear();
        if references {
            super::reference_cache::refine(body, &mut facts.references, &facts.memory);
        }
        if failures {
            super::check_elimination::failures(body, &facts.checks, &facts.memory);
        }
        return Ok(());
    }
    if !prune_cfg {
        order = RewriteOrder::ReferenceFirst;
    }
    if order == RewriteOrder::NoReclamationReuse {
        facts.references.disable_reclamation_reuse = true;
        order = RewriteOrder::ReferenceFirst;
    }
    if references && order == RewriteOrder::ReferenceFirst {
        super::reference_cache::run(body, &mut facts.references, &facts.memory);
    }
    if failures {
        super::check_elimination::failures(body, &facts.checks, &facts.memory);
    }
    if order == RewriteOrder::PruneBeforeReferences {
        let mut context = cranelift_codegen::Context::new();
        context.func = std::mem::replace(body, Function::new());
        super::physical_cfg::run(&mut context, isa)?;
        *body = context.func;
        facts.retain_live_cfg(body);
    }
    if references && order != RewriteOrder::ReferenceFirst {
        super::reference_cache::run(body, &mut facts.references, &facts.memory);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_effect_refinement_reuses_loads_without_adding_cache_phis() {
        for (legacy, opaque) in [(true, false), (false, false), (false, true)] {
            let isa = cranelift_native::builder()
                .unwrap()
                .finish(settings::Flags::new(settings::builder()))
                .unwrap();
            let mut module = PhysicalModule::new(
                ObjectBuilder::new(isa, "late-cache-refinement", default_libcall_names()).unwrap(),
            );
            let mut leaf_signature = module.make_signature();
            leaf_signature.returns.push(AbiParam::new(types::I8));
            let leaf = module
                .declare_function(
                    "leaf",
                    if opaque {
                        Linkage::Import
                    } else {
                        Linkage::Local
                    },
                    &leaf_signature,
                )
                .unwrap();
            if !opaque {
                let mut context = module.make_context();
                context.func.signature = leaf_signature;
                let mut frontend = FunctionBuilderContext::new();
                {
                    let mut b = FunctionBuilder::new(&mut context.func, &mut frontend);
                    let block = b.create_block();
                    b.switch_to_block(block);
                    let unit = b.ins().iconst(types::I8, 0);
                    b.ins().return_(&[unit]);
                    b.seal_all_blocks();
                    b.finish(&mut module, leaf);
                }
                module.plan_function(leaf, &mut context).unwrap();
            }
            let mut signature = module.make_signature();
            signature
                .params
                .extend([AbiParam::new(types::I64), AbiParam::new(types::I8)]);
            signature.returns.push(AbiParam::new(types::I64));
            let caller = module
                .declare_function("caller", Linkage::Local, &signature)
                .unwrap();
            let mut context = module.make_context();
            context.func.signature = signature;
            let mut frontend = FunctionBuilderContext::new();
            let (join, first, second);
            {
                let mut b = FunctionBuilder::new(&mut context.func, &mut frontend);
                let entry = b.create_block();
                let left = b.create_block();
                let right = b.create_block();
                join = b.create_block();
                b.append_block_params_for_function_params(entry);
                b.switch_to_block(entry);
                let p = b.block_params(entry).to_vec();
                b.ins().brif(p[1], left, &[], right, &[]);
                for (block, number) in [(left, 11), (right, 22)] {
                    b.switch_to_block(block);
                    let value = b.ins().iconst(types::I64, number);
                    let store = b.ins().store(MemFlagsData::trusted(), value, p[0], 0);
                    b.reference_facts.stores.insert(store);
                    b.memory_effects
                        .record(store, super::super::memory_effects::Effect::ValueWrite);
                    let target = module.declare_func_in_func(leaf, b.func);
                    b.ins().call(target, &[]);
                    b.ins().jump(join, &[]);
                }
                b.switch_to_block(join);
                first = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 0);
                second = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 0);
                for value in [first, second] {
                    let cranelift_codegen::ir::ValueDef::Result(inst, _) =
                        b.func.dfg.value_def(value)
                    else {
                        unreachable!()
                    };
                    b.reference_facts.loads.insert(inst);
                }
                let sum = b.ins().iadd(first, second);
                b.ins().return_(&[sum]);
                b.seal_all_blocks();
                b.finish(&mut module, caller);
            }
            module.plan_function(caller, &mut context).unwrap();
            if legacy {
                with_rewrites(true, true, RewriteOrder::ReferenceFirst, || {
                    run(&mut module)
                })
                .unwrap();
            } else {
                run(&mut module).unwrap();
            }
            let function = module.functions.iter().find(|f| f.id == caller).unwrap();
            assert_eq!(
                function.body.dfg.block_params(join).len(),
                usize::from(legacy)
            );
            assert_eq!(
                function.body.dfg.resolve_aliases(first),
                function.body.dfg.resolve_aliases(second),
                "adjacent load reuse must remain enabled"
            );
            if !legacy {
                let cranelift_codegen::ir::ValueDef::Result(inst, _) = function
                    .body
                    .dfg
                    .value_def(function.body.dfg.resolve_aliases(first))
                else {
                    unreachable!()
                };
                assert!(
                    matches!(function.body.dfg.insts[inst], InstructionData::Load { .. }),
                    "differing stores or an opaque call still require the join read"
                );
            }
            if opaque {
                assert_eq!(function.summary(), FunctionSummary::UNKNOWN);
            } else {
                assert_eq!(
                    module
                        .functions
                        .iter()
                        .find(|f| f.id == leaf)
                        .unwrap()
                        .summary(),
                    FunctionSummary::default()
                );
            }
        }
    }

    #[test]
    fn summaries_propagate_each_effect_through_cycles_diamonds_and_unknown_edges() {
        for bit in 0..5 {
            let ids = (0..6).map(FuncId::from_u32).collect::<Vec<_>>();
            let mut nodes = ids
                .iter()
                .map(|&id| (id, Node::default()))
                .collect::<HashMap<_, _>>();
            let mut leaf = FunctionSummary::default();
            match bit {
                0 => leaf.mutation = true,
                1 => leaf.destruction = true,
                2 => leaf.reentry = true,
                3 => leaf.failure = true,
                4 => leaf.scheduling = true,
                _ => unreachable!(),
            }
            nodes
                .get_mut(&ids[0])
                .unwrap()
                .calls
                .extend([ids[1], ids[2]]);
            nodes.get_mut(&ids[1]).unwrap().calls.insert(ids[3]);
            nodes.get_mut(&ids[2]).unwrap().calls.insert(ids[3]);
            nodes
                .get_mut(&ids[3])
                .unwrap()
                .calls
                .extend([ids[1], ids[4]]);
            nodes.get_mut(&ids[4]).unwrap().local = leaf;
            nodes.get_mut(&ids[5]).unwrap().calls.insert(ids[5]);
            let result = solve(&nodes);
            for id in &ids[..5] {
                assert_eq!(result[id], leaf);
            }
            assert_eq!(
                result[&ids[5]],
                FunctionSummary::default(),
                "a cycle alone creates no effect"
            );
            nodes
                .get_mut(&ids[4])
                .unwrap()
                .calls
                .insert(FuncId::from_u32(99));
            let result = solve(&nodes);
            for id in &ids[..5] {
                assert_eq!(result[id], FunctionSummary::UNKNOWN);
            }
        }
        direct_pure_chain_reuses_reference_load();
    }

    fn direct_pure_chain_reuses_reference_load() {
        let isa = cranelift_native::builder()
            .unwrap()
            .finish(settings::Flags::new(settings::builder()))
            .unwrap();
        let mut module = PhysicalModule::new(
            ObjectBuilder::new(isa, "summary-chain", default_libcall_names()).unwrap(),
        );
        let mut signature = module.make_signature();
        signature.params.push(AbiParam::new(types::I64));
        signature.returns.push(AbiParam::new(types::I64));
        let ids = ["leaf", "middle", "caller"].map(|name| {
            module
                .declare_function(name, Linkage::Local, &signature)
                .unwrap()
        });
        let mut reads = None;
        for (index, id) in ids.into_iter().enumerate() {
            let mut context = module.make_context();
            context.func.signature = signature.clone();
            let mut frontend = FunctionBuilderContext::new();
            {
                let mut b = FunctionBuilder::new(&mut context.func, &mut frontend);
                let entry = b.create_block();
                b.append_block_params_for_function_params(entry);
                b.switch_to_block(entry);
                let pointer = b.block_params(entry)[0];
                let first = b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), pointer, 0);
                let cranelift_codegen::ir::ValueDef::Result(inst, _) = b.func.dfg.value_def(first)
                else {
                    unreachable!()
                };
                b.reference_facts.loads.insert(inst);
                if index > 0 {
                    let target = module.declare_func_in_func(ids[index - 1], b.func);
                    b.ins().call(target, &[pointer]);
                }
                let second = b
                    .ins()
                    .load(types::I64, MemFlagsData::trusted(), pointer, 0);
                let cranelift_codegen::ir::ValueDef::Result(inst, _) = b.func.dfg.value_def(second)
                else {
                    unreachable!()
                };
                b.reference_facts.loads.insert(inst);
                if index == 2 {
                    reads = Some((first, second));
                }
                b.ins().return_(&[second]);
                b.seal_all_blocks();
                b.finish(&mut module, id);
            }
            module.plan_function(id, &mut context).unwrap();
        }
        let (first, second) = reads.unwrap();
        let body = &module
            .functions
            .iter()
            .find(|f| f.id == ids[2])
            .unwrap()
            .body;
        assert_ne!(
            body.dfg.resolve_aliases(first),
            body.dfg.resolve_aliases(second),
            "local analysis must respect the unclassified call"
        );
        run(&mut module).unwrap();
        let caller = module.functions.iter().find(|f| f.id == ids[2]).unwrap();
        assert_eq!(caller.summary(), FunctionSummary::default());
        assert_eq!(
            caller.body.dfg.resolve_aliases(first),
            caller.body.dfg.resolve_aliases(second),
            "the transitive pure summary must enable cross-call caching"
        );
    }

    #[test]
    fn physical_summaries_include_cleanup_and_keep_unknown_callbacks_conservative() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/native_function_summaries.fos"
        ))
        .unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let prepared = prepare_with_options(&compilation, options).unwrap();
            let physical = super::super::physical::lower(&prepared, options).unwrap();
            let mut getter = false;
            let mut drops = 0;
            let mut reclamation = 0;
            let mut opaque = 0;
            for function in physical.functions() {
                let name = physical
                    .module
                    .declarations()
                    .get_function_decl(function.id())
                    .name
                    .as_deref()
                    .unwrap_or("");
                if name == "foster_native_bytes_data" {
                    assert_eq!(function.summary(), FunctionSummary::default());
                    getter = true;
                }
                if name.starts_with("foster_drop_") {
                    assert!(function.summary().destruction);
                    drops += 1;
                    if function.summary().only_reclaims_memory() {
                        assert!(!function.summary().failure_barrier());
                        reclamation += 1;
                    }
                }
                let has_indirect = function.body.layout.blocks().any(|b| {
                    function.body.layout.block_insts(b).any(|i| {
                        matches!(
                            function.body.dfg.insts[i],
                            InstructionData::CallIndirect { .. }
                        )
                    })
                });
                if has_indirect {
                    if function.summary() == FunctionSummary::UNKNOWN {
                        opaque += 1;
                    } else {
                        assert!(name.starts_with("foster_drop_"));
                        assert!(function.summary().only_reclaims_memory());
                    }
                }
            }
            assert!(getter && drops > 0 && opaque > 0 && reclamation > 0);
        }
    }
}
