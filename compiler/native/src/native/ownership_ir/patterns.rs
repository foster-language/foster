use super::*;

/// Ownership of a projected binding before the enclosing match is committed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternBinding {
    pub layout: Option<LayoutId>,
    /// Contract adaptation already acquired this reference. A failed enclosing
    /// pattern releases it; a borrowed projection is retained only on success.
    pub acquired: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatternRetain {
    pub binding: usize,
    pub layout: LayoutId,
}

/// A pattern's ownership tree, keyed by source position and physical alternative.
/// Joining backend block parameters cannot change these ownership decisions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PatternOwnership {
    pub bindings: Vec<PatternBinding>,
    pub children: Vec<PatternOwnership>,
    pub alternatives: std::collections::BTreeMap<LayoutId, PatternOwnership>,
    pub literal: Option<LayoutId>,
    pub commit: Option<OwnershipRegion>,
    /// Acquisitions before adapting an actual contract alternative's bindings.
    pub adaptations: Vec<PatternRetain>,
}

impl PatternOwnership {
    pub fn verify(&self) -> Result<(), String> {
        let region = self
            .commit
            .as_ref()
            .ok_or("pattern has no ownership commit CFG")?;
        region.verify()?;
        if region != &commit(&self.bindings) {
            return Err("pattern commit does not match binding ownership".into());
        }
        if self.adaptations != adaptations(&self.bindings) {
            return Err("missing contract binding acquisition".into());
        }
        for child in &self.children {
            child.verify()?;
        }
        for alternative in self.alternatives.values() {
            alternative.verify()?;
        }
        Ok(())
    }
}

pub(super) fn plan(
    pattern: &Pattern,
    subject: NativeType,
    env: NativeIrEnvironment<'_>,
    borrow: bool,
) -> Result<PatternOwnership, FosterError> {
    let pointee = dereference_native_type(subject, env)?;
    if let NativeType::Object(layout) = pointee
        && env.contract_views.contains_key(&layout)
        && matches!(
            pattern.unspanned(),
            Pattern::Record { .. } | Pattern::Variant { .. }
        )
    {
        let mut result = static_plan(pattern, subject, env, borrow)?;
        for actual in env.contract_views[&layout].iter().copied().chain([layout]) {
            result.alternatives.insert(
                actual,
                static_plan(pattern, NativeType::Object(actual), env, pointee != subject)?,
            );
        }
        for binding in &mut result.bindings {
            binding.acquired = true;
        }
        result.commit = Some(commit(&result.bindings));
        result.adaptations = adaptations(&result.bindings);
        return Ok(result);
    }
    static_plan(pattern, subject, env, borrow)
}

fn static_plan(
    pattern: &Pattern,
    subject: NativeType,
    env: NativeIrEnvironment<'_>,
    borrow: bool,
) -> Result<PatternOwnership, FosterError> {
    let layouts = NativeLayouts {
        metadata: &env.program.metadata,
        logical: env.layouts,
        physical: env.physical_layouts,
    };
    let mut types = Vec::new();
    inference::native_pattern_binding_types_with_borrow(
        &env.program.metadata,
        env.layouts,
        env.physical_layouts,
        pattern,
        subject,
        &mut types,
        borrow,
    )?;
    let mut result = PatternOwnership {
        bindings: types
            .into_iter()
            .map(|ty| PatternBinding {
                layout: layouts.managed_layout(ty),
                acquired: false,
            })
            .collect(),
        ..Default::default()
    };
    let pointee = dereference_native_type(subject, env)?;
    let borrowed = borrow || pointee != subject;
    let project = |pattern, ty, storage: ValueLayout| {
        let ty = inference::pattern_projection_type(
            &env.program.metadata,
            env.layouts,
            ty,
            borrowed,
            storage.pointee,
        )?;
        plan(pattern, ty, env, false)
    };
    match pattern.unspanned() {
        Pattern::Record { fields } => {
            let NativeType::Object(layout) = pointee else {
                return Err(native_error("record ownership requires an object"));
            };
            let LayoutKind::Record { fields: slots, .. } = &env.layouts.get(layout).kind else {
                return Err(native_error("record ownership requires a record"));
            };
            for (name, child) in fields {
                let slot = slots
                    .iter()
                    .find(|slot| slot.name == *name)
                    .ok_or_else(|| native_error("unknown pattern field"))?;
                let field = env
                    .physical_layouts
                    .record_field(layout, slot.index)
                    .ok_or_else(|| native_error("unknown pattern storage"))?;
                result.children.push(project(child, &slot.ty, field.value)?);
            }
        }
        Pattern::Variant { variant, fields } => {
            let NativeType::Object(layout) = pointee else {
                return Err(native_error("variant ownership requires an object"));
            };
            let LayoutKind::Variant { alternatives, .. } = &env.layouts.get(layout).kind else {
                return Err(native_error("variant ownership requires a variant"));
            };
            let alternative = alternatives
                .iter()
                .find(|alt| alt.variant == *variant)
                .ok_or_else(|| native_error("unknown pattern alternative"))?;
            let physical = env
                .physical_layouts
                .variant_alternative(layout, alternative.tag)
                .ok_or_else(|| native_error("unknown pattern alternative storage"))?;
            for ((child, ty), field) in fields
                .iter()
                .zip(&alternative.payload)
                .zip(&physical.fields)
            {
                result.children.push(project(child, ty, field.value)?);
            }
        }
        Pattern::String(_) | Pattern::Symbol(_) => result.literal = Some(layouts.string_layout()),
        _ => {}
    }
    if !result.children.is_empty() {
        result.bindings = result
            .children
            .iter()
            .flat_map(|child| child.bindings.iter().cloned())
            .collect();
    }
    result.commit = Some(commit(&result.bindings));
    result.adaptations = adaptations(&result.bindings);
    Ok(result)
}

fn adaptations(bindings: &[PatternBinding]) -> Vec<PatternRetain> {
    bindings
        .iter()
        .enumerate()
        .filter_map(|(binding, owner)| {
            (!owner.acquired)
                .then_some(owner.layout)
                .flatten()
                .map(|layout| PatternRetain { binding, layout })
        })
        .collect()
}

fn commit(bindings: &[PatternBinding]) -> OwnershipRegion {
    use OwnershipOperation::*;
    let mut entry = Vec::new();
    let mut success = Vec::new();
    let mut failure = Vec::new();
    let mut resources = Vec::new();
    for (index, binding) in bindings.iter().enumerate() {
        let Some(layout) = binding.layout else {
            continue;
        };
        let id = ResourceId(resources.len());
        resources.push(Resource {
            kind: ResourceKind::Managed(layout),
            binding: Some(index),
        });
        if binding.acquired {
            entry.push(Acquire(id));
            failure.push(Release(id));
        } else {
            success.push(Retain(id));
        }
        success.push(Transfer(id));
    }
    OwnershipRegion {
        resources,
        blocks: vec![
            OwnershipBlock {
                operations: entry,
                terminator: OwnershipTerminator::Branch {
                    success: 1,
                    failure: 2,
                },
            },
            OwnershipBlock {
                operations: success,
                terminator: OwnershipTerminator::Return,
            },
            OwnershipBlock {
                operations: failure,
                terminator: OwnershipTerminator::Return,
            },
        ],
    }
}
