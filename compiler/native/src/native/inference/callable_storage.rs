//! Choose a stable callable representation before exposing an owning place.
//! A reference view cannot turn a concrete environment into an erased wrapper.
use super::*;
use crate::codegen::shared::PlaceId;
use crate::codegen::types::ExecutableType;

pub(super) struct CallableStorage {
    values: HashMap<ir::Value, NativeType>,
}

impl CallableStorage {
    pub(super) fn analyze(
        function: &ir::Function,
        instance: &SpecializationKey,
        environment: NativeIrEnvironment<'_>,
        types: &[Option<NativeType>],
    ) -> Result<Self, FosterError> {
        let places = &environment.places[&instance.function];
        let mut storage = HashMap::<PlaceId, NativeType>::new();
        let mut expose = |value, ty: &ExecutableType| -> Result<(), FosterError> {
            let ty = ty.specialize(&instance.substitutions);
            if matches!(ty, ExecutableType::Function { .. })
                && let Some(place) = places.place(value)
            {
                let native = native_verification_type(
                    &environment.program.metadata,
                    environment.layouts,
                    &ty,
                    None,
                )?;
                if let Some(previous) = storage.insert(place, native)
                    && previous != native
                {
                    return Err(native_error(
                        "callable storage has incompatible exposed representations",
                    ));
                }
            }
            Ok(())
        };
        for (value, pointee) in places.reference_inputs() {
            expose(*value, pointee)?;
        }
        for entry in function.blocks.iter().flat_map(|b| &b.instructions) {
            // Indirect calls acquire implicit borrowed addresses during ABI
            // legalization too. Normalize the original owning place, not a
            // temporary wrapper whose address would lose replacement aliases.
            if let ir::Instruction::Portable(Instruction::CallValue {
                callee, arguments, ..
            }) = &entry.instruction
                && let Some(NativeType::Object(layout)) = types[callee.index()]
                && let crate::native::LayoutKind::Builtin {
                    ty: ExecutableType::Function { parameters, .. },
                } = &environment.layouts.get(layout).kind
            {
                for (argument, parameter) in arguments.iter().zip(parameters) {
                    match &parameter.ty {
                        ExecutableType::Reference(pointee) => expose(*argument, pointee)?,
                        ty if parameter.mode == crate::ast::ParameterMode::Borrow => {
                            expose(*argument, ty)?;
                        }
                        _ => {}
                    }
                }
            }
            if let ir::Instruction::Portable(Instruction::MakeWholeReference {
                object,
                pointee_type,
                ..
            }) = &entry.instruction
            {
                expose(*object, pointee_type)?;
            }
            // Reference captures acquire their checked address during ABI
            // legalization, after inference. Normalize those source places too.
            if let ir::Instruction::Portable(
                Instruction::MakeClosure {
                    function: target,
                    specialization,
                    captures,
                    ..
                }
                | Instruction::CallClosure {
                    function: target,
                    specialization,
                    captures,
                    ..
                },
            ) = &entry.instruction
            {
                let substitutions = resolve_specialization(specialization, &instance.substitutions);
                for ((mode, value), ty) in captures
                    .iter()
                    .zip(&environment.program.functions[target].capture_types)
                {
                    if *mode == crate::hir::CaptureMode::Ref
                        && let ExecutableType::Reference(pointee) = ty.specialize(&substitutions)
                    {
                        expose(*value, &pointee)?;
                    }
                }
            }
        }
        let values = (0..function.values.len())
            .filter_map(|index| {
                let value = function.values.value(index).unwrap();
                Some((value, *storage.get(&places.place(value)?)?))
            })
            .collect();
        Ok(Self { values })
    }

    pub(super) fn apply(
        &self,
        types: &mut [Option<NativeType>],
        empty: &std::collections::HashSet<ir::Value>,
        environment: NativeIrEnvironment<'_>,
    ) {
        for &value in self.values.keys() {
            types[value.index()] = self.constrain(value, types[value.index()], empty, environment);
        }
    }

    pub(super) fn constrain(
        &self,
        value: ir::Value,
        ty: Option<NativeType>,
        empty: &std::collections::HashSet<ir::Value>,
        environment: NativeIrEnvironment<'_>,
    ) -> Option<NativeType> {
        let Some(expected) = self.values.get(&value) else {
            return ty;
        };
        // Incoming reference handles and their aliases keep their pointer ABI.
        // Only the callable stored at the referenced place is normalized.
        let callable = matches!(ty, Some(NativeType::Object(layout)) if matches!(
            environment.layouts.get(layout).kind,
            crate::native::LayoutKind::Closure { .. } | crate::native::LayoutKind::Builtin { ty: ExecutableType::Function { .. } }
        ));
        if callable || (ty.is_none() && empty.contains(&value)) {
            Some(*expected)
        } else {
            ty
        }
    }
}
