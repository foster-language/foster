use foster::ast::{TypeExpr, VariantKind};

#[test]
fn option_result_ownership_survives_bytecode_round_trips() {
    let compilation = foster::compile(include_str!(
        "../fixtures/programs/option_result_ownership.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let program =
            foster::vm::compile_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap();
        let decoded = foster::vm::decode_program(&foster::vm::encode_program(&program).unwrap())
            .unwrap()
            .into_verified()
            .unwrap();
        assert_eq!(
            foster::vm::Machine::new(&decoded)
                .run_main()
                .unwrap()
                .to_string(),
            "42"
        );
    }
}

#[test]
fn option_result_ownership_rejects_borrowed_extraction_and_implicit_copies() {
    let prefix = r#"
import core.option.Option
import core.result.Result
type Item { value: Int }
func success() -> Result<Item, Item> { Result.Ok(Item { value: 42 }) }
func take(value: Item) -> Int { value.value }
func noncopy_error() -> Result<Int, Item> { Result.Ok(42) }
func noncopy_success() -> Result<Item, Int> { Result.Error(42) }
"#;
    for body in [
        "let value = Option.Some(Item { value: 42 })\nvalue.unwrap_or(Item { value: 0 })",
        "let value = success()\nvalue.unwrap_or(Item { value: 0 })",
        "let value = Option.Some(Item { value: 42 })\n(move value).unwrap_or(Item { value: 0 })\nvalue.present?()",
        "let value = success()\n(move value).map((item: Item) -> move item)\nvalue.success?()",
        "let value = Option.Some(Item { value: 42 })\ntake(value.as_ref().unwrap_or_else(() -> { panic(\"empty\") }))",
        "let value = Option.Some(Item { value: 42 })\nvalue.as_ref().map((item: Item) -> move item)",
        "Option.Some(Item { value: 42 }).copy_option()",
        "success().copy_result()",
        "noncopy_error().copy_result()",
        "noncopy_success().copy_result()",
    ] {
        let source = format!("{prefix}\nfunc main() {{\n{body}\n}}\n");
        foster::compile(&source)
            .err()
            .unwrap_or_else(|| panic!("accepted invalid ownership: {body}"));
    }
}

#[test]
fn option_result_borrowed_views_retain_their_original_owner() {
    for owner in ["Option.Some(Item { value: 42 })", "success()"] {
        for body in [
            format!("func invalid() {{ let owner = {owner}\nowner.as_ref() }}"),
            format!("func invalid() {{ let owner = {owner}\nowner.as_ref().map(borrow_item) }}"),
            format!(
                "func main() {{ let owner = {owner}\nlet view = owner.as_ref()\nowner = {owner}\n(move view).map((item: &Item) -> item.value) }}"
            ),
        ] {
            let source = format!(
                "import core.option.Option\nimport core.result.Result\ntype Item {{ value: Int }}\nfunc borrow_item(value: &Item) -> &[value] Item {{ & value }}\nfunc success() -> Result<Item, Item> {{ Result.Ok(Item {{ value: 42 }}) }}\n{body}"
            );
            let error = foster::compile(&source)
                .err()
                .expect("accepted invalid borrowed view");
            assert!(
                matches!(error.code.as_deref(), Some("E0401" | "E0402")),
                "{error}"
            );
        }
    }
}

#[test]
fn reinitializing_a_field_does_not_restore_other_moved_storage() {
    let prefix = "type Item { value: Int }\ntype Pair { first: Item, second: Item }\n";
    for body in [
        "let pair = Pair { first: Item { value: 1 }, second: Item { value: 2 } }\nlet item = move pair.first\npair.first.value = 42",
        "let pair = Pair { first: Item { value: 1 }, second: Item { value: 2 } }\nlet first = move pair.first\nlet second = move pair.second\npair.first = Item { value: 42 }\npair.second.value",
        "let pair = Pair { first: Item { value: 1 }, second: Item { value: 2 } }\nlet moved = move pair\npair.first = Item { value: 42 }",
    ] {
        let source = format!("{prefix}\nfunc main() {{\n{body}\n}}");
        let error = foster::compile(&source)
            .err()
            .expect("accepted unavailable storage");
        assert_eq!(error.code.as_deref(), Some("E0382"), "{error}");
    }
}

#[test]
fn scalar_parameters_and_borrowed_callbacks_follow_library_defaults() {
    let compilation = foster::compile(include_str!(
        "../fixtures/programs/library_parameter_defaults.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        assert_eq!(
            foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap()
                .to_string(),
            "42"
        );
    }
}

#[test]
fn integer_storage_is_private_and_bootstrapped() {
    let compilation = foster::compile("func main() -> Int { 42.copy() }").unwrap();
    let int = compilation.types.core.int.expect("Foster Int declaration");
    let declaration = &compilation.hir.records[int];
    assert_eq!(declaration.fields.len(), 1);
    assert_eq!(declaration.fields[0].name, "value");
    assert!(!declaration.fields[0].public);
    assert_eq!(foster::vm::run(&compilation).unwrap().to_string(), "42");
    for source in [
        "import core.int.*\nfunc main() -> Int { 42.value }",
        "import core.int.*\nfunc main() -> Int { Int { value: 42 } }",
        "import core.int.*\nfunc expose(value: &RawInt) -> RawInt { value }\nfunc main() -> Int { 0 }",
    ] {
        assert!(
            foster::compile(source).is_err(),
            "private storage accepted: {source}"
        );
    }
}

#[test]
fn nested_receiver_results_reject_an_unrelated_implementation() {
    let error = foster::compile(
        r#"
import core.option
import core.option.*

interface Wrapped { pub func wrap() -> Option<Self> [consume self] }
type Invalid implements Wrapped { value: Int }
impl Invalid {
    func wrap() -> Option<Int> [consume self] { Option.Some(self.value) }
}
func main() -> Int { let invalid = Invalid { value: 42 }
    0 }
"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("wrap"), "{error}");
}

#[test]
fn library_declarations_use_current_type_forms_and_explicit_public_signatures() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("library");
    let mut modules = 0;
    let audit = include_str!("../../documentation/library-contract-audit.md");
    for entry in walkdir::WalkDir::new(&root) {
        let entry = entry.unwrap();
        if !entry.file_type().is_file() || entry.path().extension().is_none_or(|ext| ext != "fos") {
            continue;
        }
        let source = std::fs::read_to_string(entry.path()).unwrap();
        let program = foster::parse(&source).unwrap();
        let module = entry
            .path()
            .strip_prefix(&root)
            .unwrap()
            .with_extension("")
            .components()
            .map(|part| part.as_os_str().to_str().unwrap())
            .collect::<Vec<_>>()
            .join(".");
        let public_effects = |owner: &str, name: &str, effects: &[foster::ast::Effect]| {
            for effect in effects {
                // List$items is the documented logical element-storage projection.
                // Other explicit public bounds describe receiver/parameter storage.
                let list_items = module == "core.list"
                    && owner == "List"
                    && effect.target.root == "self"
                    && effect.target.children == ["$items"];
                assert!(
                    effect.target.children.is_empty() || list_items,
                    "{module}.{owner}.{name}: public effect exposes storage path {}",
                    effect.target
                );
            }
        };
        let borrowed_scalar = |parameter: &foster::ast::Parameter| {
            matches!(
                &parameter.ty,
                Some(TypeExpr::Reference { value, .. })
                    if matches!(value.as_ref(), TypeExpr::Named(name, arguments)
                        if arguments.is_empty() && matches!(name.as_str(),
                            "Int" | "Float" | "Bool" | "Byte" | "CodePoint" | "Symbol"))
            )
        };
        for function in &program.functions {
            if function.public && function.effects_explicit {
                public_effects(
                    function.owner.as_deref().unwrap_or(""),
                    &function.name,
                    &function.effects,
                );
            }
            // This helper is deliberately usable as a generic borrowed-key hasher.
            let key_callback = module == "std.collections.hashing" && function.name == "integer";
            assert!(
                key_callback || !function.parameters.iter().any(borrowed_scalar),
                "{module}.{}: scalar inputs should use values unless their storage is required",
                function.name
            );
        }
        for name in program
            .records
            .iter()
            .filter(|ty| ty.public)
            .map(|ty| &ty.name)
            .chain(
                program
                    .variants
                    .iter()
                    .filter(|ty| ty.public)
                    .map(|ty| &ty.name),
            )
        {
            assert!(
                audit.contains(&format!("[{module}.{name}]")),
                "public type {module}.{name} needs a contract audit entry"
            );
        }
        modules += 1;
        for declaration in &program.variants {
            if declaration.kind == VariantKind::Alias {
                assert_eq!(declaration.alternatives.len(), 1, "{}", declaration.name);
            }
        }
        for (owner, methods) in program
            .records
            .iter()
            .map(|record| (&record.name, &record.methods))
            .chain(
                program
                    .variants
                    .iter()
                    .map(|variant| (&variant.name, &variant.methods)),
            )
        {
            for required in methods {
                if required.public {
                    public_effects(owner, &required.name, &required.effects);
                }
                assert!(
                    !required.parameters.iter().any(borrowed_scalar),
                    "{module}.{owner}.{}: scalar requirements should use value parameters",
                    required.name
                );
                assert!(
                    required.return_type.is_some(),
                    "{owner}.{} needs an explicit result",
                    required.name
                );
                // A required method's `self` type is supplied by its enclosing declaration.
                for parameter in required
                    .parameters
                    .iter()
                    .skip(usize::from(required.receiver))
                {
                    assert!(
                        parameter.ty.is_some(),
                        "{owner}.{} needs an explicit parameter type",
                        required.name
                    );
                }
            }
        }
        for function in program.functions.iter().filter(|f| f.public) {
            assert!(
                function.return_type.is_some(),
                "{}: {} needs a public result type",
                entry.path().display(),
                function.name
            );
            for parameter in &function.parameters {
                assert!(
                    parameter.ty.is_some(),
                    "{}: {} needs a public parameter type",
                    entry.path().display(),
                    function.name
                );
            }
        }
        for record in &program.records {
            // Contract names are module-qualified; std.json.Writer is private storage,
            // not the unrelated public std.io.Writer capability.
            if matches!(
                (module.as_str(), record.name.as_str()),
                ("std.collections", "Collection")
                    | ("std.collections.map", "Map")
                    | ("std.collections.set", "Set")
                    | ("std.collections.queue", "Queue")
                    | ("std.collections.deque", "Deque")
                    | ("std.collections.stack", "Stack")
                    | ("std.iter", "Iterable" | "Iterator")
                    | ("std.io", "Reader" | "Writer")
                    | ("core.copy", "Copy")
                    | ("core.drop", "Drop")
            ) {
                assert!(
                    record.fields.is_empty(),
                    "{} must be a storage-free contract",
                    record.name
                );
            }
            if record.name == "HashMap" || record.name == "HashSet" {
                let expected = if record.name == "HashMap" {
                    "Map"
                } else {
                    "Set"
                };
                assert!(
                    record
                        .compositions
                        .iter()
                        .any(|ty| matches!(ty, TypeExpr::Named(name, _) if name == expected)),
                    "{} must compose {expected}",
                    record.name
                );
            }
            let expected: &[&str] = match record.name.as_str() {
                "String" => &["Copy", "Sequence", "Sized", "Iterable"],
                "Bytes" => &[
                    "Copy", "Sequence", "Sized", "Iterable", "Equality", "Hashing",
                ],
                "List" => &["Collection"],
                "Symbol" | "TomlEntry" => &["Copy"],
                "File" => &["ReadWrite", "TextWriter"],
                "Connection" => &["Drop", "Duplex", "TextWriter", "Closable"],
                "Listener" => &["Drop", "Accepting", "Closable"],
                "SystemRandom" => &["RandomSource", "secure.EntropySource"],
                _ => &[],
            };
            for expected in expected {
                assert!(
                    record
                        .compositions
                        .iter()
                        .any(|ty| matches!(ty, TypeExpr::Named(name, _) if name == expected)),
                    "{} must explicitly compose {expected}",
                    record.name
                );
            }
        }
        for variant in &program.variants {
            if variant.name == "TomlValue" {
                assert!(
                    variant
                        .compositions
                        .iter()
                        .any(|ty| matches!(ty, TypeExpr::Named(name, _) if name == "Copy"))
                );
            }
        }
    }
    assert!(modules >= 50, "review must cover both core and std");
}

#[test]
fn resource_and_entropy_types_support_their_explicit_contract_views() {
    foster::compile(
        r#"
import std.fs
import std.fs.*

import std.io
import std.io.*

import std.resource
import std.resource.*

import std.net.tcp
import std.net.tcp.*

import std.random
import std.random.*

import std.random.secure
import std.random.secure.*

func text<E>(value: &TextWriter<E>) -> () {}
func binary<E>(value: &ReadWrite<E>) -> () {}
func entropy(value: &EntropySource) -> () {}
func inspect_file(value: &File) -> () {
    text(value)
    binary(value)
}
func inspect_connection(value: &Connection) -> () { text(value) }
func inspect_system(value: &SystemRandom) -> () { entropy(value) }
func main() -> Int { 0 }
"#,
    )
    .unwrap();
}

#[test]
fn concrete_collections_work_through_shared_contracts() {
    let source = include_str!("../fixtures/programs/collection_contracts.fos");
    let compilation = foster::compile(source).unwrap();
    assert_eq!(foster::vm::run(&compilation).unwrap().to_string(), "42");
}

#[test]
fn map_contract_borrows_preserve_storage() {
    let compilation =
        foster::compile(include_str!("../fixtures/programs/map_contract_borrow.fos")).unwrap();
    for optimize in [false, true] {
        let program =
            foster::vm::compile_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap();
        assert_eq!(
            foster::vm::Machine::new(&program.clone().into_verified().unwrap())
                .run_main()
                .unwrap()
                .to_string(),
            "42"
        );
        let encoded = foster::vm::encode_program(&program).unwrap();
        let decoded = foster::vm::decode_program(&encoded).unwrap();
        assert_eq!(
            foster::vm::Machine::new(&decoded.clone().into_verified().unwrap())
                .run_main()
                .unwrap()
                .to_string(),
            "42"
        );
    }
}

#[test]
fn map_contract_borrows_reject_invalidated_storage() {
    let error = foster::compile(
        r#"
import core.option
import core.option.*

import std.collections.map
import std.collections.map.*

func lookup(values: &Map<String, Int>) -> Option<&[values] Int> {
    values.borrow("answer")
}
func main() -> Int {
    let values = ListMap.empty()
    values.put("answer", 42)
    let found = lookup(values)
    values.remove("answer")
    branch found {
        Option.Some(value) -> value + 0
        Option.None -> 0
    }
}
"#,
    )
    .unwrap_err();
    assert!(error.to_string().contains("invalidat"), "{error}");
}
