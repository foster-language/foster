use std::collections::{HashMap, HashSet};

use super::*;

mod latent;

pub(super) fn reference_capture_group(
    checker: &Checker<'_>,
    capture: &hir::Capture,
) -> Option<String> {
    let group = checker
        .locals
        .get(&capture.local)
        .and_then(|ty| reference_group(&checker.resolved(ty.clone())));
    (capture.mode == hir::CaptureMode::Ref || group.is_some()).then(|| {
        group
            .filter(|group| group != FRAME_GROUP)
            .unwrap_or_else(|| checker.hir.locals[capture.local].name.clone())
    })
}

pub(super) struct EffectDerivation<'a, 'hir> {
    checker: &'a Checker<'hir>,
    function: FunctionId,
    owners: HashMap<LocalId, crate::ast::GroupPath>,
    latent: HashMap<LocalId, Vec<crate::ast::Effect>>,
    pub(super) result_effects: Vec<crate::ast::Effect>,
    contract: HashSet<String>,
    derived: Vec<crate::ast::Effect>,
    pub(super) suspends: bool,
    summaries: Option<&'a DerivedEffects>,
    pub(super) dependencies: HashSet<FunctionId>,
    /// Collected only while explaining a rejected explicit permission bound.
    pub(super) permission_calls: Option<Vec<(ExprId, crate::ast::Effect)>>,
    current_call: Option<ExprId>,
}

impl<'a, 'hir> EffectDerivation<'a, 'hir> {
    pub(super) fn new(checker: &'a Checker<'hir>, function: FunctionId) -> Self {
        let definition = &checker.hir.functions[function];
        let mut contract = definition
            .parameters
            .iter()
            .map(|p| checker.hir.locals[p.local].name.clone())
            .collect::<HashSet<_>>();
        if !definition.effects_explicit {
            contract.extend(
                definition
                    .parameters
                    .iter()
                    .map(|parameter| checker.hir.locals[parameter.local].name.clone()),
            );
        }
        contract.extend(
            definition
                .effects
                .iter()
                .filter(|effect| {
                    definition.parameters.iter().any(|parameter| {
                        checker.hir.locals[parameter.local].name == effect.target.root
                    })
                })
                .map(|effect| effect.target.root.clone()),
        );
        if definition.name.contains('$') {
            contract.extend(
                definition
                    .effects
                    .iter()
                    .map(|effect| effect.target.root.clone()),
            );
        }
        let mut owners = HashMap::new();
        if !definition.effects_explicit && definition.name.contains('$') {
            for (_, expression) in checker.hir.expressions.iter() {
                if let hir::Expr::Closure {
                    function: closure,
                    captures,
                } = expression
                    && *closure == function
                {
                    for capture in captures {
                        if let Some(group) = reference_capture_group(checker, capture) {
                            contract.insert(group.clone());
                            owners.insert(capture.local, crate::ast::GroupPath::root(group));
                        }
                    }
                }
            }
        }
        for (index, local) in definition.parameters.iter().enumerate() {
            let reference_parameter_group = checker.functions[&function]
                .parameters
                .get(index)
                .and_then(|p| reference_group(&p.ty))
                .map(crate::ast::GroupPath::root);
            let declared_parameter_group = definition
                .effects
                .iter()
                .any(|effect| {
                    effect.kind != crate::ast::EffectKind::Consume
                        && effect.target.root == checker.hir.locals[local.local].name
                })
                .then(|| crate::ast::GroupPath::root(checker.hir.locals[local.local].name.clone()));
            let owner = reference_parameter_group
                .or(declared_parameter_group)
                .unwrap_or_else(|| {
                    if definition.effects_explicit
                        && checker.functions[&function].parameters[index].mode
                            == crate::ast::ParameterMode::Consume
                    {
                        crate::ast::GroupPath::root(FRAME_GROUP)
                    } else {
                        crate::ast::GroupPath::root(checker.hir.locals[local.local].name.clone())
                    }
                });
            owners.insert(local.local, owner);
        }
        if let Some(self_local) = definition.receiver {
            owners.insert(self_local, crate::ast::GroupPath::root("self"));
            contract.insert("self".to_owned());
        }
        Self {
            checker,
            function,
            owners,
            latent: HashMap::new(),
            result_effects: Vec::new(),
            contract,
            derived: definition
                .parameters
                .iter()
                .enumerate()
                .filter(|(_, parameter)| {
                    definition.receiver != Some(parameter.local)
                        && parameter.mode == crate::ast::ParameterMode::Consume
                })
                .map(|(_, parameter)| crate::ast::Effect {
                    capture: false,
                    kind: crate::ast::EffectKind::Consume,
                    target: crate::ast::GroupPath::root(
                        checker.hir.locals[parameter.local].name.clone(),
                    ),
                })
                .collect(),
            suspends: false,
            summaries: None,
            dependencies: HashSet::new(),
            permission_calls: None,
            current_call: None,
        }
    }

    pub(super) fn with_summaries(
        checker: &'a Checker<'hir>,
        function: FunctionId,
        summaries: &'a DerivedEffects,
    ) -> Self {
        let mut derivation = Self::new(checker, function);
        derivation.summaries = Some(summaries);
        derivation
    }

