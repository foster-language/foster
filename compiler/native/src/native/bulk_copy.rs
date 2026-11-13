//! Native specialization of the standard list's bitwise scalar copy contract.
//! Managed elements and user Copy implementations retain the library algorithm.
use super::*;

const BOUNDS_MESSAGE: &str = "List.copy_slice requires 0 <= start <= end <= length";
const CHUNK_BYTES: i64 = 64 * 1024;

pub(super) fn eligible(f: &NativeFunction, env: NativeIrEnvironment<'_>) -> Option<LayoutId> {
    let declaration = &env.compilation.hir.functions[f.source_function()];
    if Some(declaration.module) != env.compilation.hir.module_named("core.list")
        || declaration.owner.as_deref() != Some("List")
        || declaration.name != "List.copy_slice"
        || declaration.receiver.is_none()
        || !f.logical_signature().captures.is_empty()
    {
        return None;
    }
    let [NativeType::Object(layout), NativeType::Int, NativeType::Int] =
        f.ir.signature.parameters.as_slice()
    else {
        return None;
    };
    if f.ir.signature.result != NativeType::Object(*layout) {
        return None;
    }
    let LayoutKind::Builtin {
        ty: ExecutableType::List(element),
    } = &env.layouts.get(*layout).kind
    else {
        return None;
    };
    if !matches!(
        element.as_ref(),
        ExecutableType::Unit
            | ExecutableType::Bool
            | ExecutableType::Integer
            | ExecutableType::Float
            | ExecutableType::CodePoint
            | ExecutableType::Byte
    ) {
        return None;
    }
    let PhysicalKind::Buffer { element, .. } = &env.physical_layouts.get(*layout).kind else {
        return None;
    };
    if element.pointee.is_some() || !env.runtime_literal_indices.contains_key(BOUNDS_MESSAGE) {
        return None;
    }
    Some(*layout)
}

