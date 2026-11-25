//! Invocation-borrowed storage for closed, nonpublishing call trees. The caller
//! proves the complete returned graph dies locally; callees never own the region.
use super::*;

pub(super) const BYTES: u32 = 16 * 1024;
pub(super) const FLAG: i64 = 2;

#[derive(Default)]
pub(super) struct Analysis {
    pub safe: HashSet<FunctionId>,
    pub sites: HashMap<FunctionId, HashSet<ir::Value>>,
    pub used: HashSet<FunctionId>,
    pub layouts: HashSet<LayoutId>,
}

fn pointer(ty: NativeType) -> bool {
    matches!(
        ty,
        NativeType::Object(_) | NativeType::String | NativeType::Opaque
    )
}

fn runtime_safe(helper: &str) -> bool {
    matches!(
        helper,
        abi::CANCELLATION_POINT
            | abi::REF_LOAD_I8
            | abi::REF_LOAD_I32
            | abi::REF_LOAD_I64
            | abi::REF_LOAD_F64
            | abi::REF_LOAD_PTR
            | abi::REF_STORE_I8
            | abi::REF_STORE_I32
            | abi::REF_STORE_I64
            | abi::REF_STORE_F64
            | abi::CODE_POINT_STRING
    )
}

fn builtin_safe(b: crate::intrinsics::Builtin) -> bool {
    use crate::intrinsics::{NativeInlineIntrinsic as I, NativeIntrinsic as N};
    match b.descriptor().native {
        N::Print { .. } => true,
        N::Inline(
            I::IntegerToCodePoint
            | I::ByteIsValid
            | I::IntegerToByte
            | I::BytesFromList
            | I::BytesSlice
            | I::BytesToList
            | I::BufferFilled,
        ) => true,
        N::Runtime(helper) => runtime_safe(helper),
        _ => false,
    }
}

fn targets(
    entry: &ir::SpannedInstruction,
    body: &ir::Function,
    env: NativeIrEnvironment<'_>,
) -> Option<Vec<FunctionId>> {
    match &entry.instruction {
        ir::Instruction::Call { function, .. } => Some(vec![*function]),
        ir::Instruction::Portable(Instruction::CallValue {
            callee, arguments, ..
        }) => {
            let NativeType::Object(layout) = body.value_type(*callee) else {
                return None;
            };
            if let LayoutKind::Closure {
                function,
                specialization,
                ..
            } = &env.layouts.get(layout).kind
            {
                return Some(vec![
                    env.instances[&SpecializationKey {
                        function: *function,
                        substitutions: specialization.clone(),
                    }],
                ]);
            }
            // Include every native closure with this arity, including
            // reference adapters. This intentionally overapproximates dispatch.
            let result = env
                .layouts
                .layouts()
                .iter()
                .filter_map(|l| {
                    let LayoutKind::Closure {
                        function,
                        specialization,
                        captures,
                    } = &l.kind
                    else {
                        return None;
                    };
                    let target = *env.instances.get(&SpecializationKey {
                        function: *function,
                        substitutions: specialization.clone(),
                    })?;
                    let signature = &env.function_types[&target];
                    (signature.parameters.len() == captures.len() + arguments.len())
                        .then_some(target)
                })
                .collect::<HashSet<_>>();
            (!result.is_empty()).then(|| result.into_iter().collect())
        }
        ir::Instruction::Portable(Instruction::CallContractMethod {
            receiver,
            name,
            arguments,
            ..
        }) if name == "copy" && arguments.is_empty() => {
            let ty = body.value_type(*receiver);
            let ty = dereference_native_type(ty, env).ok()?;
            let candidates = contract_candidates(crate::types::COPY_SLOT, ty, &[], env).ok()?;
            Some(candidates.into_iter().map(|c| c.function).collect())
        }
        _ => None,
    }
}