    fn callee_effects(&self, function: FunctionId) -> (&[crate::ast::Effect], bool) {
        let definition = &self.checker.hir.functions[function];
        if !definition.effects_explicit
            && definition.intrinsic.is_none()
            && let Some(summary) = self
                .summaries
                .and_then(|summaries| summaries.get(&function))
        {
            return (&summary.0, summary.1);
        }
        (&definition.effects, definition.suspends)
    }

    pub(super) fn effects(&self) -> Vec<crate::ast::Effect> {
        self.derived.clone()
    }

    fn add(&mut self, mut kind: crate::ast::EffectKind, group: crate::ast::GroupPath) {
        if group.root == FRAME_GROUP || !self.contract.contains(&group.root) {
            return;
        }
        let definition = &self.checker.hir.functions[self.function];
        if kind == crate::ast::EffectKind::Consume
            && group.children.is_empty()
            && definition
                .parameters
                .iter()
                .enumerate()
                .any(|(index, parameter)| {
                    definition.receiver != Some(parameter.local)
                        && self.checker.hir.locals[parameter.local].name == group.root
                        && self.checker.functions[&self.function].parameters[index].mode
                            == crate::ast::ParameterMode::Borrow
                        && self.checker.is_copy_type(
                            &self.checker.functions[&self.function].parameters[index].ty,
                        )
                })
        {
            kind = crate::ast::EffectKind::Read;
        }
        // Ordinary borrowed arguments already permit reads. An explicit row
        // must still account for every mutation, even when it omits that input.
        if matches!(
            kind,
            crate::ast::EffectKind::Read | crate::ast::EffectKind::Consume
        ) && definition.effects_explicit
            && !definition
                .effects
                .iter()
                .any(|effect| effect.target.root == group.root)
            && definition
                .parameters
                .iter()
                .enumerate()
                .any(|(index, parameter)| {
                    definition.receiver != Some(parameter.local)
                        && self.checker.hir.locals[parameter.local].name == group.root
                        && self.checker.functions[&self.function].parameters[index].mode
                            == crate::ast::ParameterMode::Borrow
                        && (kind != crate::ast::EffectKind::Consume
                            || !matches!(
                                self.checker.functions[&self.function].parameters[index].ty,
                                Ty::Reference(..)
                            ))
                })
        {
            return;
        }
        let effect = crate::ast::Effect {
            capture: false,
            kind,
            target: group,
        };
        if let (Some(callee), Some(calls)) = (self.current_call, &mut self.permission_calls) {
            calls.push((callee, effect.clone()));
        }
        if effects_are_subset(std::slice::from_ref(&effect), &self.derived) {
            return;
        }
        self.derived.retain(|old| {
            !effects_are_subset(std::slice::from_ref(old), std::slice::from_ref(&effect))
        });
        self.derived.push(effect);
    }

    pub(super) fn walk_statements(&mut self, statements: &crate::block::Block<hir::Stmt>) {
        loop {
            let previous = self.latent.clone();
            self.walk_statement_block(statements, true);
            if self.latent == previous {
                break;
            }
        }
    }

    fn walk_statement_block(
        &mut self,
        statements: &crate::block::Block<hir::Stmt>,
        consumes_result: bool,
    ) {
        for (index, statement) in statements.iter().enumerate() {
            let is_last = consumes_result && index + 1 == statements.len();
            match statement {
                hir::Stmt::Return { value, guard } => {
                    if let Some(guard) = guard {
                        self.walk_expr(*guard);
                    }
                    self.walk_consumed_expr(*value);
                    self.return_latent(*value);
                }
                hir::Stmt::Assert { condition, message } => {
                    self.walk_expr(*condition);
                    if let Some(message) = message {
                        self.walk_expr(*message);
                    }
                }
                hir::Stmt::Loop { body, .. } => {
                    self.walk_statement_block(body, false);
                }
                hir::Stmt::Break { guard, .. } | hir::Stmt::Continue { guard } => {
                    if let Some(guard) = guard {
                        self.walk_expr(*guard);
                    }
                }
                hir::Stmt::Destructure { pattern, value, .. } => {
                    self.walk_expr(*value);
                    self.bind_record_pattern(pattern, self.place_group(*value), true);
                    self.remember_pattern_latent(pattern, *value);
                }
                hir::Stmt::Bind { local, value } => {
                    self.walk_consumed_expr(*value);
                    self.remember_latent(*local, *value);
                    let group = self.borrowed_result_group(*value).unwrap_or_else(|| {
                        match self.checker.hir.expressions[*value] {
                            hir::Expr::Reference(place) => self.place_group(place),
                            _ => self
                                .checker
                                .locals
                                .get(local)
                                .and_then(|ty| reference_group(&self.checker.resolved(ty.clone())))
                                .map(crate::ast::GroupPath::root)
                                .unwrap_or_else(|| crate::ast::GroupPath::root(FRAME_GROUP)),
                        }
                    });
                    self.owners.insert(*local, group);
                }
                hir::Stmt::Assign { local, value } => {
                    self.walk_consumed_expr(*value);
                    self.remember_latent(*local, *value);
                    let owner = self.checker.hir.locals[*local].function;
                    let borrowed_receiver = self.checker.hir.functions[owner].receiver
                        == Some(*local)
                        && self.checker.functions[&owner].parameters[0].mode
                            == crate::ast::ParameterMode::Borrow;
                    let borrowed_receiver = borrowed_receiver
                        || self.checker.locals.get(local).is_some_and(|ty| {
                            reference_group(&self.checker.resolved(ty.clone())).as_deref()
                                == Some("self")
                        });
                    let kind = if borrowed_receiver {
                        crate::ast::EffectKind::Reshape
                    } else {
                        self.assignment_effect(self.checker.locals.get(local))
                    };
                    self.add(kind, self.local_group(*local));
                }
                hir::Stmt::Expr(value) if is_last => {
                    self.walk_consumed_expr(*value);
                    self.return_latent(*value);
                }
                hir::Stmt::Expr(value) => self.walk_expr(*value),
                hir::Stmt::Set { place, value } => {
                    self.walk_consumed_expr(*value);
                    if let Some(place) = crate::semantics::expression_place(
                        self.checker.hir,
                        &self.checker.member_kinds,
                        *place,
                    ) {
                        self.remember_latent(place.root, *value);
                    }
                    self.walk_place_address(*place);
                    let kind = self.assignment_effect(self.checker.expressions.get(place));
                    self.add(kind, self.place_group(*place));
                }
            }
        }
    }

