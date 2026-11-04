//! Materialize explicitly resolved defaults before inference, preserving their lexical scope.
use super::*;
use crate::types::NominalTypeId;
use std::collections::HashSet;

mod selection;
use selection::{resolve_candidates, selections_for};

#[derive(Clone)]
struct Candidate {
    module: ModuleId,
    source: ast::Function,
    original: FunctionId,
    substitutions: HashMap<String, ast::TypeExpr>,
}

struct Owner {
    span: std::ops::Range<usize>,
    nominal: NominalTypeId,
    module: ModuleId,
    name: String,
    public: bool,
    parameters: Vec<String>,
    compositions: Vec<ast::TypeExpr>,
}

pub(super) fn materialize(
    hir: &mut PackageHir,
    package: &Package,
    source_functions: &HashMap<(ModuleId, usize), FunctionId>,
) -> Result<(), FosterError> {
    // Imported materialized methods still live in the donor's lexical module.
    // Restore compiler identities in their checked signatures so a private
    // recipient type remains accessible without making it public to consumers.
    let imported = hir
        .external_functions
        .keys()
        .copied()
        .filter(|function| hir.composition_owners.contains_key(function))
        .collect::<Vec<_>>();
    for function in imported {
        let mut definition = hir.functions[function].clone();
        for ty in definition
            .parameters
            .iter_mut()
            .filter_map(|p| p.ty.as_mut())
        {
            *ty = qualify(hir, definition.module, ty);
        }
        if let Some(ty) = &mut definition.return_type {
            *ty = qualify(hir, definition.module, ty);
        }
        hir.functions[function] = definition;
    }
    let owners = hir
        .records
        .iter()
        .map(|(id, record)| Owner {
            span: record.span.clone(),
            nominal: NominalTypeId::Record(id),
            module: record.module,
            name: record.name.clone(),
            public: record.public,
            parameters: record.parameters.clone(),
            compositions: record.compositions.clone(),
        })
        .chain(hir.variant_types.iter().map(|(id, variant)| Owner {
            span: variant.span.clone(),
            nominal: NominalTypeId::Variant(id),
            module: variant.module,
            name: variant.name.clone(),
            public: variant.public,
            parameters: variant.parameters.clone(),
            compositions: variant.compositions.clone(),
        }))
        .collect::<Vec<_>>();
    for (module_name, source) in &package.modules {
        if let Some(program) = &source.program {
            let module = hir.modules_by_name[module_name];
            for implementation in program
                .implementations
                .iter()
                .filter(|item| !item.selections.is_empty())
            {
                if !hir.modules[module]
                    .records
                    .contains_key(&implementation.owner)
                    && !hir.modules[module]
                        .variant_types
                        .contains_key(&implementation.owner)
                {
                    return Err(FosterError::runtime(
                        "default selections must be in the owner's declaring module",
                    )
                    .with_source_module(module_name.clone())
                    .with_primary_label(
                        implementation.span.clone(),
                        "this implementation cannot select defaults for that owner",
                    ));
                }
            }
        }
    }
    let mut pending = Vec::new();
    for record in owners {
        // Compiled modules already contain their materialized implementations.
        let source = &package.modules[&hir.modules[record.module].name];
        if hir.compiled_modules.contains(&record.module)
            || (source.origin == crate::package::ModuleOrigin::Dependency
                && source.source_path.is_none())
        {
            continue;
        }
        let arguments = record
            .parameters
            .iter()
            .map(|name| ast::TypeExpr::Named(name.clone(), vec![]))
            .collect::<Vec<_>>();
        let selections = selections_for(hir, package, &record, &arguments)?;
        if record.compositions.is_empty() && selections.is_empty() {
            continue;
        }
        let mut candidates = Vec::new();
        for composition in &record.compositions {
            collect_type(
                hir,
                package,
                source_functions,
                record.module,
                composition,
                &mut HashSet::new(),
                &mut candidates,
            )?;
        }
        if let Some(program) = &package.modules[&hir.modules[record.module].name].program {
            for (index, source) in program.functions.iter().enumerate() {
                if source.owner.as_deref() == Some(record.name.as_str())
                    && source.receiver
                    && source.constraints.is_empty()
                {
                    let Some(ast::TypeExpr::Named(_, patterns)) = source
                        .parameters
                        .first()
                        .and_then(|parameter| parameter.ty.as_ref())
                    else {
                        continue;
                    };
                    let mut substitutions = HashMap::new();
                    if patterns.len() != arguments.len()
                        || !patterns.iter().zip(&arguments).all(|(pattern, actual)| {
                            match_default_argument(
                                pattern,
                                actual,
                                &source.type_parameters,
                                &mut substitutions,
                            )
                        })
                    {
                        continue;
                    }
                    candidates.push(Candidate {
                        module: record.module,
                        source: source.clone(),
                        original: source_functions[&(record.module, index)],
                        substitutions,
                    });
                }
            }
        }
        let groups = resolve_candidates(
            hir,
            package,
            source_functions,
            &record,
            &arguments,
            candidates,
            selections,
            &mut HashSet::new(),
        )?;
        for group in groups {
            let mut functions = Vec::new();
            for mut candidate in group.candidates {
                let member = candidate.source.name.rsplit('.').next().unwrap().to_owned();
                let mut generic_names = record.parameters.clone();
                for name in &candidate.source.type_parameters {
                    if !candidate.substitutions.contains_key(name) && !generic_names.contains(name)
                    {
                        generic_names.push(name.clone());
                    }
                }
                let own = hir.functions[candidate.original].module == record.module
                    && candidate.source.owner.as_deref() == Some(record.name.as_str());
                let function = if own {
                    candidate.original
                } else {
                    // Keep donor methods in their original module: names, imports, and private
                    // helpers in a default body must not resolve in the recipient's scope.
                    let alias = type_identity(hir, record.nominal);
                    let mut definition = hir.functions[candidate.original].clone();
                    // A donor's inferred effects describe its old receiver. Re-infer them
                    // for the recipient, while preserving explicit template annotations,
                    // exactly as for a source-defined inherited body.
                    if hir.external_functions.contains_key(&candidate.original) {
                        assert_eq!(
                            definition.parameters.len(),
                            candidate.source.parameters.len()
                        );
                        for (parameter, source) in definition
                            .parameters
                            .iter_mut()
                            .zip(&candidate.source.parameters)
                        {
                            parameter.ty = match source.ty.clone() {
                                Some(ast::TypeExpr::Reference { group, value })
                                    if parameter.mode == ast::ParameterMode::Borrow
                                        && group == source.name =>
                                {
                                    Some(*value)
                                }
                                annotation => annotation,
                            };
                            parameter.type_span = source.type_span.clone();
                        }
                        definition.return_type = candidate.source.return_type.clone();
                        definition.effects = candidate.source.effects.clone();
                        definition.effects_explicit = candidate.source.effects_explicit;

                        definition.suspends = candidate.source.suspends;
                    }
                    definition.public &= record.public;
                    definition.name =
                        format!("{}.{member}$default{}", record.name, hir.functions.len());
                    definition.owner = Some(record.name.clone());
                    definition.body = crate::block::Block::new();
                    definition.receiver = None;
                    definition.type_parameters = generic_names;
                    for annotation in definition
                        .parameters
                        .iter_mut()
                        .filter_map(|p| p.ty.as_mut())
                    {
                        *annotation = substitute(annotation, &candidate.substitutions);
                    }
                    definition.parameters[0].ty =
                        Some(ast::TypeExpr::Named(alias, arguments.clone()));
                    if let Some(result) = &mut definition.return_type {
                        *result = substitute(result, &candidate.substitutions);
                    }
                    candidate.source.type_parameters = definition.type_parameters.clone();
                    let function = hir.functions.alloc(definition);
                    hir.composition_owners.insert(function, record.module);
                    hir.composition_dispatch.insert(candidate.original);
                    hir.composition_dispatch.insert(function);
                    pending.push((function, candidate));
                    function
                };
                functions.push(function);
            }
            let function = functions[group.winner];
            for &other in &functions {
                if other != function {
                    hir.composition_checks.push((other, function));
                }
            }
            let member = group.key.0;
            if hir.functions[function].name.contains("$default") {
                let name = format!("{}.{member}", record.name);
                hir.functions[function].name = name.clone();
                hir.modules[record.module]
                    .functions
                    .entry(name)
                    .or_default()
                    .push(function);
            }
        }
    }
    // All winners are registered before any inherited body is lowered.
    for (function, candidate) in pending {
        let imports = hir.modules[candidate.module]
            .imports
            .iter()
            .map(|(k, v)| (k.clone(), *v))
            .collect();
        let first_closure = hir.functions.len();
        FunctionLowerer {
            hir,
            module: candidate.module,
            function,
            imports: &imports,
            locals: HashMap::new(),
            captures: Vec::new(),
            self_name: None,
            loop_depth: 0,
            named_scopes: Vec::new(),
        }
        .lower_function(&candidate.source)?;
        // Nested closures retain the donor's lexical scope and specialize owner parameters.
        let owner_module = hir.composition_owners[&function];
        for (id, closure) in hir.functions.iter_mut().skip(first_closure) {
            hir.composition_owners.insert(id, owner_module);
            for annotation in closure.parameters.iter_mut().filter_map(|p| p.ty.as_mut()) {
                *annotation = substitute(annotation, &candidate.substitutions);
            }
            if let Some(result) = &mut closure.return_type {
                *result = substitute(result, &candidate.substitutions);
            }
        }
    }
    Ok(())
}