/// Incoming objects and projections can alias caller storage. Fresh constructors
/// and their moves/CFG aliases establish local roots; hints never establish this.
fn external_roots(body: &ir::Function) -> HashSet<ir::Value> {
    let mut external = body.parameters.iter().copied().collect::<HashSet<_>>();
    loop {
        let before = external.len();
        let mut edge = |target: ir::Block, args: &[ir::Value]| {
            for (p, a) in body.blocks[target.0 as usize].parameters.iter().zip(args) {
                if external.contains(a) {
                    external.insert(*p);
                }
            }
        };
        edge(body.entry, &body.entry_arguments);
        for block in &body.blocks {
            match &block.terminator {
                ir::Terminator::Jump { target, arguments } => edge(*target, arguments),
                ir::Terminator::Branch {
                    then_target,
                    then_arguments,
                    else_target,
                    else_arguments,
                    ..
                } => {
                    edge(*then_target, then_arguments);
                    edge(*else_target, else_arguments);
                }
                _ => {}
            }
        }
        for e in body.blocks.iter().flat_map(|b| &b.instructions) {
            let unknown = match &e.instruction {
                ir::Instruction::Portable(
                    Instruction::MakeRecord { .. }
                    | Instruction::MakeVariant { .. }
                    | Instruction::MakeList { .. }
                    | Instruction::MakeClosure { .. },
                )
                | ir::Instruction::Constant { .. } => false,
                ir::Instruction::Portable(
                    Instruction::Move { .. }
                    | Instruction::CopyOnWrite { .. }
                    | Instruction::MakeWholeReference { .. }
                    | Instruction::MoveOut {
                        by_reference: false,
                        ..
                    },
                )
                | ir::Instruction::ContractView { .. } => {
                    e.operands().iter().any(|v| external.contains(v))
                }
                _ => true,
            };
            if unknown {
                external.extend(
                    e.destinations()
                        .into_iter()
                        .filter(|v| pointer(body.value_type(*v))),
                );
            }
        }
        if before == external.len() {
            return external;
        }
    }
}

fn permitted(
    e: &ir::SpannedInstruction,
    f: &NativeFunction,
    env: NativeIrEnvironment<'_>,
    external: &HashSet<ir::Value>,
) -> bool {
    let body = &f.ir;
    let store = |object: ir::Value, source: ir::Value| {
        !pointer(body.value_type(source)) || !external.contains(&object)
    };
    match &e.instruction {
        ir::Instruction::RuntimeCall { helper, .. } => runtime_safe(helper),
        ir::Instruction::Portable(Instruction::Builtin { builtin, .. }) => builtin_safe(*builtin),
        ir::Instruction::Portable(
            Instruction::StoreField { object, source, .. }
            | Instruction::StoreIndex { object, source, .. },
        ) => store(*object, *source),
        ir::Instruction::Portable(
            Instruction::Push { object, value, .. } | Instruction::Append { object, value, .. },
        ) => store(*object, *value),
        ir::Instruction::Portable(
            Instruction::MakeRecord { destination, .. }
            | Instruction::MakeVariant { destination, .. },
        ) => {
            let layouts = NativeLayouts {
                metadata: &env.program.metadata,
                logical: env.layouts,
                physical: env.physical_layouts,
            };
            // Canonical String values have the same managed record storage as
            // their constructors. ABI tags must not invalidate this proof.
            layouts
                .managed_layout(body.value_type(*destination))
                .is_some_and(|layout| !layouts.cleanup_plan(layout).requires_complete_item())
        }
        ir::Instruction::Portable(
            Instruction::SpawnRemote { .. }
            | Instruction::SpawnRemoteBorrow { .. }
            | Instruction::RemoteCall { .. }
            | Instruction::Await { .. }
            | Instruction::CallContractMethod { .. }
            | Instruction::CallClosure { .. }
            | Instruction::Call { .. }
            | Instruction::CallMethod { .. },
        ) => targets(e, body, env).is_some(),
        // All remaining instructions manipulate local representations or read
        // existing objects. Calls are checked transitively below.
        _ => true,
    }
}