    fn walk_consumed_expr(&mut self, expression: ExprId) {
        match &self.checker.hir.expressions[expression] {
            hir::Expr::Member { .. }
                if matches!(
                    self.checker.member_kinds.get(&expression),
                    Some(crate::semantics::MemberKind::ComputedValue(_))
                ) =>
            {
                // Computed members produce values. Consuming that result does
                // not move from a same-named projection of the receiver.
                self.walk_expr(expression);
            }
            hir::Expr::Name(hir::ResolvedName::Local(local))
                if !self.expression_is_copy(expression) =>
            {
                self.add(
                    crate::ast::EffectKind::Consume,
                    self.consumed_binding_group(*local),
                );
            }
            hir::Expr::Member { .. } | hir::Expr::Index { .. }
                if !self.expression_is_copy(expression)
                    && crate::semantics::expression_category(
                        self.checker.hir,
                        &self.checker.member_kinds,
                        expression,
                    ) == crate::semantics::ExpressionCategory::Place =>
            {
                self.walk_place_address(expression);
                self.add(
                    crate::ast::EffectKind::Consume,
                    self.place_group(expression),
                );
            }
            hir::Expr::List(values) => {
                values
                    .iter()
                    .for_each(|value| self.walk_consumed_expr(*value));
            }
            hir::Expr::Record { fields, .. } => {
                fields
                    .iter()
                    .for_each(|(_, value)| self.walk_consumed_expr(*value));
            }
            hir::Expr::Branch { subject, arms, .. } => {
                if let Some(subject) = subject {
                    self.walk_expr(*subject);
                }
                for arm in arms {
                    if let Some(subject) = subject
                        && let hir::BranchTest::Pattern(pattern) = &arm.test
                    {
                        self.bind_borrowed_pattern(pattern, *subject);
                    }
                    if let Some(subject) = subject
                        && let hir::BranchTest::Pattern(pattern) = &arm.test
                        && let hir::Pattern::IsType {
                            binding: Some(local),
                            ..
                        } = pattern.unspanned()
                    {
                        self.owners.insert(*local, self.place_group(*subject));
                    }
                    if let hir::BranchTest::Condition(test) = arm.test {
                        self.walk_expr(test);
                    }
                    self.walk_statement_block(&arm.body, true);
                }
            }
            hir::Expr::Try { value, .. } => self.walk_consumed_expr(*value),
            hir::Expr::Closure { function, captures } => {
                self.dependencies.insert(*function);
                for capture in captures {
                    // Body constraints have settled before effect derivation. Classify
                    // pending captures from this checker's locals instead of deriving
                    // effects for a placeholder and restarting the entire typechecker.
                    let mode = if capture.mode == hir::CaptureMode::Pending {
                        self.checker
                            .locals
                            .get(&capture.local)
                            .map_or(capture.mode, |ty| {
                                if self.checker.is_copy_type(ty) {
                                    hir::CaptureMode::Copy
                                } else {
                                    hir::CaptureMode::Move
                                }
                            })
                    } else {
                        capture.mode
                    };
                    if let Some(source) = capture.source {
                        match mode {
                            hir::CaptureMode::Move | hir::CaptureMode::Pending => {
                                self.walk_consumed_expr(source);
                            }
                            hir::CaptureMode::Copy | hir::CaptureMode::Ref => {
                                self.walk_expr(source);
                            }
                        }
                        continue;
                    }
                    match mode {
                        hir::CaptureMode::Move => self.add(
                            crate::ast::EffectKind::Consume,
                            self.consumed_binding_group(capture.local),
                        ),
                        hir::CaptureMode::Copy => self.add(
                            crate::ast::EffectKind::Read,
                            self.local_group(capture.local),
                        ),
                        hir::CaptureMode::Ref | hir::CaptureMode::Pending => {}
                    }
                }
            }
            _ => self.walk_expr(expression),
        }
    }

    // Scalar writes keep their slot. Replacing an owned value can destroy
    // storage reached by descendant loans, including through a parameter.
    fn assignment_effect(&self, ty: Option<&Ty>) -> crate::ast::EffectKind {
        let mut ty = ty.map(|ty| self.checker.resolved(ty.clone()));
        while let Some(Ty::Reference(_, value)) = ty {
            ty = Some(*value);
        }
        if ty.as_ref().is_some_and(|ty| self.checker.is_copy_type(ty)) {
            crate::ast::EffectKind::Mut
        } else {
            crate::ast::EffectKind::Reshape
        }
    }

