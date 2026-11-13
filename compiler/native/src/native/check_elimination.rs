//! Proof-driven check cleanup on physical SSA. No memory load is declared
//! immutable. Unknown calls/stores are barriers to execution-local failure facts.
use super::*;
use cranelift_codegen::ir::{Function, Inst, InstructionData, Opcode};

#[derive(Default)]
pub(super) struct FailureFacts {
    pub observations: HashMap<Inst, ClifValue>,
    pub clear: HashMap<ClifBlock, ClifValue>,
}

fn predecessors(function: &Function) -> HashMap<ClifBlock, Vec<ClifBlock>> {
    let mut result = HashMap::<_, Vec<_>>::new();
    for block in function.layout.blocks() {
        for inst in function.layout.block_insts(block) {
            for edge in function.dfg.insts[inst]
                .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables)
            {
                result
                    .entry(edge.block(&function.dfg.value_lists))
                    .or_default()
                    .push(block);
            }
        }
    }
    result
}

pub(super) fn failures(
    function: &mut Function,
    facts: &FailureFacts,
    effects: &super::memory_effects::Facts,
) {
    if facts.observations.is_empty() {
        return;
    }
    let predecessors = predecessors(function);
    let blocks = function.layout.blocks().collect::<Vec<_>>();
    let contexts = facts.observations.values().copied().collect::<HashSet<_>>();
    let mut removals = HashSet::new();
    for context in contexts {
        let mut outgoing = HashMap::<ClifBlock, bool>::new();
        loop {
            let mut changed = false;
            for block in &blocks {
                let incoming = predecessors.get(block).is_some_and(|parents| {
                    !parents.is_empty()
                        && parents
                            .iter()
                            .all(|parent| outgoing.get(parent) == Some(&true))
                });
                let mut clear = incoming || facts.clear.get(block) == Some(&context);
                for inst in function.layout.block_insts(*block) {
                    if effects.invalidates_failure(function, inst) {
                        clear = false;
                    }
                }
                if outgoing.insert(*block, clear) != Some(clear) {
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for block in &blocks {
            let mut clear = predecessors.get(block).is_some_and(|parents| {
                !parents.is_empty()
                    && parents
                        .iter()
                        .all(|parent| outgoing.get(parent) == Some(&true))
            }) || facts.clear.get(block) == Some(&context);
            for inst in function.layout.block_insts(*block) {
                if clear && facts.observations.get(&inst) == Some(&context) {
                    removals.insert(inst);
                }
                if effects.invalidates_failure(function, inst) {
                    clear = false;
                }
            }
        }
    }
    for inst in removals {
        function.replace(inst).iconst(types::I8, 0);
    }
}

type Interval = (i128, i128);
const FULL: Interval = (i64::MIN as i128, i64::MAX as i128);

fn compare(cond: IntCC, left: Interval, right: Interval) -> Option<bool> {
    let (a, b) = left;
    let (c, d) = right;
    // Unsigned comparisons use the same order only for nonnegative ranges.
    if matches!(
        cond,
        IntCC::UnsignedLessThan
            | IntCC::UnsignedLessThanOrEqual
            | IntCC::UnsignedGreaterThan
            | IntCC::UnsignedGreaterThanOrEqual
    ) && (a < 0 || c < 0)
    {
        return None;
    }
    match cond {
        IntCC::Equal if b < c || d < a => Some(false),
        IntCC::Equal if a == b && c == d => Some(a == c),
        IntCC::NotEqual => compare(IntCC::Equal, left, right).map(|equal| !equal),
        IntCC::SignedLessThan | IntCC::UnsignedLessThan if b < c => Some(true),
        IntCC::SignedLessThan | IntCC::UnsignedLessThan if a >= d => Some(false),
        IntCC::SignedLessThanOrEqual | IntCC::UnsignedLessThanOrEqual if b <= c => Some(true),
        IntCC::SignedLessThanOrEqual | IntCC::UnsignedLessThanOrEqual if a > d => Some(false),
        IntCC::SignedGreaterThan | IntCC::UnsignedGreaterThan => {
            compare(IntCC::SignedLessThan, right, left)
        }
        IntCC::SignedGreaterThanOrEqual | IntCC::UnsignedGreaterThanOrEqual => {
            compare(IntCC::SignedLessThanOrEqual, right, left)
        }
        _ => None,
    }
}

pub(super) fn ranges(function: &mut Function) {
    // Start at top and only narrow. In particular, an induction cycle cannot
    // acquire an unsound finite bound from a temporarily unresolved back edge.
    let mut intervals = function
        .dfg
        .values()
        .filter(|value| function.dfg.value_type(*value) == types::I64)
        .map(|value| (value, FULL))
        .collect::<HashMap<_, _>>();
    let instructions = function
        .layout
        .blocks()
        .flat_map(|block| function.layout.block_insts(block))
        .collect::<Vec<_>>();
    let mut incoming = HashMap::<ClifValue, Vec<Option<ClifValue>>>::new();
    for inst in &instructions {
        for edge in function.dfg.insts[*inst]
            .branch_destination(&function.dfg.jump_tables, &function.dfg.exception_tables)
        {
            let block = edge.block(&function.dfg.value_lists);
            for (parameter, argument) in function
                .dfg
                .block_params(block)
                .iter()
                .zip(edge.args(&function.dfg.value_lists))
            {
                incoming
                    .entry(*parameter)
                    .or_default()
                    .push(argument.as_value());
            }
        }
    }
    loop {
        let mut changed = false;
        for inst in &instructions {
            let Some(&result) = function.dfg.inst_results(*inst).first() else {
                continue;
            };
            if !intervals.contains_key(&result) {
                continue;
            }
            let next = match function.dfg.insts[*inst] {
                InstructionData::UnaryImm {
                    opcode: Opcode::Iconst,
                    imm,
                } => {
                    let n = imm.bits() as i128;
                    (n, n)
                }
                InstructionData::Unary {
                    opcode: Opcode::Uextend,
                    arg,
                } if function.dfg.value_type(arg).bits() < 64 => {
                    (0, (1i128 << function.dfg.value_type(arg).bits()) - 1)
                }
                InstructionData::Unary {
                    opcode: Opcode::Sextend,
                    arg,
                } if function.dfg.value_type(arg).bits() < 64 => {
                    let bit = function.dfg.value_type(arg).bits() - 1;
                    (-(1i128 << bit), (1i128 << bit) - 1)
                }
                _ => FULL,
            };
            let old = intervals[&result];
            let next = (old.0.max(next.0), old.1.min(next.1));
            if next != old {
                intervals.insert(result, next);
                changed = true;
            }
        }
        for (parameter, arguments) in &incoming {
            let Some(&old) = intervals.get(parameter) else {
                continue;
            };
            let union = arguments
                .iter()
                .map(|value| {
                    value
                        .and_then(|v| intervals.get(&function.dfg.resolve_aliases(v)).copied())
                        .unwrap_or(FULL)
                })
                .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
                .unwrap_or(FULL);
            let next = (old.0.max(union.0), old.1.min(union.1));
            if next != old {
                intervals.insert(*parameter, next);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let mut folded = Vec::new();
    for inst in instructions {
        if let InstructionData::IntCompare { cond, args, .. } = function.dfg.insts[inst] {
            let left = intervals
                .get(&function.dfg.resolve_aliases(args[0]))
                .copied();
            let right = intervals
                .get(&function.dfg.resolve_aliases(args[1]))
                .copied();
            if let (Some(left), Some(right)) = (left, right) {
                if let Some(value) = compare(cond, left, right) {
                    folded.push((inst, value));
                }
            }
        }
    }
    for (inst, value) in folded {
        function.replace(inst).iconst(types::I8, i64::from(value));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cranelift_codegen::isa::CallConv;

    fn config() -> cranelift_codegen::isa::TargetFrontendConfig {
        cranelift_native::builder()
            .unwrap()
            .finish(settings::Flags::new(settings::builder()))
            .unwrap()
            .frontend_config()
    }

    #[test]
    fn ranges_fold_byte_extensions_but_keep_unknown_and_negative_unsigned_checks() {
        let mut function = Function::new();
        function.signature = ClifSignature::new(CallConv::SystemV);
        function.signature.params = vec![AbiParam::new(types::I8), AbiParam::new(types::I64)];
        function.signature.returns.push(AbiParam::new(types::I8));
        let mut frontend = FunctionBuilderContext::new();
        let comparisons;
        {
            let mut builder =
                cranelift_frontend::FunctionBuilder::new(&mut function, &mut frontend);
            let entry = builder.create_block();
            builder.append_block_params_for_function_params(entry);
            builder.switch_to_block(entry);
            let inputs = builder.block_params(entry).to_vec();
            let byte = builder.ins().uextend(types::I64, inputs[0]);
            let above = builder
                .ins()
                .icmp_imm_u(IntCC::UnsignedGreaterThan, byte, 0x10ffff);
            let below = builder
                .ins()
                .icmp_imm_s(IntCC::SignedLessThan, byte, 0xd800);
            let unknown = builder
                .ins()
                .icmp_imm_u(IntCC::UnsignedGreaterThan, inputs[1], 0x10ffff);
            let minus_one = builder.ins().iconst(types::I64, -1);
            let negative = builder
                .ins()
                .icmp_imm_u(IntCC::UnsignedLessThan, minus_one, 128);
            comparisons = [above, below, unknown, negative].map(|value| {
                let cranelift_codegen::ir::ValueDef::Result(inst, _) =
                    builder.func.dfg.value_def(value)
                else {
                    unreachable!()
                };
                inst
            });
            builder.ins().return_(&[negative]);
            builder.seal_all_blocks();
            builder.finalize(config());
        }
        ranges(&mut function);
        assert!(
            matches!(function.dfg.insts[comparisons[0]], InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } if imm.bits()==0)
        );
        assert!(
            matches!(function.dfg.insts[comparisons[1]], InstructionData::UnaryImm { opcode: Opcode::Iconst, imm } if imm.bits()==1)
        );
        assert_eq!(function.dfg.insts[comparisons[2]].opcode(), Opcode::Icmp);
        assert_eq!(function.dfg.insts[comparisons[3]].opcode(), Opcode::Icmp);
    }

    #[test]
    fn failure_facts_stop_at_calls_stores_and_unknown_merge_paths() {
        for barrier in 0..14 {
            let mut function = Function::new();
            function.signature = ClifSignature::new(CallConv::SystemV);
            function.signature.params = vec![AbiParam::new(types::I64), AbiParam::new(types::I8)];
            function.signature.returns.push(AbiParam::new(types::I8));
            let mut frontend = FunctionBuilderContext::new();
            let mut facts = FailureFacts::default();
            let mut effects = super::super::memory_effects::Facts::default();
            let observation;
            {
                let mut builder =
                    cranelift_frontend::FunctionBuilder::new(&mut function, &mut frontend);
                let entry = builder.create_block();
                builder.append_block_params_for_function_params(entry);
                builder.switch_to_block(entry);
                let inputs = builder.block_params(entry).to_vec();
                if barrier == 3 {
                    let known = builder.create_block();
                    let unknown = builder.create_block();
                    let merge = builder.create_block();
                    builder.ins().brif(inputs[1], known, &[], unknown, &[]);
                    builder.switch_to_block(known);
                    facts.clear.insert(known, inputs[0]);
                    builder.ins().jump(merge, &[]);
                    builder.switch_to_block(unknown);
                    builder.ins().jump(merge, &[]);
                    builder.switch_to_block(merge);
                } else {
                    facts.clear.insert(entry, inputs[0]);
                }
                if barrier == 1 {
                    builder
                        .ins()
                        .store(MemFlagsData::trusted(), inputs[1], inputs[0], 1);
                }
                if barrier == 2 {
                    let signature = builder.import_signature(ClifSignature::new(CallConv::SystemV));
                    builder.ins().call_indirect(signature, inputs[0], &[]);
                }
                if barrier >= 4 {
                    let inst = if barrier == 4 {
                        builder
                            .ins()
                            .store(MemFlagsData::trusted(), inputs[1], inputs[0], 8)
                    } else {
                        let signature =
                            builder.import_signature(ClifSignature::new(CallConv::SystemV));
                        builder.ins().call_indirect(signature, inputs[0], &[])
                    };
                    effects.record(
                        inst,
                        if barrier == 4 {
                            super::super::memory_effects::Effect::ValueWrite
                        } else {
                            super::super::memory_effects::Effect::Observation
                        },
                    );
                    if barrier >= 7 {
                        let mut summary = FunctionSummary::default();
                        match barrier {
                            8 => summary.mutation = true,
                            9 => summary.destruction = true,
                            10 => summary.reentry = true,
                            11 => summary.failure = true,
                            12 | 13 => summary.scheduling = true,
                            _ => {}
                        }
                        effects.record(inst, super::super::memory_effects::Effect::Call(summary));
                    }
                    if barrier == 6 {
                        let signature =
                            builder.import_signature(ClifSignature::new(CallConv::SystemV));
                        builder.ins().call_indirect(signature, inputs[0], &[]);
                    }
                }
                let value = builder
                    .ins()
                    .load(types::I8, MemFlagsData::trusted(), inputs[0], 1);
                let cranelift_codegen::ir::ValueDef::Result(inst, _) =
                    builder.func.dfg.value_def(value)
                else {
                    unreachable!()
                };
                observation = inst;
                facts.observations.insert(inst, inputs[0]);
                builder.ins().return_(&[value]);
                builder.seal_all_blocks();
                builder.finalize(config());
            }
            failures(&mut function, &facts, &effects);
            assert_eq!(
                function.dfg.insts[observation].opcode() == Opcode::Iconst,
                matches!(barrier, 0 | 4 | 5 | 7 | 8 | 9),
                "barrier {barrier}"
            );
        }
    }
}
