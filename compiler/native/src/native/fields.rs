//! Physical record field access.
use super::{
    ClifValue, FosterError, FunctionBuilder, InstBuilder, IntCC, LayoutKind, MemFlagsData, Module,
    NativeType, ObjectRuntime, PhysicalModule, abi, fail_if, load_physical_value,
    native_buffer_layout, native_buffer_tail, native_bytes_layout, native_bytes_tail, native_error,
    physical_cranelift_type, types, zero_i64,
};

#[allow(clippy::too_many_arguments)]
pub(super) fn lower_native_field(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    receiver: ClifValue,
    receiver_type: NativeType,
    result_type: NativeType,
    field: &str,
    objects: ObjectRuntime<'_>,
    backend: &super::NativeBackend<'_>,
) -> Result<ClifValue, FosterError> {
    let NativeType::Object(layout) = receiver_type else {
        return Err(native_error(format!(
            "native field `{field}` load requires a Foster object, found {receiver_type:?}"
        )));
    };
    if backend.ir.contract_views.contains_key(&layout) {
        return super::contract_results::with_layout(
            builder,
            module,
            receiver,
            layout,
            &[result_type],
            backend,
            |builder, module, actual| {
                let actual_type = super::field_type(
                    &backend.ir.program.metadata,
                    backend.ir.layouts,
                    backend.ir.physical_layouts,
                    NativeType::Object(actual),
                    field,
                )?;
                let value = lower_native_field_static(
                    builder,
                    module,
                    receiver,
                    NativeType::Object(actual),
                    actual_type,
                    field,
                    objects,
                    backend,
                )?;
                Ok(vec![super::dispatch::adapt_result(
                    builder,
                    module,
                    value,
                    actual_type,
                    result_type,
                    backend,
                )?])
            },
        )
        .map(|values| values[0]);
    }
    lower_native_field_static(
        builder,
        module,
        receiver,
        receiver_type,
        result_type,
        field,
        objects,
        backend,
    )
}

#[allow(clippy::too_many_arguments)]
fn lower_native_field_static(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    receiver: ClifValue,
    receiver_type: NativeType,
    result_type: NativeType,
    field: &str,
    objects: ObjectRuntime<'_>,
    backend: &super::NativeBackend<'_>,
) -> Result<ClifValue, FosterError> {
    let NativeType::Object(layout) = receiver_type else {
        unreachable!()
    };
    if matches!(
        objects.layouts.logical.get(layout).kind,
        LayoutKind::Builtin {
            ty: crate::codegen::types::ExecutableType::Bytes
        }
    ) {
        let (data_offset, length_offset) = native_bytes_layout(layout, objects)?;
        let word = module.target_config().pointer_type();
        let length = super::reference_cache::immutable_load(builder, word, receiver, length_offset);
        let result = match field {
            "empty?" => builder.ins().icmp_imm_s(IntCC::Equal, length, 0),
            "length" => length,
            "head" => {
                let empty = builder.ins().icmp_imm_s(IntCC::Equal, length, 0);
                let index = zero_i64(builder);
                fail_if(
                    builder,
                    module,
                    empty,
                    abi::failure::INDEX_OUT_OF_BOUNDS,
                    index,
                    length,
                )?;
                let data =
                    super::reference_cache::immutable_load(builder, word, receiver, data_offset);
                builder
                    .ins()
                    .load(types::I8, MemFlagsData::trusted(), data, 0)
            }
            "rest" => native_bytes_tail(builder, module, receiver, layout, objects)?,
            _ => return Err(native_error(format!("native Bytes has no field `{field}`"))),
        };
        return Ok(result);
    }
    if matches!(
        objects.layouts.logical.get(layout).kind,
        LayoutKind::Builtin {
            ty: crate::codegen::types::ExecutableType::ByteBuffer
        }
    ) {
        let (_, length_offset, capacity_offset, _) = native_buffer_layout(layout, objects)?;
        let offset = match field {
            "length" => length_offset,
            "capacity" => capacity_offset,
            "empty?" => {
                let length = super::reference_cache::shape_load(
                    builder,
                    module.target_config().pointer_type(),
                    receiver,
                    length_offset,
                );
                return Ok(builder.ins().icmp_imm_s(IntCC::Equal, length, 0));
            }
            _ => {
                return Err(native_error(format!(
                    "native ByteBuffer has no field `{field}`"
                )));
            }
        };
        return Ok(super::reference_cache::shape_load(
            builder,
            module.target_config().pointer_type(),
            receiver,
            offset,
        ));
    }
    if matches!(
        objects.layouts.logical.get(layout).kind,
        LayoutKind::Builtin {
            ty: crate::codegen::types::ExecutableType::List(_)
        }
    ) {
        let (data_offset, length_offset, _, element) = native_buffer_layout(layout, objects)?;
        let word = module.target_config().pointer_type();
        let length = super::reference_cache::shape_load(builder, word, receiver, length_offset);
        let result = match field {
            "empty?" => builder.ins().icmp_imm_s(IntCC::Equal, length, 0),
            "length" => length,
            "head" => {
                let empty = builder.ins().icmp_imm_s(IntCC::Equal, length, 0);
                let index = zero_i64(builder);
                fail_if(
                    builder,
                    module,
                    empty,
                    abi::failure::INDEX_OUT_OF_BOUNDS,
                    index,
                    length,
                )?;
                let data = super::reference_cache::shape_load(builder, word, receiver, data_offset);
                let value = builder.ins().load(
                    physical_cranelift_type(element.kind, word),
                    MemFlagsData::trusted(),
                    data,
                    0,
                );
                if let Some(pointee) = element.pointee
                    && objects.layouts.is_managed(pointee)
                {
                    objects.retain(builder, value, pointee);
                }
                value
            }
            "rest" => native_buffer_tail(builder, module, receiver, layout, objects)?,
            _ => return Err(native_error(format!("native list has no field `{field}`"))),
        };
        return Ok(result);
    }
    let LayoutKind::Record { fields, .. } = &objects.layouts.logical.get(layout).kind else {
        return Err(native_error("native field load requires a record or list"));
    };
    let slot = fields
        .iter()
        .find(|slot| slot.name == field)
        .ok_or_else(|| native_error(format!("record has no field `{field}`")))?;
    let physical = objects
        .layouts
        .physical
        .record_field(layout, slot.index)
        .ok_or_else(|| native_error("record field has no physical slot"))?;
    let result = if physical.value.pointee.is_none()
        && physical.value.kind != super::ScalarKind::Pointer
        && builder.promoted_records.contains(&receiver)
    {
        super::reference_cache::mutable_load(
            builder,
            physical_cranelift_type(physical.value.kind, module.target_config().pointer_type()),
            receiver,
            physical.offset,
        )
    } else {
        load_physical_value(builder, module, receiver, physical.offset, physical.value)
    };
    let storage_type = super::dispatch::field_native_type(physical.value);
    if let Some(pointee) = objects.layouts.managed_layout(storage_type) {
        objects.retain(builder, result, pointee);
    }
    super::dispatch::adapt_result(builder, module, result, storage_type, result_type, backend)
}
