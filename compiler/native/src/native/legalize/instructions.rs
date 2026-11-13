//! Per-instruction native legalization.
use crate::native::{
    BinaryOp, Constant, FosterError, FunctionDeclaration, HashMap, LayoutKind, NativeIrEnvironment,
    NativeType, ParameterMode, PhysicalKind, SpecializationKey, VerifiedRemoteCall, abi,
    contract_candidates, dereference_native_type, ir, native_error, native_field_helper,
    native_intrinsic_result_type, native_verification_type, reference_load_helper,
    reference_store_helper, resolve_specialization, runtime_signature,
};

use super::conversions::{
    ErasedConversion, allocate_shared_value, callable_conversion, erased_conversion,
    shared_call_arguments, shared_capture_arguments,
};
pub(super) fn read_scalar_operand(
    mut operand: ir::Value,
    values: &mut ir::ValueBuilder,
    environment: NativeIrEnvironment<'_>,
    lowered: &mut Vec<(ir::Instruction, Vec<ir::Value>)>,
) -> Result<ir::Value, FosterError> {
    let original = values[operand.index()];
    let pointee = dereference_native_type(original, environment)?;
    if original != pointee
        && matches!(
            pointee,
            NativeType::Unit
                | NativeType::Bool
                | NativeType::Int
                | NativeType::Float
                | NativeType::Byte
                | NativeType::CodePoint
        )
    {
        let loaded = allocate_shared_value(values, pointee);
        lowered.push((
            ir::Instruction::RuntimeCall {
                destination: loaded,
                helper: reference_load_helper(pointee),
                signature: ir::Signature {
                    parameters: vec![original],
                    result: pointee,
                },
                arguments: vec![operand],
            },
            Vec::new(),
        ));
        operand = loaded;
    }
    Ok(operand)
}

pub(super) struct NativeFunctionFacts<'a> {
    pub(super) places: &'a crate::codegen::shared::PlaceFacts,
    pub(super) projections: &'a crate::codegen::shared::SpecializedProjections,
    pub(super) reference_homes: &'a HashMap<crate::codegen::shared::PlaceId, ir::Value>,
    pub(super) remote_calls: &'a HashMap<ir::Value, VerifiedRemoteCall>,
    pub(super) scalar_snapshots: &'a mut HashMap<ir::Value, ir::Value>,
}

pub(super) fn lower_shared_instruction(
    instruction: &ir::Instruction,
    metadata: &FunctionDeclaration,
    instance: &SpecializationKey,
    environment: NativeIrEnvironment<'_>,
    values: &mut ir::ValueBuilder,
    facts: NativeFunctionFacts<'_>,
) -> Result<Vec<(ir::Instruction, Vec<ir::Value>)>, FosterError> {
    let resolved;
    let projected = if let ir::Instruction::Portable(op) = instruction {
        facts.projections.get(op)?
    } else {
        None
    };
    let projection_type = projected.map(|projection| projection.projected.clone());
    let instruction = if let Some(projection) = projected {
        resolved = ir::Instruction::Portable(projection.instruction());
        &resolved
    } else {
        instruction
    };
    lower_resolved_instruction(
        instruction,
        metadata,
        instance,
        environment,
        values,
        facts,
        projection_type,
    )
}

