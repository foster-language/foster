//! Preserve incoming storage layouts for borrowed structural contracts.
use super::*;
use crate::ast;

pub(super) fn lower(hir: &mut hir::PackageHir) -> Result<(), FosterError> {
    let mut plans = Vec::new();
    let core = crate::types::CoreRecords::resolve(hir);
    {
        let mut checker = Checker::new(hir);
        checker.declare_signatures()?;
        for (function_id, function) in hir.functions.iter() {
            for (index, parameter) in function.parameters.iter().enumerate() {
                if function.receiver == Some(parameter.local) {
                    continue;
                }
                let Some(annotation) = &parameter.ty else {
                    continue;
                };
                let Ty::Reference(group, pointee) =
                    checker.functions[&function_id].parameters[index].ty.clone()
                else {
                    continue;
                };
                if checker.reference_parameter_contract(&pointee, &core) {
                    let requirement = match annotation {
                        ast::TypeExpr::Reference { value, .. } => value.as_ref().clone(),
                        annotation => annotation.clone(),
                    };
                    let name = format!(
                        "$reference:{}:{}:{}:{index}",
                        hir.modules[function.module].name, function.name, function.span.start
                    );
                    plans.push((function_id, index, name, group, requirement));
                }
            }
        }
    }
    for (function_id, index, name, group, requirement) in plans {
        let function = &mut hir.functions[function_id];
        function.type_parameters.push(name.clone());
        function.constraints.push(ast::TypeConstraint {
            parameter: name.clone(),
            requirement,
        });
        function.parameters[index].ty = Some(ast::TypeExpr::Reference {
            group,
            value: Box::new(ast::TypeExpr::Named(name, vec![])),
        });
    }
    // Closure lowering precedes this pass; captures inherit the enclosing bounds.
    let mut closures = hir
        .expressions
        .iter()
        .filter_map(|(id, expression)| match expression {
            hir::Expr::Closure { function, .. } => Some((hir.expression_functions[&id], *function)),
            _ => None,
        })
        .collect::<Vec<_>>();
    closures.sort_by_key(|(parent, _)| parent.into_raw().into_u32());
    for (parent, child) in closures {
        let inherited = hir.functions[parent]
            .constraints
            .iter()
            .filter(|constraint| crate::types::is_reference_parameter(&constraint.parameter))
            .cloned()
            .collect::<Vec<_>>();
        for constraint in inherited {
            let child = &mut hir.functions[child];
            if !child.type_parameters.contains(&constraint.parameter) {
                child.type_parameters.push(constraint.parameter.clone());
                child.constraints.push(constraint);
            }
        }
    }
    Ok(())
}

