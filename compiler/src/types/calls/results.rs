//! Type-level fallback for callable results whose concrete target is unavailable.
use crate::{
    hir::PackageHir,
    types::{FunctionType, Type, TypeId, TypeInformation},
};
use std::collections::{HashMap, HashSet};

/// Closed builtin representations cannot conceal another implementation's fields.
/// Keep ordinary record contracts conservative when discarding call-result loans.
pub(crate) fn unborrowed_value(types: &TypeInformation, ty: TypeId) -> bool {
    match &types.types[ty] {
        Type::Never
        | Type::Unit
        | Type::Bool
        | Type::Int
        | Type::RawInt
        | Type::Float
        | Type::CodePoint
        | Type::Byte => true,
        Type::RawList(element) => unborrowed_value(types, *element),
        Type::Record { record, arguments } if Some(*record) == types.core.list => arguments
            .first()
            .is_some_and(|element| unborrowed_value(types, *element)),
        Type::Record { record, .. } => [
            types.core.string,
            types.core.bytes,
            types.core.byte_buffer,
            types.core.symbol,
        ]
        .contains(&Some(*record)),
        _ => false,
    }
}

/// Prove that the complete result representation contains no borrowers. A function
/// value can hide references in its environment even when its signature has none.
pub(crate) fn may_borrow(hir: &PackageHir, types: &TypeInformation, ty: TypeId) -> bool {
    fn visit(
        hir: &PackageHir,
        types: &TypeInformation,
        ty: TypeId,
        substitutions: &HashMap<String, TypeId>,
        active: &mut HashSet<TypeId>,
        depth: usize,
    ) -> bool {
        if depth >= 32 || !active.insert(ty) {
            return true;
        }
        let result = match &types.types[ty] {
            Type::Reference { .. } | Type::Function(_) | Type::Intersection(_) => true,
            Type::Generic(name) => substitutions
                .get(name)
                .is_none_or(|actual| visit(hir, types, *actual, substitutions, active, depth + 1)),
            Type::RawList(element) | Type::Future(element) => {
                visit(hir, types, *element, substitutions, active, depth + 1)
            }
            // Structural/remote representations may hide storage dependencies.
            Type::Sequence(_) | Type::Remote(_) => true,
            Type::Record { record, arguments } if Some(*record) == types.core.list => arguments
                .first()
                .is_none_or(|element| !unborrowed_value(types, *element)),
            Type::Record { record, .. }
                if [
                    types.core.string,
                    types.core.bytes,
                    types.core.byte_buffer,
                    types.core.symbol,
                ]
                .contains(&Some(*record)) =>
            {
                false
            }
            Type::Record { record, arguments } => {
                let declaration = &hir.records[*record];
                // Even an empty or field-only structural surface can conceal
                // implementation fields that borrow other storage.
                if declaration.fields.iter().all(|field| field.public) {
                    active.remove(&ty);
                    return true;
                }
                let mut nested = substitutions.clone();
                for (name, argument) in hir.records[*record].parameters.iter().zip(arguments) {
                    let actual = match &types.types[*argument] {
                        Type::Generic(name) => {
                            substitutions.get(name).copied().unwrap_or(*argument)
                        }
                        _ => *argument,
                    };
                    nested.insert(name.clone(), actual);
                }
                types.record_field_types.get(record).is_none_or(|fields| {
                    fields
                        .iter()
                        .any(|(_, field)| visit(hir, types, *field, &nested, active, depth + 1))
                })
            }
            Type::Variant { variant, arguments } => {
                let mut nested = substitutions.clone();
                for (name, argument) in hir.variant_types[*variant].parameters.iter().zip(arguments)
                {
                    let actual = match &types.types[*argument] {
                        Type::Generic(name) => {
                            substitutions.get(name).copied().unwrap_or(*argument)
                        }
                        _ => *argument,
                    };
                    nested.insert(name.clone(), actual);
                }
                types.variant_field_types.get(variant).is_none_or(|fields| {
                    fields
                        .iter()
                        .any(|field| visit(hir, types, *field, &nested, active, depth + 1))
                })
            }
            _ => false,
        };
        active.remove(&ty);
        result
    }
    visit(hir, types, ty, &HashMap::new(), &mut HashSet::new(), 0)
}

