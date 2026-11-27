//! Bounded write footprints over the completed physical call graph. Parameter
//! numbers are addresses, not disjointness promises: actual arguments may alias.
//! Unknown origins, callbacks, pointer-loaded addresses and overflowing recursive
//! offsets become top. No source read annotation is treated as a purity proof.
use super::*;
use cranelift_codegen::ir::{Function, InstructionData, Opcode, ValueDef};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Write {
    parameter: usize,
    offset: i64,
    bytes: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct Writes {
    unknown: bool,
    writes: BTreeSet<Write>,
}

impl Writes {
    pub(super) fn known(&self) -> bool {
        !self.unknown
    }
    fn insert(&mut self, write: Write) {
        if self.unknown {
            return;
        }
        self.writes.insert(write);
        if self.writes.len() > 64 {
            self.top()
        }
    }

    fn top(&mut self) {
        self.unknown = true;
        self.writes.clear();
    }

    fn add(&mut self, origin: Option<Origin>, offset: i64, bytes: u32) {
        match origin {
            Some(Origin {
                root: Root::Parameter(parameter),
                offset: base,
            }) => {
                if let Some(offset) = base.checked_add(offset) {
                    self.insert(Write {
                        parameter,
                        offset,
                        bytes,
                    });
                } else {
                    self.top()
                }
            }
            // The callee's frame is distinct from all caller storage. Storing a
            // pointer in it does not prove anything about the pointer's target.
            Some(Origin {
                root: Root::Frame(capacity),
                offset: base,
            }) => {
                // Locality alone does not justify arbitrary pointer arithmetic.
                // Every substituted write must stay inside its actual frame slot.
                if !within_frame(capacity, base, offset, bytes) {
                    self.top()
                }
            }
            None => self.top(),
        }
    }
}

fn within_frame(capacity: u32, base: i64, offset: i64, bytes: u32) -> bool {
    base.checked_add(offset)
        .filter(|start| *start >= 0)
        .and_then(|start| start.checked_add(i64::from(bytes)))
        .is_some_and(|end| end <= i64::from(capacity))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Root {
    Parameter(usize),
    Frame(u32),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Origin {
    root: Root,
    offset: i64,
}

struct Origins<'a> {
    function: &'a Function,
    parameters: HashMap<ClifValue, usize>,
    inputs: HashMap<ClifValue, Vec<Option<ClifValue>>>,
}

impl<'a> Origins<'a> {
    fn new(function: &'a Function) -> Self {
        let mut inputs = HashMap::<_, Vec<_>>::new();
        for block in function.layout.blocks() {
            for inst in function.layout.block_insts(block) {
                for edge in function.dfg.insts[inst]
                    .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables)
                {
                    for (parameter, argument) in function
                        .dfg
                        .block_params(edge.block(&function.dfg.value_lists))
                        .iter()
                        .zip(edge.args(&function.dfg.value_lists))
                    {
                        inputs
                            .entry(*parameter)
                            .or_default()
                            .push(argument.as_value());
                    }
                }
            }
        }
        let parameters = function
            .layout
            .entry_block()
            .into_iter()
            .flat_map(|b| function.dfg.block_params(b))
            .copied()
            .enumerate()
            .map(|(i, v)| (v, i))
            .collect();
        Self {
            function,
            parameters,
            inputs,
        }
    }

    fn get(&self, value: ClifValue) -> Option<Origin> {
        self.visit(value, &mut 128)
    }

    fn visit(&self, value: ClifValue, remaining: &mut usize) -> Option<Origin> {
        *remaining = remaining.checked_sub(1)?;
        let f = self.function;
        let value = f.dfg.resolve_aliases(value);
        if let Some(&parameter) = self.parameters.get(&value) {
            return Some(Origin {
                root: Root::Parameter(parameter),
                offset: 0,
            });
        }
        if let Some(inputs) = self.inputs.get(&value) {
            let mut origins = inputs.iter().map(|v| self.visit((*v)?, remaining));
            let first = origins.next()??;
            return origins.all(|v| v == Some(first)).then_some(first);
        }
        let ValueDef::Result(inst, _) = f.dfg.value_def(value) else {
            return None;
        };
        match f.dfg.insts[inst] {
            InstructionData::StackAddr {
                stack_slot, offset, ..
            } => Some(Origin {
                root: Root::Frame(f.sized_stack_slots[stack_slot].size),
                offset: i64::from(i32::from(offset)),
            }),
            InstructionData::Binary { args, .. } if f.dfg.insts[inst].opcode() == Opcode::Iadd => {
                for (base, increment) in [(args[0], args[1]), (args[1], args[0])] {
                    let ValueDef::Result(def, _) =
                        f.dfg.value_def(f.dfg.resolve_aliases(increment))
                    else {
                        continue;
                    };
                    if let InstructionData::UnaryImm { imm, .. } = f.dfg.insts[def]
                        && f.dfg.insts[def].opcode() == Opcode::Iconst
                        && let Some(mut origin) = self.visit(base, remaining)
                    {
                        origin.offset = origin.offset.checked_add(i64::from(imm))?;
                        return Some(origin);
                    }
                }
                None
            }
            _ => None,
        }
    }
}

#[derive(Default)]
struct Node {
    local: Writes,
    calls: Vec<(FuncId, Vec<Option<Origin>>)>,
}

fn solve(nodes: &HashMap<FuncId, Node>) -> HashMap<FuncId, Writes> {
    let mut result = nodes
        .iter()
        .map(|(&id, node)| (id, node.local.clone()))
        .collect::<HashMap<_, _>>();
    loop {
        let mut changed = false;
        for (&id, node) in nodes {
            let mut writes = node.local.clone();
            for (callee, args) in &node.calls {
                let Some(callee) = result.get(callee).filter(|s| !s.unknown) else {
                    writes.top();
                    break;
                };
                for write in &callee.writes {
                    writes.add(
                        args.get(write.parameter).copied().flatten(),
                        write.offset,
                        write.bytes,
                    );
                }
            }
            if writes != result[&id] {
                result.insert(id, writes);
                changed = true;
            }
        }
        if !changed {
            return result;
        }
    }
}

pub(super) fn analyze(module: &PhysicalModule) -> HashMap<FuncId, Writes> {
    analyze_kind(module, false, false)
}

pub(super) fn analyze_shapes(module: &PhysicalModule) -> HashMap<FuncId, Writes> {
    analyze_kind(module, true, false)
}

pub(super) fn analyze_guarded_shapes(module: &PhysicalModule) -> HashMap<FuncId, Writes> {
    analyze_kind(module, true, true)
}

fn analyze_kind(module: &PhysicalModule, shapes: bool, guarded: bool) -> HashMap<FuncId, Writes> {
    use super::memory_effects::Effect;
    let defined = module
        .functions
        .iter()
        .map(|f| f.id)
        .collect::<HashSet<_>>();
    let mut nodes = HashMap::new();
    for function in &module.functions {
        let f = &function.body;
        let origins = Origins::new(f);
        let facts = module.analysis_facts.get(&function.id);
        let mut node = Node::default();
        for block in f.layout.blocks() {
            for inst in f.layout.block_insts(block) {
                let effect = facts.and_then(|f| f.memory.effect(inst));
                if matches!(effect, Some(Effect::ReferenceCount | Effect::Observation)) {
                    continue;
                }
                if shapes && facts.is_some_and(|facts| facts.memory.element_writes.contains(&inst))
                {
                    continue;
                }
                if guarded && facts.is_some_and(|facts| facts.references.poll_calls.contains(&inst))
                {
                    continue;
                }
                let op = f.dfg.insts[inst].opcode();
                if op.is_call() {
                    if let Some(callee) = super::function_summaries::target(f, inst) {
                        if defined.contains(&callee) {
                            node.calls.push((
                                callee,
                                f.dfg
                                    .inst_args(inst)
                                    .iter()
                                    .map(|v| origins.get(*v))
                                    .collect(),
                            ));
                            continue;
                        }
                        let name = module
                            .declarations()
                            .get_function_decl(callee)
                            .name
                            .as_deref()
                            .unwrap_or("");
                        if !super::memory_effects::runtime_effects(name).value_writes {
                            continue;
                        }
                    }
                    node.local.top();
                } else if matches!(effect, Some(Effect::ValueWrite)) {
                    if let InstructionData::Store { args, offset, .. } = f.dfg.insts[inst] {
                        node.local.add(
                            origins.get(args[1]),
                            i64::from(i32::from(offset)),
                            f.dfg.value_type(args[0]).bytes(),
                        );
                    } else {
                        node.local.top()
                    }
                } else if super::memory_effects::unknown_barrier(f, inst) {
                    // Native ABI homes are explicit frame stores, but are not
                    // language ValueWrite operations. They cannot touch an
                    // incoming caller's storage, including caller result regions.
                    let private_frame = if shapes {
                        if let InstructionData::Store { args, offset, .. } = f.dfg.insts[inst] {
                            matches!(origins.get(args[1]), Some(Origin { root: Root::Frame(capacity), offset: base })
                                if within_frame(capacity, base, i64::from(i32::from(offset)), f.dfg.value_type(args[0]).bytes()))
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if !private_frame {
                        node.local.top();
                    }
                }
            }
        }
        nodes.insert(function.id, node);
    }
    solve(&nodes)
}

pub(super) fn record(
    function: &Function,
    summaries: &HashMap<FuncId, Writes>,
    facts: &mut super::memory_effects::Facts,
) {
    record_kind(function, summaries, facts, false, None)
}

pub(super) fn record_shapes(
    function: &Function,
    summaries: &HashMap<FuncId, Writes>,
    facts: &mut super::memory_effects::Facts,
) {
    record_kind(function, summaries, facts, true, None)
}

pub(super) fn record_guarded_shapes(
    function: &Function,
    summaries: &HashMap<FuncId, Writes>,
    guards: &HashMap<FuncId, (usize, super::FunctionSummary)>,
    facts: &mut super::memory_effects::Facts,
) {
    record_kind(function, summaries, facts, true, Some(guards))
}

pub(super) fn frame_writes(function: &Function) -> HashSet<cranelift_codegen::ir::Inst> {
    let origins = Origins::new(function);
    function
        .layout
        .blocks()
        .flat_map(|b| function.layout.block_insts(b))
        .filter(|inst| {
            let InstructionData::Store { args, offset, .. } = function.dfg.insts[*inst] else {
                return false;
            };
            let Some(Origin {
                root: Root::Frame(capacity),
                offset: base,
            }) = origins.get(args[1])
            else {
                return false;
            };
            // Collection headers may themselves use caller-owned stack regions.
            // Only word-sized temporary slots are categorically separate from
            // a complete header; larger writes need the ordinary alias proof.
            capacity <= 8
                && within_frame(
                    capacity,
                    base,
                    i64::from(i32::from(offset)),
                    function.dfg.value_type(args[0]).bytes(),
                )
        })
        .collect()
}

fn record_kind(
    function: &Function,
    summaries: &HashMap<FuncId, Writes>,
    facts: &mut super::memory_effects::Facts,
    shapes: bool,
    guards: Option<&HashMap<FuncId, (usize, super::FunctionSummary)>>,
) {
    let origins = Origins::new(function);
    for block in function.layout.blocks() {
        for inst in function.layout.block_insts(block) {
            let Some(callee) = super::function_summaries::target(function, inst) else {
                continue;
            };
            let Some(summary) = summaries.get(&callee).filter(|s| !s.unknown) else {
                continue;
            };
            let args = function.dfg.inst_args(inst);
            let guard_state = if let Some(guards) = guards {
                let Some((index, summary)) = guards.get(&callee) else {
                    continue;
                };
                if summary.destruction || summary.reentry || summary.scheduling {
                    continue;
                }
                let Some(state) = args.get(*index) else {
                    continue;
                };
                Some(*state)
            } else {
                None
            };
            let writes = summary
                .writes
                .iter()
                .map(|w| {
                    let mut base = *args.get(w.parameter)?;
                    let mut offset = w.offset;
                    match origins.get(base) {
                        Some(Origin {
                            root: Root::Parameter(parameter),
                            offset: displacement,
                        }) => {
                            base = function.dfg.block_params(function.layout.entry_block()?)
                                [parameter];
                            offset = offset.checked_add(displacement)?;
                        }
                        Some(Origin {
                            root: Root::Frame(capacity),
                            offset: displacement,
                        }) => {
                            if !within_frame(capacity, displacement, offset, w.bytes) {
                                return None;
                            }
                        }
                        None => {}
                    }
                    Some(super::memory_effects::CallWrite {
                        base,
                        offset,
                        bytes: w.bytes,
                    })
                })
                .collect::<Option<Vec<_>>>();
            if let Some(writes) = writes {
                if let Some(state) = guard_state {
                    facts.guarded_shape_calls.insert(inst, (state, writes));
                } else if shapes {
                    facts.shape_call_writes.insert(inst, writes);
                } else {
                    facts.call_writes.insert(inst, writes);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_frame_writes_require_in_bounds_ranges_even_after_substitution() {
        for (base, offset, bytes, safe) in [
            (0, 0, 8, true),
            (4, 0, 4, true),
            (0, 4, 8, false),
            (0, -1, 1, false),
            (4, 4, 1, false),
            (i64::MAX, 1, 1, false),
        ] {
            let mut writes = Writes::default();
            writes.add(
                Some(Origin {
                    root: Root::Frame(8),
                    offset: base,
                }),
                offset,
                bytes,
            );
            assert_eq!(writes.unknown, !safe, "{base}/{offset}/{bytes}");
        }
    }

    #[test]
    fn recursive_footprints_converge_and_widen_unknown_origins_and_offsets() {
        for case in 0..5 {
            let id = FuncId::from_u32(0);
            let mut node = Node::default();
            node.local.insert(Write {
                parameter: 0,
                offset: 8,
                bytes: 8,
            });
            let origin = match case {
                2 => None,
                _ => Some(Origin {
                    root: Root::Parameter(0),
                    offset: if case == 4 {
                        i64::MAX
                    } else {
                        i64::from(case == 1) * 8
                    },
                }),
            };
            node.calls.push((
                if case == 3 { FuncId::from_u32(1) } else { id },
                vec![origin],
            ));
            let result = solve(&HashMap::from([(id, node)]));
            assert_eq!(result[&id].unknown, case != 0);
            if case == 0 {
                assert_eq!(result[&id].writes.len(), 1)
            }
        }
    }

    #[test]
    fn cross_call_cache_proves_ranges_but_preserves_aliases_callbacks_and_loaded_pointers() {
        use cranelift_codegen::ir::ValueDef;
        for case in 0..15 {
            let isa = cranelift_native::builder()
                .unwrap()
                .finish(settings::Flags::new(settings::builder()))
                .unwrap();
            let mut module = PhysicalModule::new(
                ObjectBuilder::new(isa, "storage-proofs", default_libcall_names()).unwrap(),
            );
            let mut signature = module.make_signature();
            signature.params = vec![AbiParam::new(types::I64); 3];
            signature.returns.push(AbiParam::new(types::I64));
            let ids = ["write_leaf", "forward", "observe"].map(|name| {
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
                    let p = b.block_params(entry).to_vec();
                    let mut result = p[2];
                    if index == 0 {
                        if case == 6 {
                            let sig = b.import_signature(signature.clone());
                            b.ins().call_indirect(sig, p[2], &p);
                        } else {
                            let address = if case == 3 || case == 10 {
                                p[1]
                            } else if case == 5 {
                                b.ins().load(types::I64, MemFlagsData::trusted(), p[1], 0)
                            } else if case == 7 {
                                let slot = b.create_sized_stack_slot(StackSlotData::new(
                                    StackSlotKind::ExplicitSlot,
                                    8,
                                    3,
                                ));
                                b.ins().stack_addr(types::I64, slot, 0)
                            } else {
                                p[0]
                            };
                            let offset = match case {
                                1 => 4,
                                2 | 3 | 5 | 7 | 10 | 14 => 0,
                                _ => 8,
                            };
                            // Include a narrow access that only partially overlaps.
                            let value = if case == 1 {
                                b.ins().ireduce(types::I32, p[2])
                            } else {
                                p[2]
                            };
                            let write =
                                b.ins()
                                    .store(MemFlagsData::trusted(), value, address, offset);
                            b.memory_effects
                                .record(write, super::super::memory_effects::Effect::ValueWrite);
                        }
                    } else {
                        let first = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 0);
                        let ValueDef::Result(inst, _) = b.func.dfg.value_def(first) else {
                            unreachable!()
                        };
                        b.reference_facts.loads.insert(inst);
                        let mut args = p.clone();
                        if index == 1 && matches!(case, 4 | 12) {
                            let left = b.create_block();
                            let right = b.create_block();
                            let join = b.create_block();
                            let address = b.append_block_param(join, types::I64);
                            b.ins().brif(p[2], left, &[], right, &[]);
                            b.switch_to_block(left);
                            b.ins()
                                .jump(join, &[p[if case == 12 { 1 } else { 0 }].into()]);
                            b.switch_to_block(right);
                            b.ins().jump(join, &[p[0].into()]);
                            b.switch_to_block(join);
                            args[0] = address;
                        }
                        if index == 2 && case == 8 {
                            args[0] = b.ins().iadd_imm_s(p[0], 8)
                        }
                        if index == 2 && case == 9 {
                            args[0] = b.ins().iadd_imm_s(p[0], -8)
                        }
                        if index == 2 && case == 10 {
                            args[1] = p[0]
                        }
                        if index == 2 && matches!(case, 13 | 14) {
                            let slot = b.create_sized_stack_slot(StackSlotData::new(
                                StackSlotKind::ExplicitSlot,
                                8,
                                3,
                            ));
                            args[0] = b.ins().stack_addr(types::I64, slot, 0);
                        }
                        let target = module.declare_func_in_func(ids[index - 1], b.func);
                        b.ins().call(target, &args);
                        if index == 1 && case == 11 {
                            let recur = module.declare_func_in_func(ids[1], b.func);
                            b.ins().call(recur, &args);
                        }
                        let second = b.ins().load(types::I64, MemFlagsData::trusted(), p[0], 0);
                        let ValueDef::Result(inst, _) = b.func.dfg.value_def(second) else {
                            unreachable!()
                        };
                        b.reference_facts.loads.insert(inst);
                        if index == 2 {
                            reads = Some((first, second))
                        }
                        result = second;
                    }
                    b.ins().return_(&[result]);
                    b.seal_all_blocks();
                    b.finish(&mut module, id);
                }
                module.plan_function(id, &mut context).unwrap();
            }
            super::super::function_summaries::run(&mut module).unwrap();
            let caller = module.functions.iter().find(|f| f.id == ids[2]).unwrap();
            let (first, second) = reads.unwrap();
            assert_eq!(
                caller.body.dfg.resolve_aliases(first) == caller.body.dfg.resolve_aliases(second),
                matches!(case, 0 | 4 | 7 | 8 | 11 | 14),
                "case {case}"
            );
            assert!(
                caller.summary.mutation || case == 6,
                "the proof must refine a mutating call"
            );
        }
    }
}
