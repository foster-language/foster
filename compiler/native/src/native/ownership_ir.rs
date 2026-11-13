//! Ownership operations resolved and verified before Cranelift lowering.
use super::*;
mod flow;
mod patterns;
mod regions;
#[cfg(test)]
mod tests;
mod verify;
pub use patterns::{PatternBinding, PatternOwnership, PatternRetain};
pub use regions::{
    OwnershipBlock, OwnershipOperation, OwnershipRegion, OwnershipTerminator, Resource, ResourceId,
    ResourceKind,
};

/// Storage read when an ownership action executes. Homes are reloaded on the
/// failure edge: a failing call may already have replaced the caller's binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OwnershipSource {
    Value(ir::Value),
    Home(u16),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Release {
    pub source: OwnershipSource,
    pub layout: LayoutId,
}

/// A managed assignment through borrowed caller storage. The new reference is
/// acquired and transferred to the caller before the old reference is released.
/// A failing old destructor leaves the replacement in caller-owned storage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReferenceStore {
    pub reference: ir::Value,
    pub source: ir::Value,
    pub retain_layout: LayoutId,
    pub release_layout: LayoutId,
}

/// A modeled failure exits the current frame after these releases, returning a
/// placeholder of the function's ABI result type. Nested lowering helpers share
/// this path; they must not infer a different set of live owners.
#[derive(Debug, Clone, Default)]
pub struct FailurePath {
    pub releases: Vec<Release>,
}

/// Explicit ownership effects attached to a native instruction site.
#[derive(Debug, Clone, Default)]
pub struct OwnershipEffects {
    pub failure: FailurePath,
    pub retain_result: Option<LayoutId>,
    pub retain_source: Option<(ir::Value, LayoutId)>,
    pub release: Option<Release>,
    pub pattern: Option<PatternOwnership>,
    pub temporary: Option<OwnershipRegion>,
    /// These owners cross a native call/closure/remote boundary before failure
    /// is observed. They must no longer appear in this frame's failure cleanup.
    pub transfers: Vec<ir::Value>,
    /// Copy-on-write replaces one owned SSA name without duplicating its owner.
    pub replacement: Option<ir::Value>,
    pub borrowed_result: bool,
    pub store: Option<ReferenceStore>,
    /// A dispatch failure happens before a callee accepts its arguments.
    pub dispatch_failure: FailurePath,
    pub overwrites: Vec<Release>,
    pub failure_after_result: FailurePath,
}

impl OwnershipEffects {
    /// Normal-path resource work. Failure-only release lists do not execute
    /// unless the operation fails and exits through its existing cleanup path.
    pub(super) fn has_normal_actions(&self) -> bool {
        self.retain_result.is_some()
            || self.retain_source.is_some()
            || self.release.is_some()
            || self.pattern.is_some()
            || self.temporary.is_some()
            || !self.transfers.is_empty()
            || self.replacement.is_some()
            || self.store.is_some()
            || !self.overwrites.is_empty()
    }
}

pub(super) fn plan(
    function: &ir::Function,
    cleanup: &FailureCleanup,
    environment: NativeIrEnvironment<'_>,
) -> Result<Vec<Vec<OwnershipEffects>>, FosterError> {
    let layouts = NativeLayouts {
        metadata: &environment.program.metadata,
        logical: environment.layouts,
        physical: environment.physical_layouts,
    };
    let addressable = super::optimization::addressable_homes(function);
    let borrowed_homes = borrowed_homes(function, environment.layouts);
    let mut effects = Vec::with_capacity(function.blocks.len());
    for (block, body) in function.blocks.iter().enumerate() {
        let mut sites = Vec::with_capacity(body.instructions.len());
        for (index, entry) in body.instructions.iter().enumerate() {
            let managed = |value| layouts.managed_layout(function.value_type(value));
            let mut effects = OwnershipEffects {
                transfers: transfers(&entry.instruction)
                    .into_iter()
                    .filter(|value| managed(*value).is_some())
                    .collect(),
                ..Default::default()
            };
            if matches!(
                entry.instruction,
                ir::Instruction::Portable(ir::PortableInstruction::CallContractMethod { .. })
            ) {
                effects.dispatch_failure.releases = effects
                    .transfers
                    .iter()
                    .rev()
                    .map(|value| Release {
                        source: OwnershipSource::Value(*value),
                        layout: managed(*value).unwrap(),
                    })
                    .collect();
            }
            if let ir::Instruction::Portable(ir::PortableInstruction::CopyOnWrite {
                source,
                destination,
            }) = entry.instruction
                && managed(source).is_some()
                && managed(destination).is_some()
            {
                effects.replacement = Some(source);
            }
            effects.borrowed_result = matches!(&entry.instruction, ir::Instruction::RuntimeCall { helper, .. } if abi::lookup(helper).is_some_and(|contract| contract.result_ownership == abi::ResultOwnership::Borrowed));
            effects.borrowed_result |= entry.destinations().iter().any(|value| {
                function
                    .values
                    .hint(value.index())
                    .is_some_and(|home| borrowed_homes.contains(&home))
            });
            effects.store = reference_store(&entry.instruction, function, environment)?;
            if let Some(store) = effects.store {
                effects.temporary = Some(OwnershipRegion::reference_store(store.retain_layout));
            }
            effects.failure.releases = cleanup
                .values
                .get(&(block, index))
                .into_iter()
                .flatten()
                .filter_map(|value| {
                    Some(Release {
                        source: function
                            .values
                            .hint(value.index())
                            .filter(|home| addressable.contains(home))
                            .map_or(OwnershipSource::Value(*value), OwnershipSource::Home),
                        layout: managed(*value)?,
                    })
                })
                .collect();
            match &entry.instruction {
                ir::Instruction::Portable(ir::PortableInstruction::MatchPattern {
                    subject,
                    pattern,
                    ..
                }) => {
                    effects.pattern = Some(patterns::plan(
                        pattern,
                        function.value_type(*subject),
                        environment,
                        false,
                    )?);
                }
                ir::Instruction::Portable(ir::PortableInstruction::Append {
                    destination, ..
                }) => {
                    if let Some(layout) = managed(*destination) {
                        effects.temporary = Some(OwnershipRegion::buffer_append(layout));
                    }
                }
                ir::Instruction::Portable(ir::PortableInstruction::Builtin { builtin, .. })
                    if builtin.descriptor().native == crate::intrinsics::NativeIntrinsic::Host =>
                {
                    effects.temporary = Some(OwnershipRegion::host_response(*builtin));
                }
                ir::Instruction::Portable(ir::PortableInstruction::Drop { value }) => {
                    effects.release = managed(*value).map(|layout| Release {
                        source: OwnershipSource::Value(*value),
                        layout,
                    });
                }
                ir::Instruction::Portable(ir::PortableInstruction::Move {
                    destination, ..
                })
                | ir::Instruction::StringToBytes { destination, .. }
                | ir::Instruction::UnboxValue { destination, .. } => {
                    if !effects.borrowed_result {
                        effects.retain_result = managed(*destination);
                    }
                }
                ir::Instruction::WrapCallable { source, .. }
                | ir::Instruction::BoxValue { source, .. }
                | ir::Instruction::ContractView { source, .. } => {
                    effects.retain_source = managed(*source).map(|layout| (*source, layout));
                }
                _ => {}
            }
            sites.push(effects);
        }
        effects.push(sites);
    }
    flow::complete_failure_paths(function, &mut effects, layouts)?;
    Ok(effects)
}

