use super::*;

impl Checker<'_> {
    pub(super) fn receiver_types(&self, expected: Ty, actual: Ty) -> (Ty, Ty) {
        let value = |ty| match self.resolved(ty) {
            Ty::Reference(_, value) => *value,
            value => value,
        };
        let expected = value(expected);
        let actual = value(actual);
        // The nested self group in an implementation target is instantiated by
        // the receiver's storage argument. Reuse one binding for every occurrence;
        // ordinary unification still rejects inconsistent group relationships.
        let expected = match receiver_group(&expected, &actual) {
            Some(group) => super::calls::substitute_groups(
                expected,
                &HashMap::from([("self".into(), group.to_owned())]),
            ),
            None => expected,
        };
        (expected, actual)
    }

    pub(super) fn fresh(&mut self) -> Ty {
        let variable = self.next_variable;
        self.next_variable += 1;
        Ty::Variable(variable)
    }

    pub(super) fn check_callable_result_origins(
        &self,
        expected: &Ty,
        actual: &Ty,
        function: FunctionId,
    ) -> Result<(), FosterError> {
        fn result(ty: &Ty) -> Option<&Ty> {
            match ty {
                Ty::Callable { result, .. } | Ty::Function(_, result) => Some(result),
                _ => None,
            }
        }
        let (Some(expected_result), Some(actual_result)) = (result(expected), result(actual))
        else {
            return Ok(());
        };
        if let (Ty::Reference(expected_group, _), Ty::Reference(actual_group, _)) =
            (expected_result, actual_result)
            && expected_group != "_"
            && expected_group != FRAME_GROUP
        {
            for (parameter, allowed) in actual.parameter_types().zip(expected.parameter_types()) {
                if let Ty::Reference(group, _) = parameter
                    && (group == actual_group
                        || group == "_"
                        || actual_group == "_"
                        || group == FRAME_GROUP
                        || actual_group == FRAME_GROUP)
                    && let Ty::Reference(allowed, _) = allowed
                    && allowed != "_"
                    && allowed != FRAME_GROUP
                    && allowed != expected_group
                {
                    return Err(self.error(function, "callable result provenance is incompatible: result may borrow an argument excluded by the expected reference group"));
                }
            }
        }
        for (expected, actual) in expected.parameter_types().zip(actual.parameter_types()) {
            // Parameter callable contracts are contravariant.
            self.check_callable_result_origins(actual, expected, function)?;
        }
        self.check_callable_result_origins(expected_result, actual_result, function)
    }

    pub(super) fn unify(
        &mut self,
        left: Ty,
        right: Ty,
        function: FunctionId,
    ) -> Result<(), FosterError> {
        let left = self.resolved(left);
        let right = self.resolved(right);
        // Bottom coercion applies to an expression, not to mutable container arguments.
        if right == Ty::Never && !matches!(left, Ty::Variable(_)) {
            return Ok(());
        }
        self.unify_exact(left, right, function, false)
    }

    fn unify_exact(
        &mut self,
        left: Ty,
        right: Ty,
        function: FunctionId,
        invariant: bool,
    ) -> Result<(), FosterError> {
        let left = self.resolved(left);
        let right = self.resolved(right);
        self.check_callable_result_origins(&left, &right, function)?;
        // Callable storage names are bound by their parameter positions, not by
        // the spelling chosen in another function's signature.
        let groups = left
            .parameter_types()
            .zip(right.parameter_types())
            .filter_map(|(expected, actual)| match (expected, actual) {
                (Ty::Reference(a, _), Ty::Reference(b, _)) => Some((b.clone(), a.clone())),
                _ => None,
            })
            .collect::<HashMap<_, _>>();
        let right = super::calls::substitute_groups(right, &groups);
        match (left, right) {
            (Ty::Variable(a), Ty::Variable(b)) if a == b => Ok(()),
            (Ty::Variable(variable), ty) | (ty, Ty::Variable(variable)) => {
                if self.occurs(variable, &ty) {
                    return Err(self.error(function, "type contains itself"));
                }
                self.substitutions.insert(variable, ty.clone());
                for bound in self.substitutions.take_layout_bounds(variable) {
                    if let Ty::Variable(other) = ty {
                        self.substitutions.add_layout_bound(other, bound);
                    } else {
                        // Infer the contract's generic arguments from the item;
                        // the variable itself keeps the item's original type.
                        self.coerce_constraint(bound, ty.clone(), function)?;
                    }
                }
                Ok(())
            }
            (Ty::RawList(a), Ty::RawList(b)) | (Ty::Sequence(a), Ty::Sequence(b)) => {
                self.unify_exact(*a, *b, function, true)
            }
            (Ty::Remote(a), Ty::Remote(b)) | (Ty::Future(a), Ty::Future(b)) => {
                self.unify_exact(*a, *b, function, true)
            }
            (Ty::Record(a_record, a_arguments), Ty::Record(b_record, b_arguments))
                if a_record == b_record =>
            {
                for (a, b) in a_arguments.into_iter().zip(b_arguments) {
                    self.unify_exact(a, b, function, true)?;
                }
                Ok(())
            }
            (Ty::Intersection(a), Ty::Intersection(b)) if a.len() == b.len() => self
                .unify_intersection_members(&a, &b, function)
                .then_some(())
                .ok_or_else(|| {
                    self.error(
                        function,
                        format!(
                            "type mismatch: expected `{}`, found `{}`",
                            self.describe(&Ty::Intersection(a)),
                            self.describe(&Ty::Intersection(b))
                        ),
                    )
                }),
            (Ty::Variant(a, aa), Ty::Variant(b, ba)) if a == b => {
                for (x, y) in aa.into_iter().zip(ba) {
                    self.unify_exact(x, y, function, true)?;
                }
                Ok(())
            }
            (Ty::Function(a_params, a_result), Ty::Function(b_params, b_result)) => {
                if a_params.len() != b_params.len() {
                    return Err(self.error(
                        function,
                        format!(
                            "function expects {} argument(s), received {}",
                            a_params.len(),
                            b_params.len()
                        ),
                    ));
                }
                for (a, b) in a_params.into_iter().zip(b_params) {
                    self.coerce(a, b, function)?;
                }
                self.unify_exact(*a_result, *b_result, function, invariant)
            }
            (
                Ty::Callable {
                    parameters: a_params,
                    result: a_result,
                    erased: a_erased,
                    effects: a_effects,
                    suspends: a_suspends,
                },
                Ty::Callable {
                    parameters: b_params,
                    result: b_result,
                    erased: b_erased,
                    effects: b_effects,
                    suspends: b_suspends,
                },
            ) => {
                if a_params.len() != b_params.len() {
                    return Err(self.error(function, "function arity mismatch"));
                }
                let modes_compatible = a_params
                    .iter()
                    .map(|p| p.mode)
                    .zip(b_params.iter().map(|p| p.mode))
                    .all(|(expected, actual)| {
                        !matches!(
                            (expected, actual),
                            (
                                crate::ast::ParameterMode::Borrow,
                                crate::ast::ParameterMode::Consume
                            )
                        )
                    });
                let invariant_permissions = !invariant
                    || (a_params
                        .iter()
                        .map(|p| p.mode)
                        .eq(b_params.iter().map(|p| p.mode))
                        && a_suspends == b_suspends
                        && callable_effects_are_subset(&a_effects, &b_effects, &a_params));
                if !modes_compatible
                    || !invariant_permissions
                    || !callable_effects_are_subset(&b_effects, &a_effects, &b_params)
                    || (!a_erased && b_erased)
                    || (!a_suspends && b_suspends)
                {
                    let mut error = self.error(
                        function,
                        "callable contract is incompatible with the expected function type",
                    );
                    for (index, (expected, actual)) in a_params.iter().zip(&b_params).enumerate() {
                        if expected.mode == crate::ast::ParameterMode::Borrow
                            && actual.mode == crate::ast::ParameterMode::Consume
                        {
                            error.notes.push(format!(
                                "Callback parameter {} must borrow its argument, but the supplied callback takes ownership of it.",
                                index + 1
                            ));
                        }
                    }
                    let missing = b_effects
                        .iter()
                        .filter(|effect| {
                            !callable_effects_are_subset(
                                std::slice::from_ref(effect),
                                &a_effects,
                                &b_params,
                            )
                        })
                        .cloned()
                        .collect::<Vec<_>>();
                    if !missing.is_empty() {
                        error.notes.push(format!(
                            "The supplied callback requires effect(s) [{}], which the expected callable contract does not permit.",
                            describe_callable_effects(&missing)
                        ));
                        error.notes.push(format!(
                            "The expected callable permits effects [{}].",
                            describe_callable_effects(&a_effects)
                        ));
                        if missing.iter().any(|effect| effect.capture) {
                            error.notes.push("These effects access borrowed captures: storage belonging to the enclosing function, rather than owned callback state.".into());
                            error.help = Some("use a loop or an owned fold accumulator for updates, or an API whose callback contract permits these captured effects".into());
                        }
                    }
                    if !a_suspends && b_suspends {
                        error.notes.push("The supplied callback may suspend, but the expected callable contract does not permit suspension.".into());
                    }
                    if !a_erased && b_erased {
                        error.notes.push("This position requires a concrete callable; the supplied callable has an erased type.".into());
                    }
                    if !invariant_permissions {
                        error.notes.push("This storage boundary requires matching parameter ownership modes, suspension, and effect permissions in both directions.".into());
                    }
                    return Err(error);
                }
                for (a, b) in a_params.into_iter().zip(b_params) {
                    // A generic owned argument can itself be a reference. A callback
                    // borrowing its pointee accepts that handle without taking the
                    // pointee's ownership. Retained reference types still unify their
                    // groups normally, including callable result provenance.
                    let expected = match (self.resolved(a.ty), self.resolved(b.ty.clone())) {
                        (Ty::Reference(_, value), actual)
                            if !invariant
                                && a.mode == crate::ast::ParameterMode::Consume
                                && b.mode == crate::ast::ParameterMode::Borrow
                                && !matches!(actual, Ty::Reference(..)) =>
                        {
                            let mut value = *value;
                            while let Ty::Reference(_, inner) = self.resolved(value.clone()) {
                                value = *inner;
                            }
                            value
                        }
                        (expected, _) => expected,
                    };
                    self.unify_exact(expected, b.ty, function, invariant)?;
                }
                self.unify_exact(*a_result, *b_result, function, invariant)
            }
            (
                Ty::Callable {
                    parameters: a_params,
                    result: a_result,
                    ..
                },
                Ty::Function(b_params, b_result),
            ) => {
                if a_params.len() != b_params.len() {
                    return Err(self.error(function, "function arity mismatch"));
                }
                for (a, b) in a_params.into_iter().zip(b_params) {
                    self.coerce(a.ty, b, function)?;
                }
                self.unify_exact(*a_result, *b_result, function, invariant)
            }
            (
                Ty::Function(a_params, a_result),
                Ty::Callable {
                    parameters: b_params,
                    result: b_result,
                    ..
                },
            ) => {
                if a_params.len() != b_params.len() {
                    return Err(self.error(function, "function arity mismatch"));
                }
                for (a, b) in a_params.into_iter().zip(b_params) {
                    self.unify_exact(a, b.ty, function, invariant)?;
                }
                self.unify_exact(*a_result, *b_result, function, invariant)
            }
            (Ty::Reference(a_group, a), Ty::Reference(b_group, b))
                if a_group == b_group
                    || a_group == "_"
                    || b_group == "_"
                    || a_group == FRAME_GROUP
                    || b_group == FRAME_GROUP =>
            {
                self.unify_exact(*a, *b, function, invariant)
            }
            (a, b) if a == b => Ok(()),
            (a, b) => Err(self.error(
                function,
                format!(
                    "type mismatch: expected `{}`, found `{}`",
                    self.describe(&a),
                    self.describe(&b)
                ),
            )),
        }
    }

    /// Intersections are unordered structural contracts. Matching uses backtracking because a
    /// successful candidate can bind inference variables and a later member may require a
    /// different pairing.
    fn unify_intersection_members(
        &mut self,
        left: &[Ty],
        right: &[Ty],
        function: FunctionId,
    ) -> bool {
        let Some((member, remaining_left)) = left.split_first() else {
            return right.is_empty();
        };
        for index in 0..right.len() {
            let substitutions = self.substitutions.clone();
            if self
                .unify(member.clone(), right[index].clone(), function)
                .is_ok()
            {
                let mut remaining_right = right.to_vec();
                remaining_right.remove(index);
                if self.unify_intersection_members(remaining_left, &remaining_right, function) {
                    return true;
                }
            }
            self.substitutions = substitutions;
        }
        false
    }

    pub(super) fn resolved(&self, mut ty: Ty) -> Ty {
        loop {
            match ty {
                Ty::Variable(variable) => match self.substitutions.get(&variable) {
                    Some(replacement) => ty = replacement.clone(),
                    None => return Ty::Variable(variable),
                },
                Ty::RawList(element) => return Ty::RawList(Box::new(self.resolved(*element))),
                Ty::Sequence(element) => {
                    return Ty::Sequence(Box::new(self.resolved(*element)));
                }
                Ty::Remote(value) => return Ty::Remote(Box::new(self.resolved(*value))),
                Ty::Future(value) => return Ty::Future(Box::new(self.resolved(*value))),
                Ty::Variant(id, args) => {
                    return Ty::Variant(id, args.into_iter().map(|t| self.resolved(t)).collect());
                }
                Ty::Function(parameters, result) => {
                    return Ty::Function(
                        parameters
                            .into_iter()
                            .map(|parameter| self.resolved(parameter))
                            .collect(),
                        Box::new(self.resolved(*result)),
                    );
                }
                Ty::Callable {
                    parameters,
                    result,
                    erased,
                    effects,
                    suspends,
                } => {
                    return Ty::Callable {
                        parameters: parameters
                            .into_iter()
                            .map(|parameter| parameter.map(|ty| self.resolved(ty)))
                            .collect(),
                        result: Box::new(self.resolved(*result)),
                        erased,
                        effects,
                        suspends,
                    };
                }
                Ty::Reference(group, value) => {
                    return Ty::Reference(group, Box::new(self.resolved(*value)));
                }
                Ty::Record(record, arguments) => {
                    if self.is_int_record(record) && arguments.is_empty() {
                        return Ty::Int;
                    }
                    return Ty::Record(
                        record,
                        arguments
                            .into_iter()
                            .map(|argument| self.resolved(argument))
                            .collect(),
                    );
                }
                Ty::Intersection(members) => {
                    return Ty::Intersection(
                        members
                            .into_iter()
                            .map(|member| self.resolved(member))
                            .collect(),
                    );
                }
                concrete => return concrete,
            }
        }
    }

    pub(super) fn occurs(&self, variable: u32, ty: &Ty) -> bool {
        match self.resolved(ty.clone()) {
            Ty::Variable(found) => found == variable,
            Ty::RawList(element)
            | Ty::Sequence(element)
            | Ty::Remote(element)
            | Ty::Future(element) => self.occurs(variable, &element),
            Ty::Function(parameters, result) => {
                parameters.iter().any(|ty| self.occurs(variable, ty))
                    || self.occurs(variable, &result)
            }
            Ty::Callable {
                parameters, result, ..
            } => {
                parameters.iter().any(|ty| self.occurs(variable, &ty.ty))
                    || self.occurs(variable, &result)
            }
            Ty::Reference(_, value) => self.occurs(variable, &value),
            Ty::Record(_, arguments) | Ty::Variant(_, arguments) => arguments
                .iter()
                .any(|argument| self.occurs(variable, argument)),
            Ty::Intersection(members) => members.iter().any(|member| self.occurs(variable, member)),
            _ => false,
        }
    }
}