    fn expression_is_copy(&self, expression: ExprId) -> bool {
        self.checker
            .expressions
            .get(&expression)
            .is_some_and(|ty| self.checker.is_copy_type(ty))
    }

    fn walk_expr(&mut self, expression: ExprId) {
        match &self.checker.hir.expressions[expression] {
            hir::Expr::Name(ResolvedName::Local(local)) => {
                self.add(crate::ast::EffectKind::Read, self.local_group(*local))
            }
            hir::Expr::List(values) => values.iter().for_each(|value| self.walk_expr(*value)),
            hir::Expr::Call { callee, arguments } => {
                self.walk_call(*callee, arguments);
                self.remember_call_latent(*callee, arguments);
                if self.call_target(*callee).is_some_and(|function| {
                    self.checker.hir.functions[function]
                        .intrinsic
                        .as_deref()
                        .and_then(Intrinsic::from_key)
                        .is_some_and(Intrinsic::is_list_operation)
                }) {
                    arguments
                        .iter()
                        .for_each(|argument| self.walk_consumed_expr(*argument));
                    return;
                }
                if matches!(
                    self.checker.hir.expressions[*callee],
                    hir::Expr::Name(hir::ResolvedName::Variant(_))
                ) {
                    arguments
                        .iter()
                        .for_each(|argument| self.walk_consumed_expr(*argument));
                    return;
                }
                if !matches!(
                    self.checker.hir.expressions[*callee],
                    hir::Expr::Member { .. }
                ) {
                    self.walk_expr(*callee);
                }
                arguments
                    .iter()
                    .for_each(|argument| self.walk_expr(*argument));
            }
            hir::Expr::Member { object, .. } => {
                if self.checker.member_kinds.get(&expression)
                    == Some(&crate::semantics::MemberKind::StoredPlace)
                    && crate::semantics::expression_category(
                        self.checker.hir,
                        &self.checker.member_kinds,
                        expression,
                    ) == crate::semantics::ExpressionCategory::Place
                {
                    self.walk_place_address(expression);
                    self.add(crate::ast::EffectKind::Read, self.place_group(expression));
                } else {
                    self.walk_expr(*object);
                }
            }
            hir::Expr::Index { object, index } => {
                if crate::semantics::expression_category(
                    self.checker.hir,
                    &self.checker.member_kinds,
                    expression,
                ) == crate::semantics::ExpressionCategory::Place
                {
                    self.walk_place_address(expression);
                    self.add(crate::ast::EffectKind::Read, self.place_group(expression));
                } else {
                    self.walk_expr(*object);
                    self.walk_expr(*index);
                }
            }
            hir::Expr::Reference(place) => self.walk_place_address(*place),
            hir::Expr::MoveOut(place) => {
                self.walk_place_address(*place);
                let group = match self.checker.hir.expressions[*place] {
                    hir::Expr::Name(ResolvedName::Local(local)) => {
                        self.consumed_binding_group(local)
                    }
                    _ => self.place_group(*place),
                };
                self.add(crate::ast::EffectKind::Consume, group);
            }
            hir::Expr::Remote(value) => self.walk_expr(*value),
            hir::Expr::Panic(value) => self.walk_expr(*value),
            hir::Expr::Await(value) => {
                self.suspends = true;
                self.walk_expr(*value);
            }
            hir::Expr::Try { value, .. } => self.walk_expr(*value),
            hir::Expr::Record { fields, .. } => {
                fields.iter().for_each(|(_, value)| self.walk_expr(*value))
            }
            hir::Expr::Unary { operand, .. } => self.walk_expr(*operand),
            hir::Expr::Binary { left, right, .. } => {
                self.walk_expr(*left);
                self.walk_expr(*right);
            }
            hir::Expr::Branch { subject, arms, .. } => {
                if let Some(subject) = subject {
                    self.walk_expr(*subject);
                }
                for arm in arms {
                    if let Some(subject) = subject
                        && let hir::BranchTest::Pattern(pattern) = &arm.test
                    {
                        self.bind_borrowed_pattern(pattern, *subject);
                    }
                    if let hir::BranchTest::Condition(test) = arm.test {
                        self.walk_expr(test);
                    }
                    if let Some(subject) = subject
                        && let hir::BranchTest::Pattern(pattern) = &arm.test
                        && let hir::Pattern::IsType {
                            binding: Some(local),
                            ..
                        } = pattern.unspanned()
                    {
                        self.owners.insert(*local, self.place_group(*subject));
                    }
                    self.walk_statement_block(&arm.body, false);
                }
            }
            hir::Expr::Closure { function, .. } => {
                self.dependencies.insert(*function);
            }
            hir::Expr::Deferred
            | hir::Expr::Unit
            | hir::Expr::Bool(_)
            | hir::Expr::Integer(_)
            | hir::Expr::Float(_)
            | hir::Expr::String(_)
            | hir::Expr::CodePoint(_)
            | hir::Expr::Symbol(_)
            | hir::Expr::Name(_) => {}
        }
    }

    fn walk_call(&mut self, callee: ExprId, arguments: &[ExprId]) {
        let previous = self.current_call.replace(callee);
        self.walk_call_effects(callee, arguments);
        self.current_call = previous;
    }

