//! Checked interface promises, separate from structural conformance and concrete identity.
use super::*;

impl Checker<'_> {
    /// Every interface implementation supplies an operation in its public contract.
    /// Algorithms which require only that contract belong in ordinary functions.
    pub(super) fn validate_interface_operations(&mut self) -> Result<(), FosterError> {
        for (_, record) in self
            .hir
            .records
            .iter()
            .filter(|(_, record)| record.interface)
        {
            if record.methods.iter().any(|method| !method.receiver) {
                return Err(FosterError::runtime("interface operations must be instance methods; use an ordinary function for factories and shared algorithms")
                    .with_source_module(self.hir.modules[record.module].name.clone())
                    .with_primary_label(record.span.clone(), "declare an overridable instance operation"));
            }
        }
        let functions = self
            .hir
            .functions
            .iter()
            .filter_map(|(id, function)| {
                if self.hir.composition_owners.contains_key(&id) || function.owner.is_none() {
                    return None;
                }
                let receiver = self
                    .functions
                    .get(&id)
                    .and_then(|signature| signature.parameters.first())
                    .map(|parameter| self.resolved(parameter.ty.clone()));
                let receiver = receiver.map(|ty| match ty {
                    Ty::Reference(_, value) => *value,
                    value => value,
                });
                let (owner, arguments) = match receiver {
                    Some(Ty::Record(owner, arguments)) if function.receiver.is_some() => {
                        (owner, arguments)
                    }
                    _ => {
                        let visible = self
                            .hir
                            .visible_types(function.module, function.owner.as_ref()?);
                        let [crate::types::NominalTypeId::Record(owner)] = visible.as_slice()
                        else {
                            return None;
                        };
                        (*owner, Vec::new())
                    }
                };
                self.hir.records[owner]
                    .interface
                    .then_some((id, owner, arguments))
            })
            .collect::<Vec<_>>();
        for (function, owner, arguments) in functions {
            let definition = self.hir.functions[function].clone();
            let name = definition.name.rsplit('.').next().unwrap();
            if definition.module != self.hir.records[owner].module {
                return Err(self.error(function, "interface defaults belong in the interface's declaring module; use an ordinary function for an imported interface's shared algorithm"));
            }
            if definition.receiver.is_none() || !definition.public {
                return Err(self.error(function, "interface implementations must be public instance operations; move shared algorithms and factories to ordinary functions"));
            }
            let signature = self.functions[&function].clone();
            let receiver = Ty::Record(owner, arguments.clone());
            let methods = self.effective_record_methods(owner, &arguments)?;
            let mut owner_generics = HashMap::new();
            super::composition::preserve_generics_for_operation(&receiver, &mut owner_generics);
            let method_generics = definition
                .type_parameters
                .iter()
                .filter(|name| {
                    !owner_generics.contains_key(*name)
                        && !crate::types::is_reference_parameter(name)
                })
                .enumerate()
                .map(|(i, name)| (name.clone(), Ty::Generic(format!("$operation{i}"))))
                .collect::<HashMap<_, _>>();
            let mut actual_generics = owner_generics.clone();
            actual_generics.extend(method_generics.clone());
            let mut found = false;
            for method in methods.into_iter().filter(|method| {
                method.name == name && method.parameters.len() + 1 == signature.parameters.len()
            }) {
                if method.type_parameters.len() != method_generics.len() {
                    continue;
                }
                let Ok(method) = self.align_required_groups(&method, &signature, function) else {
                    continue;
                };
                let mut required_generics = owner_generics.clone();
                required_generics.extend(
                    method
                        .type_parameters
                        .iter()
                        .enumerate()
                        .map(|(i, name)| (name.clone(), Ty::Generic(format!("$operation{i}"))))
                        .collect::<HashMap<_, _>>(),
                );
                let substitutions = self.substitutions.clone();
                let next_variable = self.next_variable;
                let parameters_match = method
                    .parameters
                    .iter()
                    .zip(signature.parameters.iter().skip(1))
                    .all(|(expected, actual)| {
                        if expected.mode != actual.mode {
                            return false;
                        }
                        let parameter = |ty: &Ty, mode: crate::ast::ParameterMode| match ty {
                            Ty::Reference(_, value)
                                if mode == crate::ast::ParameterMode::Borrow =>
                            {
                                *value.clone()
                            }
                            value => value.clone(),
                        };
                        let expected = self.instantiate(
                            parameter(&expected.ty, expected.mode),
                            &mut required_generics.clone(),
                        );
                        let mut actual_type = parameter(&actual.ty, actual.mode);
                        if let Ty::Generic(name) = &actual_type
                            && crate::types::is_reference_parameter(name)
                            && let Some(contract) = self.reference_contracts.get(name)
                        {
                            actual_type = contract.clone();
                        }
                        let actual = self.instantiate(actual_type, &mut actual_generics.clone());
                        self.unify(expected, actual, function).is_ok()
                    });
                self.substitutions = substitutions;
                self.next_variable = next_variable;
                if parameters_match {
                    self.check_method_implementation(function, owner, &arguments, &method)?;
                    found = true;
                    break;
                }
            }
            if !found {
                return Err(self.error(function, format!("interface method `{name}` has no matching declared operation; declare the operation in the interface or use an ordinary function for the shared algorithm")));
            }
        }
        Ok(())
    }

    pub(super) fn require_interface(&self, ty: &Ty) -> Result<(), FosterError> {
        let valid = match ty {
            Ty::Record(id, _) => self.hir.records[*id].interface,
            Ty::Sequence(_) => true,
            Ty::Intersection(members) => members
                .iter()
                .all(|member| self.require_interface(member).is_ok()),
            _ => false,
        };
        if valid {
            Ok(())
        } else {
            Err(FosterError::runtime(format!(
                "`{}` is a concrete type; implementation clauses require interfaces",
                self.describe(ty)
            )))
        }
    }

    pub(super) fn validate_interface_implementations(&mut self) -> Result<(), FosterError> {
        let site = self.hir.functions.iter().next().map(|(id, _)| id);
        for (owner, definition) in self
            .hir
            .records
            .iter()
            .map(|(id, d)| (id, d.clone()))
            .collect::<Vec<_>>()
        {
            if definition.interface
                || definition.intrinsic
                || self.hir.compiled_modules.contains(&definition.module)
            {
                continue;
            }
            let arguments = definition
                .parameters
                .iter()
                .map(|p| Ty::Generic(p.clone()))
                .collect::<Vec<_>>();
            let declaration_site = self
                .hir
                .functions
                .iter()
                .find(|(id, function)| {
                    function.owner.as_deref() == Some(definition.name.as_str())
                        && (function.module == definition.module
                            || self.hir.composition_owners.get(id) == Some(&definition.module))
                })
                .map(|(id, _)| id)
                .or_else(|| {
                    self.hir
                        .functions
                        .iter()
                        .find(|(_, function)| function.module == definition.module)
                        .map(|(id, _)| id)
                });
            let methods = self.effective_record_methods(owner, &arguments)?;
            for method in methods {
                let substitutions = self.substitutions.clone();
                let next_variable = self.next_variable;
                let Some(site) = declaration_site.or(site) else {
                    return Err(FosterError::runtime(format!(
                        "type `{}` is missing required method `{}`",
                        definition.name, method.name
                    ))
                    .with_source_module(self.hir.modules[definition.module].name.clone())
                    .with_primary_label(
                        definition.span.clone(),
                        "implement every declared interface function",
                    ));
                };
                self.check_method_implementation(site, owner, &arguments, &method)
                    .map_err(|error| {
                        if error.message.contains("missing required method") {
                            FosterError::runtime(format!(
                                "type `{}` is missing required method `{}`",
                                definition.name, method.name
                            ))
                            .with_source_module(self.hir.modules[definition.module].name.clone())
                            .with_primary_label(
                                definition.span.clone(),
                                "implement every declared interface function",
                            )
                        } else {
                            error
                        }
                    })?;
                self.substitutions = substitutions;
                self.next_variable = next_variable;
            }
        }
        for (module, implementation) in self.hir.interface_impls.clone() {
            if implementation.interfaces.is_empty() || self.hir.compiled_modules.contains(&module) {
                continue;
            }
            let implementation_site = self
                .hir
                .functions
                .iter()
                .find(|(_, function)| {
                    function.module == module
                        && function.owner.as_deref() == Some(implementation.owner.as_str())
                        && implementation.span.start <= function.span.start
                        && function.span.end <= implementation.span.end
                })
                .map(|(id, _)| id)
                .or(site);
            let bindings = implementation
                .parameters
                .iter()
                .map(|p| (p.clone(), Ty::Generic(p.clone())))
                .collect();
            let target = implementation.target.clone().unwrap_or_else(|| {
                crate::ast::TypeExpr::Named(
                    implementation.owner.clone(),
                    implementation
                        .parameters
                        .iter()
                        .map(|p| crate::ast::TypeExpr::Named(p.clone(), vec![]))
                        .collect(),
                )
            });
            let target = self.annotation_type(module, &target, &bindings)?;
            let owner_module = match &target {
                Ty::Record(owner, _) if self.hir.records[*owner].interface => {
                    return Err(FosterError::runtime(
                        "interface inheritance belongs in the interface declaration; an impl clause requires a concrete target",
                    ));
                }
                Ty::Record(owner, _) => Some(self.hir.records[*owner].module),
                Ty::Variant(owner, _) => Some(self.hir.variant_types[*owner].module),
                _ => None,
            };
            if owner_module.is_some_and(|owner| owner != module) {
                return Err(FosterError::runtime(
                    "an interface implementation must be declared in the concrete type's defining module",
                ));
            }
            for interface in implementation.interfaces {
                let required = self.annotation_type(module, &interface, &bindings)?;
                self.require_interface(&required)?;
                let public = match &target {
                    Ty::Record(id, _) => self.hir.records[*id].public,
                    Ty::Variant(id, _) => self.hir.variant_types[*id].public,
                    _ => true,
                };
                if public && let Some(private) = self.private_type_in(&required) {
                    return Err(FosterError::runtime(format!(
                        "public type `{}` implements private interface `{private}`",
                        implementation.owner
                    )));
                }
                let Some(site) = implementation_site else {
                    return Err(FosterError::runtime(
                        "interface implementation has no implementing functions",
                    ));
                };
                self.coerce_constraint(required, target.clone(), site)?;
            }
        }
        Ok(())
    }
}