/// Preserve the owned native argument snapshot on every exit. Allocate one
/// destination backing store, and poll between bounded non-overlapping copies.
pub(super) fn lower(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    f: &NativeFunction,
    backend: &NativeBackend<'_>,
    regional: bool,
) -> Result<bool, FosterError> {
    let Some(layout) = eligible(f, backend.ir) else {
        return Ok(false);
    };
    let entry = builder.create_block();
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);
    let parameters = builder.block_params(entry).to_vec();
    let (source, start, end) = (parameters[0], parameters[1], parameters[2]);
    builder.failure_state = Some(parameters[3]);
    builder.context_is_shared = true;
    if regional {
        builder.allocation_region = Some(parameters[4]);
        builder.region_layouts = backend.call_regions.layouts.clone();
    }
    let source_cleanup = (
        super::cleanup::CleanupSource::Value(source),
        backend.release_thunks[&layout],
    );
    builder.set_cleanup(vec![source_cleanup]);
    let poll = |b: &mut FunctionBuilder<'_>, m: &mut PhysicalModule| {
        runtime_call(
            b,
            m,
            abi::CANCELLATION_POINT,
            &ir::Signature {
                parameters: vec![],
                result: NativeType::Bool,
            },
            &[],
        )
        .map(|_| ())
    };
    poll(builder, module)?;
    let (data_offset, length_offset, _, element) = native_buffer_layout(layout, backend.objects)?;
    let word = module.target_config().pointer_type();
    let length = builder
        .ins()
        .load(word, MemFlagsData::trusted(), source, length_offset as i32);
    let negative = builder.ins().icmp_imm_s(IntCC::SignedLessThan, start, 0);
    let reversed = builder.ins().icmp(IntCC::SignedLessThan, end, start);
    let beyond = builder.ins().icmp(IntCC::SignedGreaterThan, end, length);
    let invalid = builder.ins().bor(negative, reversed);
    let invalid = builder.ins().bor(invalid, beyond);
    let failed = builder.create_block();
    let valid = builder.create_block();
    builder.ins().brif(invalid, failed, &[], valid, &[]);
    builder.switch_to_block(failed);
    builder.set_cold_block(failed);
    // Keep the library's exact assertion text and release its owned message.
    let index = builder.ins().iconst(
        types::I64,
        backend.ir.runtime_literal_indices[BOUNDS_MESSAGE] as i64,
    );
    let message = runtime_call(
        builder,
        module,
        abi::STRING_CONSTANT,
        &ir::Signature {
            parameters: vec![NativeType::Int],
            result: NativeType::String,
        },
        &[index],
    )?;
    let string = backend.objects.layouts.string_layout();
    builder.set_cleanup(vec![
        (
            super::cleanup::CleanupSource::Value(message),
            backend.release_thunks[&string],
        ),
        source_cleanup,
    ]);
    let no = builder.ins().iconst(types::I8, 0);
    runtime_call(
        builder,
        module,
        abi::ASSERT,
        &ir::Signature {
            parameters: vec![NativeType::Bool, NativeType::String],
            result: NativeType::Unit,
        },
        &[no, message],
    )?;
    // The assertion always fails. Finish the unreachable success continuation
    // too, so every emitted CFG path has ordinary ownership and a terminator.
    backend.objects.release(builder, module, message, string)?;
    backend.objects.release(builder, module, source, layout)?;
    let zero = builder.ins().iconst(word, 0);
    builder.ins().return_(&[zero]);
    builder.switch_to_block(valid);
    builder.set_cleanup(vec![source_cleanup]);
    // Bounds prove this difference and its byte count fit the source allocation.
    let count = builder.ins().isub(end, start);
    let target = super::buffers::allocate_native_buffer_dynamic(
        builder,
        module,
        layout,
        count,
        backend.objects,
    )?;
    builder.set_cleanup(vec![
        (
            super::cleanup::CleanupSource::Value(target),
            backend.release_thunks[&layout],
        ),
        source_cleanup,
    ]);
    let source_data = builder
        .ins()
        .load(word, MemFlagsData::trusted(), source, data_offset as i32);
    let offset = builder.ins().imul_imm_u(start, i64::from(element.size));
    let source_data = builder.ins().iadd(source_data, offset);
    let target_data = builder
        .ins()
        .load(word, MemFlagsData::trusted(), target, data_offset as i32);
    let bytes = builder.ins().imul_imm_u(count, i64::from(element.size));
    let header = builder.create_block();
    let copy = builder.create_block();
    let done = builder.create_block();
    builder.append_block_param(header, word);
    let zero = builder.ins().iconst(word, 0);
    builder.ins().jump(header, &[zero.into()]);
    builder.switch_to_block(header);
    let offset = builder.block_params(header)[0];
    poll(builder, module)?;
    let finished = builder
        .ins()
        .icmp(IntCC::UnsignedGreaterThanOrEqual, offset, bytes);
    builder.ins().brif(finished, done, &[], copy, &[]);
    builder.switch_to_block(copy);
    let remaining = builder.ins().isub(bytes, offset);
    let small = builder
        .ins()
        .icmp_imm_s(IntCC::UnsignedLessThan, remaining, CHUNK_BYTES);
    let maximum = builder.ins().iconst(word, CHUNK_BYTES);
    let chunk = builder.ins().select(small, remaining, maximum);
    let from = builder.ins().iadd(source_data, offset);
    let to = builder.ins().iadd(target_data, offset);
    super::buffers::copy_native_bytes(builder, module, to, from, chunk)?;
    let next = builder.ins().iadd(offset, chunk);
    builder.ins().jump(header, &[next.into()]);
    builder.switch_to_block(done);
    builder.set_cleanup(Vec::new());
    backend.objects.release(builder, module, source, layout)?;
    builder.ins().return_(&[target]);
    builder.seal_all_blocks();
    Ok(true)
}
