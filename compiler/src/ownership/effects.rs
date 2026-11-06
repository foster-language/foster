use crate::hir::{self, ExprId};
use crate::types::TypeInformation;

use super::InvalidationKind;

pub(crate) fn call_mutations(
    types: &TypeInformation,
    callee: ExprId,
) -> Vec<(hir::Place, InvalidationKind)> {
    let mut changes = Vec::new();
    visit_call_effects(types, callee, true, |place, kind, _| {
        changes.push((place, kind));
    });
    changes
}

/// Consume the same prebound effects for analysis and diagnostic explanations. The effect
/// remains in the callee's vocabulary; the place names storage in the caller.
/// Return structural capture groups not fully represented by explicit targets.
pub(super) fn visit_call_effects(
    types: &TypeInformation,
    callee: ExprId,
    include_mut: bool,
    mut visit: impl FnMut(hir::Place, InvalidationKind, &crate::ast::Effect),
) -> Vec<crate::ast::GroupPath> {
    let mut captures = Vec::new();
    for planned in &types.call_plan(callee).effects {
        let kind = match planned.effect.kind {
            crate::ast::EffectKind::Mut if include_mut => InvalidationKind::Reshape,
            crate::ast::EffectKind::Reshape => InvalidationKind::Reshape,
            crate::ast::EffectKind::Consume => InvalidationKind::Consume,
            _ => continue,
        };
        if planned.captured_reshape {
            captures.push(planned.effect.target.clone());
        }
        for target in &planned.targets {
            visit(target.clone(), kind, &planned.effect);
        }
    }
    captures
}