fn describe_callable_effects(effects: &[crate::ast::Effect]) -> String {
    let mut descriptions = effects
        .iter()
        .map(|effect| format!("{} {}", effect_kind_name(effect.kind), effect.target))
        .collect::<Vec<_>>();
    descriptions.sort();
    descriptions.dedup();
    descriptions.join(", ")
}

pub(super) fn receiver_group<'a>(expected: &Ty, actual: &'a Ty) -> Option<&'a str> {
    match (expected, actual) {
        (Ty::Reference(group, _), Ty::Reference(actual, _)) if group == "self" => Some(actual),
        (Ty::Reference(_, expected), Ty::Reference(_, actual))
        | (Ty::RawList(expected), Ty::RawList(actual))
        | (Ty::Sequence(expected), Ty::Sequence(actual))
        | (Ty::Remote(expected), Ty::Remote(actual))
        | (Ty::Future(expected), Ty::Future(actual)) => receiver_group(expected, actual),
        (Ty::Record(a, expected), Ty::Record(b, actual)) if a == b => expected
            .iter()
            .zip(actual)
            .find_map(|(a, b)| receiver_group(a, b)),
        (Ty::Variant(a, expected), Ty::Variant(b, actual)) if a == b => expected
            .iter()
            .zip(actual)
            .find_map(|(a, b)| receiver_group(a, b)),
        (Ty::Intersection(expected), Ty::Intersection(actual)) => expected
            .iter()
            .zip(actual)
            .find_map(|(a, b)| receiver_group(a, b)),
        (
            Ty::Function(_, expected_result)
            | Ty::Callable {
                result: expected_result,
                ..
            },
            Ty::Function(_, actual_result)
            | Ty::Callable {
                result: actual_result,
                ..
            },
        ) => expected
            .parameter_types()
            .zip(actual.parameter_types())
            .find_map(|(a, b)| receiver_group(a, b))
            .or_else(|| receiver_group(expected_result, actual_result)),
        _ => None,
    }
}

