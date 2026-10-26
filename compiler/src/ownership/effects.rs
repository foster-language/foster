use crate::hir::{self, ExprId, Projection};
use crate::types::TypeInformation;

use super::InvalidationKind;

pub(crate) fn call_mutations(
    hir: &hir::PackageHir,
    types: &TypeInformation,
    callee: ExprId,
    arguments: &[ExprId],
) -> Vec<(hir::Place, InvalidationKind)> {
    let mut changes = Vec::new();
    visit_call_effects(hir, types, callee, arguments, true, |place, kind, _| {
        changes.push((place, kind));
    });
    changes
}

/// Share argument/group substitution with diagnostic explanations. The effect
/// remains in the callee's vocabulary; the place names storage in the caller.
/// Return structural capture groups not fully represented by explicit targets.
pub(super) fn visit_call_effects(
    hir: &hir::PackageHir,
    types: &TypeInformation,
    callee: ExprId,
    arguments: &[ExprId],
    include_mut: bool,
    mut visit: impl FnMut(hir::Place, InvalidationKind, &crate::ast::Effect),
) -> Vec<crate::ast::GroupPath> {
    let Some(ty) = types.expression_type(callee) else {
        return Vec::new();
    };
    let crate::types::Type::Function(signature) = &types.types[ty] else {
        return Vec::new();
    };
    let function = types.resolved_function_for_callee(callee);
    let receiver = match hir.expressions[callee] {
        hir::Expr::Member { object, .. }
            if types.member_kinds.get(&callee) == Some(&crate::semantics::MemberKind::Method)
                && function.is_none_or(|id| hir.functions[id].receiver.is_some()) =>
        {
            Some(object)
        }
        _ => None,
    };

    let mut captures = Vec::new();
    for effect in &signature.effects {
        let kind = match effect.kind {
            crate::ast::EffectKind::Mut if include_mut => InvalidationKind::Reshape,
            crate::ast::EffectKind::Reshape => InvalidationKind::Reshape,
            crate::ast::EffectKind::Consume => InvalidationKind::Consume,
            _ => continue,
        };
        let mut targets = Vec::new();
        if effect.target.root == "self" && !effect.capture && receiver.is_some() {
            targets.extend(receiver.and_then(|receiver| {
                crate::semantics::borrow_origin_place(hir, &types.member_kinds, receiver)
            }));
        } else if let Some(function) = function {
            let definition = &hir.functions[function];
            for (index, parameter) in definition.parameters.iter().enumerate() {
                if hir.locals[parameter.local].name != effect.target.root
                    && !matches!(parameter.ty.as_ref(),
                        Some(crate::ast::TypeExpr::Reference { group, .. }) if *group == effect.target.root)
                {
                    continue;
                }
                let argument = if receiver.is_some() && index == 0 {
                    receiver
                } else {
                    index
                        .checked_sub(usize::from(receiver.is_some()))
                        .and_then(|index| arguments.get(index).copied())
                };
                targets.extend(argument.and_then(|argument| {
                    crate::semantics::borrow_origin_place(hir, &types.member_kinds, argument)
                }));
            }
        } else {
            // Function values and contract methods expose parameter groups in
            // their checked signature even when no implementation is known.
            // Bound method signatures already exclude the implicit receiver.
            let mut bound_parameter = false;
            for (index, parameter) in signature.parameters.iter().enumerate() {
                if matches!(&types.types[parameter.ty],
                    crate::types::Type::Reference { group, .. } if *group == effect.target.root)
                {
                    bound_parameter = true;
                    targets.extend(arguments.get(index).and_then(|argument| {
                        crate::semantics::borrow_origin_place(hir, &types.member_kinds, *argument)
                    }));
                }
            }
            // Free groups in an annotated callback type refer to the enclosing
            // function's incoming groups, rather than the callback's arguments.
            if (!bound_parameter || effect.capture || signature.erased)
                && effect.target.root != "captures"
                && let Some(caller) = hir.expression_functions.get(&callee)
            {
                for parameter in &hir.functions[*caller].parameters {
                    if hir.locals[parameter.local].name == effect.target.root
                        || matches!(parameter.ty.as_ref(), Some(crate::ast::TypeExpr::Reference { group, .. }) if *group == effect.target.root)
                    {
                        targets.push(hir::Place {
                            root: parameter.local,
                            projections: Vec::new(),
                        });
                    }
                }
            }
        }
        if effect.kind == crate::ast::EffectKind::Reshape && (effect.capture || targets.is_empty())
        {
            captures.push(effect.target.clone());
        }
        for mut target in targets {
            target.projections.extend(
                effect
                    .target
                    .children
                    .iter()
                    .cloned()
                    .map(Projection::Field),
            );
            visit(target, kind, effect);
        }
    }
    captures
}
