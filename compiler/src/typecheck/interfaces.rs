//! Checked interface promises, separate from structural conformance and concrete identity.
use super::*;

impl Checker<'_> {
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