#[cfg(test)]
mod receiver_tests {
    #[test]
    fn named_groups_match_specialized_and_overloaded_receivers() {
        let source = r#"
type Item { value: Int }
type View<S> { source: S }
impl<> View<&[self] Item> {
    func size() -> Int { self.source.value }
    func pick(index: &Int) -> Int { self.source.value }
    func pick(flag: &Bool) -> Int { self.source.value }
}
func inspect(owner: &Item, view: &View<&[owner] Item>) -> Int {
    view.size() + view.pick(0) + view.pick(false)
}
func relay(source: &Item, window: &View<&[source] Item>) -> Int { inspect(source, window) }
func main() -> Int { let owner = Item { value: 14 }
    relay(owner, View { source: & owner }) }
"#;
        assert_eq!(crate::run(source).unwrap(), crate::vm::Value::Integer(42));
    }

    #[test]
    fn named_receiver_groups_preserve_implementation_constraints() {
        let source = r#"
interface Readable { func read() -> Int [read self] }
type Item implements Readable { value: Int }
impl Item { func read() -> Int { self.value } }
type View<S, T> { source: S, extra: T }
impl<T & Readable> View<&[self] Item, T> {
    func read() -> Int { self.source.value + self.extra.read() }
}
func inspect(owner: &Item, view: &View<&[owner] Item, Item>) -> Int { view.read() }
func main() -> Int { let owner = Item { value: 20 }
    inspect(owner, View { source: & owner, extra: Item { value: 22 } }) }
"#;
        assert_eq!(crate::run(source).unwrap(), crate::vm::Value::Integer(42));
    }