impl Analysis {
    pub fn analyze(prepared: &NativeProgram<'_>) -> Self {
        let env = prepared.environment();
        let mut result = Self::default();
        let mut dependencies = HashMap::new();
        for f in &prepared.functions {
            let external = external_roots(&f.ir);
            let mut deps = HashSet::new();
            if f.ir.blocks.iter().flat_map(|b| &b.instructions).all(|e| {
                if !permitted(e, f, env, &external) {
                    return false;
                }
                if matches!(
                    e.instruction,
                    ir::Instruction::Call { .. }
                        | ir::Instruction::Portable(
                            Instruction::CallValue { .. } | Instruction::CallContractMethod { .. }
                        )
                ) {
                    let Some(targets) = targets(e, &f.ir, env) else {
                        return false;
                    };
                    deps.extend(targets);
                }
                true
            }) {
                result.safe.insert(f.instance.ir_function);
            }
            dependencies.insert(f.instance.ir_function, deps);
        }
        // Greatest fixed point: recursion is permitted only when every member
        // is nonpublishing and all outgoing calls satisfy the same proof.
        loop {
            let before = result.safe.len();
            let old = result.safe.clone();
            result
                .safe
                .retain(|id| dependencies[id].iter().all(|d| old.contains(d)));
            if before == result.safe.len() {
                break;
            }
        }
        for f in &prepared.functions {
            let mut sites = HashSet::new();
            for block in &f.ir.blocks {
                for e in &block.instructions {
                    let ir::Instruction::Call {
                        destination,
                        function,
                        ..
                    } = e.instruction
                    else {
                        continue;
                    };
                    let layouts = NativeLayouts {
                        metadata: &env.program.metadata,
                        logical: env.layouts,
                        physical: env.physical_layouts,
                    };
                    let fresh = prepared
                        .functions
                        .iter()
                        .find(|f| f.instance.ir_function == function)
                        .is_some_and(|f| result_storage::fresh(f, layouts).is_some());
                    if !fresh
                        && result.safe.contains(&function)
                        && local_result(f, destination, &result.safe, env)
                    {
                        sites.insert(destination);
                        result.used.insert(function);
                        break; // bounded to one 16 KiB region per block
                    }
                }
                if sites.len() == 2 {
                    break;
                } // bounded stack growth per invocation
            }
            result.sites.insert(f.instance.ir_function, sites);
        }
        loop {
            let before = result.used.len();
            for id in result.used.clone() {
                result.used.extend(dependencies[&id].iter().copied());
            }
            if before == result.used.len() {
                break;
            }
        }
        if !result.used.is_empty() {
            let layouts = NativeLayouts {
                metadata: &env.program.metadata,
                logical: env.layouts,
                physical: env.physical_layouts,
            };
            result.layouts.extend(env.physical_layouts.layouts().iter().filter(|l| {
                l.materialized && l.size <= 4096 && matches!(l.kind, PhysicalKind::Record { .. } | PhysicalKind::Variant { .. })
                    && !layouts.cleanup_plan(l.id).requires_complete_item()
                    && !matches!(env.layouts.get(l.id).kind, LayoutKind::Record { record, .. } if env.program.metadata.records[&record].interface)
            }).map(|l| l.id));
        }
        result
    }
}