fn collect(
    hir: &mut PackageHir,
    package: &Package,
    sources: &HashMap<(ModuleId, usize), FunctionId>,
    record: RecordId,
    arguments: &[ast::TypeExpr],
    visiting: &mut HashSet<RecordId>,
) -> Result<Vec<Candidate>, FosterError> {
    if !visiting.insert(record) {
        return Err(FosterError::runtime(format!(
            "type `{}` has a cyclic composed contract",
            hir.records[record].name
        )));
    }
    let definition = hir.records[record].clone();
    let substitutions = definition
        .parameters
        .iter()
        .cloned()
        .zip(arguments.iter().cloned())
        .collect::<HashMap<_, _>>();
    let mut candidates = Vec::new();
    for composition in &definition.compositions {
        collect_type(
            hir,
            package,
            sources,
            definition.module,
            &substitute(composition, &substitutions),
            visiting,
            &mut candidates,
        )?;
    }
    // A concrete implementation's private representation is not part of its
    // composable contract. Its methods remain implementations of that concrete
    // type, rather than default bodies transplanted onto a storage-free view.
    if definition.interface
        && let Some(program) = &package.modules[&hir.modules[definition.module].name].program
    {
        for (index, source) in program.functions.iter().enumerate() {
            let original = sources[&(definition.module, index)];
            let source = if let Some(external) = hir.external_functions.get(&original) {
                let Some(template) = external.context.default_template.as_ref() else {
                    continue;
                };
                template
            } else {
                source
            };
            if source.owner.as_deref() != Some(definition.name.as_str())
                || !source.receiver
                || !source.public
                || source.intrinsic.is_some()
                || !source.constraints.is_empty()
            {
                continue;
            }
            let mut method_substitutions = substitutions.clone();
            if let Some(ast::TypeExpr::Named(_, parameters)) =
                source.parameters.first().and_then(|p| p.ty.as_ref())
            {
                let mut bindings = HashMap::new();
                if parameters.len() != arguments.len()
                    || !parameters.iter().zip(arguments).all(|(pattern, actual)| {
                        match_default_argument(
                            pattern,
                            actual,
                            &source.type_parameters,
                            &mut bindings,
                        )
                    })
                {
                    continue;
                }
                method_substitutions.extend(bindings);
            }
            candidates.push(Candidate {
                module: definition.module,
                source: source.clone(),
                original,
                substitutions: method_substitutions,
            });
        }
    }
    let owner = Owner {
        span: definition.span.clone(),
        nominal: NominalTypeId::Record(record),
        module: definition.module,
        name: definition.name.clone(),
        public: definition.public,
        parameters: definition.parameters.clone(),
        compositions: definition
            .compositions
            .iter()
            .map(|ty| substitute(ty, &substitutions))
            .collect(),
    };
    let selections = selections_for(hir, package, &owner, arguments)?;
    let groups = resolve_candidates(
        hir, package, sources, &owner, arguments, candidates, selections, visiting,
    )?;
    visiting.remove(&record);
    Ok(groups
        .into_iter()
        .map(|mut group| group.candidates.swap_remove(group.winner))
        .collect())
}