impl Checker<'_> {
    fn receiver_may_replace(&self, target: FunctionId) -> bool {
        let method = &self.hir.functions[target];
        method
            .effects
            .iter()
            .chain(&method.result_effects)
            .any(|effect| {
                effect.kind == ast::EffectKind::Reshape
                    && effect.target == ast::GroupPath::root("self")
            })
            && hir::queries::receiver_requires_storage(self.hir, target)
    }

    pub(super) fn layout_generic_receiver(&self, ty: &Ty) -> bool {
        match self.resolved(ty.clone()) {
            Ty::Reference(_, value) | Ty::Remote(value) => self.layout_generic_receiver(&value),
            Ty::Generic(_) => true,
            _ => false,
        }
    }

    pub(super) fn check_contract_receiver_replacement(
        &mut self,
        caller: FunctionId,
        callee: ExprId,
        target: FunctionId,
    ) -> Result<(), FosterError> {
        let hir::Expr::Member { object, .. } = self.hir.expressions[callee] else {
            return Ok(());
        };
        let actual = self.expressions[&object].clone();
        if !self.layout_generic_receiver(&actual) {
            return Ok(());
        }
        if !self.receiver_may_replace(target) {
            // A whole-receiver reborrow must not expose the same narrowing
            // operation through a returned alias or a captured callback.
            if hir::queries::receiver_requires_storage(self.hir, target) {
                let receiver = self.functions[&target].parameters[0].ty.clone();
                let (expected, actual) = self.receiver_types(receiver, actual);
                self.check_reference_contract_replacement(caller, &expected, &actual)?;
            }
            return Ok(());
        }
        let definition = &self.hir.functions[target];
        let mut error = self.error(
            caller,
            format!(
                "method `{}` cannot replace a receiver whose actual type is known only through a contract",
                definition.name
            ),
        );
        error.notes.push("An implementation attached to the contract can construct its own receiver type, but the original item may have additional fields and different cleanup obligations.".into());
        error.help = Some("Declare the replacement method in the contract and implement it on the actual item, or update the permitted fields individually.".into());
        Err(self.error_at_expression(
            error,
            caller,
            callee,
            "this implementation cannot guarantee preservation of the original item's type and storage",
        ))
    }

    pub(super) fn check_reference_contract_replacement(
        &mut self,
        function: FunctionId,
        expected: &Ty,
        actual: &Ty,
    ) -> Result<(), FosterError> {
        if self.resolved(expected.clone()) == self.resolved(actual.clone()) {
            return Ok(());
        }
        let (record, arguments) = match self.resolved(expected.clone()) {
            Ty::Record(record, arguments) => (record, arguments),
            Ty::Intersection(members) => {
                for member in members {
                    self.check_reference_contract_replacement(function, &member, actual)?;
                }
                return Ok(());
            }
            _ => return Ok(()),
        };
        let required = self.effective_record_methods(record, &arguments)?;
        let owner = &self.hir.records[record];
        let prefix = format!("{}.", owner.name);
        for target in self.hir.modules[owner.module]
            .functions
            .range(prefix.clone()..)
            .take_while(|(name, _)| name.starts_with(&prefix))
            .flat_map(|(_, overloads)| overloads)
        {
            let method = &self.hir.functions[*target];
            if method.receiver.is_some()
                && self.receiver_may_replace(*target)
                && !required.iter().any(|requirement| {
                    method.name.rsplit('.').next() == Some(requirement.name.as_str())
                })
            {
                let mut error = self.error(function, format!("reference contract `{}` exposes method `{}` that can replace the original item with a different type", owner.name, method.name));
                error.notes.push("A borrowed result keeps the original item's storage. Its contract must not make a narrower receiver replacement available to the caller.".into());
                error.help = Some("Declare the replacement method in the contract and implement it on the actual item, or expose field mutation instead.".into());
                return Err(error);
            }
        }
        Ok(())
    }

    pub(super) fn reference_parameter_contract(
        &self,
        ty: &Ty,
        core: &crate::types::CoreRecords,
    ) -> bool {
        match ty {
            Ty::Intersection(_) => true,
            Ty::Record(record, _) => {
                // Visibility limits access, not the incoming item's layout. Only
                // intrinsic storage and compiler-backed builtins have a fixed ABI.
                !self.hir.records[*record].intrinsic
                    && ![
                        core.string,
                        core.symbol,
                        core.bytes,
                        core.byte_buffer,
                        core.list,
                    ]
                    .contains(&Some(*record))
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests {
    const SOURCE: &str =
        include_str!("../../../tests/fixtures/programs/contract_reference_parameters.fos");

    fn check(source: &str) {
        let compilation = crate::compile(source).unwrap();
        assert_eq!(
            crate::vm::run(&compilation).unwrap(),
            crate::vm::Value::Integer(42)
        );
    }

    #[test]
    fn reference_contract_parameters_preserve_argument_storage() {
        check(SOURCE);
    }

    #[test]
    fn contract_methods_dispatch_to_the_original_item_through_inputs_and_results() {
        let source = include_str!("../../../tests/fixtures/programs/contract_method_dispatch.fos");
        let compilation = crate::compile(source).unwrap();
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }

    #[test]
    fn implicit_parameter_storage_allows_purer_method_implementations() {
        check(include_str!(
            "../../../tests/fixtures/programs/implicit_parameter_contracts.fos"
        ));
    }

    #[test]
    fn implicit_parameter_storage_retains_composed_default_methods() {
        check(include_str!(
            "../../../tests/fixtures/programs/cursor_dispatch.fos"
        ));
    }

    #[test]
    fn reference_contract_parameters_preserve_field_layouts() {
        check(include_str!(
            "../../../tests/fixtures/programs/structural_reference_fields.fos"
        ));
    }

    #[test]
    fn private_contract_parameters_preserve_argument_storage() {
        check(include_str!(
            "../../../tests/fixtures/programs/private_contract_parameters.fos"
        ));
    }

    #[test]
    fn private_record_reference_constraints_preserve_forwarded_storage() {
        let source = include_str!("../../../tests/fixtures/programs/buffer_view_named_groups.fos");
        check(source);
        check(&source.replace(
            "inspect(source, window)",
            "let borrowed = ref source\ninspect(borrowed, window)",
        ));
        check(&source.replace(
            "func relay(source: Buffer<Int>",
            "type Marker = {}\nfunc relay<T & Buffer<Int> & Marker>(source: T",
        ));
        check(&format!(
            "{source}\nfunc inspect(owner: Bool, view: Bool) -> Int {{ 0 }}"
        ));
    }

    #[test]
    fn private_record_reference_constraints_preserve_privacy_and_type_arguments() {
        let source = r#"
import core.buffer
import core.buffer.Buffer
func length<T & Buffer<Int>>(item: T) -> Int { item.length() }
func main() -> Int {
    let owner = buffer::integers(42, 0)
    length(ref owner)
}
"#;
        check(source);
        let wrong_element = source.replace("buffer::integers(42, 0)", "buffer::floats(42, 0.0)");
        let error = crate::compile(&wrong_element).unwrap_err();
        assert!(
            error.message.contains("Int") && error.message.contains("Float"),
            "{error:#?}"
        );
        let different_record = source
            .replace(
                "func main()",
                "type Fake = { pub storage: List<Int> }\nfunc main()",
            )
            .replace("buffer::integers(42, 0)", "Fake { storage: [42] }");
        let error = crate::compile(&different_record).unwrap_err();
        assert!(
            error.message.contains("storage") && error.message.contains("private"),
            "{error:#?}"
        );
        let private_access = source.replace("item.length()", "item.storage.length");
        let error = crate::compile(&private_access).unwrap_err();
        assert!(
            error.message.contains("storage") && error.message.contains("private"),
            "{error:#?}"
        );
    }

    #[test]
    fn private_record_reference_constraints_preserve_named_groups() {
        let source = include_str!("../../../tests/fixtures/programs/buffer_view_named_groups.fos");
        let invalidated = source.replace(
            "assert(relay(owner, view) == 42)",
            "owner = buffer::integers(2, 0)\nassert(relay(owner, view) == 42)",
        );
        let error = crate::compile(&invalidated).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("E0401"), "{error:#?}");
        let declarations = source.split("func main()").next().unwrap();
        let source = format!(
            "{declarations}\nfunc wrong(owner: Buffer<Int>, other: Buffer<Int>, view: BufferView<ref[other] Buffer<Int>>) -> Int {{ inspect(owner, view) }}\nfunc main() -> Int {{ 42 }}"
        );
        let error = crate::compile(&source).unwrap_err();
        assert!(
            error.message.contains("ref[owner]") && error.message.contains("ref[other]"),
            "{error:#?}"
        );
    }

    #[test]
    fn generic_contract_results_are_available_to_member_inference() {
        check(include_str!(
            "../../../tests/fixtures/programs/symbol_reborrows.fos"
        ));
        let source = include_str!("../../../tests/fixtures/programs/generic_contract_results.fos");
        check(source);
        check(&source.replace("value: T", "pub value: T"));
    }

    #[test]
    fn generic_result_inference_preserves_contract_and_loan_checks() {
        let source = include_str!("../../../tests/fixtures/programs/generic_contract_results.fos");
        let hidden = source.replacen("ref holder.value", "ref holder.padding", 1);
        let error = crate::compile(&hidden).unwrap_err();
        assert!(error.message.contains("padding"), "{error}");
        let invalidated = source.replace(
            "replace(selected)",
            "numbers = Extra { padding: 9, value: 0 }\nreplace(selected)",
        );
        let error = crate::compile(&invalidated).unwrap_err();
        assert_eq!(error.code.as_deref(), Some("E0401"), "{error}");
        let error = crate::compile(
            r#"
type Pair<T> = { left: T, right: T }
type Different = { left: Int, right: String }
func first<T>(item: Pair<T>) -> ref[item] T { ref item.left }
func main() -> Int { first(Different { left: 42, right: "wrong" }).copy() }
"#,
        )
        .unwrap_err();
        assert!(error.message.contains("writable field `right`"), "{error}");
        assert!(!error.message.contains("$reference:"), "{error}");
    }

    #[test]
    fn private_contract_parameter_loops_converge() {
        for source in [
            include_str!("../../../tools/driver/format.fos"),
            include_str!("../../../tools/driver/project.fos"),
        ] {
            crate::compile(source).unwrap();
        }
    }

    #[test]
    fn private_contract_method_parameters_preserve_groups() {
        check(include_str!(
            "../../../tests/fixtures/programs/parameter_groups.fos"
        ));
        let source = r#"
type Item = { value: Int }
type Reader = { pub func borrow(item: Item) -> ref[item] Item }
type Implementation = & Reader & {}
impl Implementation {
    func borrow(other: Item) -> ref[other] Item { ref other }
}
impl Item {
    func choose(item: Item) -> ref[item] Item { ref item }
    func forward(other: Item) -> ref[self] Item { other.choose(self) }
}
func main() -> Int {
    let reader = Implementation {}
    let item = Item { value: 42 }
    reader.borrow(item).value
}
"#;
        crate::compile(source).unwrap();
        let error = crate::compile(&source.replace("reader.borrow(item)", "reader.borrow(42)"))
            .unwrap_err();
        assert!(!error.message.contains("$reference:"), "{error}");
    }

    #[test]
    fn private_contract_parameters_reject_replacing_an_unknown_shape() {
        for (annotation, replacement) in [
            ("Value", "item = Value { value: 42 }"),
            ("Alias", "item = Value { value: 42 }"),
            ("Composed", "item = Composed { value: 42 }"),
            (
                "Value",
                "let action = [ref item] () -> { item = Value { value: 42 } }\naction()",
            ),
        ] {
            let source = format!(
                "type Value = {{ value: Int }}\n\
                 type Alias = Value\n\
                 type Composed = & Value & {{ value: Int }}\n\
                 type Item = {{ extra: String, value: Int }}\n\
                 func replace(item: {annotation}) -> () {{ {replacement} }}\n\
                 func main() -> Int {{ let item = Item {{ extra: \"preserve\", value: 1 }}\n\
                 replace(item)\nitem.extra.length }}"
            );
            let error = crate::compile(&source).unwrap_err();
            assert!(error.message.contains("type mismatch"), "{error:#?}");
            assert!(
                error
                    .notes
                    .iter()
                    .any(|note| note.contains("original item")),
                "{error:#?}"
            );
            assert!(
                error
                    .help
                    .as_deref()
                    .is_some_and(|help| help.contains("replacement operation")),
                "{error:#?}"
            );
            assert!(!error.message.contains("$reference:"), "{error:#?}");
        }
    }

    #[test]
    fn contract_methods_cannot_replace_an_unknown_receiver_shape() {
        for effects in ["", "[reshape self]"] {
            for (methods, call) in [
                ("", "item.reset()"),
                ("func forward() -> () { self.reset() }", "item.forward()"),
                (
                    "func reset(value: Int) -> () { self = Value { value } }",
                    "item.reset(42)",
                ),
                (
                    "",
                    "let action = [ref item] () -> { item.reset() }\naction()",
                ),
                (
                    "func reset_captured() -> () { let action = [ref self] () -> { self = Value { value: 42 } }\naction() }",
                    "item.reset_captured()",
                ),
            ] {
                for receiver in ["item", "alias"] {
                    let source = format!(
                        "type Value = {{ pub value: Int }}\n\
                         impl Value {{ func reset() -> () {effects} {{ self = Value {{ value: 42 }} }}\n{methods} }}\n\
                         type Item = {{ pub extra: String, pub value: Int }}\n\
                         func reset_item(item: Value) -> () {{ let alias = ref item\n{} }}\n\
                         func main() -> Int {{ let item = Item {{ extra: \"preserve\", value: 1 }}\nreset_item(item)\nitem.extra.length }}",
                        call.replace("item", receiver),
                    );
                    let error = crate::compile(&source).unwrap_err();
                    assert!(
                        error.message.contains("replace") && error.message.contains("receiver")
                            || error.message.contains("reference contract"),
                        "{error:#?}"
                    );
                    assert!(
                        error
                            .notes
                            .iter()
                            .any(|note| note.contains("original item")),
                        "{error:#?}"
                    );
                    assert!(
                        error
                            .help
                            .as_deref()
                            .is_some_and(|help| help.contains("Declare the replacement method")),
                        "{error:#?}"
                    );
                    assert!(!error.message.contains("$reference:"), "{error:#?}");
                }
            }
        }
    }

    #[test]
    fn contract_receiver_replacement_dispatches_to_the_original_item() {
        let source =
            include_str!("../../../tests/fixtures/programs/contract_receiver_replacement.fos");
        check(source);
        let error = crate::compile(&source.replace(
            "reset_item(item)",
            "reset_item(item)\nassert(borrowed == 2)",
        ))
        .unwrap_err();
        assert_eq!(error.code.as_deref(), Some("E0401"), "{error:#?}");
    }

    #[test]
    fn borrowed_contract_results_cannot_expose_narrowing_receiver_methods() {
        let definitions = r#"
pub type Value = { pub value: Int }
impl Value {
    pub func reset() -> () { self = Value { value: 42 } }
    pub func borrow() -> ref[self] Value { ref self }
}
pub type Item = { pub extra: String, pub value: Int }
"#;
        for declaration in [
            "func borrowed(item: Value) -> ref[item] Value { ref item }",
            "func borrowed(item: Value) -> ref[item] Value { item.borrow() }",
            "func borrowed(item: Value) -> ref[item] Value { let alias = ref item\nref alias }",
        ] {
            let source = format!(
                "{definitions}\n{declaration}\nfunc main() -> Int {{ let item = Item {{ extra: \"preserve\", value: 1 }}\nborrowed(item).reset()\nitem.extra.length }}"
            );
            let error = crate::compile(&source).unwrap_err();
            assert!(error.message.contains("reference contract"), "{error:#?}");
            assert!(error.message.contains("original item"), "{error:#?}");
            assert!(
                error
                    .help
                    .as_deref()
                    .is_some_and(|help| help.contains("Declare the replacement method")),
                "{error:#?}"
            );
        }
    }

    #[test]
    fn overloaded_contract_replacement_uses_the_original_implementation() {
        check(
            r#"
type Value = {
    pub value: Int
    pub func reset() -> () [reshape self]
    pub func reset(value: Int) -> () [reshape self]
}
impl Value {
    func reset() -> () [reshape self] { self = Value { value: 0 } }
    func reset(value: Int) -> () [reshape self] { self = Value { value } }
}
type Item = & Value & { pub extra: Int }
impl Item {
    func reset() -> () [reshape self] { self = Item { extra: 9, value: 1 } }
    func reset(value: Int) -> () [reshape self] { self = Item { extra: 9, value } }
}
func update(item: Value) -> () {
    item.reset()
    item.reset(42)
}
func main() -> Int {
    let item = Item { extra: 9, value: 0 }
    update(item)
    assert(item.extra == 9)
    item.value
}
"#,
        );
    }

    #[test]
    fn contract_receiver_field_mutation_remains_valid() {
        check(
            r#"
type Value = { pub value: Int }
impl Value { func bump() -> () { self.value = self.value + 1 } }
type Item = { pub extra: String, pub value: Int }
func update(item: Value) -> () { item.bump() }
func main() -> Int {
    let item = Item { extra: "preserve", value: 41 }
    update(item)
    assert(item.extra == "preserve")
    item.value
}
"#,
        );
    }

    #[test]
    fn private_contract_parameters_do_not_expose_extra_fields() {
        let source =
            include_str!("../../../tests/fixtures/programs/private_contract_parameters.fos")
                .replace("item.value = 40", "item.extra");
        let error = crate::compile(&source).unwrap_err();
        assert!(error.message.contains("extra"), "{error:#?}");
        assert!(!error.message.contains("$reference:"), "{error:#?}");
    }

    #[test]
    fn reference_contract_parameters_restrict_body_members() {
        let source = SOURCE.replacen("item.replace(21)", "item.extra()\n()", 1);
        let error = crate::compile(&source).unwrap_err();
        assert!(!error.message.contains("$reference:"));
    }

    #[test]
    fn explicit_effect_bounds_cannot_hide_implicit_parameter_mutation() {
        let source =
            "func replace(other: Int, value: Int) -> Int [read other] { value = other\nvalue }";
        let error = crate::compile(source).unwrap_err();
        assert!(error.message.contains("mut value"), "{error}");
        crate::compile(&source.replace("[read other]", "[mut value]")).unwrap();
    }

    #[test]
    fn reference_contract_parameters_reject_nonconforming_arguments() {
        let source = SOURCE.replace("pair(holder.first, holder.second)", "update(42)");
        let error = crate::compile(&source).unwrap_err();
        assert!(!error.message.contains("$reference:"));
    }

    #[test]
    fn reference_contract_parameters_reject_replacing_an_unknown_shape() {
        let error = crate::compile(
            r#"
type Value = { pub value: Int }
type Extended = { pub value: Int, pub extra: Int }
func replace(item: Value) -> () {
    item = Value { value: 42 }
    ()
}
func main() -> Int {
    let item = Extended { value: 1, extra: 9 }
    replace(item)
    item.extra
}
"#,
        )
        .unwrap_err();
        assert!(
            error
                .message
                .contains("assigned value has an incompatible type")
                || error.message.contains("type mismatch"),
            "{error}"
        );
        assert!(!error.message.contains("$reference:"));
    }

    #[test]
    fn reference_contract_parameters_support_aliases_and_intersections() {
        for (declaration, annotation) in [
            ("type Alias = Replace", "Alias"),
            ("type More = & Replace & {}", "More"),
            ("type Marker = { pub value: Int }", "Replace & Marker"),
        ] {
            let source =
                format!("{SOURCE}\n{declaration}").replace(": Replace", &format!(": {annotation}"));
            check(&source);
        }
    }

    #[test]
    fn reference_contract_parameters_support_required_methods() {
        let source = SOURCE.replace("type Replace =", "pub type Replace =").replace("func main() -> Int", r#"
pub type Updater = { pub func apply(item: Replace) -> () [reshape item] }
pub type Implementation = & Updater & {}
impl Implementation {
    pub func apply(item: Replace) -> () [reshape item] { update(item) }
}
func invoke(updater: Updater, item: Replace) -> () [reshape item] {
    updater.apply(item)
}
func main() -> Int"#).replace("pair(holder.first, holder.second)", "let updater = Implementation {}\ninvoke(updater, holder.first)\ninvoke(updater, holder.second)");
        check(&source);
    }

    #[test]
    fn structural_fields_preserve_original_write_obligations() {
        let definitions = r#"
type Small = { pub value: Int }
type Large = { pub value: Int, pub extra: Int }
type View = { pub child: Small }
type Owner = { pub child: Large }
type Alias = View
type Marker = { pub child: Small }
type GenericView<T> = { pub child: T }
"#;
        for (parameter, body) in [
            ("View", "owner.child = Small { value: 42 }"),
            ("Alias", "owner.child = Small { value: 42 }"),
            ("View & Marker", "owner.child = Small { value: 42 }"),
            ("GenericView<Small>", "owner.child = Small { value: 42 }"),
            (
                "View",
                "let alias = ref owner\nalias.child = Small { value: 42 }",
            ),
        ] {
            let source = format!(
                "{definitions}\nfunc replace(owner: {parameter}) -> () {{ {body} }}\nfunc forward(owner: Owner) -> () {{ replace(owner) }}\nfunc main() -> Int {{ 42 }}"
            );
            let error = crate::compile(&source).unwrap_err();
            assert!(
                error.message.contains("writable field `child`"),
                "{error:#?}"
            );
            assert!(
                error.message.contains("Small") && error.message.contains("Large"),
                "{error:#?}"
            );
            assert!(
                error
                    .notes
                    .iter()
                    .any(|note| note.contains("both reads and writes")),
                "{error:#?}"
            );
            assert!(
                error
                    .help
                    .as_deref()
                    .is_some_and(|help| help.contains("method")),
                "{error:#?}"
            );
            assert!(!error.message.contains("$reference:"), "{error:#?}");
        }
        for result in ["View", "ref[owner] View"] {
            let source = if result == "View" {
                format!(
                    "{definitions}\nfunc invalid() -> View {{ Owner {{ child: Large {{ value: 1, extra: 7 }} }} }}\nfunc main() -> Int {{ 42 }}"
                )
            } else {
                format!(
                    "{definitions}\nfunc invalid(owner: Owner) -> {result} {{ ref owner }}\nfunc main() -> Int {{ 42 }}"
                )
            };
            let error = crate::compile(&source).unwrap_err();
            assert!(
                error.message.contains("writable field `child`"),
                "{error:#?}"
            );
        }
        let private_fields = format!(
            "{}\nfunc replace(owner: View) -> () {{ owner.child = Small {{ value: 42 }} }}\nfunc forward(owner: Owner) -> () {{ replace(owner) }}\nfunc main() -> Int {{ 42 }}",
            definitions.replace("pub ", ""),
        );
        let error = crate::compile(&private_fields).unwrap_err();
        assert!(
            error.message.contains("writable field `child`"),
            "{error:#?}"
        );
    }

    #[test]
    fn structural_callable_fields_preserve_effect_obligations_in_both_directions() {
        let error = crate::compile(
            r#"
type View = { pub action: func() -> Int [suspend] }
type Owner = { pub action: func() -> Int }
func accept(view: View) -> () { () }
func invalid(owner: Owner) -> () { accept(owner) }
func main() -> Int { 42 }
"#,
        )
        .unwrap_err();
        assert!(
            error.message.contains("writable field `action`"),
            "{error:#?}"
        );
    }

    #[test]
    fn structural_fields_allow_matching_storage_and_method_views() {
        check(include_str!(
            "../../../tests/fixtures/programs/structural_field_contracts.fos"
        ));
    }
}