    fn callable_type(&self, callee: ExprId) -> Option<Ty> {
        let mut ty = self
            .checker
            .resolved(self.checker.expressions.get(&callee)?.clone());
        while let Ty::Reference(_, value) = ty {
            ty = self.checker.resolved(*value);
        }
        Some(ty)
    }

    fn effect_uses_callable_storage(&self, effect: &crate::ast::Effect) -> bool {
        // Preserve a known caller origin when it is in this contract. A
        // captured callable can also hide that origin behind its environment;
        // publish those effects through the callable's incoming storage group.
        effect.target.root == "$captures"
            || (effect.capture && !self.contract.contains(&effect.target.root))
    }

    fn walk_call_effects(&mut self, callee: ExprId, arguments: &[ExprId]) {
        if let Some(Ty::Callable { effects, .. }) = self.callable_type(callee) {
            for effect in effects {
                if effect.capture || effect.target.root == "$captures" {
                    self.invoke_latent(callee);
                } else if matches!(
                    effect.kind,
                    crate::ast::EffectKind::Mut | crate::ast::EffectKind::Reshape
                ) && effect.target.root == "self"
                    && let hir::Expr::Member { object, .. } = self.checker.hir.expressions[callee]
                {
                    self.invoke_latent(object);
                }
            }
        }
        if let hir::Expr::Member { object, .. } = &self.checker.hir.expressions[callee] {
            self.walk_place_address(*object);
            let receiver = self
                .checker
                .resolved(self.checker.expressions[object].clone());
            if let Ty::Remote(value) = receiver {
                let receiver_group = match *value {
                    Ty::Reference(group, _) => Some(group),
                    _ => None,
                };
                if let Some(method) = self.call_target(callee) {
                    self.dependencies.insert(method);
                    let definition = &self.checker.hir.functions[method];
                    let parameter_names = definition
                        .parameters
                        .iter()
                        .skip(1)
                        .map(|parameter| self.checker.hir.locals[parameter.local].name.clone())
                        .collect::<Vec<_>>();
                    let effects = self.callee_effects(method).0.to_vec();
                    for effect in effects {
                        let group = if effect.target.root == "self" {
                            receiver_group
                                .as_ref()
                                .map(|group| crate::ast::GroupPath::root(group.clone()))
                        } else {
                            parameter_names
                                .iter()
                                .position(|name| *name == effect.target.root)
                                .and_then(|index| arguments.get(index))
                                .map(|argument| self.place_group(*argument))
                        };
                        if let Some(group) = group {
                            self.add(effect.kind, group.with_children(&effect.target.children));
                        }
                    }
                }
                return;
            }
            if let Some(method) = self.call_target(callee) {
                self.apply_callee(method, Some(*object), arguments);
                return;
            }
            if let Some(target) = self.call_target(callee) {
                self.apply_callee(target, Some(*object), arguments);
                return;
            }
            if let Some(Ty::Callable {
                parameters,
                effects,
                suspends,
                ..
            }) = self.callable_type(callee)
            {
                self.suspends |= suspends;
                for effect in effects {
                    let group = if self.effect_uses_callable_storage(&effect) {
                        self.place_group(callee)
                    } else if effect.target.root == "self" {
                        self.place_group(*object)
                    } else {
                        parameters
                            .iter()
                            .position(|parameter| {
                                reference_group(&parameter.ty).as_deref()
                                    == Some(effect.target.root.as_str())
                            })
                            .and_then(|index| arguments.get(index))
                            .and_then(|argument| self.effect_argument_group(*argument, &effect))
                            .unwrap_or_else(|| {
                                crate::ast::GroupPath::root(effect.target.root.clone())
                            })
                    }
                    .with_children(&effect.target.children);
                    self.add(effect.kind, group);
                }
                return;
            }
            self.add(crate::ast::EffectKind::Read, self.place_group(*object));
        }
        match self.checker.hir.expressions[callee] {
            hir::Expr::Name(ResolvedName::Builtin(
                Builtin::TcpRead
                | Builtin::TcpWrite
                | Builtin::TcpReadBytes
                | Builtin::TcpWriteBytes,
            )) => {
                if let Some(buffer) = arguments.first() {
                    self.add(crate::ast::EffectKind::Mut, self.place_group(*buffer));
                }
            }
            hir::Expr::Name(ResolvedName::Function(target)) => {
                self.apply_callee(target, None, arguments)
            }
            _ => {
                if let Some(Ty::Callable {
                    parameters,
                    effects,
                    suspends,
                    ..
                }) = self.callable_type(callee)
                {
                    self.suspends |= suspends;
                    for effect in effects {
                        let group = if self.effect_uses_callable_storage(&effect) {
                            self.place_group(callee)
                        } else {
                            parameters
                                .iter()
                                .position(|parameter| {
                                    reference_group(&parameter.ty).as_deref()
                                        == Some(effect.target.root.as_str())
                                })
                                .and_then(|index| arguments.get(index))
                                .and_then(|argument| self.effect_argument_group(*argument, &effect))
                                .unwrap_or_else(|| {
                                    crate::ast::GroupPath::root(effect.target.root.clone())
                                })
                                .with_children(&effect.target.children)
                        };
                        self.add(effect.kind, group);
                    }
                }
            }
        }
    }