fn collect_type(
    hir: &mut PackageHir,
    package: &Package,
    sources: &HashMap<(ModuleId, usize), FunctionId>,
    module: ModuleId,
    ty: &ast::TypeExpr,
    visiting: &mut HashSet<RecordId>,
    result: &mut Vec<Candidate>,
) -> Result<(), FosterError> {
    let (module, expanded) = expand_interface_alias(hir, module, ty);
    let ty = &expanded;
    match ty {
        ast::TypeExpr::Intersection(members) => {
            for member in members {
                collect_type(hir, package, sources, module, member, visiting, result)?;
            }
        }
        ast::TypeExpr::Named(name, arguments) => {
            if let Some(NominalTypeId::Record(record)) = resolve(hir, module, name) {
                let arguments = arguments
                    .iter()
                    .map(|argument| qualify(hir, module, argument))
                    .collect::<Vec<_>>();
                result.extend(collect(
                    hir, package, sources, record, &arguments, visiting,
                )?);
            }
        }
        _ => {}
    }
    Ok(())
}

fn expand_interface_alias(
    hir: &mut PackageHir,
    mut module: ModuleId,
    ty: &ast::TypeExpr,
) -> (ModuleId, ast::TypeExpr) {
    let mut current = ty.clone();
    let mut seen = HashSet::new();
    loop {
        let ast::TypeExpr::Named(name, arguments) = &current else {
            break;
        };
        let Some(NominalTypeId::Variant(id)) = resolve(hir, module, name) else {
            break;
        };
        let definition = hir.variant_types[id].clone();
        if definition.kind != ast::VariantKind::Alias
            || !seen.insert(id)
            || definition.parameters.len() != arguments.len()
        {
            break;
        }
        let Some(target) = definition
            .alternatives
            .first()
            .and_then(|id| hir.variants[*id].member.clone())
        else {
            break;
        };
        let bindings = definition
            .parameters
            .iter()
            .cloned()
            .zip(arguments.iter().map(|ty| qualify(hir, module, ty)))
            .collect();
        current = substitute(&target, &bindings);
        module = definition.module;
    }
    (module, current)
}

