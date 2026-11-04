use super::*;

type Key = (String, String);
pub(super) struct Group {
    pub key: Key,
    pub candidates: Vec<Candidate>,
    pub winner: usize,
}

pub(super) fn selections_for(
    hir: &PackageHir,
    package: &Package,
    owner: &Owner,
    arguments: &[ast::TypeExpr],
) -> Result<Vec<ast::DefaultSelection>, FosterError> {
    let Some(program) = &package.modules[&hir.modules[owner.module].name].program else {
        return Ok(Vec::new());
    };
    let mut result = Vec::new();
    for implementation in program
        .implementations
        .iter()
        .filter(|item| item.owner == owner.name && !item.selections.is_empty())
    {
        let patterns = match &implementation.target {
            Some(ast::TypeExpr::Named(_, arguments)) => arguments.clone(),
            None => implementation
                .parameters
                .iter()
                .map(|name| ast::TypeExpr::Named(name.clone(), vec![]))
                .collect(),
            _ => unreachable!(),
        };
        // Selection belongs to the nominal declaration, not to a conditional specialization.
        let mut names = HashSet::new();
        let unconditional = implementation.constraints.is_empty()
            && patterns.len() == owner.parameters.len()
            && patterns.iter().all(|ty| matches!(ty, ast::TypeExpr::Named(name, args)
                if args.is_empty() && implementation.parameters.contains(name) && names.insert(name.clone())));
        if !unconditional {
            return Err(problem(
                hir,
                owner,
                implementation.span.clone(),
                "default selections require an unconstrained implementation of the complete generic owner",
            ));
        }
        let bindings = patterns
            .iter()
            .zip(arguments)
            .map(|(pattern, argument)| {
                let ast::TypeExpr::Named(name, _) = pattern else {
                    unreachable!()
                };
                (name.clone(), argument.clone())
            })
            .collect();
        for selection in &implementation.selections {
            let mut selection = selection.clone();
            selection.interface = substitute(&selection.interface, &bindings);
            result.push(selection);
        }
    }
    Ok(result)
}

fn problem(
    hir: &PackageHir,
    owner: &Owner,
    span: std::ops::Range<usize>,
    message: impl Into<String>,
) -> FosterError {
    let message = message.into();
    FosterError::runtime(message.clone())
        .with_source_module(hir.modules[owner.module].name.clone())
        .with_primary_label(span, message)
}

fn key(hir: &mut PackageHir, owner: &Owner, candidate: &Candidate) -> Key {
    let mut generics = owner.parameters.clone();
    for name in &candidate.source.type_parameters {
        if !candidate.substitutions.contains_key(name) && !generics.contains(name) {
            generics.push(name.clone());
        }
    }
    let canonical = generics
        .into_iter()
        .enumerate()
        .map(|(index, name)| {
            (
                name,
                ast::TypeExpr::Named(format!("$generic{index}"), vec![]),
            )
        })
        .collect();
    let parameters = candidate
        .source
        .parameters
        .iter()
        .skip(1)
        .map(|parameter| {
            parameter.ty.as_ref().map(|ty| {
                let ty = match ty {
                    ast::TypeExpr::Reference { group, value } if group == &parameter.name => {
                        value.as_ref()
                    }
                    ty => ty,
                };
                let ty = substitute(&substitute(ty, &candidate.substitutions), &canonical);
                qualify(hir, candidate.module, &ty)
            })
        })
        .collect::<Vec<_>>();
    (
        candidate.source.name.rsplit('.').next().unwrap().to_owned(),
        format!("{parameters:?}"),
    )
}

fn identity(
    hir: &mut PackageHir,
    candidate: &Candidate,
) -> (FunctionId, BTreeMap<String, ast::TypeExpr>) {
    (
        candidate.original,
        candidate
            .substitutions
            .iter()
            .map(|(name, ty)| (name.clone(), qualify(hir, candidate.module, ty)))
            .collect(),
    )
}

fn inherited_interfaces(
    hir: &mut PackageHir,
    module: ModuleId,
    ty: &ast::TypeExpr,
    path: &mut HashSet<RecordId>,
    result: &mut Vec<(RecordId, Vec<ast::TypeExpr>)>,
) {
    let (module, expanded) = expand_interface_alias(hir, module, ty);
    let ty = &expanded;
    match ty {
        ast::TypeExpr::Intersection(members) => {
            for member in members {
                inherited_interfaces(hir, module, member, path, result);
            }
        }
        ast::TypeExpr::Named(name, arguments) => {
            let Some(NominalTypeId::Record(id)) = resolve(hir, module, name) else {
                return;
            };
            if !hir.records[id].interface || !path.insert(id) {
                return;
            }
            let arguments = arguments
                .iter()
                .map(|arg| qualify(hir, module, arg))
                .collect::<Vec<_>>();
            if !result.contains(&(id, arguments.clone())) {
                result.push((id, arguments.clone()));
            }
            let definition = hir.records[id].clone();
            let bindings = definition
                .parameters
                .iter()
                .cloned()
                .zip(arguments)
                .collect();
            for parent in &definition.compositions {
                inherited_interfaces(
                    hir,
                    definition.module,
                    &substitute(parent, &bindings),
                    path,
                    result,
                );
            }
            path.remove(&id);
        }
        _ => {}
    }
}