    fn apply_callee(&mut self, target: FunctionId, receiver: Option<ExprId>, arguments: &[ExprId]) {
        self.dependencies.insert(target);
        let definition = &self.checker.hir.functions[target];
        let (effects, suspends) = self.callee_effects(target);
        let effects = effects.to_vec();
        self.suspends |= suspends;
        for effect in &effects {
            if matches!(
                effect.kind,
                crate::ast::EffectKind::Mut | crate::ast::EffectKind::Reshape
            ) {
                let offset = usize::from(receiver.is_some());
                if let Some(argument) = definition
                    .parameters
                    .iter()
                    .position(|parameter| {
                        self.checker.hir.locals[parameter.local].name == effect.target.root
                    })
                    .and_then(|index| index.checked_sub(offset))
                    .and_then(|index| arguments.get(index))
                {
                    self.invoke_latent(*argument);
                }
            }
            let group = match (effect.target.root.as_str(), receiver) {
                ("self", Some(receiver)) => self
                    .place_group(receiver)
                    .with_children(&effect.target.children),
                ("self", None) => crate::ast::GroupPath::root(FRAME_GROUP),
                _ => {
                    let offset = usize::from(receiver.is_some());
                    let parameter =
                        definition
                            .parameters
                            .iter()
                            .enumerate()
                            .find(|(index, local)| {
                                self.checker.hir.locals[local.local].name == effect.target.root
                                    || self.checker.functions[&target]
                                        .parameters
                                        .get(*index)
                                        .and_then(|p| reference_group(&p.ty))
                                        .as_deref()
                                        == Some(effect.target.root.as_str())
                            });
                    let group = match parameter {
                        Some((index, _)) => arguments
                            .get(index.saturating_sub(offset))
                            .and_then(|argument| self.effect_argument_group(*argument, &effect))
                            .unwrap_or_else(|| crate::ast::GroupPath::root(FRAME_GROUP)),
                        None => crate::ast::GroupPath::root(effect.target.root.clone()),
                    };
                    group.with_children(&effect.target.children)
                }
            };
            self.add(effect.kind, group);
        }
    }

    fn method_for(&self, object: ExprId, name: &str) -> Option<FunctionId> {
        let receiver = self
            .checker
            .resolved(self.checker.expressions.get(&object)?.clone());
        let (module, owner) = match receiver {
            Ty::Record(record, _) => (
                self.checker.hir.records[record].module,
                self.checker.hir.records[record].name.as_str(),
            ),
            Ty::RawBytes => (self.checker.hir.module_named("core.bytes")?, "RawBytes"),
            Ty::RawByteBuffer => (
                self.checker.hir.module_named("core.bytes.buffer")?,
                "RawByteBuffer",
            ),
            _ => return None,
        };
        let method = self
            .checker
            .hir
            .function_named(module, &format!("{owner}.{name}"))?;
        self.checker.hir.functions[method]
            .receiver
            .is_some()
            .then_some(method)
    }

    fn call_target(&self, callee: ExprId) -> Option<FunctionId> {
        if let Some(call) = self.checker.resolved_calls.get(&callee) {
            // Contract dispatch has no single implementation. Use the callable's
            // required bound rather than rediscovering the contract's default.
            return call.function();
        }
        match &self.checker.hir.expressions[callee] {
            hir::Expr::Name(ResolvedName::Function(function)) => Some(*function),
            hir::Expr::Member { object, name } => self.method_for(*object, name),
            _ => None,
        }
    }

