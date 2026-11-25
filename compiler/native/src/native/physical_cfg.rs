//! Prune only constant-proven edges before interprocedural may-effect analysis.
//! No load, source effect annotation or assumed branch frequency is a proof.
use super::*;
use cranelift_codegen::ir::{Function, InstructionData, Opcode, ValueDef};

pub(super) fn constant(function: &Function, value: ClifValue, depth: u8) -> Option<u64> {
    if depth == 0 {
        return None;
    }
    let value = function.dfg.resolve_aliases(value);
    let ty = function.dfg.value_type(value);
    if !ty.is_int() || ty.bits() > 64 {
        return None;
    }
    let mask = u64::MAX >> (64 - ty.bits());
    let ValueDef::Result(inst, _) = function.dfg.value_def(value) else {
        return None;
    };
    let equal = |cond, left, right| match cond {
        IntCC::Equal => Some(u64::from(left == right)),
        IntCC::NotEqual => Some(u64::from(left != right)),
        _ => None,
    };
    match function.dfg.insts[inst] {
        InstructionData::UnaryImm {
            opcode: Opcode::Iconst,
            imm,
        } => Some(imm.bits() as u64 & mask),
        InstructionData::IntCompare { cond, args, .. } => equal(
            cond,
            constant(function, args[0], depth - 1)?,
            constant(function, args[1], depth - 1)?,
        ),
        _ => None,
    }
}

pub(super) fn run(
    context: &mut cranelift_codegen::Context,
    isa: &dyn cranelift_codegen::isa::TargetIsa,
) -> Result<(), FosterError> {
    let function = &mut context.func;
    let blocks = function.layout.blocks().collect::<Vec<_>>();
    for block in &blocks {
        let Some(inst) = function.layout.last_inst(*block) else {
            continue;
        };
        if let InstructionData::Brif { arg, blocks, .. } = function.dfg.insts[inst]
            && let Some(value) = constant(function, arg, 8)
        {
            // Keep the selected BlockCall intact, including every phi argument.
            function.dfg.insts[inst] = InstructionData::Jump {
                opcode: Opcode::Jump,
                destination: blocks[usize::from(value == 0)],
            };
            crate::compiler::profile::count("native.physical_cfg.folded_edges");
        }
    }
    // Recompute rather than reusing lowering's predecessor/dominator state.
    // Cranelift also clears jump/exception tables owned only by removed blocks.
    context.flowgraph();
    context
        .eliminate_unreachable_code(isa)
        .map_err(|e| native_error(format!("cannot prune physical CFG: {e}")))?;
    for _ in context.func.layout.blocks().count()..blocks.len() {
        crate::compiler::profile::count("native.physical_cfg.removed_blocks");
    }
    Ok(())
}

pub(super) fn live_value(function: &Function, value: ClifValue) -> bool {
    match function.dfg.value_def(function.dfg.resolve_aliases(value)) {
        ValueDef::Result(inst, _) => function.layout.inst_block(inst).is_some(),
        ValueDef::Param(block, _) => function.layout.is_block_inserted(block),
        _ => false,
    }
}

#[cfg(test)]
mod tests;
