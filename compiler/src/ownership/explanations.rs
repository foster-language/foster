//! Explain checked invalidations on the error path. Reuse the actual call-effect
//! substitutions and MIR provenance instead of guessing from operation names or
//! running a second effect inference pass.

use std::collections::{HashMap, HashSet, VecDeque};
use std::ops::Range;

use crate::ast::{Effect, EffectKind};
use crate::error::FosterError;
use crate::hir::{self, ExprId, FunctionId, PackageHir, Projection};
use crate::types::TypeInformation;

use super::{InvalidationKind, MirPoint, Operation, Place, Program, UseMode};

#[cfg(test)]
mod tests;

pub(super) fn explain_invalidation(
    mut error: FosterError,
    hir: &PackageHir,
    types: &TypeInformation,
    program: &Program,
    caller: FunctionId,
    point: MirPoint,
) -> FosterError {
    let operation = &program.functions[&caller].blocks[point.block].operations[point.operation];
    let explanation = match operation {
        Operation::Invalidate {
            kind: InvalidationKind::Reshape,
            ..
        }
        | Operation::InvalidateCaptures { .. } => {
            "A structural change may move or remove the borrowed contents. Their references become invalid even if this execution would not reallocate storage."
        }
        Operation::Invalidate {
            kind: InvalidationKind::Consume,
            ..
        }
        | Operation::Use {
            mode: UseMode::Move,
            ..
        }
        | Operation::Destroy { .. } => {
            error.help = Some("finish using the borrower before transferring or destroying its owner, or keep the owner alive until the borrow's last use".into());
            "Moving or destroying the owner ends references that depend on its storage. Keeping a reference does not keep that owner alive."
        }
        _ => {
            "Replacing borrowed storage ends references to the previous item; an existing reference does not silently retarget to its replacement."
        }
    };
    error.notes.push(explanation.into());
    if let Operation::InvalidateCaptures { group, .. } = operation {
        return error.with_note(format!(
            "This call applies `[reshape {group}]` to its captured storage."
        ));
    }
    let Operation::Invalidate { place, kind, span } = operation else {
        return error;
    };
    let context = Context::new(hir, types, program);
    let Some(cause) = context.call_cause(caller, span, place, *kind) else {
        return error;
    };
    let (path, ending) = context.trace(cause);
    for (index, cause) in path.iter().enumerate() {
        let contract = context.contract(cause.target);
        let message = if index == 0 {
            format!(
                "Call to `{}` applies its {contract} effect `[{}]` to `{}`.",
                cause.name,
                effect_name(&cause.effect),
                place_name(hir, &cause.place),
            )
        } else {
            let previous = &path[index - 1];
            format!(
                "`{}` requires `[{}]` because it calls `{}`, whose {contract} effect `[{}]` applies to `{}`.",
                previous.name,
                effect_name(&previous.effect),
                cause.name,
                effect_name(&cause.effect),
                place_name(hir, &cause.place),
            )
        };
        error.notes.push(message);
        // Diagnostic labels belong to one source module. Cross-module causes
        // keep their qualified names in notes, never foreign byte offsets.
        if index > 0 && hir.functions[cause.caller].module == hir.functions[caller].module {
            error = error.with_label(
                cause.span.clone(),
                format!("this call requires `[{}]`", effect_name(&cause.effect)),
            );
        }
    }
    error.notes.push(ending);
    error
}

#[derive(Clone)]
struct Cause {
    caller: FunctionId,
    target: Option<FunctionId>,
    name: String,
    effect: Effect,
    place: Place,
    span: Range<usize>,
}

struct Context<'a> {
    hir: &'a PackageHir,
    types: &'a TypeInformation,
    program: &'a Program,
    calls: HashMap<(FunctionId, usize, usize), ExprId>,
}

impl<'a> Context<'a> {
    fn new(hir: &'a PackageHir, types: &'a TypeInformation, program: &'a Program) -> Self {
        let calls = hir
            .expressions
            .iter()
            .filter_map(|(id, expression)| {
                if !matches!(expression, hir::Expr::Call { .. }) {
                    return None;
                }
                let function = *hir.expression_functions.get(&id)?;
                let span = hir.expression_spans.get(&id)?;
                Some(((function, span.start, span.end), id))
            })
            .collect();
        Self {
            hir,
            types,
            program,
            calls,
        }
    }