fn lower_resolved_instruction(
    instruction: &ir::Instruction,
    metadata: &FunctionDeclaration,
    instance: &SpecializationKey,
    environment: NativeIrEnvironment<'_>,
    values: &mut ir::ValueBuilder,
    facts: NativeFunctionFacts<'_>,
    projection_type: Option<crate::codegen::projection::ProjectionType>,
) -> Result<Vec<(ir::Instruction, Vec<ir::Value>)>, FosterError> {
    // Interface and callable storage may receive concrete values. Normalize
    // their representation before retaining them in an erased storage home.
    let mut adapted = instruction.clone();
    let mut wrappers = Vec::new();
    let mut prefix = Vec::new();
    if let ir::Instruction::Portable(portable) = &mut adapted {
        let object_layout =
            |value: ir::Value| match dereference_native_type(values[value.index()], environment)
                .ok()?
            {
                NativeType::Object(layout) => Some(layout),
                _ => None,
            };
        let mut sources = Vec::new();
        match portable {
            ir::PortableInstruction::MatchPattern { pattern, .. } => {
                let inner = match pattern {
                    crate::hir::Pattern::Spanned { pattern, .. } => pattern.as_mut(),
                    pattern => pattern,
                };
                if let crate::hir::Pattern::IsType { source, .. } = inner {
                    *source = source.specialize(&instance.substitutions);
                }
            }
            ir::PortableInstruction::Move {
                destination,
                source,
            } => {
                // A reference destination stores the handle itself. Loading its
                // pointee here would box the handle before copying it.
                if let NativeType::Object(layout) = values[destination.index()] {
                    sources.push((source, Some(layout)));
                }
            }
            ir::PortableInstruction::MakeRecord {
                destination,
                fields,
                ..
            } => {
                if let Some(layout) = object_layout(*destination)
                    && let PhysicalKind::Record {
                        fields: expected, ..
                    } = &environment.physical_layouts.get(layout).kind
                {
                    for (name, source) in fields.iter_mut() {
                        if let Some(field) = expected.iter().find(|field| field.name == *name) {
                            sources.push((source, field.value.pointee));
                        }
                    }
                }
            }
            ir::PortableInstruction::MakeVariant {
                destination,
                variant,
                payload,
                ..
            } => {
                if let Some(layout) = object_layout(*destination)
                    && let LayoutKind::Variant { alternatives, .. } =
                        &environment.layouts.get(layout).kind
                    && let Some(tag) = alternatives
                        .iter()
                        .find(|alternative| alternative.variant == *variant)
                        .map(|alternative| alternative.tag)
                    && let PhysicalKind::Variant { alternatives, .. } =
                        &environment.physical_layouts.get(layout).kind
                    && let Some(alternative) = alternatives
                        .iter()
                        .find(|alternative| alternative.tag == tag)
                {
                    for (source, field) in payload.iter_mut().zip(&alternative.fields) {
                        sources.push((source, field.value.pointee));
                    }
                }
            }
            ir::PortableInstruction::MakeList {
                destination,
                elements,
                ..
            } => {
                if let Some(layout) = object_layout(*destination)
                    && let PhysicalKind::Buffer { element, .. } =
                        &environment.physical_layouts.get(layout).kind
                {
                    for source in elements {
                        sources.push((source, element.pointee));
                    }
                }
            }
            ir::PortableInstruction::StoreField {
                object,
                field,
                source,
            } => {
                if let Some(layout) = object_layout(*object)
                    && let PhysicalKind::Record { fields, .. } =
                        &environment.physical_layouts.get(layout).kind
                    && let Some(field) = fields.iter().find(|candidate| candidate.name == *field)
                {
                    sources.push((source, field.value.pointee));
                }
            }
            ir::PortableInstruction::StoreIndex { object, source, .. }
            | ir::PortableInstruction::Push {
                object,
                value: source,
                ..
            } => {
                if let Some(layout) = object_layout(*object)
                    && let PhysicalKind::Buffer { element, .. } =
                        &environment.physical_layouts.get(layout).kind
                {
                    sources.push((source, element.pointee));
                }
            }
            _ => {}
        }
        for (source, layout) in sources {
            if let Some(layout) = layout {
                let expected = NativeType::Object(layout);
                let conversion =
                    if callable_conversion(values[source.index()], expected, environment.layouts) {
                        Some(true)
                    } else if matches!(
                        erased_conversion(values[source.index()], expected, environment.layouts),
                        Some(ErasedConversion::Box)
                    ) {
                        Some(false)
                    } else {
                        None
                    };
                if let Some(callable) = conversion {
                    let wrapper = allocate_shared_value(values, expected);
                    prefix.push((
                        if callable {
                            ir::Instruction::WrapCallable {
                                destination: wrapper,
                                source: *source,
                            }
                        } else {
                            ir::Instruction::BoxValue {
                                destination: wrapper,
                                source: *source,
                            }
                        },
                        Vec::new(),
                    ));
                    wrappers.push(wrapper);
                    *source = wrapper;
                }
            }
        }
    }
    if !wrappers.is_empty() {
        prefix.extend(lower_resolved_instruction(
            &adapted,
            metadata,
            instance,
            environment,
            values,
            facts,
            projection_type,
        )?);
        prefix.extend(wrappers.into_iter().map(|value| {
            (
                ir::Instruction::Portable(ir::PortableInstruction::Drop { value }),
                Vec::new(),
            )
        }));
        return Ok(prefix);
    }
    if let ir::Instruction::Portable(ir::PortableInstruction::MatchPattern { pattern, .. }) =
        &adapted
        && matches!(pattern.unspanned(), crate::hir::Pattern::IsType { .. })
    {
        return Ok(vec![(adapted, Vec::new())]);
    }
    if let ir::Instruction::BorrowedFieldIndex {
        destination,
        object,
        field,
        index,
    } = instruction
    {
        let mut lowered = Vec::new();
        let index = read_scalar_operand(*index, values, environment, &mut lowered)?;
        lowered.push((
            ir::Instruction::BorrowedFieldIndex {
                destination: *destination,
                object: *object,
                field: field.clone(),
                index,
            },
            Vec::new(),
        ));
        return Ok(lowered);
    }
    if let ir::Instruction::Portable(ir::PortableInstruction::StoreIndex {
        object,
        index,
        source,
    }) = instruction
    {
        let mut lowered = Vec::new();
        let index = read_scalar_operand(*index, values, environment, &mut lowered)?;
        let target = dereference_native_type(values[object.index()], environment)?;
        let scalar_element = matches!(target, NativeType::Object(layout)
            if matches!(&environment.physical_layouts.get(layout).kind, PhysicalKind::Buffer { element, .. } if element.pointee.is_none()));
        let source = if scalar_element {
            read_scalar_operand(*source, values, environment, &mut lowered)?
        } else {
            *source
        };
        lowered.push((
            ir::Instruction::Portable(ir::PortableInstruction::StoreIndex {
                object: *object,
                index,
                source,
            }),
            Vec::new(),
        ));
        return Ok(lowered);
    }
    let ty = |value: ir::Value| values[value.index()];
    let one = |instruction| vec![(instruction, Vec::new())];
    let ir::Instruction::Portable(portable) = instruction else {
        return Ok(one(instruction.clone()));
    };
    match portable {
        ir::PortableInstruction::LoadConstant {
            destination,
            constant,
        } => {
            let value = match environment.program.metadata.constants[usize::from(*constant)] {
                Constant::Unit => ir::Constant::Unit,
                Constant::Bool(value) => ir::Constant::Bool(value),
                Constant::Integer(value) => ir::Constant::Integer(value),
                Constant::Float(value) => ir::Constant::Float(value),
                Constant::CodePoint(value) => ir::Constant::CodePoint(value),
                Constant::String(_) => {
                    ir::Constant::RuntimeString(environment.runtime_string_indices[constant])
                }
                Constant::Symbol(_) => {
                    ir::Constant::RuntimeString(environment.runtime_string_indices[constant])
                }
            };
            Ok(one(ir::Instruction::Constant {
                destination: *destination,
                value,
            }))
        }
        ir::PortableInstruction::CopyOnWrite {
            destination,
            source,
        } => {
            // Retained ABI aliases do not copy the source item. Mutating a
            // borrowed binding must update the same allocation observed by its caller.
            if facts
                .places
                .place(*source)
                .is_some_and(|home| facts.places.borrowed().contains(&home))
            {
                return Ok(one(ir::Instruction::Portable(
                    ir::PortableInstruction::Move {
                        destination: *destination,
                        source: *source,
                    },
                )));
            }
            let Some(reference) = facts
                .places
                .place(*source)
                .and_then(|home| facts.reference_homes.get(&home).copied())
            else {
                return Ok(one(instruction.clone()));
            };
            // The SSA home holds a loaded parameter value. Detach through the
            // original address so replacing storage updates the caller as well.
            let reference_type = ty(reference);
            let value_type = ty(*destination);
            let unique = allocate_shared_value(values, reference_type);
            Ok(vec![
                (
                    ir::Instruction::Portable(ir::PortableInstruction::CopyOnWrite {
                        destination: unique,
                        source: reference,
                    }),
                    Vec::new(),
                ),
                (
                    ir::Instruction::RuntimeCall {
                        destination: *destination,
                        helper: reference_load_helper(value_type),
                        signature: ir::Signature {
                            parameters: vec![reference_type],
                            result: value_type,
                        },
                        arguments: vec![unique],
                    },
                    Vec::new(),
                ),
            ])
        }
        ir::PortableInstruction::MakeWholeReference {
            destination,
            object,
            ..
        } => {
            if let Some(reference) = facts
                .places
                .place(*object)
                .and_then(|home| facts.reference_homes.get(&home).copied())
            {
                // A reborrow of a reference parameter/capture must keep the caller's
                // address, not return the address of this frame's loaded snapshot.
                Ok(one(ir::Instruction::Portable(
                    ir::PortableInstruction::Move {
                        destination: *destination,
                        source: reference,
                    },
                )))
            } else if matches!(ty(*object), NativeType::Object(layout)
                if matches!(environment.layouts.get(layout).kind, LayoutKind::Pointer { .. }))
            {
                // Reborrowing a computed reference keeps its original address.
                Ok(one(ir::Instruction::Portable(
                    ir::PortableInstruction::Move {
                        destination: *destination,
                        source: *object,
                    },
                )))
            } else {
                Ok(one(instruction.clone()))
            }
        }
        ir::PortableInstruction::Move {
            destination,
            source,
        } => {
            let Some(reference) = facts
                .places
                .place(*destination)
                .and_then(|home| facts.reference_homes.get(&home).copied())
            else {
                return Ok(one(instruction.clone()));
            };
            let stored_type = ty(*source);
            let reference_type = ty(reference);
            let stored = allocate_shared_value(values, NativeType::Unit);
            Ok(vec![
                (
                    ir::Instruction::RuntimeCall {
                        destination: stored,
                        helper: reference_store_helper(stored_type),
                        signature: ir::Signature {
                            parameters: vec![reference_type, stored_type],
                            result: NativeType::Unit,
                        },
                        arguments: vec![reference, *source],
                    },
                    Vec::new(),
                ),
                (instruction.clone(), Vec::new()),
            ])
        }
        ir::PortableInstruction::Unary {
            destination,
            operator,
            operand,
        } => {
            let mut result = Vec::new();
            let mut operand = *operand;
            while let NativeType::Object(layout) = values[operand.index()]
                && let LayoutKind::Pointer { pointee, .. } = &environment.layouts.get(layout).kind
            {
                let loaded_type = native_verification_type(
                    &environment.program.metadata,
                    environment.layouts,
                    pointee,
                    None,
                )?;
                let loaded = allocate_shared_value(values, loaded_type);
                result.push((
                    ir::Instruction::RuntimeCall {
                        destination: loaded,
                        helper: reference_load_helper(loaded_type),
                        signature: ir::Signature {
                            parameters: vec![NativeType::Object(layout)],
                            result: loaded_type,
                        },
                        arguments: vec![operand],
                    },
                    Vec::new(),
                ));
                operand = loaded;
            }
            result.push((
                ir::Instruction::Unary {
                    destination: *destination,
                    operator: *operator,
                    operand,
                },
                Vec::new(),
            ));
            Ok(result)
        }
        ir::PortableInstruction::Binary {
            destination,
            operator,
            left,
            right,
        } => {
            let mut result = Vec::new();
            let mut left = *left;
            let mut right = *right;
            for operand in [&mut left, &mut right] {
                let operand_type = values[operand.index()];
                if let NativeType::Object(layout) = operand_type
                    && let LayoutKind::Pointer { pointee, .. } =
                        &environment.layouts.get(layout).kind
                {
                    let loaded_type = native_verification_type(
                        &environment.program.metadata,
                        environment.layouts,
                        pointee,
                        None,
                    )?;
                    let loaded = allocate_shared_value(values, loaded_type);
                    result.push((
                        ir::Instruction::RuntimeCall {
                            destination: loaded,
                            helper: reference_load_helper(loaded_type),
                            signature: ir::Signature {
                                parameters: vec![NativeType::Object(layout)],
                                result: loaded_type,
                            },
                            arguments: vec![*operand],
                        },
                        Vec::new(),
                    ));
                    *operand = loaded;
                }
            }
            if matches!(
                operator,
                BinaryOp::Add | BinaryOp::Subtract | BinaryOp::Multiply | BinaryOp::Divide
            ) && values[destination.index()] == NativeType::Int
            {
                for operand in [&mut left, &mut right] {
                    if matches!(
                        values[operand.index()],
                        NativeType::Byte | NativeType::CodePoint
                    ) {
                        let extended = allocate_shared_value(values, NativeType::Int);
                        result.push((
                            ir::Instruction::IntegerExtend {
                                destination: extended,
                                operand: *operand,
                            },
                            Vec::new(),
                        ));
                        *operand = extended;
                    }
                }
            }
            if values[left.index()] == NativeType::Int
                && matches!(
                    values[right.index()],
                    NativeType::Byte | NativeType::CodePoint
                )
            {
                let extended = allocate_shared_value(values, NativeType::Int);
                result.push((
                    ir::Instruction::IntegerExtend {
                        destination: extended,
                        operand: right,
                    },
                    Vec::new(),
                ));
                right = extended;
            } else if !matches!(operator, BinaryOp::ShiftLeft | BinaryOp::ShiftRight)
                && values[right.index()] == NativeType::Int
                && matches!(
                    values[left.index()],
                    NativeType::Byte | NativeType::CodePoint
                )
            {
                let extended = allocate_shared_value(values, NativeType::Int);
                result.push((
                    ir::Instruction::IntegerExtend {
                        destination: extended,
                        operand: left,
                    },
                    Vec::new(),
                ));
                left = extended;
            }
            result.push((
                ir::Instruction::Binary {
                    destination: *destination,
                    operator: *operator,
                    left,
                    right,
                },
                Vec::new(),
            ));
            Ok(result)
        }
        ir::PortableInstruction::Call {
            destination,
            function,
            specialization,
            arguments,
        } => {
            let mut result = Vec::new();
            let target = environment.instances[&SpecializationKey {
                function: *function,
                substitutions: resolve_specialization(specialization, &instance.substitutions),
            }];
            let (arguments, consumed) = shared_call_arguments(
                arguments,
                environment.program.functions[function]
                    .parameters
                    .iter()
                    .map(|p| p.mode),
                &environment.function_types[&target].parameters,
                environment,
                facts.places,
                values,
                &mut result,
            )?;
            Ok({
                result.push((
                    ir::Instruction::Call {
                        destination: *destination,
                        function: target,
                        specialization: Default::default(),
                        arguments,
                    },
                    consumed,
                ));
                result
            })
        }
        ir::PortableInstruction::CallMethod {
            destination,
            receiver,
            function,
            specialization,
            arguments,
        } => {
            let mut sources = vec![*receiver];
            sources.extend(arguments);
            let mut result = Vec::new();
            let target = environment.instances[&SpecializationKey {
                function: *function,
                substitutions: resolve_specialization(specialization, &instance.substitutions),
            }];
            // Method receivers alias the caller's place in the VM, independently
            // of the ordinary parameter mode inferred for `self`. Transfer a
            // retained reference to the native callee, which releases its input.
            let mut modes = environment.program.functions[function]
                .parameters
                .iter()
                .map(|p| p.mode)
                .collect::<Vec<_>>();
            modes[0] = ParameterMode::Borrow;
            let (arguments, consumed) = shared_call_arguments(
                &sources,
                modes.iter().copied(),
                &environment.function_types[&target].parameters,
                environment,
                facts.places,
                values,
                &mut result,
            )?;
            result.push((
                ir::Instruction::Call {
                    destination: *destination,
                    function: target,
                    specialization: Default::default(),
                    arguments,
                },
                consumed,
            ));
            Ok(result)
        }
        ir::PortableInstruction::CallClosure {
            destination,
            function,
            specialization,
            captures,
            arguments,
        } => {
            let mut result = Vec::new();
            let target = environment.instances[&SpecializationKey {
                function: *function,
                substitutions: resolve_specialization(specialization, &instance.substitutions),
            }];
            let expected_captures =
                &environment.function_types[&target].parameters[..captures.len()];
            let (mut lowered, mut consumed) = shared_capture_arguments(
                captures,
                expected_captures,
                environment,
                values,
                facts.places,
                &mut result,
                &metadata.name,
            )?;
            let (ordinary, ordinary_consumed) = shared_call_arguments(
                arguments,
                environment.program.functions[function]
                    .parameters
                    .iter()
                    .map(|p| p.mode),
                &environment.function_types[&target].parameters[captures.len()..],
                environment,
                facts.places,
                values,
                &mut result,
            )?;
            lowered.extend(ordinary);
            consumed.extend(ordinary_consumed);
            result.push((
                ir::Instruction::Call {
                    destination: *destination,
                    function: target,
                    specialization: Default::default(),
                    arguments: lowered,
                },
                consumed,
            ));
            Ok(result)
        }
        ir::PortableInstruction::MakeClosure {
            destination,
            function,
            specialization,
            captures,
        } => {
            let mut result = Vec::new();
            let specialization = resolve_specialization(specialization, &instance.substitutions);
            let target = environment.instances[&SpecializationKey {
                function: *function,
                substitutions: specialization.clone(),
            }];
            let expected_captures =
                &environment.function_types[&target].parameters[..captures.len()];
            let (captures, consumed) = shared_capture_arguments(
                captures,
                expected_captures,
                environment,
                values,
                facts.places,
                &mut result,
                &metadata.name,
            )?;
            let layout = environment
                .layouts
                .closure_instance(*function, &specialization)
                .ok_or_else(|| native_error("closure construction has no concrete layout"))?;
            let wrapped = callable_conversion(
                NativeType::Object(layout),
                values[destination.index()],
                environment.layouts,
            );
            let concrete = if wrapped {
                allocate_shared_value(values, NativeType::Object(layout))
            } else {
                *destination
            };
            result.push((
                ir::Instruction::Portable(ir::PortableInstruction::MakeClosure {
                    destination: concrete,
                    function: target,
                    specialization: Default::default(),
                    captures: captures
                        .into_iter()
                        .map(|value| (crate::hir::CaptureMode::Move, value))
                        .collect(),
                }),
                consumed,
            ));
            if wrapped {
                result.push((
                    ir::Instruction::WrapCallable {
                        destination: *destination,
                        source: concrete,
                    },
                    Vec::new(),
                ));
                result.push((
                    ir::Instruction::Portable(ir::PortableInstruction::Drop { value: concrete }),
                    Vec::new(),
                ));
            }
            Ok(result)
        }
        ir::PortableInstruction::CallValue {
            destination,
            callee,
            arguments,
        } => {
            let NativeType::Object(layout) = ty(*callee) else {
                return Err(native_error(format!(
                    "dynamic call in `{}` crosses an erased callable boundary",
                    metadata.name
                )));
            };
            let mut result = Vec::new();
            let (mut modes, expected, snapshots) = match &environment.layouts.get(layout).kind {
                LayoutKind::Closure {
                    function: target,
                    specialization,
                    captures,
                } => {
                    let target_instance = environment.instances[&SpecializationKey {
                        function: *target,
                        substitutions: specialization.clone(),
                    }];
                    (
                        environment.program.functions[target]
                            .parameters
                            .iter()
                            .map(|p| p.mode)
                            .collect::<Vec<_>>(),
                        environment.function_types[&target_instance].parameters[captures.len()..]
                            .to_vec(),
                        vec![false; arguments.len()],
                    )
                }
                LayoutKind::Builtin {
                    ty: crate::codegen::types::ExecutableType::Function { parameters, .. },
                } => (
                    parameters.iter().map(|p| p.mode).collect::<Vec<_>>(),
                    parameters
                        .iter()
                        .map(|parameter| {
                            super::super::callable_parameter_type(
                                &environment.program.metadata,
                                environment.layouts,
                                parameter,
                            )
                        })
                        .collect::<Result<Vec<_>, _>>()?,
                    parameters
                        .iter()
                        .map(|parameter| {
                            super::super::representation::callable_scalar_parameter(&parameter.ty)
                        })
                        .collect::<Vec<_>>(),
                ),
                _ => {
                    return Err(native_error(format!(
                        "dynamic call in `{}` requires a callable layout",
                        metadata.name
                    )));
                }
            };
            let mut inputs = arguments.clone();
            let mut snapshot_values = Vec::new();
            for ((argument, snapshot), mode) in inputs.iter_mut().zip(snapshots).zip(&mut modes) {
                if snapshot && *mode == ParameterMode::Consume {
                    *argument = read_scalar_operand(*argument, values, environment, &mut result)?;
                }
                // Scalar ownership has no release obligation. Both contracts
                // borrow their ABI cell; owned inputs use a private snapshot.
                if snapshot {
                    *mode = ParameterMode::Borrow;
                }
                if !snapshot
                    || !matches!(
                        values[argument.index()],
                        NativeType::Unit
                            | NativeType::Bool
                            | NativeType::Int
                            | NativeType::Float
                            | NativeType::Byte
                            | NativeType::CodePoint
                    )
                {
                    continue;
                }
                // A plain scalar in the callable contract is already a value
                // snapshot. Reference-typed contracts must keep the original
                // place, including aliases reached through other parameters or
                // captures. Only the uniform ABI needs an address here: use a
                // private home rather than memory-backing the source's entire
                // SSA binding (including its loop-carried versions).
                let home = match values.hints().flatten().copied().max() {
                    Some(home) => home.checked_add(1),
                    None => Some(0),
                };
                if let Some(home) = home {
                    let value = values.allocate(values[argument.index()], Some(home));
                    result.push((
                        ir::Instruction::Portable(ir::PortableInstruction::Move {
                            destination: value,
                            source: *argument,
                        }),
                        Vec::new(),
                    ));
                    *argument = value;
                    snapshot_values.push(value);
                }
            }
            let (arguments, consumed) = shared_call_arguments(
                &inputs,
                modes.iter().copied(),
                &expected,
                environment,
                facts.places,
                values,
                &mut result,
            )?;
            for (input, reference) in inputs.iter().zip(&arguments) {
                if snapshot_values.contains(input) {
                    facts.scalar_snapshots.insert(*reference, *input);
                }
            }
            result.push((
                ir::Instruction::Portable(ir::PortableInstruction::CallValue {
                    destination: *destination,
                    callee: *callee,
                    arguments,
                }),
                consumed,
            ));
            Ok(result)
        }
        ir::PortableInstruction::MakeRecord {
            destination,
            record,
            type_arguments,
            fields,
        } => Ok(one(ir::Instruction::Portable(
            ir::PortableInstruction::MakeRecord {
                destination: *destination,
                record: *record,
                type_arguments: type_arguments
                    .iter()
                    .map(|ty| ty.specialize(&instance.substitutions))
                    .collect(),
                fields: fields.clone(),
            },
        ))),
        ir::PortableInstruction::MakeVariant {
            destination,
            variant,
            type_arguments,
            payload,
        } => Ok(one(ir::Instruction::Portable(
            ir::PortableInstruction::MakeVariant {
                destination: *destination,
                variant: *variant,
                type_arguments: type_arguments
                    .iter()
                    .map(|ty| ty.specialize(&instance.substitutions))
                    .collect(),
                payload: payload.clone(),
            },
        ))),
        ir::PortableInstruction::MakeReference {
            destination,
            pointee_type,
            object,
            index,
        } => {
            let mut lowered = Vec::new();
            let index = read_scalar_operand(*index, values, environment, &mut lowered)?;
            lowered.push((
                ir::Instruction::Portable(ir::PortableInstruction::MakeReference {
                    destination: *destination,
                    pointee_type: pointee_type.specialize(&instance.substitutions),
                    object: *object,
                    index,
                }),
                Vec::new(),
            ));
            Ok(lowered)
        }
        ir::PortableInstruction::MoveOut {
            source,
            by_reference,
            ..
        } => Ok(vec![(
            instruction.clone(),
            if *by_reference { vec![] } else { vec![*source] },
        )]),
        ir::PortableInstruction::Index {
            destination,
            object,
            index,
        } => {
            let receiver_type = dereference_native_type(ty(*object), environment)?;
            let mut lowered = Vec::new();
            let object = if ty(*object) != receiver_type {
                let loaded = allocate_shared_value(values, receiver_type);
                lowered.push((
                    ir::Instruction::RuntimeCall {
                        destination: loaded,
                        helper: reference_load_helper(receiver_type),
                        signature: ir::Signature {
                            parameters: vec![values[object.index()]],
                            result: receiver_type,
                        },
                        arguments: vec![*object],
                    },
                    Vec::new(),
                ));
                loaded
            } else {
                *object
            };
            if !matches!(receiver_type, NativeType::Object(layout) if matches!(
                environment.physical_layouts.get(layout).kind,
                PhysicalKind::Buffer { .. } | PhysicalKind::Bytes { .. }
            )) {
                return Err(native_error(
                    "resolved indexing requires collection storage",
                ));
            }
            let index = read_scalar_operand(*index, values, environment, &mut lowered)?;
            lowered.push((
                ir::Instruction::Portable(ir::PortableInstruction::Index {
                    destination: *destination,
                    object,
                    index,
                }),
                Vec::new(),
            ));
            Ok(lowered)
        }
        ir::PortableInstruction::LoadField {
            destination,
            object,
            field,
            by_reference,
        } if !matches!(
            dereference_native_type(ty(*object), environment)?,
            NativeType::Object(_)
        ) =>
        {
            use crate::codegen::projection::{Meaning, Property};
            let meaning = &projection_type
                .as_ref()
                .ok_or_else(|| native_error("field load has no resolved member meaning"))?
                .meaning;
            if *by_reference {
                return Err(native_error(format!(
                    "native compilation does not support reference field `{field}`"
                )));
            }
            // Properties inspect the referenced value, not the address of its slot.
            let original_type = ty(*object);
            let receiver_type = dereference_native_type(original_type, environment)?;
            let mut lowered = Vec::new();
            let object = if receiver_type != original_type {
                let loaded = allocate_shared_value(values, receiver_type);
                lowered.push((
                    ir::Instruction::RuntimeCall {
                        destination: loaded,
                        helper: reference_load_helper(receiver_type),
                        signature: ir::Signature {
                            parameters: vec![original_type],
                            result: receiver_type,
                        },
                        arguments: vec![*object],
                    },
                    Vec::new(),
                ));
                loaded
            } else {
                *object
            };
            let finish = |instruction| {
                lowered.push((instruction, Vec::new()));
                lowered
            };
            if *meaning == Meaning::Property(Property::StringBytes)
                || (receiver_type == NativeType::String
                    && *meaning == Meaning::StoredField
                    && field == "value")
            {
                let bytes = environment
                    .layouts
                    .builtin(&crate::codegen::types::ExecutableType::Bytes)
                    .ok_or_else(|| native_error("String byte storage has no native layout"))?;
                values[destination.index()] = NativeType::Object(bytes);
                return Ok(finish(ir::Instruction::StringToBytes {
                    destination: *destination,
                    source: object,
                }));
            }
            if *meaning == Meaning::Property(Property::ByteInteger) {
                return Ok(finish(ir::Instruction::IntegerExtend {
                    destination: *destination,
                    operand: object,
                }));
            }
            if *meaning == Meaning::Property(Property::CodePointWhitespace) {
                return Ok(finish(ir::Instruction::RuntimeCall {
                    destination: *destination,
                    helper: abi::CODE_POINT_WHITESPACE,
                    signature: ir::Signature {
                        parameters: vec![NativeType::CodePoint],
                        result: NativeType::Bool,
                    },
                    arguments: vec![object],
                }));
            }
            if *meaning == Meaning::Property(Property::CodePointString) {
                return Ok(finish(ir::Instruction::RuntimeCall {
                    destination: *destination,
                    helper: abi::CODE_POINT_STRING,
                    signature: ir::Signature {
                        parameters: vec![NativeType::CodePoint],
                        result: NativeType::String,
                    },
                    arguments: vec![object],
                }));
            }
            let helper = native_field_helper(receiver_type, field)?;
            let arguments = vec![object];
            Ok(finish(ir::Instruction::RuntimeCall {
                destination: *destination,
                helper,
                signature: runtime_signature(*destination, &arguments, values),
                arguments,
            }))
        }
        ir::PortableInstruction::CallContractMethod {
            destination,
            receiver,
            slot,
            ..
        } if *slot == crate::types::COPY_SLOT
            && matches!(
                ty(*destination),
                NativeType::Unit
                    | NativeType::Bool
                    | NativeType::Int
                    | NativeType::Float
                    | NativeType::Byte
                    | NativeType::CodePoint
            ) =>
        {
            let result = ty(*destination);
            if ty(*receiver) == result {
                Ok(one(ir::Instruction::Portable(
                    ir::PortableInstruction::Move {
                        destination: *destination,
                        source: *receiver,
                    },
                )))
            } else {
                Ok(one(ir::Instruction::RuntimeCall {
                    destination: *destination,
                    helper: reference_load_helper(result),
                    signature: ir::Signature {
                        parameters: vec![ty(*receiver)],
                        result,
                    },
                    arguments: vec![*receiver],
                }))
            }
        }
        ir::PortableInstruction::CallContractMethod {
            destination,
            receiver,
            slot,
            name,
            arguments,
            result_type,
        } => {
            let result_type = result_type.specialize(&instance.substitutions);
            let argument_types = arguments
                .iter()
                .map(|argument| ty(*argument))
                .collect::<Vec<_>>();
            let candidates = contract_candidates(
                *slot,
                dereference_native_type(ty(*receiver), environment)?,
                &argument_types,
                environment,
            )?;
            let mut lowered = Vec::new();
            let (arguments, consumed) = if let Some(first) = candidates.first() {
                let target = &environment.function_types[&first.function];
                let modes = &environment.program.functions[&first.implementation]
                    .parameters
                    .iter()
                    .map(|p| p.mode)
                    .collect::<Vec<_>>();
                if target.parameters.len() != arguments.len() + 1
                    || modes.len() != arguments.len() + 1
                {
                    return Err(native_error(format!(
                        "contract implementation for `{name}` has an inconsistent arity"
                    )));
                }
                shared_call_arguments(
                    arguments,
                    modes[1..].iter().copied(),
                    &target.parameters[1..],
                    environment,
                    facts.places,
                    values,
                    &mut lowered,
                )?
            } else {
                (arguments.clone(), Vec::new())
            };
            lowered.push((
                ir::Instruction::Portable(ir::PortableInstruction::CallContractMethod {
                    destination: *destination,
                    receiver: *receiver,
                    slot: *slot,
                    name: name.clone(),
                    arguments,
                    result_type,
                }),
                consumed,
            ));
            Ok(lowered)
        }
        ir::PortableInstruction::Builtin {
            destination,
            builtin,
            arguments,
        } => {
            values[destination.index()] = native_intrinsic_result_type(*builtin, environment)?;
            if *builtin == crate::intrinsics::Builtin::CCallbackNew {
                // The registry owns the adapter until unregister. Transfer this
                // reference so ordinary frame cleanup cannot release it early.
                return Ok(vec![(instruction.clone(), vec![arguments[0]])]);
            }
            if matches!(
                builtin.descriptor().native,
                crate::intrinsics::NativeIntrinsic::Print { .. }
            ) {
                let mut result = Vec::new();
                let mut lowered = Vec::new();
                for argument in arguments {
                    let source = values[argument.index()];
                    let pointee = dereference_native_type(source, environment)?;
                    if source != pointee {
                        let loaded = allocate_shared_value(values, pointee);
                        result.push((
                            ir::Instruction::RuntimeCall {
                                destination: loaded,
                                helper: reference_load_helper(pointee),
                                signature: ir::Signature {
                                    parameters: vec![source],
                                    result: pointee,
                                },
                                arguments: vec![*argument],
                            },
                            Vec::new(),
                        ));
                        lowered.push(loaded);
                    } else {
                        lowered.push(*argument);
                    }
                }
                result.push((
                    ir::Instruction::Portable(ir::PortableInstruction::Builtin {
                        destination: *destination,
                        builtin: *builtin,
                        arguments: lowered,
                    }),
                    Vec::new(),
                ));
                Ok(result)
            } else {
                Ok(one(instruction.clone()))
            }
        }
        ir::PortableInstruction::SpawnRemote { value, .. } => {
            Ok(vec![(instruction.clone(), vec![*value])])
        }
        ir::PortableInstruction::SpawnRemoteBorrow { source, .. } => {
            if !matches!(ty(*source), NativeType::Object(_)) {
                return Err(native_error(format!(
                    "native borrowed remote state in `{}` must use an object layout",
                    metadata.name
                ))
                .with_help("wrap scalar state in a Foster record before borrowing it remotely"));
            }
            Ok(one(instruction.clone()))
        }
        ir::PortableInstruction::RemoteCall {
            destination,
            remote,
            arguments,
            ..
        } => {
            let target = facts
                .remote_calls
                .get(destination)
                .ok_or_else(|| native_error("remote SSA call has no verified specialization"))?
                .target;
            let modes = arguments.iter().map(|(mode, _)| *mode).collect::<Vec<_>>();
            let sources = arguments
                .iter()
                .map(|(_, value)| *value)
                .collect::<Vec<_>>();
            let mut result = Vec::new();
            let (lowered, consumed) = shared_call_arguments(
                &sources,
                modes.iter().copied(),
                &environment.function_types[&target].parameters[1..],
                environment,
                facts.places,
                values,
                &mut result,
            )?;
            result.push((
                ir::Instruction::Portable(ir::PortableInstruction::RemoteCall {
                    destination: *destination,
                    remote: *remote,
                    function: target,
                    arguments: modes.into_iter().zip(lowered).collect(),
                }),
                consumed,
            ));
            Ok(result)
        }
        ir::PortableInstruction::Assert { condition, message } => {
            let mut lowered = Vec::new();
            let condition = read_scalar_operand(*condition, values, environment, &mut lowered)?;
            lowered.push((
                ir::Instruction::Assert {
                    condition,
                    message: *message,
                },
                Vec::new(),
            ));
            Ok(lowered)
        }
        _ => Ok(one(instruction.clone())),
    }
}