    #[test]
    fn receiver_group_matching_keeps_repeated_group_relationships() {
        let error = crate::compile(
            r#"
type Item { value: Int }
type Pair<A, B> { left: A, right: B }
impl<> Pair<&[self] Item, &[self] Item> {
    func read() -> Int { self.left.value + self.right.value }
}
func read(left: &Item, right: &Item, pair: &Pair<&[left] Item, &[right] Item>) -> Int {
    pair.read()
}
func main() -> Int { 42 }
"#,
        )
        .unwrap_err();
        assert!(
            error.message.contains("&[left]") && error.message.contains("&[right]"),
            "{error}"
        );
    }

    #[test]
    fn receiver_matching_does_not_relax_argument_groups() {
        let error = crate::compile(
            r#"
type Item { value: Int }
type View<S> { source: S }
impl<> View<&[self] Item> { func size() -> Int { self.source.value } }
func inspect(owner: &Item, view: &View<&[owner] Item>) -> Int { view.size() }
func wrong(owner: &Item, other: &Item, view: &View<&[other] Item>) -> Int {
    inspect(owner, view)
}
func main() -> Int { 42 }
"#,
        )
        .unwrap_err();
        assert!(
            error.message.contains("&[owner]") && error.message.contains("&[other]"),
            "{error}"
        );
    }
}