    fn call_cause(
        &self,
        caller: FunctionId,
        span: &Range<usize>,
        place: &Place,
        kind: InvalidationKind,
    ) -> Option<Cause> {
        let call = self.calls.get(&(caller, span.start, span.end))?;
        let hir::Expr::Call { callee, .. } = &self.hir.expressions[*call] else {
            unreachable!("call index contains only calls")
        };
        let mut found = None;
        super::effects::visit_call_effects(
            self.types,
            *callee,
            false,
            |changed, change_kind, effect| {
                if found.is_none() && kind == change_kind && Place::from_hir(changed) == *place {
                    found = Some(effect.clone());
                }
            },
        );
        let effect = found?;
        let target = self.types.resolved_function_for_callee(*callee);
        let name = target.map(|id| self.function_name(id)).unwrap_or_else(|| {
            match &self.hir.expressions[*callee] {
                hir::Expr::Member { name, .. } => name.clone(),
                hir::Expr::Name(hir::ResolvedName::Local(local)) => {
                    self.hir.locals[*local].name.clone()
                }
                _ => "indirect callable".into(),
            }
        });
        Some(Cause {
            caller,
            target,
            name,
            effect,
            place: place.clone(),
            span: span.clone(),
        })
    }

    fn function_name(&self, id: FunctionId) -> String {
        let definition = &self.hir.functions[id];
        format!(
            "{}::{}",
            self.hir.modules[definition.module].name, definition.name
        )
    }

    fn contract(&self, target: Option<FunctionId>) -> &'static str {
        match target {
            None => "required",
            Some(id) if self.hir.external_functions.contains_key(&id) => "published",
            Some(id) if self.hir.functions[id].effects_explicit => "declared",
            Some(_) => "inferred",
        }
    }

    fn trace(&self, first: Cause) -> (Vec<Cause>, String) {
        // Choose a short non-recursive explanation deterministically. Bounds
        // affect only the explanation, never checking or effect contracts.
        const MAX_STEPS: usize = 8;
        const MAX_STATES: usize = 64;
        let mut fallback = vec![first];
        let mut queue = VecDeque::from([fallback.clone()]);
        let mut seen = HashSet::new();
        let mut limited = false;
        while let Some(path) = queue.pop_front() {
            if path.len() > fallback.len() {
                fallback = path.clone();
            }
            let cause = path.last().unwrap();
            let Some(target) = cause.target else {
                return (path, "The call is checked against its callable contract; no single implementation is assumed.".into());
            };
            let definition = &self.hir.functions[target];
            if definition.effects_explicit
                || definition.intrinsic.is_some()
                || self.hir.external_functions.contains_key(&target)
            {
                let ending = format!(
                    "`{}` exposes `[{}]` as its {} contract. Callers must respect this permission even when a particular execution would leave the storage unchanged.",
                    cause.name,
                    effect_name(&cause.effect),
                    self.contract(Some(target)),
                );
                return (path, ending);
            }
            if path.len() >= MAX_STEPS || seen.len() >= MAX_STATES {
                limited = true;
                continue;
            }
            if !seen.insert((target, cause.effect.clone())) {
                continue;
            }
            let affected = self.effect_places(target, &cause.effect);
            if affected.is_empty() {
                continue;
            }
            let Some(function) = self.program.functions.get(&target) else {
                continue;
            };
            let Some(provenance) = self.program.provenance.get(&target) else {
                continue;
            };
            for (block, basic_block) in function.blocks.iter().enumerate() {
                let Some(points) = &provenance.points[block] else {
                    continue;
                };
                for (index, operation) in basic_block.operations.iter().enumerate() {
                    let Some((changed, kind, span)) =
                        witness(operation, definition, cause.effect.kind)
                    else {
                        continue;
                    };
                    // A generic incoming loan can expand to the whole parameter.
                    // Keep a direct, disjoint sibling write out of the explanation.
                    if affected.iter().any(|place| place.root == changed.root)
                        && !affected
                            .iter()
                            .any(|place| super::mir::places_overlap(changed, place))
                    {
                        continue;
                    }
                    if !super::regions::invalidation_places(
                        operation,
                        function,
                        &points[index],
                        &self.program.reference_places,
                    )
                    .iter()
                    .any(|place| {
                        affected
                            .iter()
                            .any(|affected| super::mir::places_overlap(place, affected))
                    }) {
                        continue;
                    }
                    if let Some(next) = self.call_cause(target, span, changed, kind) {
                        if queue.len() + seen.len() < MAX_STATES {
                            let mut next_path = path.clone();
                            next_path.push(next);
                            queue.push_back(next_path);
                        } else {
                            limited = true;
                        }
                    } else if !self.calls.contains_key(&(target, span.start, span.end)) {
                        let action = if kind == InvalidationKind::Consume {
                            "moves"
                        } else {
                            "replaces"
                        };
                        let ending = format!(
                            "`{}` infers `[{}]` because its body {action} `{}`.",
                            cause.name,
                            effect_name(&cause.effect),
                            place_name(self.hir, changed)
                        );
                        return (path, ending);
                    }
                }
            }
        }
        let ending = if limited {
            "Further calls are omitted to keep this explanation bounded. The checked effect contract still permits invalidating the borrowed storage."
        } else {
            "No more body details are available for this effect. The checked contract permits invalidating the borrowed storage, so callers cannot keep using references that depend on it."
        }.into();
        (fallback, ending)
    }

    fn effect_places(&self, target: FunctionId, effect: &Effect) -> Vec<Place> {
        self.hir.functions[target].parameters.iter().filter(|parameter| {
            self.hir.locals[parameter.local].name == effect.target.root
                || matches!(parameter.ty.as_ref(),
                    Some(crate::ast::TypeExpr::Reference { group, .. }) if *group == effect.target.root)
        }).map(|parameter| {
            let mut place = Place::local(parameter.local);
            place.projections.extend(effect.target.children.iter().cloned().map(Projection::Field));
            place
        }).collect()
    }
}

