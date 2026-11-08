//! Structural requirements on implementation parameters, independent of value representation.
use super::*;

impl Checker<'_> {
    pub(super) fn check_unconditional_constraints(
        &mut self,
        target: FunctionId,
        bindings: &HashMap<String, Ty>,
    ) -> Result<(), FosterError> {
        let previous = self.suppress_constraint_assumptions;
        self.suppress_constraint_assumptions = true;
        let result = self.check_constraints_with_bindings(target, target, bindings);
        self.suppress_constraint_assumptions = previous;
        result
    }
    pub(super) fn validate_constraints(&mut self) -> Result<(), FosterError> {
        for (function, definition) in self.hir.functions.iter() {
            if definition
                .constraints
                .iter()
                .any(|constraint| !crate::types::is_reference_parameter(&constraint.parameter))
                && definition.receiver.is_some()
            {
                let receiver = self.functions[&function].parameters[0].ty.clone();
                let methods = match receiver {
                    Ty::Record(record, arguments) => {
                        self.effective_record_methods(record, &arguments)?
                    }
                    _ => Vec::new(),
                };
                for required in methods.iter().filter(|required| {
                    definition.name.rsplit('.').next() == Some(required.name.as_str())
                }) {
                    let signature = self.functions[&function].clone();
                    if required.parameters.len() + 1 != signature.parameters.len() {
                        continue;
                    }
                    let substitutions = self.substitutions.clone();
                    let matches = required
                        .parameters
                        .iter()
                        .zip(signature.parameters.iter().skip(1))
                        .all(|(expected, actual)| {
                            expected.mode == actual.mode
                                && self
                                    .unify(expected.ty.clone(), actual.ty.clone(), function)
                                    .is_ok()
                        });
                    self.substitutions = substitutions;
                    if matches {
                        let bindings = definition
                            .type_parameters
                            .iter()
                            .map(|name| (name.clone(), Ty::Generic(name.clone())))
                            .collect();
                        self.check_unconditional_constraints(function, &bindings)?;
                    }
                }
            }
            if definition
                .constraints
                .iter()
                .any(|constraint| !crate::types::is_reference_parameter(&constraint.parameter))
                && definition.receiver.is_some()
                && matches!(definition.name.rsplit('.').next(), Some("copy" | "deinit"))
            {
                return Err(self.error(function, "conditional copy and deinit methods require runtime generic evidence and are not supported"));
            }
            let generics = definition
                .type_parameters
                .iter()
                .map(|name| (name.clone(), Ty::Generic(name.clone())))
                .collect();
            for constraint in &definition.constraints {
                if !definition.type_parameters.contains(&constraint.parameter) {
                    return Err(self.error(
                        function,
                        "implementation constraint names an undeclared type parameter",
                    ));
                }
                let requirement =
                    self.annotation_type(definition.module, &constraint.requirement, &generics)?;
                if definition.public
                    && let Some(private) = self.private_type_in(&requirement)
                {
                    return Err(self.error(
                        function,
                        format!(
                            "public function `{}` exposes private constraint type `{private}`",
                            definition.name
                        ),
                    ));
                }
                self.require_interface(&requirement)?;
            }
        }
        Ok(())
    }

    pub(super) fn validate_runtime_constraints(
        &mut self,
        caller: FunctionId,
        expected: &Ty,
    ) -> Result<(), FosterError> {
        let Ty::Record(record, arguments) = expected else {
            return Ok(());
        };
        // Concrete queries test identity, not structural method availability.
        if !self.hir.records[*record].interface {
            return Ok(());
        }
        let requirements = self.effective_record_methods(*record, arguments)?;
        for (_, method) in self.hir.functions.iter() {
            if method.receiver.is_some()
                && method
                    .constraints
                    .iter()
                    .any(|constraint| !crate::types::is_reference_parameter(&constraint.parameter))
                && requirements
                    .iter()
                    .any(|required| method.name.rsplit('.').next() == Some(required.name.as_str()))
            {
                return Err(self.error(caller, format!("runtime `is` cannot test conditional method `{}`: generic argument evidence is unavailable; use a statically checked structural parameter", method.name)));
            }
        }
        Ok(())
    }

    pub(super) fn constraint_requirements(
        &mut self,
        function: FunctionId,
        ty: &Ty,
    ) -> Result<Vec<Ty>, FosterError> {
        if self.suppress_constraint_assumptions {
            return Ok(Vec::new());
        }
        let Ty::Generic(name) = self.resolved(ty.clone()) else {
            return Ok(Vec::new());
        };
        let definition = &self.hir.functions[function];
        let generics = definition
            .type_parameters
            .iter()
            .map(|name| (name.clone(), Ty::Generic(name.clone())))
            .collect();
        definition
            .constraints
            .iter()
            .filter(|bound| bound.parameter == name)
            .map(|bound| self.annotation_type(definition.module, &bound.requirement, &generics))
            .collect()
    }

    pub(super) fn constraint_view(
        &mut self,
        function: FunctionId,
        ty: Ty,
    ) -> Result<Ty, FosterError> {
        let mut requirements = self.constraint_requirements(function, &ty)?;
        Ok(match requirements.len() {
            0 => ty,
            // Retain the contract's identity so composed default methods remain
            // available after a borrowed parameter gains a layout constraint.
            1 => requirements.pop().unwrap(),
            _ => Ty::Intersection(requirements),
        })
    }

    pub(super) fn check_constraints_with_bindings(
        &mut self,
        caller: FunctionId,
        target: FunctionId,
        bindings: &HashMap<String, Ty>,
    ) -> Result<(), FosterError> {
        self.check_constraint_bindings(caller, target, bindings, false, &HashMap::new())
    }

    pub(super) fn check_receiver_constraints(
        &mut self,
        caller: FunctionId,
        target: FunctionId,
        bindings: &HashMap<String, Ty>,
    ) -> Result<(), FosterError> {
        // Member lookup precedes argument inference. The final callable check
        // proves parameter layout bounds after the arguments have been checked.
        self.check_constraint_bindings(caller, target, bindings, true, &HashMap::new())
    }

    fn check_constraint_bindings(
        &mut self,
        caller: FunctionId,
        target: FunctionId,
        bindings: &HashMap<String, Ty>,
        receiver_only: bool,
        groups: &HashMap<String, String>,
    ) -> Result<(), FosterError> {
        if self.hir.functions[target].constraints.is_empty() {
            return Ok(());
        }
        let mut bindings = bindings.clone();
        for parameter in &self.hir.functions[target].type_parameters {
            if !bindings.contains_key(parameter) {
                bindings.insert(parameter.clone(), self.fresh());
            }
        }
        let key = (
            target,
            self.hir.functions[target]
                .type_parameters
                .iter()
                .filter_map(|name| bindings.get(name))
                .map(|ty| self.resolved(ty.clone()))
                .collect(),
        );
        if self.constraint_proofs.contains(&key) || self.constraint_proofs.len() >= 64 {
            return Err(self.error(
                caller,
                "cyclic implementation constraint cannot establish structural conformance",
            ));
        }
        self.constraint_proofs.push(key);
        let result = self.prove_constraints(caller, target, &bindings, receiver_only, groups);
        self.constraint_proofs.pop();
        result
    }

    fn prove_constraints(
        &mut self,
        caller: FunctionId,
        target: FunctionId,
        bindings: &HashMap<String, Ty>,
        receiver_only: bool,
        groups: &HashMap<String, String>,
    ) -> Result<(), FosterError> {
        let definition = &self.hir.functions[target];
        // Layout bounds can infer type parameters that no longer occur directly
        // in the physical signature. Establish them before checking user bounds.
        for constraint in
            definition
                .constraints
                .iter()
                .filter(|constraint| crate::types::is_reference_parameter(&constraint.parameter))
                .chain(definition.constraints.iter().filter(|constraint| {
                    !crate::types::is_reference_parameter(&constraint.parameter)
                }))
        {
            if self.suppress_constraint_assumptions
                && crate::types::is_reference_parameter(&constraint.parameter)
            {
                continue;
            }
            let actual = bindings
                .get(&constraint.parameter)
                .cloned()
                .ok_or_else(|| {
                    self.error(
                        caller,
                        format!(
                            "cannot establish constraint on `{}` for `{}`",
                            constraint.parameter, definition.name
                        ),
                    )
                })?;
            let actual = self.resolved(actual);
            let expected =
                self.annotation_type(definition.module, &constraint.requirement, bindings)?;
            let expected = super::calls::substitute_groups(expected, groups);
            if contains_variable(&actual) {
                if receiver_only && crate::types::is_reference_parameter(&constraint.parameter) {
                    continue;
                }
                return Err(self.error(
                    caller,
                    format!(
                        "cannot infer constrained parameter `{}` for `{}`",
                        constraint.parameter, definition.name
                    ),
                ));
            }
            self.coerce_constraint(expected.clone(), actual.clone(), caller).map_err(|error| {
                let mut outer = self.error(caller,
                    format!("implementation constraint for `{}` is not satisfied: `{}` must satisfy `{}` ({})",
                        definition.name, self.describe(&actual), self.describe(&expected), error.message));
                outer.notes = error.notes;
                // Byte ranges belong to their source module. Keep foreign
                // context in the qualified message/notes, not caller labels.
                if error.source_module == outer.source_module {
                    outer.labels = error.labels;
                }
                outer.help = error.help;
                outer
            })?;
        }
        Ok(())
    }

    pub(super) fn check_callable_constraints(
        &mut self,
        caller: FunctionId,
        target: FunctionId,
        callable: &Ty,
        receiver: Option<Ty>,
        call_groups: &HashMap<String, String>,
    ) -> Result<HashMap<String, Ty>, FosterError> {
        self.check_callable_constraints_in_context(
            caller,
            target,
            callable,
            receiver,
            false,
            call_groups,
        )
    }

    fn check_callable_constraints_in_context(
        &mut self,
        caller: FunctionId,
        target: FunctionId,
        callable: &Ty,
        receiver: Option<Ty>,
        closure: bool,
        call_groups: &HashMap<String, String>,
    ) -> Result<HashMap<String, Ty>, FosterError> {
        if self.hir.functions[target].constraints.is_empty() {
            return Ok(HashMap::new());
        }
        let signature = self.functions[&target].clone();
        let mut bindings = self.hir.functions[target]
            .type_parameters
            .iter()
            .map(|name| (name.clone(), self.fresh()))
            .collect::<HashMap<_, _>>();
        if closure {
            // Captured parameters retain their enclosing layout bounds even
            // when they do not occur in the closure's callable signature.
            for name in &self.hir.functions[caller].type_parameters {
                if bindings.contains_key(name) {
                    bindings.insert(name.clone(), Ty::Generic(name.clone()));
                }
            }
        }
        let expected = signature
            .parameters
            .iter()
            .map(|p| self.instantiate(p.ty.clone(), &mut bindings))
            .collect::<Vec<_>>();
        let expected_result = self.instantiate(signature.result, &mut bindings);
        let remote = matches!(receiver, Some(Ty::Remote(_)));
        let receiver = receiver.map(|ty| match self.resolved(ty) {
            Ty::Remote(value) => *value,
            ty => ty,
        });
        let has_receiver = receiver.is_some();
        let actual = receiver
            .into_iter()
            .chain(callable.parameter_types().cloned())
            .collect::<Vec<_>>();
        if expected.len() != actual.len() {
            return Err(self.error(caller, "constrained callable has inconsistent arity"));
        }
        let groups = expected
            .iter()
            .zip(&actual)
            .skip(usize::from(has_receiver))
            .filter_map(|(expected, actual)| match (expected, actual) {
                (Ty::Reference(expected, _), Ty::Reference(actual, _)) => {
                    Some((actual.clone(), expected.clone()))
                }
                _ => None,
            })
            .collect();
        for (index, (expected, actual)) in expected.into_iter().zip(actual).enumerate() {
            let actual = super::calls::substitute_groups(actual, &groups);
            let (expected, actual) = if index == 0 && has_receiver {
                self.receiver_types(expected, actual)
            } else {
                (expected, actual)
            };
            self.unify(expected, actual, caller)?;
        }
        if !remote && let Ty::Callable { result, .. } | Ty::Function(_, result) = callable {
            self.unify(
                expected_result,
                super::calls::substitute_groups((**result).clone(), &groups),
                caller,
            )?;
        }
        // Validate bounds in the caller's storage names, just like the call's
        // parameter/result types. A bound behind a layout generic retains those names.
        let mut groups: HashMap<_, _> = groups
            .into_iter()
            .map(|(actual, formal)| (formal, actual))
            .collect();
        groups.extend(
            call_groups
                .iter()
                .map(|(formal, actual)| (formal.clone(), actual.clone())),
        );
        self.check_constraint_bindings(caller, target, &bindings, false, &groups)?;
        Ok(bindings)
    }

    pub(super) fn call_constraint_groups(
        &self,
        callable: &Ty,
        arguments: &[ExprId],
    ) -> HashMap<String, String> {
        let mut actual = arguments
            .iter()
            .map(|argument| self.expressions[argument].clone())
            .collect::<Vec<_>>();
        self.borrow_argument_types(callable, arguments, &mut actual);
        callable
            .parameter_types()
            .zip(actual)
            .filter_map(|(formal, actual)| match (formal, actual) {
                (Ty::Reference(formal, _), Ty::Reference(actual, _)) => {
                    Some((formal.clone(), actual))
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn validate_constraint_uses(
        &mut self,
    ) -> Result<HashMap<ExprId, HashMap<String, Ty>>, FosterError> {
        let mut arguments = HashMap::new();
        let call_arguments = self
            .hir
            .expressions
            .iter()
            .filter_map(|(_, expression)| {
                if let hir::Expr::Call { callee, arguments } = expression {
                    Some((*callee, arguments.as_slice()))
                } else {
                    None
                }
            })
            .collect::<HashMap<_, _>>();
        let calls = self
            .resolved_calls
            .iter()
            .map(|(expr, call)| (*expr, call.clone()))
            .collect::<Vec<_>>();
        for (expression, call) in calls {
            let Some(target) = call.function() else {
                continue;
            };
            let caller = self.hir.expression_functions[&expression];
            if matches!(call, ResolvedCall::Method { .. }) {
                self.check_contract_receiver_replacement(caller, expression, target)?;
            }
            if self.hir.functions[target].constraints.is_empty() {
                continue;
            }
            let Some(callable) = self.expressions.get(&expression).cloned() else {
                continue;
            };
            let groups = call_arguments
                .get(&expression)
                .map(|arguments| self.call_constraint_groups(&callable, arguments))
                .unwrap_or_default();
            let receiver = if matches!(call, ResolvedCall::Method { .. }) {
                match self.hir.expressions[expression] {
                    hir::Expr::Member { object, .. } => self.expressions.get(&object).cloned(),
                    _ => None,
                }
            } else {
                None
            };
            let bindings = self
                .check_callable_constraints(caller, target, &callable, receiver, &groups)
                .map_err(|error| {
                    self.error_at_expression(
                        error,
                        caller,
                        expression,
                        "this implementation requires a declared interface with a compatible contract",
                    )
                })?;
            arguments.insert(expression, bindings);
        }
        for (expression, value) in self.hir.expressions.iter() {
            // A resolved overload may differ from the name's representative,
            // including selecting a target with no constraints at all.
            if self.resolved_calls.contains_key(&expression) {
                continue;
            }
            let target = match value {
                hir::Expr::Name(ResolvedName::Function(target))
                | hir::Expr::Closure {
                    function: target, ..
                } => target,
                _ => continue,
            };
            if self.hir.functions[*target].constraints.is_empty() {
                continue;
            }
            let Some(callable) = self.expressions.get(&expression).cloned() else {
                continue;
            };
            let bindings = self.check_callable_constraints_in_context(
                self.hir.expression_functions[&expression],
                *target,
                &callable,
                None,
                matches!(value, hir::Expr::Closure { .. }),
                &HashMap::new(),
            )?;
            arguments.insert(expression, bindings);
        }
        Ok(arguments)
    }
}
