//! Closed release-slot provenance, separate from the callable's invocation effects.
//! Only compiler-authored constructors establish targets. A module stays closed only
//! while imported typed values cannot introduce or replace callable storage. Ordinary
//! invocation dispatch uses the code slot installed by these same constructors: an
//! unknown invocation effect is not an unknown origin for the values it constructs.
//! If an import can expose callable storage, all release provenance becomes unknown;
//! an external callable could return or replace further callables. Missing evidence
//! stays unknown; a function signature or source read effect is never a cleanup proof.
use super::*;

pub(super) struct Provenance {
    contained: HashMap<LayoutId, HashSet<LayoutId>>,
    unknown: bool,
}

impl Default for Provenance {
    fn default() -> Self {
        // A module without a complete layout inventory has no closed-world proof.
        Self {
            contained: HashMap::new(),
            unknown: true,
        }
    }
}

impl Provenance {
    pub(super) fn new(layouts: &PhysicalRegistry) -> Self {
        let all = layouts
            .layouts()
            .iter()
            .filter_map(|l| matches!(l.kind, PhysicalKind::Callable { .. }).then_some(l.id))
            .collect::<HashSet<_>>();
        let mut contained = HashMap::<_, HashSet<_>>::new();
        let mut edges = HashMap::<_, Vec<_>>::new();
        for layout in layouts.layouts() {
            let mut children = vec![];
            let mut field = |v: ValueLayout| {
                if let Some(id) = v.pointee {
                    children.push(id);
                }
            };
            match &layout.kind {
                PhysicalKind::Record { fields, .. } => {
                    for f in fields {
                        field(f.value);
                    }
                }
                PhysicalKind::Closure { captures, .. } => {
                    for f in captures {
                        field(f.value);
                    }
                }
                PhysicalKind::Variant { alternatives, .. } => {
                    for a in alternatives {
                        for f in &a.fields {
                            field(f.value);
                        }
                    }
                }
                PhysicalKind::Buffer { element, .. } => field(*element),
                // An erased payload or host-provided place can hide any callable.
                PhysicalKind::Opaque { .. }
                | PhysicalKind::Place { .. }
                | PhysicalKind::Handle { .. } => {
                    contained.insert(layout.id, all.clone());
                }
                PhysicalKind::Callable { .. } => {
                    contained.entry(layout.id).or_default().insert(layout.id);
                }
                _ => {}
            }
            edges.insert(layout.id, children);
        }
        loop {
            let mut changed = false;
            for (&parent, children) in &edges {
                for child in children {
                    let values = contained.get(child).cloned().unwrap_or_default();
                    let set = contained.entry(parent).or_default();
                    let old = set.len();
                    set.extend(values);
                    changed |= old != set.len();
                }
            }
            if !changed {
                break;
            }
        }
        Self {
            contained,
            unknown: false,
        }
    }

    pub(super) fn unknown_result(&mut self, ty: NativeType) {
        if let NativeType::Object(layout) = ty {
            self.unknown |= self.contained.get(&layout).is_some_and(|v| !v.is_empty());
        }
    }

    pub(super) fn targets(&self, module: &PhysicalModule) -> HashMap<LayoutId, HashSet<FuncId>> {
        let mut result = HashMap::<_, HashSet<_>>::new();
        if self.unknown {
            return result;
        }
        for facts in module.analysis_facts.values() {
            for &(layout, release) in facts.memory.callable_constructors.values() {
                result.entry(layout).or_default().insert(release);
            }
        }
        result
    }
}

#[cfg(test)]
mod tests;

/// Keep the proof attached to the actual immutable slot store, so CFG pruning
/// discards unreachable producers along with their instructions.
pub(super) fn store_release(
    builder: &mut FunctionBuilder<'_>,
    object: ClifValue,
    offset: u32,
    value: ClifValue,
    layout: LayoutId,
    release: FuncId,
) {
    store_physical_value(builder, object, offset, value);
    let inst = builder
        .func
        .layout
        .last_inst(builder.current_block().unwrap())
        .unwrap();
    builder
        .memory_effects
        .callable_constructors
        .insert(inst, (layout, release));
}