fn local_result(
    f: &NativeFunction,
    root: ir::Value,
    safe: &HashSet<FunctionId>,
    env: NativeIrEnvironment<'_>,
) -> bool {
    let Some(place) = f.storage_places.place(root) else {
        return false;
    };
    if f.storage_places.borrowed().contains(&place)
        || f.storage_places.references().contains_key(&place)
    {
        return false;
    }
    if !matches!(f.ir.value_type(root), NativeType::Object(_)) {
        return false;
    }
    let mut values = HashSet::from([root]);
    loop {
        let before = values.len();
        for e in f.ir.blocks.iter().flat_map(|b| &b.instructions) {
            if e.operands().iter().any(|v| values.contains(v)) {
                values.extend(
                    e.destinations()
                        .into_iter()
                        .filter(|v| pointer(f.ir.value_type(*v))),
                );
            }
        }
        if before == values.len() {
            break;
        }
    }
    let homes = values
        .iter()
        .flat_map(|v| {
            f.ir.values
                .hint(v.index())
                .into_iter()
                .chain(f.storage_places.place(*v).map(|p| p.storage_hint()))
        })
        .collect::<HashSet<_>>();
    let mut containing_block = None;
    for (bi, b) in f.ir.blocks.iter().enumerate() {
        for e in &b.instructions {
            if !e.operands().iter().any(|v| values.contains(v)) {
                continue;
            }
            if containing_block.is_some_and(|previous| previous != bi) {
                return false;
            }
            containing_block = Some(bi);
            match &e.instruction {
                ir::Instruction::Call { function, .. } if safe.contains(function) => {}
                ir::Instruction::RuntimeCall { helper, .. } if runtime_safe(helper) => {}
                ir::Instruction::Portable(Instruction::Builtin { builtin, .. })
                    if builtin_safe(*builtin) => {}
                ir::Instruction::Portable(
                    Instruction::Drop { .. }
                    | Instruction::Move { .. }
                    | Instruction::MoveOut { .. }
                    | Instruction::LoadField { .. }
                    | Instruction::MakeWholeReference { .. }
                    | Instruction::MakeFieldReference { .. }
                    | Instruction::MakeReference { .. }
                    | Instruction::Index { .. }
                    | Instruction::MatchPattern { .. },
                )
                | ir::Instruction::StringToBytes { .. }
                | ir::Instruction::BorrowedFieldIndex { .. }
                | ir::Instruction::ContractView { .. }
                | ir::Instruction::UnboxValue { .. } => {}
                ir::Instruction::Portable(
                    Instruction::CallValue { .. } | Instruction::CallContractMethod { .. },
                ) if targets(e, &f.ir, env)
                    .is_some_and(|ts| ts.iter().all(|t| safe.contains(t))) => {}
                _ => return false,
            }
        }
        let used = match &b.terminator {
            ir::Terminator::Return(v) => values.contains(v),
            ir::Terminator::Jump { arguments, .. } => arguments.iter().any(|v| values.contains(v)),
            ir::Terminator::Branch {
                condition,
                then_arguments,
                else_arguments,
                ..
            } => {
                values.contains(condition)
                    || then_arguments
                        .iter()
                        .chain(else_arguments)
                        .any(|v| values.contains(v))
            }
            ir::Terminator::Unreachable => false,
        };
        if used {
            return false;
        }
    }
    let Some(block) = containing_block else {
        return false;
    };
    if !f.ir.blocks[block]
        .instructions
        .iter()
        .any(|e| e.destinations().contains(&root))
    {
        return false;
    }
    if f.ir
        .parameters
        .iter()
        .chain(f.ir.blocks.iter().flat_map(|b| &b.parameters))
        .any(|v| {
            pointer(f.ir.value_type(*v))
                && !values.contains(v)
                && f.ir
                    .values
                    .hint(v.index())
                    .is_some_and(|h| homes.contains(&h))
        })
    {
        return false;
    }
    // Failure-only owners and reused homes must obey the same local lifetime.
    for (bi, b) in f.ir.blocks.iter().enumerate() {
        for (ii, e) in b.instructions.iter().enumerate() {
            if e.destinations().iter().any(|v| {
                pointer(f.ir.value_type(*v))
                    && !values.contains(v)
                    && f.ir
                        .values
                        .hint(v.index())
                        .is_some_and(|h| homes.contains(&h))
            }) {
                return false;
            }
            if bi != block {
                let effects = &f.ownership()[bi][ii];
                if effects
                    .failure
                    .releases
                    .iter()
                    .chain(&effects.failure_after_result.releases)
                    .chain(&effects.dispatch_failure.releases)
                    .chain(&effects.overwrites)
                    .chain(effects.release.iter())
                    .any(|r| match r.source {
                        OwnershipSource::Value(v) => values.contains(&v),
                        OwnershipSource::Home(h) => homes.contains(&h),
                    })
                {
                    return false;
                }
            }
        }
    }
    true
}