fn witness<'a>(
    operation: &'a Operation,
    definition: &hir::Function,
    effect: EffectKind,
) -> Option<(&'a Place, InvalidationKind, &'a Range<usize>)> {
    match operation {
        Operation::Invalidate { place, kind, span }
            if matches!(
                (effect, kind),
                (EffectKind::Reshape, InvalidationKind::Reshape)
                    | (EffectKind::Consume, InvalidationKind::Consume)
            ) =>
        {
            Some((place, *kind, span))
        }
        Operation::Use {
            place,
            mode: UseMode::Move,
            span,
        } if effect == EffectKind::Consume => Some((place, InvalidationKind::Consume, span)),
        Operation::StoreBorrower {
            destination, span, ..
        } if effect == EffectKind::Reshape
            && destination.projections.is_empty()
            && destination
                .local_root()
                .is_some_and(|local| definition.receiver == Some(local)) =>
        {
            Some((destination, InvalidationKind::Reshape, span))
        }
        _ => None,
    }
}

fn effect_name(effect: &Effect) -> String {
    let kind = match effect.kind {
        EffectKind::Read => "read",
        EffectKind::Mut => "mut",
        EffectKind::Reshape => "reshape",
        EffectKind::Consume => "consume",
    };
    format!("{kind} {}", effect.target)
}

fn place_name(hir: &PackageHir, place: &Place) -> String {
    let mut name = match place.root {
        super::PlaceRoot::Local(local) => hir.locals[local].name.clone(),
        super::PlaceRoot::ParameterContents(local) => hir.locals[local].name.clone(),
        super::PlaceRoot::Temporary(_) => "temporary storage".into(),
    };
    for projection in &place.projections {
        match projection {
            Projection::Field(field) => {
                if !field.starts_with('$') {
                    name.push('.');
                }
                name.push_str(field);
            }
            Projection::Index {
                constant: Some(index),
                ..
            } => name.push_str(&format!("[{index}]")),
            Projection::Index { .. } => name.push_str("[?]"),
            Projection::Dereference => name.push_str(".*"),
        }
    }
    name
}
