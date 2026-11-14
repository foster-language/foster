//! Finalized source call contracts. Construction runs after inference and overload
//! selection, including when body results were restored from the editor cache.
//! Physical layouts and ABI adapters remain backend decisions.
use super::{FunctionType, Parameter, ResolvedCall, Type, TypeId, TypeInformation};
use crate::{
    ast::{self, ParameterMode},
    error::FosterError,
    hir::{self, ExprId, FunctionId, ResolvedName},
    intrinsics::{Intrinsic, IntrinsicReceiverMode, OpcodeIntrinsic},
};
use std::collections::BTreeMap;

pub(crate) mod results;

/// Source-level failure propagation; runtime checks remain backend decisions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallFailure {
    Contained,
    Propagate,
    Host(crate::intrinsics::Builtin),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallResultContract {
    /// Closed builtin storage cannot hide result loans, even through a direct call.
    pub closed_value: bool,
    /// Conservative type fallback when the concrete callable target is unknown.
    pub may_borrow: bool,
    /// Argument positions permitted to contribute loans to an unknown result.
    pub fallback_parameters: Vec<usize>,
    /// A virtual method may expose borrowers already carried by its receiver.
    pub receiver_contents: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CallTarget {
    Resolved(ResolvedCall),
    Builtin(crate::intrinsics::Builtin),
    Variant(hir::VariantId),
    /// Generated-value iterators take an independent immutable snapshot.
    IteratorFactory {
        function: FunctionId,
        source: Option<ResolvedCall>,
    },
    Dynamic,
}

/// Evaluation of one source operand, independent of its eventual ABI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Passing {
    Value,
    ScalarSnapshot,
    Reference,
    Receiver,
    ReadReceiver,
    Owned,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallOperand {
    pub expression: ExprId,
    pub parameter: Parameter,
    pub passing: Passing,
    /// The result contract exposes this operand's storage, rather than only
    /// references already carried inside its payload.
    pub result_borrows_storage: bool,
    /// Whole-operand reshaping also applies when evaluation creates a temporary.
    pub reshapes_storage: bool,
    /// A callable view accepted by the checker. Backends materialize any ABI
    /// adaptation from this expected contract, preserving the original callable.
    pub callable_contract: Option<TypeId>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallEffect {
    pub effect: ast::Effect,
    pub targets: Vec<hir::Place>,
    pub captured_reshape: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CallPlan {
    pub call: ExprId,
    pub target: CallTarget,
    /// Instantiated callable contract; a bound method excludes its receiver.
    pub signature: FunctionType,
    pub receiver: Option<CallOperand>,
    pub arguments: Vec<CallOperand>,
    pub type_arguments: BTreeMap<String, Option<TypeId>>,
    pub effects: Vec<CallEffect>,
    /// Declaration-side provenance: a generic payload reference is not a new
    /// borrow of the receiver merely because its external group is named self.
    pub borrows_receiver: bool,
    pub result: CallResultContract,
    pub failure: CallFailure,
}
impl CallPlan {
    pub fn resolved(&self) -> Option<&ResolvedCall> {
        match &self.target {
            CallTarget::Resolved(target) => Some(target),
            CallTarget::IteratorFactory { source, .. } => source.as_ref(),
            _ => None,
        }
    }
    pub fn function(&self) -> Option<FunctionId> {
        self.resolved().and_then(ResolvedCall::function)
    }
    pub fn consumes_receiver(&self) -> bool {
        self.receiver
            .as_ref()
            .is_some_and(|r| r.parameter.mode == ParameterMode::Consume)
    }

    /// Source-order arguments whose ownership transfers at invocation. Borrowed
    /// arguments remain in the plan for evaluation and provenance, not transfer.
    pub fn consumed_arguments(&self) -> impl Iterator<Item = &CallOperand> {
        self.arguments
            .iter()
            .filter(|operand| operand.parameter.mode == ParameterMode::Consume)
    }
}

impl TypeInformation {
    pub fn call_plan(&self, callee: ExprId) -> &CallPlan {
        self.call_plans
            .get(&callee)
            .expect("checked call has a finalized plan")
    }
    pub(crate) fn build_call_plans(&mut self, hir: &hir::PackageHir) -> Result<(), FosterError> {
        let captures = hir
            .expressions
            .iter()
            .filter_map(|(_, e)| match e {
                hir::Expr::Closure { function, captures } => Some((*function, captures.as_slice())),
                _ => None,
            })
            .collect::<std::collections::HashMap<_, _>>();
        for (call, expression) in hir.expressions.iter() {
            let hir::Expr::Call { callee, arguments } = expression else {
                continue;
            };
            // Unchecked/orphan expressions can remain in recovery HIR. They are
            // never emitted; every typed call must have a complete callable type.
            if self.expression_type(call).is_none() {
                continue;
            }
            let Some(ty) = self.expression_type(*callee) else {
                return Err(FosterError::runtime(
                    "checked call is missing its callable contract",
                ));
            };
            let Type::Function(signature) = &self.types[ty] else {
                return Err(FosterError::runtime(
                    "checked call contract is not callable",
                ));
            };
            let signature = signature.clone();
            if signature.parameters.len() != arguments.len() {
                return Err(FosterError::runtime(
                    "checked call contract has the wrong arity",
                ));
            }
            let selected = self.resolved_call(*callee).cloned();
            let direct = selected.as_ref().and_then(ResolvedCall::function);
            let effect_receiver = match hir.expressions[*callee] {
                hir::Expr::Member { object, .. }
                    if self.member_kinds.get(callee)
                        == Some(&crate::semantics::MemberKind::Method)
                        && direct.is_none_or(|f| hir.functions[f].receiver.is_some()) =>
                {
                    Some(object)
                }
                _ => None,
            };
            let mut receiver_expression = match hir.expressions[*callee] {
                hir::Expr::Member { object, .. }
                    if matches!(
                        selected,
                        Some(ResolvedCall::Method { .. } | ResolvedCall::ContractMethod { .. })
                    ) =>
                {
                    Some(object)
                }
                _ => effect_receiver,
            };
            let target = if let hir::Expr::Name(ResolvedName::Variant(v)) = hir.expressions[*callee]
            {
                CallTarget::Variant(v)
            } else if let hir::Expr::Name(ResolvedName::Builtin(b)) = hir.expressions[*callee] {
                CallTarget::Builtin(b)
            } else if let hir::Expr::Member { object, ref name } = hir.expressions[*callee]
                && name == "iterator"
                && arguments.is_empty()
                && let Some(factory) = iterator_factory(hir, self, object)
            {
                CallTarget::IteratorFactory {
                    function: factory,
                    source: selected.clone(),
                }
            } else if let Some(selected) = selected.clone() {
                CallTarget::Resolved(selected)
            } else {
                CallTarget::Dynamic
            };
            if matches!(target, CallTarget::IteratorFactory { .. })
                && receiver_expression.is_none()
                && let hir::Expr::Member { object, .. } = hir.expressions[*callee]
            {
                receiver_expression = Some(object);
            }
            let receiver = receiver_expression.map(|expression| {
                let mode = match &selected {
                    Some(ResolvedCall::Method { function, .. }) => {
                        self.functions[function].parameters[0].mode
                    }
                    _ if signature.effects.iter().any(|e| {
                        e.kind == ast::EffectKind::Consume
                            && e.target.root == "self"
                            && e.target.is_root()
                    }) =>
                    {
                        ParameterMode::Consume
                    }
                    _ => ParameterMode::Borrow,
                };
                let ty = self
                    .expression_type(expression)
                    .expect("checked receiver type");
                let passing = receiver_passing(hir, self, selected.as_ref(), expression, mode);
                CallOperand {
                    expression,
                    parameter: Parameter { ty, mode },
                    passing,
                    result_borrows_storage: selected.as_ref().is_some_and(|target| match target {
                        ResolvedCall::ContractMethod {
                            requirement: Some((record, method)),
                            ..
                        } => hir::queries::type_exposes_group(
                            hir.records[*record].methods[*method].return_type.as_ref(),
                            "self",
                        ),
                        _ => direct.is_some_and(|f| result_exposes_parameter(hir, f, 0)),
                    }),
                    reshapes_storage: signature.effects.iter().any(|e| {
                        e.kind == ast::EffectKind::Reshape
                            && e.target.root == "self"
                            && e.target.is_root()
                    }),
                    callable_contract: None,
                }
            });
            let planned_arguments = arguments
                .iter()
                .zip(&signature.parameters)
                .enumerate()
                .map(|(index, (expression, parameter))| {
                    let declared = direct
                        .and_then(|f| self.function_type(f))
                        .and_then(|s| s.parameters.get(index + usize::from(receiver.is_some())))
                        .unwrap_or(parameter);
                    let passing = match target {
                        CallTarget::Variant(_) => Passing::Owned,
                        CallTarget::Builtin(_) => Passing::ScalarSnapshot,
                        _ if index == 0
                            && direct
                                .and_then(|f| intrinsic(hir, f))
                                .and_then(Intrinsic::opcode)
                                == Some(OpcodeIntrinsic::ListClear)
                            && receiver.is_none() =>
                        {
                            Passing::Reference
                        }
                        _ => argument_passing(
                            hir,
                            self,
                            direct,
                            index + usize::from(receiver.is_some()),
                            *expression,
                            declared,
                        ),
                    };
                    let callable_contract = callable_contract(self, parameter.ty);
                    CallOperand {
                        expression: *expression,
                        parameter: parameter.clone(),
                        passing,
                        result_borrows_storage: if let Some(function) = direct {
                            result_exposes_parameter(
                                hir,
                                function,
                                index + usize::from(receiver.is_some()),
                            )
                        } else if let Type::Reference { ref group, .. } = self.types[parameter.ty] {
                            type_exposes_group(self, signature.result, group)
                        } else {
                            false
                        },
                        reshapes_storage: direct.is_some_and(|function| {
                            let parameter = &hir.functions[function].parameters
                                [index + usize::from(receiver.is_some())];
                            hir.functions[function].effects.iter().any(|effect| {
                                effect.kind == ast::EffectKind::Reshape
                                    && effect.target.root == hir.locals[parameter.local].name
                                    && effect.target.is_root()
                            })
                        }),
                        callable_contract,
                    }
                })
                .collect();
            let mut specialization_arguments = receiver_expression.into_iter().collect::<Vec<_>>();
            specialization_arguments.extend(arguments);
            let type_arguments = match &target {
                CallTarget::Resolved(
                    ResolvedCall::Function(f) | ResolvedCall::Method { function: f, .. },
                )
                | CallTarget::IteratorFactory { function: f, .. } => infer_type_arguments(
                    hir,
                    self,
                    *f,
                    &specialization_arguments,
                    call,
                    captures.get(f).copied().unwrap_or_default(),
                ),
                _ => BTreeMap::new(),
            };
            let effects = bind_effects(
                hir,
                self,
                *callee,
                arguments,
                &signature,
                direct,
                effect_receiver,
            );
            let borrows_receiver = match &selected {
                Some(ResolvedCall::ContractMethod {
                    requirement: Some((record, method)),
                    ..
                }) => hir::queries::type_exposes_group(
                    hir.records[*record].methods[*method].return_type.as_ref(),
                    "self",
                ),
                _ if direct.is_some() && receiver.is_some() => {
                    result_exposes_parameter(hir, direct.unwrap(), 0)
                }
                _ => type_exposes_group(self, signature.result, "self"),
            };
            let may_borrow = results::may_borrow(hir, self, signature.result);
            let result = CallResultContract {
                closed_value: results::unborrowed_value(self, signature.result),
                may_borrow,
                fallback_parameters: results::parameter_origins(self, &signature),
                // Unknown methods can forward hidden borrowers in their receiver,
                // including callable environments and opaque interface storage.
                // Use the same borrower-free proof as other unknown-call results.
                receiver_contents: receiver.is_some() && may_borrow,
            };
            let failure = call_failure(hir, &target);
            self.call_plans.insert(
                *callee,
                CallPlan {
                    call,
                    target,
                    signature,
                    receiver,
                    arguments: planned_arguments,
                    type_arguments,
                    effects,
                    borrows_receiver,
                    result,
                    failure,
                },
            );
        }
        Ok(())
    }
}
fn call_failure(hir: &hir::PackageHir, target: &CallTarget) -> CallFailure {
    use crate::intrinsics::{Builtin, BuiltinExecution};
    let resolved = match target {
        CallTarget::Resolved(resolved) => Some(resolved),
        CallTarget::IteratorFactory { source, .. } => source.as_ref(),
        _ => None,
    };
    if matches!(resolved, Some(ResolvedCall::Method { remote: true, .. })) {
        return CallFailure::Contained;
    }
    let builtin = match target {
        CallTarget::Builtin(builtin) => Some(*builtin),
        _ => resolved
            .and_then(ResolvedCall::function)
            .and_then(|function| hir.functions[function].intrinsic.as_deref())
            .and_then(Builtin::from_intrinsic_key),
    };
    if let Some(builtin) = builtin
        && builtin.descriptor().execution == BuiltinExecution::Host
    {
        return if matches!(
            builtin,
            Builtin::IoExists
                | Builtin::IoIsFile
                | Builtin::IoIsDirectory
                | Builtin::IoJoin
                | Builtin::IoParent
                | Builtin::IoFileName
                | Builtin::IoExtension
                | Builtin::TimeMonotonicNow
                | Builtin::TimeWallNow
        ) {
            CallFailure::Host(builtin)
        } else {
            CallFailure::Contained
        };
    }
    CallFailure::Propagate
}

fn intrinsic(hir: &hir::PackageHir, function: FunctionId) -> Option<Intrinsic> {
    hir.functions[function]
        .intrinsic
        .as_deref()
        .and_then(Intrinsic::from_key)
}
fn callable_contract(types: &TypeInformation, mut ty: TypeId) -> Option<TypeId> {
    let mut visited = std::collections::HashSet::new();
    while visited.insert(ty) {
        match &types.types[ty] {
            Type::Reference { value, .. } => ty = *value,
            Type::Generic(name) => ty = *types.reference_contracts.get(name)?,
            Type::Function(_) => return Some(ty),
            _ => return None,
        }
    }
    None
}

fn argument_passing(
    hir: &hir::PackageHir,
    types: &TypeInformation,
    direct: Option<FunctionId>,
    index: usize,
    argument: ExprId,
    parameter: &Parameter,
) -> Passing {
    if parameter.mode == ParameterMode::Consume
        && types
            .expression_type(argument)
            .is_some_and(|ty| types.is_copy(ty))
    {
        return Passing::ScalarSnapshot;
    }
    if index == 0
        && direct
            .and_then(|f| intrinsic(hir, f))
            .and_then(Intrinsic::opcode)
            == Some(OpcodeIntrinsic::BufferWrite)
        && types
            .expression_type(argument)
            .is_some_and(|ty| matches!(types.types[ty], Type::Reference { .. }))
    {
        return Passing::Value;
    }
    if matches!(types.types[parameter.ty], Type::Reference { .. })
        && !matches!(hir.expressions[argument], hir::Expr::Reference(_))
    {
        Passing::Reference
    } else {
        Passing::Value
    }
}
fn receiver_passing(
    hir: &hir::PackageHir,
    types: &TypeInformation,
    selected: Option<&ResolvedCall>,
    object: ExprId,
    mode: ParameterMode,
) -> Passing {
    let Some(ResolvedCall::Method { function, remote }) = selected else {
        return if mode == ParameterMode::Consume {
            Passing::Receiver
        } else {
            Passing::Reference
        };
    };
    let function = *function;
    let intrinsic = intrinsic(hir, function);
    let opcode = intrinsic.and_then(Intrinsic::opcode);
    if mode == ParameterMode::Consume
        && types
            .expression_type(object)
            .is_some_and(|ty| types.is_copy(ty))
    {
        return Passing::ScalarSnapshot;
    }
    if opcode == Some(OpcodeIntrinsic::BufferWrite) {
        return if types
            .expression_type(object)
            .is_some_and(|ty| matches!(types.types[ty], Type::Reference { .. }))
        {
            Passing::Value
        } else {
            Passing::Receiver
        };
    }
    if opcode == Some(OpcodeIntrinsic::ListClear)
        || (!remote
            && (hir::queries::receiver_requires_storage(hir, function)
                || types.function_type(function).is_some_and(|signature| {
                    signature.parameters.first().is_some_and(|parameter| {
                        matches!(types.types[parameter.ty], Type::Reference { .. })
                    })
                })
                || hir::queries::type_exposes_group(
                    hir.functions[function].return_type.as_ref(),
                    "self",
                )
                || matches!(
                    hir.functions[function]
                        .parameters
                        .first()
                        .and_then(|p| p.ty.as_ref()),
                    Some(ast::TypeExpr::Reference { .. })
                )))
    {
        return Passing::Reference;
    }
    if *remote
        || intrinsic.and_then(Intrinsic::receiver_mode) == Some(IntrinsicReceiverMode::Consume)
    {
        return Passing::Value;
    }
    if intrinsic.and_then(Intrinsic::receiver_mode) == Some(IntrinsicReceiverMode::Read)
        || (!hir.functions[function].suspends
            && hir.functions[function]
                .effects
                .iter()
                .all(|e| e.kind == ast::EffectKind::Read))
    {
        return Passing::ReadReceiver;
    }
    Passing::Receiver
}
fn iterator_factory(
    hir: &hir::PackageHir,
    types: &TypeInformation,
    expression: ExprId,
) -> Option<FunctionId> {
    let ty = types.expression_type(expression)?;
    let (module, name) = match types.types[ty] {
        Type::RawBytes => ("std.iter", "from_bytes"),
        Type::Record { record, .. } if Some(record) == types.core.bytes => {
            ("std.iter", "from_bytes")
        }
        Type::Record { record, .. } if Some(record) == types.core.string => {
            ("core.string", "String.iterator")
        }
        _ => return None,
    };
    hir.module_named(module)
        .and_then(|m| hir.function_named(m, name))
}
pub(crate) fn result_exposes_parameter(
    hir: &hir::PackageHir,
    function: FunctionId,
    parameter: usize,
) -> bool {
    let definition = &hir.functions[function];
    let parameter = &definition.parameters[parameter];
    let group = match &parameter.ty {
        Some(ast::TypeExpr::Reference { group, .. }) => group.as_str(),
        _ => hir.locals[parameter.local].name.as_str(),
    };
    let contents = match parameter.ty.as_ref() {
        Some(ast::TypeExpr::Reference { value, .. }) => Some(value.as_ref()),
        other => other,
    };
    hir::queries::type_exposes_group(definition.return_type.as_ref(), group)
        && !hir::queries::type_exposes_group(contents, group)
}
fn type_exposes_group(types: &TypeInformation, ty: TypeId, expected: &str) -> bool {
    match &types.types[ty] {
        Type::Reference { group, value } => {
            group == expected || type_exposes_group(types, *value, expected)
        }
        Type::Record { arguments, .. }
        | Type::Variant { arguments, .. }
        | Type::Intersection(arguments) => arguments
            .iter()
            .any(|ty| type_exposes_group(types, *ty, expected)),
        Type::RawList(value) | Type::Sequence(value) | Type::Future(value) => {
            type_exposes_group(types, *value, expected)
        }
        Type::Function(s) => {
            s.parameters
                .iter()
                .any(|p| type_exposes_group(types, p.ty, expected))
                || type_exposes_group(types, s.result, expected)
                || s.effects.iter().any(|e| e.target.root == expected)
        }
        _ => false,
    }
}

fn bind_effects(
    hir: &hir::PackageHir,
    types: &TypeInformation,
    callee: ExprId,
    arguments: &[ExprId],
    signature: &FunctionType,
    function: Option<FunctionId>,
    receiver: Option<ExprId>,
) -> Vec<CallEffect> {
    let mut planned = Vec::new();
    for effect in &signature.effects {
        match effect.kind {
            crate::ast::EffectKind::Mut => (),
            crate::ast::EffectKind::Reshape => (),
            crate::ast::EffectKind::Consume => (),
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
                && effect.target.root != "$captures"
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
        let captured_reshape =
            effect.kind == ast::EffectKind::Reshape && (effect.capture || targets.is_empty());
        for target in &mut targets {
            target.projections.extend(
                effect
                    .target
                    .children
                    .iter()
                    .cloned()
                    .map(hir::Projection::Field),
            );
        }
        planned.push(CallEffect {
            effect: effect.clone(),
            targets,
            captured_reshape,
        });
    }
    planned
}

fn collect_generic_names(
    information: &TypeInformation,
    ty: crate::types::TypeId,
    names: &mut std::collections::BTreeSet<String>,
) {
    use crate::types::Type;
    match &information.types[ty] {
        Type::Generic(name) => {
            names.insert(name.clone());
        }
        Type::Reference { value, .. }
        | Type::RawList(value)
        | Type::Sequence(value)
        | Type::Remote(value)
        | Type::Future(value) => collect_generic_names(information, *value, names),
        Type::Function(function) => {
            for parameter in &function.parameters {
                collect_generic_names(information, parameter.ty, names);
            }
            collect_generic_names(information, function.result, names);
        }
        Type::Record { arguments, .. } | Type::Variant { arguments, .. } => {
            for argument in arguments {
                collect_generic_names(information, *argument, names);
            }
        }
        Type::Intersection(members) => {
            for member in members {
                collect_generic_names(information, *member, names);
            }
        }
        Type::Never
        | Type::Unit
        | Type::Bool
        | Type::Int
        | Type::RawInt
        | Type::Float
        | Type::CodePoint
        | Type::Byte
        | Type::RawBytes
        | Type::RawByteBuffer
        | Type::Module(_) => {}
    }
}

fn match_generic_types(
    information: &TypeInformation,
    schema: crate::types::TypeId,
    actual: crate::types::TypeId,
    substitutions: &mut BTreeMap<String, crate::types::TypeId>,
) {
    use crate::types::Type;
    match (&information.types[schema], &information.types[actual]) {
        (Type::Generic(name), _) => {
            substitutions.entry(name.clone()).or_insert(actual);
        }
        (Type::Reference { value: left, .. }, Type::Reference { value: right, .. })
        | (Type::RawList(left), Type::RawList(right))
        | (Type::Sequence(left), Type::Sequence(right))
        | (Type::Remote(left), Type::Remote(right))
        | (Type::Future(left), Type::Future(right)) => {
            match_generic_types(information, *left, *right, substitutions);
        }
        (Type::Reference { value, .. }, _) => {
            match_generic_types(information, *value, actual, substitutions);
        }
        (_, Type::Reference { value, .. }) => {
            match_generic_types(information, schema, *value, substitutions);
        }
        (_, Type::Generic(name)) => {
            // A retained contract can infer an implementation's type arguments;
            // matching a generic schema above still keeps the original item type.
            if let Some(contract) = information.reference_contracts.get(name) {
                match_generic_types(information, schema, *contract, substitutions);
            }
        }
        (
            Type::Record {
                record: left,
                arguments: left_arguments,
            },
            Type::Record {
                record: right,
                arguments: right_arguments,
            },
        ) if left == right => {
            for (left, right) in left_arguments.iter().zip(right_arguments) {
                match_generic_types(information, *left, *right, substitutions);
            }
        }
        (
            Type::Variant {
                variant: left,
                arguments: left_arguments,
            },
            Type::Variant {
                variant: right,
                arguments: right_arguments,
            },
        ) if left == right => {
            for (left, right) in left_arguments.iter().zip(right_arguments) {
                match_generic_types(information, *left, *right, substitutions);
            }
        }
        (Type::Function(left), Type::Function(right)) => {
            for (left, right) in left.parameters.iter().zip(&right.parameters) {
                match_generic_types(information, left.ty, right.ty, substitutions);
            }
            match_generic_types(information, left.result, right.result, substitutions);
        }
        _ => {}
    }
}

pub(crate) fn infer_type_arguments(
    hir: &hir::PackageHir,
    types: &TypeInformation,
    function: FunctionId,
    arguments: &[ExprId],
    result: ExprId,
    captures: &[hir::Capture],
) -> BTreeMap<String, Option<TypeId>> {
    let Some(signature) = types.function_type(function) else {
        return Default::default();
    };
    let mut substitutions = std::collections::BTreeMap::new();
    for (schema, argument) in signature.parameters.iter().zip(arguments) {
        if let Some(actual) = types.expression_type(*argument) {
            match_generic_types(types, schema.ty, actual, &mut substitutions);
        }
    }
    // A structural implementation can have a different nominal identity from its
    // parameter contract. Recover the already inferred contract arguments from
    // the checked callee instead of trying to match those two record identities.
    if let hir::Expr::Call { callee, .. } = hir.expressions[result]
        && let Some(callee_type) = types.expression_type(callee)
        && let crate::types::Type::Function(checked) = &types.types[callee_type]
    {
        let offset = usize::from(hir.functions[function].receiver.is_some());
        let parameters = if signature.parameters.len() == checked.parameters.len() {
            &signature.parameters[..]
        } else if signature.parameters.len() == checked.parameters.len() + offset {
            &signature.parameters[offset..]
        } else {
            &[]
        };
        for (schema, actual) in parameters.iter().zip(&checked.parameters) {
            match_generic_types(types, schema.ty, actual.ty, &mut substitutions);
        }
    }
    if let Some(actual) = types.expression_type(result) {
        if matches!(
            hir.expressions[result],
            hir::Expr::Closure { .. } | hir::Expr::Name(ResolvedName::Function(_))
        ) {
            if let crate::types::Type::Function(checked) = &types.types[actual] {
                for (schema, actual) in signature.parameters.iter().zip(&checked.parameters) {
                    match_generic_types(types, schema.ty, actual.ty, &mut substitutions);
                }
                match_generic_types(types, signature.result, checked.result, &mut substitutions);
            }
        } else {
            match_generic_types(types, signature.result, actual, &mut substitutions);
        }
    }
    let callee = match hir.expressions[result] {
        hir::Expr::Call { callee, .. } => callee,
        _ => result,
    };
    if let Some(arguments) = types.callable_type_arguments.get(&callee) {
        for (name, ty) in arguments {
            substitutions.entry(name.clone()).or_insert(*ty);
        }
    }
    let mut names = std::collections::BTreeSet::new();
    names.extend(substitutions.keys().cloned());
    for parameter in &signature.parameters {
        collect_generic_names(types, parameter.ty, &mut names);
    }
    collect_generic_names(types, signature.result, &mut names);
    for capture in captures {
        if let Some(ty) = types.local_type(capture.local) {
            collect_generic_names(types, ty, &mut names);
        }
    }
    names
        .into_iter()
        .map(|name| {
            let ty = substitutions.get(&name).copied();
            (name, ty)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_contract_distinguishes_host_results_from_propagated_failures() {
        use crate::intrinsics::Builtin;
        let checked = crate::compile("func main() -> Int { 42 }").unwrap();
        assert_eq!(
            call_failure(&checked.hir, &CallTarget::Dynamic),
            CallFailure::Propagate
        );
        assert_eq!(
            call_failure(&checked.hir, &CallTarget::Builtin(Builtin::IoExists)),
            CallFailure::Host(Builtin::IoExists)
        );
        assert_eq!(
            call_failure(&checked.hir, &CallTarget::Builtin(Builtin::TimeWallNow)),
            CallFailure::Host(Builtin::TimeWallNow)
        );
        // Result-returning host operations contain their own failures.
        assert_eq!(
            call_failure(&checked.hir, &CallTarget::Builtin(Builtin::IoReadText)),
            CallFailure::Contained
        );
    }

    #[test]
    fn remote_calls_contain_failures_in_their_future() {
        let checked = crate::compile(include_str!(
            "../../../tests/fixtures/programs/native_virtual_threads.fos"
        ))
        .unwrap();
        let remote = checked
            .types
            .call_plans
            .values()
            .filter(|plan| {
                matches!(
                    plan.resolved(),
                    Some(ResolvedCall::Method { remote: true, .. })
                )
            })
            .collect::<Vec<_>>();
        assert!(!remote.is_empty());
        for plan in remote {
            assert_eq!(plan.failure, CallFailure::Contained);
        }
    }

    #[test]
    fn equivalent_callable_paths_preserve_result_loans() {
        for invocation in [
            "select(value)",
            "select(& value)",
            "stored(value)",
            "stored(& value)",
        ] {
            let source = format!(
                r#"
type Cell {{ value: Int }}
func select(item: &Cell) -> &[item] Cell {{ & item }}
func main() -> Int {{
    let value = Cell {{ value: 42 }}
    let stored = select
    let result = {invocation}
    result.value
}}
"#
            );
            let checked = crate::compile(&source).unwrap();
            for optimize in [false, true] {
                assert_eq!(
                    crate::vm::run_with_options(&checked, crate::vm::CompileOptions { optimize })
                        .unwrap(),
                    crate::vm::Value::Integer(42)
                );
            }
            let escaping = source
                .replace(
                    "func main() -> Int",
                    "func main(outer: &Cell) -> &[outer] Cell",
                )
                .replace("result.value", "result");
            let error = crate::compile(&escaping).unwrap_err();
            assert_eq!(
                error.code.as_deref(),
                Some("E0402"),
                "{invocation}: {error:?}"
            );
        }
    }

    #[test]
    fn immediate_and_stored_closures_read_the_same_borrowed_argument() {
        for invocation in ["stored(value)", "((item: &Cell) -> item.value)(value)"] {
            let source = format!(
                r#"
type Cell {{ value: Int }}
func main() -> Int {{
    let value = Cell {{ value: 42 }}
    let stored = (item: &Cell) -> item.value
    {invocation}
}}
"#
            );
            let checked = crate::compile(&source).unwrap();
            for optimize in [false, true] {
                assert_eq!(
                    crate::vm::run_with_options(&checked, crate::vm::CompileOptions { optimize })
                        .unwrap(),
                    crate::vm::Value::Integer(42)
                );
            }
        }
    }

    #[test]
    fn finalized_plans_cover_every_checked_call_and_keep_operand_order() {
        let checked = crate::compile(include_str!(
            "../../../tests/fixtures/programs/library_parameter_defaults.fos"
        ))
        .unwrap();
        for (id, expression) in checked.hir.expressions.iter() {
            if let hir::Expr::Call { callee, arguments } = expression
                && checked.types.expression_type(id).is_some()
            {
                let plan = checked.types.call_plan(*callee);
                assert_eq!(plan.call, id);
                assert_eq!(
                    plan.arguments
                        .iter()
                        .map(|a| a.expression)
                        .collect::<Vec<_>>(),
                    *arguments
                );
                assert_eq!(plan.signature.parameters.len(), arguments.len());
            }
        }
        assert!(
            checked
                .types
                .call_plans
                .values()
                .any(|p| p.arguments.iter().any(|a| a.callable_contract.is_some()))
        );
        assert!(checked.types.call_plans.values().any(|p| {
            p.arguments
                .iter()
                .any(|a| a.passing == Passing::ScalarSnapshot)
        }));
        assert!(checked.types.call_plans.values().any(|p| {
            p.receiver
                .as_ref()
                .is_some_and(|r| r.passing == Passing::Reference)
        }));
    }

    #[test]
    fn plans_distinguish_payload_consumption_from_consuming_the_receiver() {
        let checked = crate::compile(include_str!(
            "../../../tests/fixtures/programs/option_result_ownership.fos"
        ))
        .unwrap();
        let plans = checked.types.call_plans.values().collect::<Vec<_>>();
        let drain = plans
            .iter()
            .find(|p| {
                p.function()
                    .is_some_and(|f| checked.hir.functions[f].name.ends_with("Output.drain"))
            })
            .expect("drain call");
        assert!(!drain.consumes_receiver());
        assert!(plans.iter().any(|p| p.consumes_receiver()));
        assert!(plans.iter().any(|p| p.borrows_receiver));
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&checked, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }

    #[test]
    fn late_selected_methods_have_receivers_but_callable_fields_do_not() {
        let checked = crate::compile(
            r#"
            pub interface Values {
                func value() -> Int
                func value(amount: Int) -> Int
            }
            impl Values {
                pub func value() -> Int { 20 }
                pub func value(amount: Int) -> Int { amount }
            }
            type Item implements Values {}
            type Plain {}
            impl Plain {
                func value() -> Int { 20 }
                func value(amount: Int) -> Int { amount }
            }
            type Handler { action: func(Int) -> Int }
            func main() -> Int {
                let item = Item {}
                let plain = Plain {}
                let handler = Handler { action: (value: Int) -> value }
                assert(handler.action(42) == 42)
                assert(plain.value() + plain.value(22) == 42)
                item.value() + item.value(22)
            }
        "#,
        )
        .unwrap();
        for plan in checked.types.call_plans.values() {
            if matches!(
                plan.resolved(),
                Some(ResolvedCall::Method { .. } | ResolvedCall::ContractMethod { .. })
            ) {
                assert!(plan.receiver.is_some());
            }
        }
        assert!(checked.types.call_plans.iter().any(|(callee, plan)| matches!(&checked.hir.expressions[*callee], hir::Expr::Member { name, .. } if name == "action") && plan.receiver.is_none() && matches!(plan.target, CallTarget::Dynamic)));
        assert_eq!(
            crate::vm::run(&checked).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }

    #[test]
    fn implicit_iteration_keeps_its_existing_move_and_borrow_conventions() {
        let checked = crate::compile(include_str!(
            "../../../tests/fixtures/programs/list_slices.fos"
        ))
        .unwrap();
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&checked, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }

    #[test]
    fn effect_targets_are_bound_to_the_callers_storage() {
        let checked = crate::compile(
            r#"
            type Counter { value: Int }
            impl Counter {
                func next() -> Int [mut self] { self.value = self.value + 1
 self.value }
            }
            func pair(first: Int, second: Int) -> Int { first * 10 + second }
            func main() -> Int {
                let counter = Counter { value: 3 }
                pair(counter.value, counter.next()) + 8
            }
        "#,
        )
        .unwrap();
        let plan = checked
            .types
            .call_plans
            .values()
            .find(|p| {
                p.function()
                    .is_some_and(|f| checked.hir.functions[f].name.ends_with("Counter.next"))
            })
            .unwrap();
        assert!(plan.effects.iter().any(|effect| {
            effect
                .targets
                .iter()
                .any(|target| checked.hir.locals[target.root].name == "counter")
        }));
        assert_eq!(
            crate::vm::run(&checked).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }

    #[test]
    fn cached_bodies_rebuild_plans_after_expression_ids_shift() {
        let cache: crate::typecheck::incremental::SharedBodyCache = Default::default();
        let package = |source: &str| {
            let mut package = crate::package::Package::from_program_with_core(
                "main",
                crate::parse(source).unwrap(),
            )
            .unwrap();
            package.modules.get_mut("main").unwrap().source = Some(source.to_owned());
            package
        };
        let source = "func leaf() -> Int { 40 }\nfunc caller() -> Int { leaf() + 2 }";
        crate::compiler::check_recovering_cached(package(source), cache.clone()).unwrap();
        let before = cache.borrow().stats.clone();
        let edited = source.replace("{ 40 }", "{ let extra = 20\n extra * 2 }");
        let cached =
            crate::compiler::check_recovering_cached(package(&edited), cache.clone()).unwrap();
        let fresh = crate::compiler::check(package(&edited)).unwrap();
        assert!(cached.diagnostics.is_empty());
        assert!(
            cache.borrow().stats.reused.get("main::caller#0") > before.reused.get("main::caller#0")
        );
        for (callee, plan) in &cached.types.call_plans {
            let other = fresh.types.call_plan(*callee);
            assert_eq!(plan.target, other.target);
            assert_eq!(plan.result, other.result);
            assert_eq!(plan.failure, other.failure);
            assert_eq!(
                plan.arguments
                    .iter()
                    .map(|p| (p.expression, p.passing, p.parameter.mode))
                    .collect::<Vec<_>>(),
                other
                    .arguments
                    .iter()
                    .map(|p| (p.expression, p.passing, p.parameter.mode))
                    .collect::<Vec<_>>()
            );
            assert_eq!(
                cached.types.display(plan.signature.result),
                fresh.types.display(other.signature.result)
            );
        }
    }
}