/// Explicit reference groups already form part of callable compatibility checking.
/// Unknown groups and aggregate/environment dependencies keep the conservative union.
pub(crate) fn parameter_origins(types: &TypeInformation, signature: &FunctionType) -> Vec<usize> {
    signature
        .parameters
        .iter()
        .enumerate()
        .filter_map(|(index, parameter)| {
            let excluded = match &types.types[signature.result] {
                Type::Reference { group: result, .. } if result != "_" && result != "<frame>" => {
                    match &types.types[parameter.ty] {
                        Type::Reference { group: input, .. } => {
                            input != "_" && input != "<frame>" && result != input
                        }
                        _ => matches!(
                            types.types[parameter.ty],
                            Type::Never
                                | Type::Unit
                                | Type::Bool
                                | Type::Int
                                | Type::RawInt
                                | Type::Float
                                | Type::CodePoint
                                | Type::Byte
                        ),
                    }
                }
                _ => false,
            };
            (!excluded).then_some(index)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn structural_views_keep_hidden_reference_and_callback_origins() {
        for fields in ["", "func marker() -> Int [read self]"] {
            for payload in ["& local", "[& local] () -> local"] {
                let source = format!(
                    r#"
pub interface View {{ {fields} }}
type Hidden<T> implements View {{ pub marker: Int, payload: T }}
impl<T> Hidden<T> {{ func marker() -> Int {{ self.marker }} }}
func hide(item: View) -> View [consume item] {{ move item }}
func make() -> View {{
    let local = 42
    hide(Hidden {{ marker: 7, payload: {payload} }})
}}
func main() -> Int {{ make()
    42 }}
"#
                );
                let error = crate::compile(&source).unwrap_err();
                assert_eq!(error.code.as_deref(), Some("E0402"), "{error:?}");
                // The same view can return a fully owned item without retaining
                // the consumed argument's local binding as borrowed storage.
                let owned = source.replace(&format!("payload: {payload}"), "payload: 42");
                crate::compile(&owned).unwrap();
            }
        }
    }

    const HIDDEN_CLEANUP: &str = r#"
pub interface View { FIELDS }
pub type Target { pub value: Int }
type Watcher implements View { pub marker: Int, target: &[self] Target }
impl Watcher {
    func marker() -> Int { self.marker }
    func deinit() -> () { assert(self.target.value == 42) }
}
func hide(item: View) -> View [consume item] { move item }
func wrap(item: View) -> View [consume item] {
    hide(move item)
}
func main() -> Int {
    let target = Target { value: 42 }
    let view = wrap(Watcher { marker: 7, target: & target })
    42
}
"#;

    #[test]
    fn structural_views_preserve_hidden_cleanup_borrows_across_helpers() {
        for fields in ["", "func marker() -> Int [read self]"] {
            let source = HIDDEN_CLEANUP.replace("FIELDS", fields);
            let compilation = crate::compile(&source).unwrap();
            for optimize in [false, true] {
                assert_eq!(
                    crate::vm::run_with_options(
                        &compilation,
                        crate::vm::CompileOptions { optimize }
                    )
                    .unwrap(),
                    crate::vm::Value::Integer(42)
                );
            }
            let escaping = source
                .replace("\n    42\n}", "\n    move view\n}")
                .replace("func main() -> Int", "func main() -> View");
            let error = crate::compile(&escaping).unwrap_err();
            assert_eq!(error.code.as_deref(), Some("E0402"), "{error:?}");
        }
    }

    #[test]
    fn reference_results_exclude_plain_scalars_but_keep_aggregate_dependencies() {
        for (other, expected) in [("Int", vec![0]), ("Closed", vec![0, 1])] {
            let source = format!(
                "type Closed {{ value: Int }}\nfunc select(left: &Int, other: &{other}) -> &[left] Int {{ & left }}"
            );
            let compilation = crate::compile(&source).unwrap();
            let module = compilation.hir.module_named("main").unwrap();
            let function = compilation.hir.function_named(module, "select").unwrap();
            let signature = compilation.types.function_type(function).unwrap();
            assert_eq!(
                super::parameter_origins(&compilation.types, signature),
                expected
            );
        }
    }
}

pub(crate) fn receiver_contents(
    types: &TypeInformation,
    receiver: crate::hir::ExprId,
    result: TypeId,
) -> bool {
    fn visit(
        types: &crate::types::TypeInformation,
        ty: crate::types::TypeId,
        generics: &mut std::collections::HashSet<String>,
        depth: usize,
    ) -> bool {
        if depth > 32 {
            return true;
        }
        match &types.types[ty] {
            crate::types::Type::Reference { value, .. } => {
                visit(types, *value, generics, depth + 1);
                true
            }
            crate::types::Type::Generic(name) => {
                generics.insert(name.clone());
                false
            }
            crate::types::Type::Record { arguments, .. }
            | crate::types::Type::Variant { arguments, .. } => {
                arguments.iter().fold(false, |found, ty| {
                    visit(types, *ty, generics, depth + 1) || found
                })
            }
            crate::types::Type::RawList(ty)
            | crate::types::Type::Sequence(ty)
            | crate::types::Type::Future(ty) => visit(types, *ty, generics, depth + 1),
            _ => false,
        }
    }
    let mut outputs = std::collections::HashSet::new();
    if visit(types, result, &mut outputs, 0) {
        return true;
    }
    let mut inputs = std::collections::HashSet::new();
    if let Some(receiver) = types.expression_type(receiver) {
        visit(types, receiver, &mut inputs, 0);
    }
    !outputs.is_disjoint(&inputs)
}