pub(super) fn resolve_candidates(
    hir: &mut PackageHir,
    package: &Package,
    sources: &HashMap<(ModuleId, usize), FunctionId>,
    owner: &Owner,
    _arguments: &[ast::TypeExpr],
    candidates: Vec<Candidate>,
    selections: Vec<ast::DefaultSelection>,
    visiting: &mut HashSet<RecordId>,
) -> Result<Vec<Group>, FosterError> {
    let mut groups = BTreeMap::<Key, Vec<Candidate>>::new();
    for candidate in candidates {
        let group = groups.entry(key(hir, owner, &candidate)).or_default();
        let candidate_id = identity(hir, &candidate);
        if !group
            .iter()
            .any(|existing| identity(hir, existing) == candidate_id)
        {
            group.push(candidate);
        }
    }
    let mut choices = BTreeMap::<Key, usize>::new();
    if !selections.is_empty() {
        let mut inherited = Vec::new();
        for ty in &owner.compositions {
            inherited_interfaces(hir, owner.module, ty, &mut HashSet::new(), &mut inherited);
        }
        for selection in selections {
            let (provider_module, expanded) =
                expand_interface_alias(hir, owner.module, &selection.interface);
            let ast::TypeExpr::Named(name, requested) = &expanded else {
                return Err(problem(
                    hir,
                    owner,
                    selection.span,
                    "a default selection must name a single interface, not an intersection",
                ));
            };
            let Some(NominalTypeId::Record(provider)) = resolve(hir, provider_module, name) else {
                return Err(problem(
                    hir,
                    owner,
                    selection.span,
                    format!("unknown interface `{name}` in default selection"),
                ));
            };
            let requested = requested
                .iter()
                .map(|ty| qualify(hir, provider_module, ty))
                .collect::<Vec<_>>();
            let matches = inherited
                .iter()
                .filter(|(id, args)| {
                    *id == provider && (requested.is_empty() || *args == requested)
                })
                .cloned()
                .collect::<Vec<_>>();
            if matches.len() != 1 {
                return Err(problem(
                    hir,
                    owner,
                    selection.span,
                    format!(
                        "default selection `{name}.{}` must name one inherited interface instantiation; specify its type arguments when ambiguous",
                        selection.method
                    ),
                ));
            }
            let mut provided = collect(hir, package, sources, provider, &matches[0].1, visiting)?;
            provided.retain(|candidate| {
                candidate.source.name.rsplit('.').next() == Some(selection.method.as_str())
            });
            if provided.is_empty() {
                return Err(problem(
                    hir,
                    owner,
                    selection.span,
                    format!(
                        "interface `{name}` has no public default method `{}`",
                        selection.method
                    ),
                ));
            }
            for candidate in provided {
                let key = key(hir, owner, &candidate);
                let candidate_id = identity(hir, &candidate);
                let Some(group) = groups.get(&key) else {
                    return Err(problem(
                        hir,
                        owner,
                        selection.span.clone(),
                        "selected default is not inherited by this owner",
                    ));
                };
                let Some(index) = group
                    .iter()
                    .position(|item| identity(hir, item) == candidate_id)
                else {
                    return Err(problem(
                        hir,
                        owner,
                        selection.span.clone(),
                        "selected default is not inherited by this owner",
                    ));
                };
                if choices.insert(key, index).is_some() {
                    return Err(problem(
                        hir,
                        owner,
                        selection.span.clone(),
                        format!(
                            "duplicate or conflicting default selections for `{}`",
                            selection.method
                        ),
                    ));
                }
            }
        }
    }
    let mut resolved = Vec::new();
    for (key, candidates) in groups {
        let own = candidates
            .iter()
            .enumerate()
            .filter(|(_, candidate)| {
                candidate.module == owner.module
                    && candidate.source.owner.as_deref() == Some(owner.name.as_str())
            })
            .map(|(index, _)| index)
            .collect::<Vec<_>>();
        if own.len() > 1 {
            return Err(problem(
                hir,
                owner,
                owner.span.clone(),
                format!(
                    "duplicate or ambiguous local defaults for method `{}`",
                    key.0
                ),
            ));
        }
        let own = own.first().copied();
        let winner = if let Some(index) = own {
            if choices.contains_key(&key) {
                return Err(problem(
                    hir,
                    owner,
                    owner.span.clone(),
                    format!(
                        "local method `{}` conflicts with a use selection; remove the selection",
                        key.0
                    ),
                ));
            }
            index
        } else if let Some(index) = choices.remove(&key) {
            index
        } else if candidates.len() == 1 {
            0
        } else {
            return Err(problem(
                hir,
                owner,
                owner.span.clone(),
                format!(
                    "ambiguous defaults for method `{}` on `{}`; add `use Interface.{}` in its impl block or define a local method",
                    key.0, owner.name, key.0
                ),
            ));
        };
        resolved.push(Group {
            key,
            candidates,
            winner,
        });
    }
    Ok(resolved)
}