pub(super) use verify::verify;

fn transfers(instruction: &ir::Instruction) -> Vec<ir::Value> {
    use ir::PortableInstruction as P;
    match instruction {
        ir::Instruction::Call { arguments, .. } => arguments.clone(),
        ir::Instruction::Portable(P::CallValue { arguments, .. }) => arguments.clone(),
        ir::Instruction::Portable(P::CallContractMethod { arguments, .. }) => arguments.clone(),
        ir::Instruction::Portable(P::MakeClosure { captures, .. }) => {
            captures.iter().map(|(_, value)| *value).collect()
        }
        ir::Instruction::Portable(P::RemoteCall { arguments, .. }) => {
            arguments.iter().map(|(_, value)| *value).collect()
        }
        ir::Instruction::Portable(P::SpawnRemote { value, .. }) => vec![*value],
        ir::Instruction::Portable(P::Builtin {
            builtin: crate::intrinsics::Builtin::CCallbackNew,
            arguments,
            ..
        }) => arguments.first().copied().into_iter().collect(),
        ir::Instruction::Portable(P::MoveOut {
            source,
            by_reference: false,
            ..
        }) => vec![*source],
        ir::Instruction::RuntimeCall {
            helper, arguments, ..
        } => abi::lookup(helper)
            .map(|contract| {
                arguments
                    .iter()
                    .zip(contract.parameters)
                    .filter_map(|(value, (_, ownership))| {
                        (*ownership == abi::ArgumentOwnership::Consumed).then_some(*value)
                    })
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn borrowed_homes(function: &ir::Function, layouts: &LayoutRegistry) -> HashSet<u16> {
    function.parameters.iter().filter(|value| matches!(function.value_type(**value), NativeType::Object(layout) if matches!(layouts.get(layout).kind, LayoutKind::Pointer { .. }))).filter_map(|value| function.values.hint(value.index())).collect()
}

fn reference_store(
    instruction: &ir::Instruction,
    function: &ir::Function,
    env: NativeIrEnvironment<'_>,
) -> Result<Option<ReferenceStore>, FosterError> {
    let ir::Instruction::RuntimeCall {
        helper: abi::REF_STORE_PTR,
        arguments,
        ..
    } = instruction
    else {
        return Ok(None);
    };
    let layouts = NativeLayouts {
        metadata: &env.program.metadata,
        logical: env.layouts,
        physical: env.physical_layouts,
    };
    let (Some(&reference), Some(&source)) = (arguments.first(), arguments.get(1)) else {
        return Err(native_error("managed reference store has invalid arity"));
    };
    let Some(retain_layout) = layouts.managed_layout(function.value_type(source)) else {
        return Ok(None);
    };
    let old = dereference_native_type(function.value_type(reference), env)?;
    let release_layout = layouts
        .managed_layout(old)
        .ok_or_else(|| native_error("managed reference store has no managed pointee"))?;
    Ok(Some(ReferenceStore {
        reference,
        source,
        retain_layout,
        release_layout,
    }))
}
