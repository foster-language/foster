use super::*;

impl Checker<'_> {
    pub(super) fn coerce_constraint(
        &mut self,
        expected: Ty,
        actual: Ty,
        function: FunctionId,
    ) -> Result<(), FosterError> {
        match (expected, actual) {
            (Ty::Record(record, arguments), actual @ Ty::Reference(..)) => {
                self.coerce_record_shape(function, record, &arguments, actual)
            }
            (Ty::Intersection(requirements), actual @ Ty::Reference(..)) => {
                for requirement in requirements {
                    self.coerce_constraint(requirement, actual.clone(), function)?;
                }
                Ok(())
            }
            (expected, actual) => self.coerce(expected, actual, function),
        }
    }

    pub(super) fn coerce_expression(
        &mut self,
        expected: Ty,
        actual: Ty,
        function: FunctionId,
        expression: ExprId,
    ) -> Result<(), FosterError> {
        let expected = self.resolved(expected);
        let actual = self.resolved(actual);
        if actual == Ty::Never {
            return self.unify(expected, actual, function);
        }
        if self.has_type_evidence(expression, &expected) {
            return Ok(());
        }
        if expected == Ty::Int && matches!(actual, Ty::CodePoint | Ty::Byte) {
            self.integer_promotions.insert(expression);
            self.expressions.insert(expression, Ty::Int);
            return Ok(());
        }
        let Ty::Variant(union, arguments) = expected.clone() else {
            return self.coerce(expected, actual, function);
        };
        if self.hir.variant_types[union].kind == crate::ast::VariantKind::Enum {
            return self.coerce(expected, actual, function);
        }
        if matches!(actual, Ty::Variant(found, _) if found == union) {
            return self.coerce(expected, actual, function);
        }

        let definition = self.hir.variant_types[union].clone();
        let generics = definition
            .parameters
            .iter()
            .cloned()
            .zip(arguments)
            .collect::<HashMap<_, _>>();
        let initial = self.substitutions.clone();
        let mut matched_substitutions = None;
        for member in definition.alternatives {
            self.substitutions = initial.clone();
            let member_type = self.annotation_type(
                definition.module,
                self.hir.variants[member]
                    .member
                    .as_ref()
                    .expect("a type alias has a target type"),
                &generics,
            )?;
            if self.unify(member_type, actual.clone(), function).is_ok() {
                matched_substitutions.get_or_insert_with(|| self.substitutions.clone());
            }
        }
        self.substitutions = initial;
        if let Some(substitutions) = matched_substitutions {
            self.substitutions = substitutions;
            Ok(())
        } else {
            self.coerce(expected, actual, function)
        }
    }

    pub(super) fn coerce(
        &mut self,
        expected: Ty,
        actual: Ty,
        function: FunctionId,
    ) -> Result<(), FosterError> {
        let expected = self.resolved(expected);
        let actual = self.resolved(actual);
        if actual == Ty::Never {
            return self.unify(expected, actual, function);
        }
        if let (
            Ty::Variant(expected_union, expected_arguments),
            Ty::Variant(actual_union, actual_arguments),
        ) = (expected.clone(), actual.clone())
            && self.hir.variant_types[expected_union].kind == crate::ast::VariantKind::Alias
            && self.hir.variant_types[actual_union].kind == crate::ast::VariantKind::Alias
        {
            return self.coerce_union_to_union(
                function,
                expected_union,
                expected_arguments,
                actual_union,
                actual_arguments,
            );
        }
        if let Ty::Variant(union, arguments) = expected.clone()
            && self.hir.variant_types[union].kind == crate::ast::VariantKind::Alias
        {
            return self.coerce_to_union(function, union, arguments, actual);
        }
        if let Ty::Variant(union, arguments) = actual.clone()
            && self.hir.variant_types[union].kind == crate::ast::VariantKind::Alias
        {
            return self.coerce_from_union(function, expected, union, arguments);
        }
        if let Ty::Sequence(element) = &expected
            && self.is_string_type(&actual)
        {
            return self.unify((**element).clone(), self.string_type(), function);
        }
        if let Ty::Sequence(element) = &expected
            && self.is_bytes_type(&actual)
        {
            return self.unify((**element).clone(), Ty::Byte, function);
        }
        match (expected, actual) {
            (Ty::Sequence(expected), Ty::RawList(actual)) => {
                self.unify(*expected, *actual, function)
            }
            (Ty::Sequence(expected), Ty::RawBytes) => self.unify(*expected, Ty::Byte, function),
            (Ty::Sequence(expected), actual @ Ty::Record(_, _)) => {
                self.coerce_sequence_shape(function, *expected, actual)
            }
            (Ty::Sequence(expected), Ty::Sequence(actual)) => {
                self.unify(*expected, *actual, function)
            }
            (expected @ Ty::Intersection(_), actual @ Ty::Intersection(_)) => {
                self.unify(expected, actual, function)
            }
            (Ty::Intersection(requirements), actual) => {
                for requirement in requirements {
                    self.coerce(requirement, actual.clone(), function)?;
                }
                Ok(())
            }
            (Ty::Reference(expected_group, expected), Ty::Reference(actual_group, actual))
                if expected_group == actual_group
                    || expected_group == "_"
                    || actual_group == "_"
                    || expected_group == FRAME_GROUP
                    || actual_group == FRAME_GROUP =>
            {
                self.check_reference_contract_replacement(function, &expected, &actual)?;
                self.coerce(*expected, *actual, function)
            }
            (Ty::Record(expected, expected_arguments), Ty::Record(actual, actual_arguments))
                if expected != actual =>
            {
                self.coerce_record_shape(
                    function,
                    expected,
                    &expected_arguments,
                    Ty::Record(actual, actual_arguments),
                )
            }
            (Ty::Record(expected, expected_arguments), actual @ Ty::Variant(_, _)) => {
                self.coerce_record_shape(function, expected, &expected_arguments, actual)
            }
            (Ty::Record(expected, expected_arguments), actual @ Ty::Generic(_)) => {
                self.coerce_record_shape(function, expected, &expected_arguments, actual)
            }
            (
                Ty::Record(expected, expected_arguments),
                actual @ (Ty::RawList(_) | Ty::Sequence(_) | Ty::RawBytes),
            ) => self.coerce_record_shape(function, expected, &expected_arguments, actual),
            (
                Ty::Record(expected, arguments),
                actual @ (Ty::Int | Ty::Bool | Ty::Float | Ty::Byte | Ty::CodePoint | Ty::Unit),
            ) => self.coerce_record_shape(function, expected, &arguments, actual),
            (expected, actual) => self.unify(expected, actual, function),
        }
    }

    fn coerce_to_union(
        &mut self,
        function: FunctionId,
        union: VariantTypeId,
        arguments: Vec<Ty>,
        actual: Ty,
    ) -> Result<(), FosterError> {
        if matches!(&actual, Ty::Variant(found, _) if *found == union) {
            return self.unify(Ty::Variant(union, arguments), actual, function);
        }
        let definition = self.hir.variant_types[union].clone();
        let generics = definition
            .parameters
            .iter()
            .cloned()
            .zip(arguments)
            .collect::<HashMap<_, _>>();
        let initial = self.substitutions.clone();
        for alternative in definition.alternatives {
            self.substitutions = initial.clone();
            let member = self.annotation_type(
                definition.module,
                self.hir.variants[alternative]
                    .member
                    .as_ref()
                    .expect("a type alias has a target type"),
                &generics,
            )?;
            if self.coerce(member, actual.clone(), function).is_ok() {
                return Ok(());
            }
        }
        self.substitutions = initial;
        Err(self.error(
            function,
            format!(
                "type `{}` does not satisfy type alias `{}`",
                self.describe(&actual),
                definition.name
            ),
        ))
    }

    fn coerce_from_union(
        &mut self,
        function: FunctionId,
        expected: Ty,
        union: VariantTypeId,
        arguments: Vec<Ty>,
    ) -> Result<(), FosterError> {
        let definition = self.hir.variant_types[union].clone();
        let generics = definition
            .parameters
            .iter()
            .cloned()
            .zip(arguments)
            .collect::<HashMap<_, _>>();
        for alternative in definition.alternatives {
            let member = self.annotation_type(
                definition.module,
                self.hir.variants[alternative]
                    .member
                    .as_ref()
                    .expect("a type alias has a target type"),
                &generics,
            )?;
            self.coerce(expected.clone(), member, function)?;
        }
        Ok(())
    }

    fn coerce_union_to_union(
        &mut self,
        function: FunctionId,
        expected: VariantTypeId,
        expected_arguments: Vec<Ty>,
        actual: VariantTypeId,
        actual_arguments: Vec<Ty>,
    ) -> Result<(), FosterError> {
        if expected == actual {
            return self.unify(
                Ty::Variant(expected, expected_arguments),
                Ty::Variant(actual, actual_arguments),
                function,
            );
        }
        let definition = self.hir.variant_types[actual].clone();
        let generics = definition
            .parameters
            .iter()
            .cloned()
            .zip(actual_arguments)
            .collect::<HashMap<_, _>>();
        for alternative in definition.alternatives {
            let member = self.annotation_type(
                definition.module,
                self.hir.variants[alternative]
                    .member
                    .as_ref()
                    .expect("a type alias has a target type"),
                &generics,
            )?;
            self.coerce_to_union(function, expected, expected_arguments.clone(), member)?;
        }
        Ok(())
    }

    fn coerce_sequence_shape(
        &mut self,
        function: FunctionId,
        element: Ty,
        actual: Ty,
    ) -> Result<(), FosterError> {
        for (name, expected) in [
            ("empty?", Ty::Bool),
            ("length", Ty::Int),
            ("head", element.clone()),
        ] {
            let Some(found) = self.structural_accessor_type(function, &actual, name)? else {
                return Err(self.error(
                    function,
                    format!(
                        "type `{}` cannot adapt to `Sequence<{}>`: missing accessible member `{name}`",
                        self.describe(&actual),
                        self.describe(&element)
                    ),
                ));
            };
            self.unify(expected, found, function)?;
        }
        let Some(rest) = self.structural_accessor_type(function, &actual, "rest")? else {
            return Err(self.error(
                function,
                format!(
                    "type `{}` cannot adapt to `Sequence<{}>`: missing accessible member `rest`",
                    self.describe(&actual),
                    self.describe(&element)
                ),
            ));
        };
        if self.resolved(rest.clone()) == self.resolved(actual) {
            return Ok(());
        }
        self.coerce(Ty::Sequence(Box::new(element)), rest, function)
    }

    fn structural_accessor_type(
        &mut self,
        function: FunctionId,
        actual: &Ty,
        name: &str,
    ) -> Result<Option<Ty>, FosterError> {
        let allowed = [crate::ast::Effect {
            capture: false,
            kind: crate::ast::EffectKind::Read,
            target: crate::ast::GroupPath::root("self"),
        }];
        for (method, _) in self.interface_method_types(function, actual, name)? {
            if let Ty::Callable {
                parameters,
                result,
                effects,
                suspends,
                ..
            } = self.resolved(method)
                && parameters.is_empty()
                && !suspends
                && effects_are_subset(&effects, &allowed)
            {
                return Ok(Some(*result));
            }
        }
        Ok(None)
    }

    fn coerce_record_shape(
        &mut self,
        function: FunctionId,
        expected: RecordId,
        expected_arguments: &[Ty],
        actual: Ty,
    ) -> Result<(), FosterError> {
        // Adaptation checks implementation contracts beyond the selected call target. Until
        // those edges are represented individually, do not replay this body's type results.
        self.body_cacheable = false;
        let caller_module = self.hir.functions[function].module;
        let expected_definition = self.hir.records[expected].clone();
        let mut pointee = self.resolved(actual.clone());
        while let Ty::Reference(_, value) = pointee {
            pointee = self.resolved(*value);
        }
        let pointee = self.constraint_view(function, pointee)?;
        let pointee = match &pointee {
            Ty::Intersection(requirements) => requirements.iter().find(|requirement| {
                matches!(requirement, Ty::Record(record, _) if *record == expected)
            }).cloned().unwrap_or(pointee),
            _ => pointee,
        };
        if !expected_definition.interface
            && !matches!(&pointee, Ty::Record(record, _) if *record == expected)
        {
            return Err(self.error(
                function,
                format!(
                    "type mismatch: concrete type `{}` requires its own identity; `{}` is a different type",
                    expected_definition.name,
                    self.describe(&actual)
                ),
            ));
        }
        if !expected_definition.interface {
            return self.unify(
                Ty::Record(expected, expected_arguments.to_vec()),
                pointee,
                function,
            );
        }
        let expected_methods = self.effective_record_methods(expected, expected_arguments)?;
        for method in expected_methods {
            if !method.public && expected_definition.module != caller_module {
                continue;
            }
            let actual_methods = self.interface_method_types(function, &actual, &method.name)?;
            if actual_methods.is_empty() {
                return Err(self.error(
                    function,
                    format!(
                        "type `{}` cannot adapt to `{}`: missing accessible method `{}`",
                        self.describe(&actual),
                        expected_definition.name,
                        method.name
                    ),
                ));
            }
            let initial_substitutions = self.substitutions.clone();
            let initial_next_variable = self.next_variable;
            let mut matched = None;
            let mut permission_failures = Vec::new();
            for (actual_method, receiver_groups) in actual_methods {
                self.substitutions = initial_substitutions.clone();
                self.next_variable = initial_next_variable;
                let Ty::Callable {
                    parameters,
                    result,
                    effects,
                    suspends,
                    ..
                } = self.resolved(actual_method)
                else {
                    unreachable!("structural method lookup returns a callable")
                };
                let signature = Signature {
                    parameters: std::iter::once(crate::types::Parameter {
                        ty: actual.clone(),
                        mode: crate::ast::ParameterMode::Borrow,
                    })
                    .chain(parameters.iter().cloned())
                    .collect(),
                    result: (*result).clone(),
                };
                // A specialized receiver can bind its nested `self` group to a
                // caller's named source group. Instantiate that binding on both
                // contracts, retaining all other provenance relationships.
                let mut method = method.clone();
                for parameter in &mut method.parameters {
                    parameter.ty =
                        super::calls::substitute_groups(parameter.ty.clone(), &receiver_groups);
                }
                method.result = super::calls::substitute_groups(method.result, &receiver_groups);
                let Ok(required) = self.align_required_groups(&method, &signature, function) else {
                    continue;
                };
                let mut allowed_effects = required.effects.clone();
                allowed_effects.push(crate::ast::Effect {
                    capture: false,
                    kind: crate::ast::EffectKind::Read,
                    target: crate::ast::GroupPath::root("self"),
                });
                for required in &effects {
                    let explanation = crate::types::permissions::PermissionExplanation::check(
                        required,
                        &allowed_effects,
                    );
                    if !explanation.is_granted() {
                        permission_failures
                            .push(explanation.note("The implementation", "the interface contract"));
                    }
                }
                if parameters.len() != required.parameters.len()
                    || !parameters
                        .iter()
                        .map(|p| p.mode)
                        .eq(required.parameters.iter().map(|p| p.mode))
                    || !effects_are_subset(&effects, &allowed_effects)
                    || (suspends && !method.suspends)
                {
                    continue;
                }
                let parameters_match =
                    required.parameters.iter().cloned().zip(parameters).all(
                        |(expected, actual)| self.unify(expected.ty, actual.ty, function).is_ok(),
                    );
                let required_result = self.method_result_for_receiver(&required, actual.clone());
                if parameters_match && self.coerce(required_result, *result, function).is_ok() {
                    matched = Some((self.substitutions.clone(), self.next_variable));
                    break;
                }
            }
            let Some((substitutions, next_variable)) = matched else {
                self.substitutions = initial_substitutions;
                self.next_variable = initial_next_variable;
                let mut error = self.error(
                    function,
                    format!(
                        "type `{}` has an incompatible implementation of method `{}`",
                        self.describe(&actual),
                        method.name
                    ),
                );
                permission_failures.sort();
                permission_failures.dedup();
                error.notes.extend(permission_failures);
                return Err(error);
            };
            self.substitutions = substitutions;
            self.next_variable = next_variable;
        }
        Ok(())
    }

    fn interface_method_types(
        &mut self,
        caller: FunctionId,
        actual: &Ty,
        name: &str,
    ) -> Result<Vec<(Ty, HashMap<String, String>)>, FosterError> {
        let actual = self.resolved(actual.clone());
        if let Ty::Reference(_, value) = &actual {
            return self.interface_method_types(caller, value, name);
        }
        if matches!(actual, Ty::Generic(_)) {
            let mut methods = Vec::new();
            for requirement in self.constraint_requirements(caller, &actual)? {
                for method in self.contract_method_overloads(caller, requirement, name)? {
                    let result = self.method_result_for_receiver(&method, actual.clone());
                    methods.push((
                        Ty::Callable {
                            parameters: method.parameters,
                            result: Box::new(result),
                            erased: false,
                            effects: method.effects,
                            suspends: method.suspends,
                        },
                        HashMap::new(),
                    ));
                }
            }
            return Ok(methods);
        }
        if let Ty::Record(record, arguments) = &actual
            && self.hir.records[*record].interface
        {
            return Ok(self
                .effective_record_methods(*record, arguments)?
                .into_iter()
                .filter(|method| method.name == name)
                .map(|method| {
                    (
                        Ty::Callable {
                            parameters: method.parameters,
                            result: Box::new(method.result),
                            erased: false,
                            effects: method.effects,
                            suspends: method.suspends,
                        },
                        HashMap::new(),
                    )
                })
                .collect());
        }
        let public = match &actual {
            Ty::Record(record, _) => self.hir.records[*record].public,
            Ty::Variant(variant, _) => self.hir.variant_types[*variant].public,
            _ => true,
        };
        let mut methods = Vec::new();
        for function in self.inherent_method_overloads(caller, &actual, name) {
            let definition = &self.hir.functions[function];
            if public && !definition.public {
                continue;
            }
            let mut effects = callable_effects(self.hir, function);
            effects.extend(
                definition
                    .effects
                    .iter()
                    .filter(|effect| {
                        effect.kind == crate::ast::EffectKind::Consume
                            && effect.target.root == "self"
                    })
                    .cloned(),
            );
            let suspends = definition.suspends;
            let signature = self.functions[&function].clone();
            let saved = self.substitutions.clone();
            let mut generics = HashMap::new();
            let mut parameters = signature
                .parameters
                .into_iter()
                .map(|p| p.map(|ty| self.instantiate(ty, &mut generics)))
                .collect::<Vec<_>>();
            let receiver = parameters.remove(0);
            let receiver_value = match self.resolved(receiver.ty.clone()) {
                Ty::Reference(_, value) => *value,
                value => value,
            };
            let receiver_groups = super::unify::receiver_group(&receiver_value, &actual)
                .map(|group| HashMap::from([("self".into(), group.to_owned())]))
                .unwrap_or_default();
            let (expected, found) = self.receiver_types(receiver.ty, actual.clone());
            if self.unify(expected, found, caller).is_err()
                || self
                    .check_receiver_constraints(caller, function, &generics)
                    .is_err()
            {
                self.substitutions = saved;
                continue;
            }
            let result = self.instantiate(signature.result, &mut generics);
            let result = super::calls::substitute_groups(result, &receiver_groups);
            for parameter in &mut parameters {
                parameter.ty =
                    super::calls::substitute_groups(parameter.ty.clone(), &receiver_groups);
            }
            methods.push((
                Ty::Callable {
                    parameters,
                    result: Box::new(result),
                    erased: false,
                    effects,
                    suspends,
                },
                receiver_groups,
            ));
        }
        if methods.is_empty()
            && let Ty::Record(record, arguments) = &actual
            && (self.hir.records[*record].intrinsic
                || self
                    .hir
                    .compiled_modules
                    .contains(&self.hir.records[*record].module))
        {
            for method in self
                .effective_record_methods(*record, arguments)?
                .into_iter()
                .filter(|method| method.name == name && method.public)
            {
                let result = self.method_result_for_receiver(&method, actual.clone());
                methods.push((
                    Ty::Callable {
                        parameters: method.parameters,
                        result: Box::new(result),
                        erased: false,
                        effects: method.effects,
                        suspends: method.suspends,
                    },
                    HashMap::new(),
                ));
            }
        }
        if methods.is_empty() {
            if let Some(method) = self.builtin_collection_method(&actual, name) {
                methods.push((method, HashMap::new()));
            } else if matches!(
                actual,
                Ty::Int | Ty::Bool | Ty::Float | Ty::Byte | Ty::CodePoint | Ty::Unit
            ) && let Ok(method @ Ty::Callable { .. }) =
                self.infer_member(caller, actual, name)
            {
                methods.push((method, HashMap::new()));
            }
        }
        Ok(methods)
    }

    pub(super) fn builtin_collection_method(&self, actual: &Ty, name: &str) -> Option<Ty> {
        if (self.is_byte_buffer_type(actual) || matches!(actual, Ty::RawByteBuffer))
            && matches!(name, "empty?" | "length" | "capacity")
        {
            return Some(self.observation_method(if name == "empty?" {
                Ty::Bool
            } else {
                Ty::Int
            }));
        }
        if self.list_element(actual).is_some() && matches!(name, "head" | "rest") {
            return None;
        }
        let element = if self.is_string_type(actual) {
            self.string_type()
        } else if self.is_bytes_type(actual) {
            Ty::Byte
        } else if let Some(element) = self.list_element(actual) {
            element
        } else {
            match actual {
                Ty::RawList(element) | Ty::Sequence(element) => (**element).clone(),
                Ty::RawBytes => Ty::Byte,
                _ => return None,
            }
        };
        let result = match name {
            "empty?" => Ty::Bool,
            "whitespace?" if self.is_string_type(actual) => Ty::Bool,
            "length" => Ty::Int,
            "head" => element.clone(),
            "rest" => actual.clone(),
            "bytes" if self.is_string_type(actual) => self.bytes_type(),
            "iterator" if self.is_string_type(actual) || self.is_bytes_type(actual) => {
                self.core_record_type("std.iter", "Iterator", element)?
            }
            _ => return None,
        };
        Some(self.observation_method(result))
    }

    fn core_record_type(&self, module: &str, name: &str, argument: Ty) -> Option<Ty> {
        let module = self.hir.module_named(module)?;
        let record = self.hir.modules[module].records.get(name).copied()?;
        Some(Ty::Record(record, vec![argument]))
    }

    pub(super) fn infer_record(
        &mut self,
        function: FunctionId,
        record: RecordId,
        supplied: &[(String, ExprId)],
    ) -> Result<Ty, FosterError> {
        let definition = self.hir.records[record].clone();
        if definition.interface {
            return Err(self.error(
                function,
                format!(
                    "interface `{}` cannot be constructed; construct an implementing type",
                    definition.name
                ),
            ));
        }
        let arguments = definition
            .parameters
            .iter()
            .map(|_| self.fresh())
            .collect::<Vec<_>>();
        self.infer_record_as(function, record, supplied, arguments)
    }

    pub(super) fn infer_record_as(
        &mut self,
        function: FunctionId,
        record: RecordId,
        supplied: &[(String, ExprId)],
        arguments: Vec<Ty>,
    ) -> Result<Ty, FosterError> {
        let definition = self.hir.records[record].clone();
        let fields = self.effective_record_fields(record, &arguments)?;
        if !self.can_access_module(function, definition.module)
            && fields.iter().any(|field| !field.public)
        {
            return Err(self.error(
                function,
                format!(
                    "record `{}` cannot be constructed outside its module because it has private fields",
                    definition.name
                ),
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for (name, expression) in supplied {
            if !seen.insert(name.as_str()) {
                return Err(self.error(function, format!("field `{name}` is initialized twice")));
            }
            let field = fields
                .iter()
                .find(|field| field.name == *name)
                .ok_or_else(|| {
                    self.error(
                        function,
                        format!("record `{}` has no field `{name}`", definition.name),
                    )
                })?;
            if !self.can_access_module(function, definition.module) && !field.public {
                return Err(self.error(
                    function,
                    format!("field `{}.{name}` is private", definition.name),
                ));
            }
            self.check_expression(function, *expression, field.ty.clone())?;
        }
        let missing = fields
            .iter()
            .filter(|field| !seen.contains(field.name.as_str()))
            .map(|field| field.name.as_str())
            .collect::<Vec<_>>();
        if !missing.is_empty() {
            return Err(self.error(
                function,
                format!(
                    "record `{}` is missing field(s): {}",
                    definition.name,
                    missing.join(", ")
                ),
            ));
        }
        for method in self.effective_record_methods(record, &arguments)? {
            self.check_method_implementation(function, record, &arguments, &method)?;
        }
        Ok(self.resolved(Ty::Record(record, arguments)))
    }

    pub(super) fn record_field_type(
        &mut self,
        function: FunctionId,
        record: RecordId,
        arguments: &[Ty],
        name: &str,
    ) -> Result<Ty, FosterError> {
        let definition = self.hir.records[record].clone();
        let fields = self.effective_record_fields(record, arguments)?;
        let field = fields
            .iter()
            .find(|field| field.name == name)
            .ok_or_else(|| {
                self.error(
                    function,
                    format!("record `{}` has no field `{name}`", definition.name),
                )
            })?;
        if !self.can_access_module(function, definition.module) && !field.public {
            return Err(self.error(
                function,
                format!("field `{}.{name}` is private", definition.name),
            ));
        }
        Ok(field.ty.clone())
    }

    pub(super) fn solve_member_constraints(&mut self) -> Result<(), FosterError> {
        let constraints = std::mem::take(&mut self.member_constraints);
        let had_deferred_members = !constraints.is_empty();
        let mut pending = constraints;
        loop {
            let mut next = Vec::new();
            let mut progress = false;
            for constraint in pending {
                let receiver = self.resolved(constraint.receiver.clone());
                if matches!(receiver, Ty::Variable(_)) {
                    next.push(constraint);
                    continue;
                }
                let member = self.infer_member(constraint.function, receiver, &constraint.name)?;
                self.unify(constraint.result, member, constraint.function)?;
                progress = true;
            }
            if next.is_empty() {
                return if had_deferred_members {
                    self.resolve_deferred_member_calls()
                } else {
                    Ok(())
                };
            }
            if !progress {
                let constraint = &next[0];
                return Err(self.error(
                    constraint.function,
                    format!(
                        "cannot resolve member `{}` until the receiver type is known; add a type annotation",
                        constraint.name
                    ),
                ));
            }
            pending = next;
        }
    }

    fn resolve_deferred_member_calls(&mut self) -> Result<(), FosterError> {
        // Resolving a receiver also determines dispatch, not just its result type.
        // A provisional callable member must not reach codegen as a stored field.
        let calls = self
            .hir
            .expressions
            .iter()
            .filter_map(|(call, expression)| {
                let hir::Expr::Call { callee, arguments } = expression else {
                    return None;
                };
                let hir::Expr::Member { object, ref name } = self.hir.expressions[*callee] else {
                    return None;
                };
                (self.expressions.contains_key(callee)
                    && !self.resolved_calls.contains_key(callee)
                    && self.member_kinds.get(callee)
                        != Some(&crate::semantics::MemberKind::StoredPlace))
                .then(|| (call, *callee, object, name.clone(), arguments.clone()))
            })
            .collect::<Vec<_>>();
        for (call, callee, object, name, arguments) in calls {
            let Some(receiver) = self.expressions.get(&object).cloned() else {
                continue;
            };
            let function = self.hir.expression_functions[&call];
            let storage = self.constraint_view(function, receiver.clone())?;
            if self.has_stored_member(&storage, &name)? {
                continue;
            }
            let member = self.infer_member(function, receiver, &name)?;
            if matches!(self.resolved(member.clone()), Ty::Callable { .. }) {
                self.member_kinds
                    .insert(callee, crate::semantics::MemberKind::Method);
            }
            self.expressions.insert(callee, member);
            let result = self.infer_call(function, call, callee, &arguments)?;
            self.expressions.insert(call, result);
        }
        Ok(())
    }
}