pub(super) fn create(builder: &mut FunctionBuilder<'_>, word: ClifType) -> ClifValue {
    let slot = builder.create_sized_stack_slot(StackSlotData::new(
        StackSlotKind::ExplicitSlot,
        BYTES + 16,
        4,
    ));
    let region = builder.ins().stack_addr(word, slot, 0);
    let start = builder.ins().iadd_imm_s(region, 16);
    builder
        .ins()
        .store(MemFlagsData::trusted(), start, region, 0);
    let end = builder.ins().iadd_imm_s(start, BYTES as i64);
    builder.ins().store(MemFlagsData::trusted(), end, region, 8);
    region
}

pub(super) fn allocate(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    region: ClifValue,
    layout: &crate::codegen::layout::physical::PhysicalLayout,
) -> Result<(ClifValue, ClifValue), FosterError> {
    let word = module.target_config().pointer_type();
    let current = builder.ins().load(word, MemFlagsData::trusted(), region, 0);
    let end = builder.ins().load(word, MemFlagsData::trusted(), region, 8);
    let aligned = builder
        .ins()
        .iadd_imm_s(current, i64::from(layout.align - 1));
    let aligned = builder.ins().band_imm_s(aligned, -i64::from(layout.align));
    let next = builder.ins().iadd_imm_s(aligned, i64::from(layout.size));
    let fits = builder
        .ins()
        .icmp(IntCC::UnsignedLessThanOrEqual, next, end);
    let local = builder.create_block();
    let heap = builder.create_block();
    let done = builder.create_block();
    builder.append_block_param(done, word);
    builder.append_block_param(done, types::I32);
    builder.ins().brif(fits, local, &[], heap, &[]);
    builder.switch_to_block(local);
    builder
        .ins()
        .store(MemFlagsData::trusted(), next, region, 0);
    // Keep the zero-initialization guarantee of the ordinary allocator.
    builder.emit_small_memset(
        module.target_config(),
        aligned,
        0,
        u64::from(layout.size),
        layout.align as u8,
        MemFlagsData::trusted(),
    );
    let flag = builder.ins().iconst(types::I32, FLAG);
    builder.ins().jump(done, &[aligned.into(), flag.into()]);
    builder.switch_to_block(heap);
    let size = builder.ins().iconst(types::I64, i64::from(layout.size));
    let align = builder.ins().iconst(types::I64, i64::from(layout.align));
    let object = runtime_call(
        builder,
        module,
        abi::ALLOC,
        &ir::Signature {
            parameters: vec![NativeType::Int, NativeType::Int],
            result: NativeType::Object(layout.id),
        },
        &[size, align],
    )?;
    let flag = builder.ins().iconst(types::I32, 0);
    builder.ins().jump(done, &[object.into(), flag.into()]);
    builder.switch_to_block(done);
    Ok((builder.block_params(done)[0], builder.block_params(done)[1]))
}

pub(super) fn call(
    builder: &mut FunctionBuilder<'_>,
    module: &mut PhysicalModule,
    target: FunctionId,
    mut arguments: Vec<ClifValue>,
    backend: &NativeBackend<'_>,
) -> Result<ClifValue, FosterError> {
    if backend.callable_specialization
        && let Some(callee) = backend
            .prepared_functions
            .iter()
            .find(|f| f.instance.ir_function == target)
        && super::callable_specialization::inlineable(callee)
    {
        let result =
            super::callable_specialization::inline(builder, module, callee, &arguments, backend)?;
        propagate_native_failure(builder, module)?;
        return Ok(result);
    }
    arguments.push(super::operations::context_argument(builder, module)?);
    let target = if let Some(region) = builder.allocation_region
        && let Some(target) = backend.region_functions.get(&target)
    {
        arguments.push(region);
        *target
    } else {
        backend.context_functions[&target]
    };
    let target = module.declare_func_in_func(target, builder.func);
    let call = builder.ins().call(target, &arguments);
    propagate_native_failure(builder, module)?;
    Ok(builder.inst_results(call)[0])
}