    fn borrowed_result_group(&self, expression: ExprId) -> Option<crate::ast::GroupPath> {
        fn contains_reference(ty: &Ty, group: Option<&str>) -> bool {
            match ty {
                Ty::Reference(found, _) => group.is_none_or(|group| group == found),
                Ty::Record(_, arguments) | Ty::Variant(_, arguments) => {
                    arguments.iter().any(|ty| contains_reference(ty, group))
                }
                _ => false,
            }
        }
        let ty = self.checker.expressions.get(&expression)?;
        // An owned record containing a loan has its own mutable storage. A
        // cursor's position is not part of the collection it borrows. Reference
        // fields retain their groups when projected; enum loan payloads keep the
        // existing pattern-binding provenance.
        if matches!(self.checker.resolved(ty.clone()), Ty::Record(_, _)) {
            return None;
        }
        if !contains_reference(&self.checker.resolved(ty.clone()), None) {
            return None;
        }
        match self.checker.hir.expressions[expression] {
            hir::Expr::Name(ResolvedName::Local(local)) => Some(self.local_group(local)),
            hir::Expr::Reference(place) => Some(self.place_group(place)),
            hir::Expr::Call { callee, .. } => {
                if let hir::Expr::Member { object, .. } = self.checker.hir.expressions[callee]
                    && let Some(Ty::Callable { result, .. }) = self
                        .checker
                        .expressions
                        .get(&callee)
                        .map(|ty| self.checker.resolved(ty.clone()))
                    && contains_reference(&result, Some("self"))
                {
                    Some(self.place_group(object))
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    fn bind_record_pattern(
        &mut self,
        pattern: &hir::Pattern,
        group: crate::ast::GroupPath,
        consuming: bool,
    ) {
        match pattern.unspanned() {
            hir::Pattern::Binding(local) => {
                let ty = self.checker.locals.get(local);
                if consuming && ty.is_some_and(|ty| !self.checker.is_copy_type(ty)) {
                    self.add(crate::ast::EffectKind::Consume, group.clone());
                }
                let owner = ty
                    .and_then(|ty| reference_group(&self.checker.resolved(ty.clone())))
                    .map(crate::ast::GroupPath::root)
                    .unwrap_or_else(|| crate::ast::GroupPath::root(FRAME_GROUP));
                self.owners.insert(*local, owner);
            }
            hir::Pattern::Record { fields } => {
                for (name, field) in fields {
                    self.bind_record_pattern(field, group.clone().child(name), consuming);
                }
            }
            _ => {}
        }
    }
    fn bind_borrowed_pattern(&mut self, pattern: &hir::Pattern, subject: ExprId) {
        match pattern.unspanned() {
            hir::Pattern::Binding(local)
                if self.checker.locals.get(local).is_some_and(|ty| {
                    matches!(self.checker.resolved(ty.clone()), Ty::Reference(..))
                }) =>
            {
                let subject_group = self.borrowed_result_group(subject);
                let type_group = self
                    .checker
                    .locals
                    .get(local)
                    .and_then(|ty| reference_group(&self.checker.resolved(ty.clone())))
                    .map(crate::ast::GroupPath::root);
                let group = subject_group
                    .as_ref()
                    .filter(|group| group.root != FRAME_GROUP)
                    .cloned()
                    .or_else(|| type_group.filter(|group| group.root != FRAME_GROUP))
                    .or(subject_group);
                if let Some(group) = group {
                    self.owners.insert(*local, group);
                }
            }
            hir::Pattern::Record { .. } => {
                self.bind_record_pattern(pattern, self.place_group(subject), false)
            }
            hir::Pattern::Variant { fields, .. } => {
                for field in fields {
                    self.bind_borrowed_pattern(field, subject);
                }
            }
            _ => {}
        }
    }

    fn effect_argument_group(
        &self,
        expression: ExprId,
        effect: &crate::ast::Effect,
    ) -> Option<crate::ast::GroupPath> {
        // An owned scalar parameter receives a value copy. Its consume effect
        // does not consume the caller's binding, receiver, or indexed storage.
        if effect.kind == crate::ast::EffectKind::Consume
            && effect.target.children.is_empty()
            && self.expression_is_copy(expression)
        {
            return None;
        }
        if effect.kind == crate::ast::EffectKind::Consume
            && effect.target.children.is_empty()
            && let hir::Expr::MoveOut(place) = self.checker.hir.expressions[expression]
            && let hir::Expr::Name(ResolvedName::Local(local)) = self.checker.hir.expressions[place]
        {
            return Some(self.consumed_binding_group(local));
        }
        self.argument_group(expression)
    }

    fn argument_group(&self, expression: ExprId) -> Option<crate::ast::GroupPath> {
        match self.checker.hir.expressions[expression] {
            hir::Expr::Reference(place) | hir::Expr::MoveOut(place) => {
                Some(self.place_group(place))
            }
            hir::Expr::Name(ResolvedName::Local(local)) => Some(self.local_group(local)),
            _ => self
                .checker
                .expressions
                .get(&expression)
                .and_then(|ty| reference_group(&self.checker.resolved(ty.clone())))
                .map(crate::ast::GroupPath::root),
        }
    }

    fn walk_place_address(&mut self, expression: ExprId) {
        match self.checker.hir.expressions[expression] {
            hir::Expr::Member { object, .. } => self.walk_place_address(object),
            hir::Expr::Index { object, index } => {
                self.walk_place_address(object);
                self.walk_expr(index);
            }
            hir::Expr::Reference(place) => self.walk_place_address(place),
            hir::Expr::Name(_) => {}
            _ => self.walk_expr(expression),
        }
    }

    fn place_group(&self, expression: ExprId) -> crate::ast::GroupPath {
        if let hir::Expr::Member { .. } = self.checker.hir.expressions[expression]
            && let Some(group) = self
                .checker
                .expressions
                .get(&expression)
                .and_then(|ty| reference_group(&self.checker.resolved(ty.clone())))
        {
            return crate::ast::GroupPath::root(group);
        }
        match self.checker.hir.expressions[expression] {
            hir::Expr::Name(ResolvedName::Local(local)) => self.local_group(local),
            hir::Expr::Member { object, ref name } => {
                let object = self.place_group(object);
                if self.checker.member_kinds.get(&expression)
                    == Some(&crate::semantics::MemberKind::StoredPlace)
                {
                    object.child(name.clone())
                } else {
                    object
                }
            }
            hir::Expr::Index { object, .. } => self.place_group(object).child("$items"),
            hir::Expr::Reference(object) => self.place_group(object),
            _ => crate::ast::GroupPath::root(FRAME_GROUP),
        }
    }

    fn consumed_binding_group(&self, local: LocalId) -> crate::ast::GroupPath {
        let definition = &self.checker.hir.locals[local];
        if definition.function == self.function && definition.kind == hir::LocalKind::Binding {
            // Moving a local owner or reference transfers the local value and its
            // loans. It does not consume the storage reached through those loans.
            crate::ast::GroupPath::root(FRAME_GROUP)
        } else {
            self.local_group(local)
        }
    }

    fn local_group(&self, local: LocalId) -> crate::ast::GroupPath {
        self.owners.get(&local).cloned().unwrap_or_else(|| {
            // Outer locals matter only when referenced. Do not populate every other
            // function's locals for each derivation; preserve the original group fallback.
            if self.checker.hir.locals[local].function != self.function
                && let Some(ty) = self.checker.locals.get(&local)
            {
                let group = self
                    .checker
                    .local_groups
                    .get(&local)
                    .cloned()
                    .unwrap_or_else(|| {
                        reference_group(&self.checker.resolved(ty.clone())).unwrap_or_else(|| {
                            if self.checker.hir.locals[local].name == "self" {
                                "self".to_owned()
                            } else {
                                FRAME_GROUP.to_owned()
                            }
                        })
                    });
                return crate::ast::GroupPath::root(group);
            }
            crate::ast::GroupPath::root(FRAME_GROUP)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTRACT_EFFECTS: &str =
        include_str!("../../../tests/fixtures/programs/contract_method_effects.fos");

    #[test]
    fn contract_method_effects_use_the_required_bound() {
        let compilation = crate::compile(CONTRACT_EFFECTS).unwrap();
        let (_, helper) = compilation
            .hir
            .functions
            .iter()
            .find(|(_, function)| function.name == "reset_item")
            .unwrap();
        assert!(
            helper
                .effects
                .iter()
                .any(|effect| effect.kind == crate::ast::EffectKind::Reshape
                    && effect.target == crate::ast::GroupPath::root("item"))
        );
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }

    #[test]
    fn contract_method_effects_invalidate_borrows_and_enforce_explicit_bounds() {
        let invalidated = CONTRACT_EFFECTS.replace(
            "assert(item.extra ==",
            "assert(selected == 1)\n    assert(item.extra ==",
        );
        let error = crate::compile(&invalidated).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("E0401"), "{error:?}");
        let readonly = CONTRACT_EFFECTS.replace(
            "func reset_item(item: &View) -> () {",
            "func reset_item(item: &View) -> () [read item] {",
        );
        let error = crate::compile(&readonly).unwrap_err();
        assert!(error.message.contains("reshape item"), "{error:?}");
    }

    #[test]
    fn contract_method_effects_substitute_argument_groups_and_keep_suspension() {
        let mutation = r#"
pub interface View { pub func update(value: &Int) -> () [mut value] }
pub type Item implements View {}
impl Item { pub func update(other: &Int) -> () { () } }
func invoke(item: &View, target: &Int) -> () [read target] { item.update(target) }
func main() -> Int {
    let value = 0
    invoke(Item {}, value)
    42
}
"#;
        let error = crate::compile(mutation).unwrap_err();
        assert!(error.message.contains("mut target"), "{error:?}");
        let suspension = r#"
pub interface View { pub func answer() -> Int [suspend] }
pub type Item implements View {}
impl Item { pub func answer() -> Int { 42 } }
func invoke(item: &View) -> Int { item.answer() }
func main() -> Int { invoke(Item {}) }
"#;
        let compilation = crate::compile(suspension).unwrap();
        let (_, helper) = compilation
            .hir
            .functions
            .iter()
            .find(|(_, function)| function.name == "invoke")
            .unwrap();
        assert!(helper.suspends);
        let error = crate::compile(&suspension.replace(
            "func invoke(item: &View) -> Int {",
            "func invoke(item: &View) -> Int [read item] {",
        ))
        .unwrap_err();
        assert!(error.message.contains("may suspend"), "{error:?}");
    }

    #[test]
    fn referenced_outer_groups_match_eager_derivation() {
        let source = r#"
func make(value: &Int) -> func() -> Int [mut value] {
    [& value] () -> [mut value] {
        value = value + 1
        value
    }
}
func main() -> Int {
    let unrelated = 100
    let count = 0
    let increment = [& count] () -> {
        count = count + 1
        count
    }
    increment()
}
"#;
        let package =
            crate::package::Package::from_program_with_core("main", crate::parse(source).unwrap())
                .unwrap();
        let compilation = crate::compiler::check(package).unwrap();
        let mut checker = Checker::new(&compilation.hir)
            .check(None)
            .unwrap_or_else(|errors| panic!("{errors:?}"));
        // Check both recorded local groups and the type/name fallback used when absent.
        for recorded_groups in [true, false] {
            if !recorded_groups {
                checker.local_groups = Default::default();
            }
            for (function, definition) in checker
                .hir
                .functions
                .iter()
                .filter(|(_, definition)| checker.hir.modules[definition.module].name == "main")
            {
                let mut lazy = EffectDerivation::new(&checker, function);
                let mut eager = EffectDerivation::new(&checker, function);
                // Reference behavior before lazy lookup: seed every typed foreign local.
                for (local, ty) in &checker.locals {
                    if checker.hir.locals[*local].function != function {
                        let group = checker.local_groups.get(local).cloned().unwrap_or_else(|| {
                            reference_group(&checker.resolved(ty.clone())).unwrap_or_else(|| {
                                match checker.hir.locals[*local].name.as_str() {
                                    "self" => "self".to_owned(),
                                    _ => FRAME_GROUP.to_owned(),
                                }
                            })
                        });
                        eager.owners.entry(*local).or_insert_with(|| group.into());
                    }
                }
                lazy.walk_statements(&definition.body);
                eager.walk_statements(&definition.body);
                assert_eq!(lazy.effects(), eager.effects(), "{}", definition.name);
                assert_eq!(lazy.suspends, eager.suspends, "{}", definition.name);
            }
        }
    }
}
