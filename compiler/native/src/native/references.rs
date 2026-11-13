//! Primitive references keep their original slots and ownership. Only their raw
//! memory access is exposed to machine optimization; no owner is scalar-replaced.
use super::*;

#[derive(Clone, Copy)]
enum Slot {
    Byte,
    CodePoint,
    Integer,
    Float,
    Pointer,
}

fn load_slot(name: &str) -> Option<Slot> {
    Some(match name {
        abi::REF_LOAD_I8 => Slot::Byte,
        abi::REF_LOAD_I32 => Slot::CodePoint,
        abi::REF_LOAD_I64 => Slot::Integer,
        abi::REF_LOAD_F64 => Slot::Float,
        abi::REF_LOAD_PTR => Slot::Pointer,
        _ => return None,
    })
}

pub(super) fn is_load(name: &str) -> bool {
    load_slot(name).is_some()
}

/// Closed, inlined slot accesses: no failure, scheduling or ownership work.
/// Managed pointer replacement is excluded; its caller owns retain/release.
pub(super) fn has_trivial_access(name: &str) -> bool {
    load_slot(name).is_some() || store_slot(name).is_some_and(|slot| !matches!(slot, Slot::Pointer))
}

fn store_slot(name: &str) -> Option<Slot> {
    Some(match name {
        abi::REF_STORE_I8 => Slot::Byte,
        abi::REF_STORE_I32 => Slot::CodePoint,
        abi::REF_STORE_I64 => Slot::Integer,
        abi::REF_STORE_F64 => Slot::Float,
        abi::REF_STORE_PTR => Slot::Pointer,
        _ => return None,
    })
}

pub(super) fn lower(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    name: &str,
    signature: &ir::Signature,
    arguments: &[ClifValue],
) -> Result<Option<ClifValue>, FosterError> {
    let load = load_slot(name);
    let Some(slot) = load.or_else(|| store_slot(name)) else {
        return Ok(None);
    };
    // Keep the same ABI validation as an out-of-line call. Verified lowering
    // supplies a live, initialized and aligned slot with the required permission.
    abi::verify_call(name, signature).map_err(native_error)?;
    let ty = match slot {
        Slot::Byte => types::I8,
        Slot::CodePoint => types::I32,
        Slot::Integer => types::I64,
        Slot::Float => types::F64,
        Slot::Pointer => module.target_config().pointer_type(),
    };
    let value = if load.is_some() {
        // Deliberately mutable memory: calls, reentry and aliasing stores must
        // remain barriers. Do not mark a load readonly or invariant.
        let value = builder
            .ins()
            .load(ty, MemFlagsData::trusted(), arguments[0], 0);
        if let cranelift_codegen::ir::ValueDef::Result(inst, _) = builder.func.dfg.value_def(value)
        {
            builder.reference_facts.loads.insert(inst);
        }
        value
    } else {
        // Retains, replacement and release actions still belong to the caller.
        let inst = builder
            .ins()
            .store(MemFlagsData::trusted(), arguments[1], arguments[0], 0);
        builder.reference_facts.stores.insert(inst);
        builder
            .memory_effects
            .record(inst, super::memory_effects::Effect::ValueWrite);
        builder.ins().iconst(types::I8, 0)
    };
    Ok(Some(value))
}