fn resolve(hir: &PackageHir, module: ModuleId, name: &str) -> Option<NominalTypeId> {
    if let Some(found) = hir.composition_types.get(name) {
        return Some(*found);
    }
    let found = hir.visible_types(module, name);
    (found.len() == 1).then(|| found[0])
}

fn type_identity(hir: &mut PackageHir, nominal: NominalTypeId) -> String {
    let name = format!("$composition{nominal:?}");
    hir.composition_types.insert(name.clone(), nominal);
    name
}

fn qualify(hir: &mut PackageHir, module: ModuleId, ty: &ast::TypeExpr) -> ast::TypeExpr {
    match ty {
        ast::TypeExpr::Named(name, arguments) => {
            let name = resolve(hir, module, name)
                .map(|nominal| type_identity(hir, nominal))
                .unwrap_or_else(|| name.clone());
            ast::TypeExpr::Named(
                name,
                arguments
                    .iter()
                    .map(|argument| qualify(hir, module, argument))
                    .collect(),
            )
        }
        ast::TypeExpr::Intersection(members) => {
            ast::TypeExpr::Intersection(members.iter().map(|ty| qualify(hir, module, ty)).collect())
        }
        ast::TypeExpr::Reference { group, value } => ast::TypeExpr::Reference {
            group: group.clone(),
            value: Box::new(qualify(hir, module, value)),
        },
        ast::TypeExpr::Function {
            parameters,
            parameter_modes,
            result,
            effects,
            suspends,
        } => ast::TypeExpr::Function {
            parameters: parameters
                .iter()
                .map(|ty| qualify(hir, module, ty))
                .collect(),
            parameter_modes: parameter_modes.clone(),
            result: Box::new(qualify(hir, module, result)),
            effects: effects.clone(),
            suspends: *suspends,
        },
        ast::TypeExpr::Unit => ast::TypeExpr::Unit,
    }
}

fn substitute(ty: &ast::TypeExpr, substitutions: &HashMap<String, ast::TypeExpr>) -> ast::TypeExpr {
    use ast::TypeExpr;
    match ty {
        TypeExpr::Named(name, arguments) => {
            if arguments.is_empty()
                && let Some(value) = substitutions.get(name)
            {
                return value.clone();
            }
            TypeExpr::Named(
                name.clone(),
                arguments
                    .iter()
                    .map(|ty| substitute(ty, substitutions))
                    .collect(),
            )
        }
        TypeExpr::Intersection(members) => TypeExpr::Intersection(
            members
                .iter()
                .map(|ty| substitute(ty, substitutions))
                .collect(),
        ),
        TypeExpr::Reference { group, value } => TypeExpr::Reference {
            group: group.clone(),
            value: Box::new(substitute(value, substitutions)),
        },
        TypeExpr::Function {
            parameters,
            parameter_modes,
            result,
            effects,
            suspends,
        } => TypeExpr::Function {
            parameters: parameters
                .iter()
                .map(|ty| substitute(ty, substitutions))
                .collect(),
            parameter_modes: parameter_modes.clone(),
            result: Box::new(substitute(result, substitutions)),
            effects: effects.clone(),
            suspends: *suspends,
        },
        TypeExpr::Unit => TypeExpr::Unit,
    }
}

/// Specialized defaults apply only when the declared interface arguments match.
fn match_default_argument(
    pattern: &ast::TypeExpr,
    actual: &ast::TypeExpr,
    parameters: &[String],
    bindings: &mut HashMap<String, ast::TypeExpr>,
) -> bool {
    use ast::TypeExpr as T;
    match (pattern, actual) {
        (T::Named(name, nested), actual) if nested.is_empty() && parameters.contains(name) => {
            if let Some(bound) = bindings.get(name) {
                bound == actual
            } else {
                bindings.insert(name.clone(), actual.clone());
                true
            }
        }
        (T::Named(left, a), T::Named(right, b)) => {
            left == right
                && a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|(a, b)| match_default_argument(a, b, parameters, bindings))
        }
        (T::Reference { value: a, .. }, T::Reference { value: b, .. }) => {
            match_default_argument(a, b, parameters, bindings)
        }
        _ => pattern == actual,
    }
}
