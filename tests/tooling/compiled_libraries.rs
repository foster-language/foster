#![allow(clippy::result_large_err)]

use foster::{library, package::Package, vm::Value};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

#[test]
fn symbolic_regions_and_ordinary_fields_survive_library_round_trips() {
    let workspace = Workspace::new();
    workspace.library(
        r#"
pub type Holder { pub items: List<Int> }
pub func grow(holder: &Holder) -> () [reshape holder.items$items] { holder.items.push(20) }
pub func apply(action: &func() -> Int [mut $captures]) -> Int { action() }
"#,
    );
    let application = workspace
        .consumer(
            r#"
import api.*
func main() -> Int {
    let holder = Holder { items: [] }
    grow(holder)
    let count = 21
    let value = apply([& count] () -> { count = count + 1
        count })
    holder.items[0] + value
}
"#,
        )
        .unwrap();
    assert_eq!(run(&application), Value::Integer(42));
    foster::native::prepare(&application).unwrap();
    let error = workspace
        .consumer(
            r#"
import api.*
func invalid(holder: &Holder) -> () [reshape holder.items.items] { grow(holder) }
func main() -> Int { 42 }
"#,
        )
        .unwrap_err();
    assert!(error.message.contains("effect"), "{error:?}");
}

#[test]
fn collection_defaults_survive_library_round_trips_for_noncopy_client_types() {
    let workspace = Workspace::new();
    workspace.library(
        r#"
import std.collections.Collection
import std.iter.BorrowIterator
import std.iter.Iterator
pub type Bag<T> implements Collection<T> { values: List<T> }
impl Bag<T> {
    pub static func from(values: List<T>) -> Self [consume values] { Bag { values: move values } }
    pub func length() -> Int { self.values.length() }
    pub func iterator() -> BorrowIterator<&[self] T> { self.values.iterator() }
    pub func into_iterator() -> Iterator<T> [consume self] { (move self.values).into_iterator() }
}
"#,
    );
    let application = workspace
        .consumer(
            r#"
import api.Bag
import core.option.Option
type Item { value: Int }
func main() -> Int {
    let bag = Bag.from([Item { value: 20 }, Item { value: 22 }])
    assert(!bag.empty?())
    assert(bag.first().map((item: &Item) -> item.value).unwrap_or(0) == 20)
    assert(bag.last().map((item: &Item) -> item.value).unwrap_or(0) == 22)
    assert(bag.find((item: &Item) -> item.value == 22).present?())
    assert(bag.map((item: &Item) -> item.value) == [20, 22])
    bag.fold(0, (total: Int, item: &Item) -> total + item.value)
}
"#,
        )
        .unwrap();
    assert_eq!(run(&application), Value::Integer(42));
    foster::native::prepare(&application).unwrap();
}

#[test]
fn self_types_survive_compiled_factories_and_inherited_results() {
    let workspace = Workspace::new();
    workspace.library(
        r#"
import core.option.Option
pub type Box<T> { pub value: T }
impl Box<T> { pub static func new(value: T) -> Self [consume value] { Box { value } } }
pub interface Wrapped { pub func wrap() -> Option<Self> [consume self] }
impl Wrapped {
    pub func wrap() -> Option<Self> [consume self] { Option.Some(move self) }
}
"#,
    );
    let application = workspace
        .consumer(
            r#"
import api.*
import core.option.Option
pub type Item implements Wrapped { pub value: Int }
func main() -> Int {
    let box = Box.new(42)
    let item = Item { value: box.value }
    branch (move item).wrap() {
        Option.Some(value) -> value.value
        Option.None -> 0
    }
}
"#,
        )
        .unwrap();
    assert_eq!(run(&application), Value::Integer(42));
}

struct Workspace(PathBuf);
static NEXT_WORKSPACE: AtomicU64 = AtomicU64::new(0);
impl Workspace {
    fn new() -> Self {
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/flib-tests")
            .join(format!(
                "{}-{}-{}",
                std::process::id(),
                NEXT_WORKSPACE.fetch_add(1, Ordering::Relaxed),
                SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap()
                    .as_nanos()
            ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }
    fn library(&self, source: &str) -> library::Library {
        let mut package =
            Package::from_program_with_core("main", foster::parse(source).unwrap()).unwrap();
        package
            .symbol_modules
            .insert("main".into(), ("example".into(), "main".into()));
        let compilation = foster::compiler::check(package).unwrap();
        let compiled = library::build(&compilation).unwrap();
        fs::write(
            self.0.join("example.flib"),
            library::encode(&compiled).unwrap(),
        )
        .unwrap();
        compiled
    }
    fn consumer(
        &self,
        source: &str,
    ) -> Result<foster::compiler::Compilation, foster::error::FosterError> {
        fs::create_dir_all(self.0.join("src")).unwrap();
        fs::write(
            self.0.join("foster.toml"),
            "[package]\nname = 'consumer'\n[dependencies]\napi = { path = 'example.flib' }\n",
        )
        .unwrap();
        fs::write(self.0.join("src/main.fos"), source).unwrap();
        foster::check_project(&foster::project::Project::load(&self.0).unwrap())
    }
}
impl Drop for Workspace {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
fn run(compilation: &foster::compiler::Compilation) -> Value {
    let code = foster::vm::compile(compilation).unwrap();
    let bytes = foster::vm::encode_program(&code).unwrap();
    let code = foster::vm::decode_program(&bytes).unwrap();
    foster::vm::Machine::new(&code.clone().into_verified().unwrap())
        .run_main()
        .unwrap()
}

#[test]
fn branching_owned_results_retain_type_evidence_when_linked() {
    let workspace = Workspace::new();
    workspace.library(
        r#"
pub func echo(values: List<Int>, remaining: &Int) -> List<Int> [consume values] {
    return values if remaining == 0
    let next = branch remaining {
        1 -> values
        _ -> values
    }
    echo(move next, remaining - 1)
}

"#,
    );
    let compilation = workspace
        .consumer("import api.*\n\nimport core.list\nfunc main() -> Int { api::echo([42], 2).copy_head() }")
        .unwrap();
    assert_eq!(run(&compilation), Value::Integer(42));
    foster::native::prepare(&compilation).unwrap();
}

#[test]
fn named_import_uses_each_compiled_overloads_receiver_descriptor() {
    let workspace = Workspace::new();
    workspace.library(
        r#"
pub type Counter {}
impl Counter {
    pub func step() -> Int { 1 }
    pub static func step(amount: Int) -> Int { amount }
}
"#,
    );
    let compilation = workspace
        .consumer("import api.Counter\nimport api.Counter.step\nfunc main() -> Int { assert(Counter.step(42) == 42)\nlet action = step\naction(42) }")
        .unwrap();
    assert_eq!(run(&compilation), Value::Integer(42));
    assert!(
        workspace
            .consumer("import api.Counter\nimport api.Counter.step\nfunc main() -> Int { step(Counter {}) }")
            .is_err(),
        "importing an associated overload must not expose receiver overloads"
    );
}

#[test]
fn unified_imports_preserve_compiled_overload_sets_and_constants() {
    let workspace = Workspace::new();
    workspace.library(
        r#"
pub const ANSWER = 42
pub type Item { pub value: Int }
pub func size(value: Int) -> Int { value }
pub func size(value: &String) -> Int { value.length() }
func size(value: Bool) -> Int { 0 }
"#,
    );
    for imports in [
        "import api.*",
        "import api.Item\nimport api.ANSWER\nimport api.size",
    ] {
        let compilation = workspace
            .consumer(&format!(
                "{imports}\nfunc main() -> Int {{ assert(size(\"ok\") == 2)\nsize(Item {{ value: ANSWER }}.value) }}"
            ))
            .unwrap();
        assert_eq!(run(&compilation), Value::Integer(42));
        foster::native::prepare(&compilation).unwrap();
        assert!(
            workspace
                .consumer(&format!("{imports}\nfunc main() -> Int {{ size(true) }}"))
                .is_err()
        );
    }
}

#[test]
fn embedded_defaults_materialized_in_a_library_belong_to_its_receiver_package() {
    let workspace = Workspace::new();
    let library = workspace.library(
        r#"
import core.option.Option
import std.iter.Iterator
type Counter implements Iterator<Int> { remaining: Int }
impl Counter {
    func next() -> Option<Int> [mut self.remaining] {
        return Option.None if self.remaining == 0
        self.remaining = self.remaining - 1
        Option.Some(42)
    }
}
pub func values() -> Iterator<Int> { Counter { remaining: 2 } }
"#,
    );
    let definition = library
        .code
        .metadata
        .symbols
        .modules
        .iter()
        .flat_map(|module| &module.definitions)
        .find(|definition| definition.symbol.name.name == "Counter.iterator")
        .unwrap();
    assert_eq!(definition.symbol.name.module.package, "example");
    let compilation = workspace
        .consumer("import api\nimport std.iter\nfunc main() -> Int { assert(iter::all?(api::values(), (value: &Int) -> value == 42))\n42 }")
        .unwrap();
    assert_eq!(run(&compilation), Value::Integer(42));
    foster::native::prepare(&compilation).unwrap();
}

#[test]
fn receiver_borrows_survive_library_and_bytecode_round_trip() {
    let workspace = Workspace::new();
    workspace.library(
        r#"
import core.option.*

pub type Box { pub value: Int }
impl Box {
    pub func borrow() -> Option<&[self] Int> [read self] {
        Option.Some(& self.value)
    }
    pub func replace() -> () [reshape self] {
        self = Box { value: 0 }
        ()
    }
}
"#,
    );
    let good = workspace
        .consumer(
            r#"
import api.*

import core.option.*

func main() -> Int {
    let owner = Box { value: 1 }
    branch owner.borrow() {
        Option.Some(value) -> { value = 42 }
        Option.None -> { assert(false) }
    }
    owner.value
}
"#,
        )
        .unwrap();
    assert_eq!(run(&good), Value::Integer(42));
    foster::native::prepare(&good).unwrap();
    let error = workspace
        .consumer(
            r#"
import api.*

import core.option.*

func main() -> Int {
    let owner = Box { value: 1 }
    let borrowed = owner.borrow()
    owner.replace()
    branch borrowed { Option.Some(value) -> value
        Option.None -> 0 }
}
"#,
        )
        .expect_err("linked borrower retains its owner dependency");
    assert_eq!(error.code.as_deref(), Some("E0401"));
}

#[test]
fn implementation_constraints_survive_library_round_trip() {
    let workspace = Workspace::new();
    let mut compiled = workspace.library(
        r#"
import core.copy.*

pub type Box<T> { pub value: T }
impl Box<T & Copy> {
    pub func copied() -> T [read self] { self.value.copy() }
}
"#,
    );
    let good = workspace
        .consumer("import api.*\n\nfunc main() -> Int { Box { value: 42 }.copied() }")
        .unwrap();
    assert_eq!(run(&good), Value::Integer(42));
    foster::native::prepare(&good).unwrap();
    let error = workspace.consumer("import api.*\n\ntype Item { value: Int }\nfunc main() -> Int { Box { value: Item { value: 1 } }.copied().value }").err().unwrap();
    assert!(error.message.contains("constraint"), "{}", error.message);
    let declaration = compiled
        .interface
        .modules
        .iter_mut()
        .flat_map(|module| &mut module.declarations.functions)
        .find(|function| function.name == "Box.copied")
        .unwrap();
    declaration.constraints.clear();
    assert!(
        library::encode(&compiled).is_err(),
        "library declarations cannot erase descriptor constraints"
    );
}

#[test]
fn intersection_dispatch_links_reordered_client_implementations() {
    let workspace = Workspace::new();
    let mut compiled = workspace.library(
        r#"
pub interface A<T> { func first() -> T [read self] }
pub interface B<T> { func second() -> T [read self] }
pub interface Contract { pub func apply<T, U>(value: &A<T> & B<U>, marker: &T) -> Int }
pub func invoke<T, U>(receiver: &Contract, value: &A<T> & B<U>, marker: &T) -> Int {
    receiver.apply(value, marker)
}
"#,
    );
    let client = r#"
import api.*

type Item implements A<Int>, B<Bool> { pub first: Int, pub second: Bool }
impl Item { func first() -> Int { self.first }
func second() -> Bool { self.second } }
type Implementation implements Contract {}
impl Implementation {
    func apply<X, Y>(value: &B<Y> & A<X>, marker: &X) -> Int { 42 }
}
func main() -> Int { invoke(Implementation {}, Item { first: 7, second: true }, 5) }
"#;
    let compilation = workspace.consumer(client).unwrap();
    assert_eq!(run(&compilation), Value::Integer(42));

    // Older artifacts may retain source member order. Normalize those keys while relocating
    // slots, rather than requiring callers to rebuild every dependency with this compiler.
    let slot = compiled
        .interface
        .slots
        .iter_mut()
        .find(|slot| slot.key.name == "apply")
        .unwrap();
    let foster::symbols::SymbolType::Intersection(members) = &mut slot.key.parameters[0].ty else {
        panic!("expected an intersection dispatch parameter");
    };
    members.reverse();
    fs::write(
        workspace.0.join("example.flib"),
        library::encode(&compiled).unwrap(),
    )
    .unwrap();
    assert_eq!(
        run(&workspace.consumer(client).unwrap()),
        Value::Integer(42)
    );
}

#[test]
fn discovered_library_runs_without_an_explicit_dependency() {
    let workspace = Workspace::new();
    workspace.library("pub func answer() -> Int { 42 }");
    fs::create_dir_all(workspace.0.join("src")).unwrap();
    fs::create_dir(workspace.0.join("vendor")).unwrap();
    fs::rename(
        workspace.0.join("example.flib"),
        workspace.0.join("vendor/example.flib"),
    )
    .unwrap();
    fs::write(
        workspace.0.join("foster.toml"),
        "[package]\nname = 'consumer'\n[discovery]\nlibraries = ['vendor']\n",
    )
    .unwrap();
    fs::write(
        workspace.0.join("src/main.fos"),
        "import example.*\nfunc main() -> Int { answer() }\n",
    )
    .unwrap();
    let compilation =
        foster::check_project(&foster::project::Project::load(&workspace.0).unwrap()).unwrap();
    assert_eq!(run(&compilation), Value::Integer(42));
    let executable = workspace
        .0
        .join(format!("discovered{}", std::env::consts::EXE_SUFFIX));
    foster::native::build_executable(
        &compilation,
        &executable,
        foster::native::CompileOptions::default(),
    )
    .unwrap();
    let output = Command::new(executable).output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
}

#[test]
fn closure_factory_metadata_preserves_hidden_parameter_dependencies() {
    let workspace = Workspace::new();
    workspace.library(
        r#"
pub func wrap(keep: func() -> Int, discard: &func() -> Int) -> func() -> Int {
    [move keep] () -> keep()
}
"#,
    );
    let source = r#"
import api.*

func main() -> Int {
    let left = [42]
    let right = [99]
    let selected = & left[0]
    let ignored = & right[0]
    let keep = [& selected] () -> selected
    let discard = [& ignored] () -> ignored
    let reader = wrap(move keep, discard)
    right.push(100)
    reader()
}
"#;
    assert_eq!(
        run(&workspace.consumer(source).unwrap()),
        Value::Integer(42)
    );
    assert_eq!(
        workspace
            .consumer(&source.replace("right.push(100)", "left.push(100)"))
            .expect_err("captured loan must remain live")
            .code
            .as_deref(),
        Some("E0401")
    );
}

#[test]
fn named_scopes_survive_compiled_default_templates() {
    let w = Workspace::new();
    w.library(
        r#"
pub interface Sized { pub func length() -> Int
    pub func score() -> Int
    pub func checked_score() -> Int
}
func adjustment(value: &Int) -> Int { value + 2 }
impl Sized {
    pub func score() -> Int {
        :calculation { adjustment(self.length()) }
    }
    pub func checked_score() -> Int {
        let result = 0
        :validation {
            break validation if self.length() == 0
            result = adjustment(self.length())
        }
        result
    }
}
"#,
    );
    let app = w
        .consumer(
            r#"
import api.*

pub type Local implements Sized { count: Int }
impl Local { pub func length() -> Int { self.count } }
func main() -> Int {
    assert(Local { count: 0 }.checked_score() == 0)
    assert(Local { count: 40 }.checked_score() == 42)
    Local { count: 40 }.score()
}
"#,
        )
        .unwrap();
    assert_eq!(run(&app), Value::Integer(42));
}

#[test]
fn consumers_inherit_compiled_defaults_for_new_receivers() {
    let w = Workspace::new();
    w.library(
        r#"
pub interface Sized { pub func length() -> Int
    pub func score() -> Int
    pub func twice() -> Int
    pub func closure() -> func(&Int) -> Int
}
func adjustment(value: &Int) -> Int { value + 2 }
impl Sized {
    pub func score() -> Int { adjustment(self.length()) }
    pub func twice() -> Int { self.score() * 2 }
    pub func closure() -> func(&Int) -> Int {
        let offset = self.length()
        (value: &Int) -> adjustment(value) + offset
    }
}
pub interface Provider<T> {
    pub func echo(value: T) -> T [consume value]
    pub func number(value: &Int) -> Int
    pub func number(value: &String) -> Int
}
impl<T> Provider<T> {
    pub func echo(value: T) -> T [consume value] { value }
}

impl<T> Provider<T> {
    pub func number(value: &Int) -> Int { value + 1 }
}

impl<T> Provider<T> {
    pub func number(value: &String) -> Int { 9 }
}
pub interface Middle<U> implements Provider<U> {}
pub interface Other {
    pub func score() -> Int
}
impl Other { pub func score() -> Int { 21 } }
"#,
    );
    let app = w
        .consumer(
            r#"
import api.*

pub type Local implements Sized { count: Int }
impl Local { pub func length() -> Int { self.count } }
pub type Ordered implements Sized, Other {}
impl Ordered { use Other.score }
impl Ordered { pub func length() -> Int { 100 } }
pub type Override implements Sized, Other {}
impl Override {
    pub func length() -> Int { 100 }
    pub func score() -> Int { 7 }
}
pub interface Generic<V> implements Middle<V> {}
type Concrete implements Generic<Int> {}
func adjustment(value: &Int) -> Int { 999 }
func main() -> Int {
    let local = Local { count: 40 }
    assert(local.twice() == 84)
    assert(local.closure()(0) == 42)
    assert(Ordered {}.twice() == 42)
    assert(Override {}.twice() == 14)
    let generic = Concrete {}
    assert(generic.echo(42) == 42)
    assert(generic.number(10) == 11)
    assert(generic.number("text") == 9)
    local.score()
}
"#,
        )
        .unwrap();
    assert_eq!(run(&app), Value::Integer(42));
    let prepared = foster::native::prepare(&app).unwrap();
    for optimize in [false, true] {
        let executable = w.0.join(format!(
            "defaults-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        prepared
            .build_executable(&executable, foster::native::CompileOptions { optimize })
            .unwrap();
        let output = Command::new(executable).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
    }
    // A second compiled boundary must retain the original donor templates and imports.
    fs::write(
        w.0.join("example.flib"),
        library::encode(&library::build(&app).unwrap()).unwrap(),
    )
    .unwrap();
    fs::write(
        w.0.join("foster.toml"),
        "[package]\nname = 'final_consumer'\n[dependencies]\napi = { path = 'example.flib' }\n",
    )
    .unwrap();
    fs::write(
        w.0.join("src/main.fos"),
        r#"
import api.*

type Final implements Generic<Int> {}
func main() -> Int { Final {}.echo(42) }
"#,
    )
    .unwrap();
    let final_app = foster::check_project(&foster::project::Project::load(&w.0).unwrap()).unwrap();
    assert_eq!(run(&final_app), Value::Integer(42));
}

#[test]
fn generic_records_closures_and_private_calls_link_without_bodies() {
    let w = Workspace::new();
    let lib = w.library(
        r#"
pub type Box<T> { pub value: T }
func offset(x: &Int) -> Int { x + 1 }
pub func identity<T>(x: T) -> T [consume x] { x }
pub func multiplier(factor: &Int) -> func(&Int) -> Int { (x: &Int) -> factor * offset(x) }
pub func boxed(x: &Int) -> Box<Int> { Box { value: x } }
"#,
    );
    assert!(
        lib.interface
            .modules
            .iter()
            .flat_map(|m| &m.declarations.functions)
            .all(|f| f.body.is_empty())
    );
    let app=w.consumer("import api.*\n\nfunc main() -> Int { let f = multiplier(2)\nlet b = identity(boxed(20))\nf(b.value) }").unwrap();
    assert_eq!(run(&app), Value::Integer(42));
}

#[test]
fn structural_calls_find_client_implementations() {
    let w = Workspace::new();
    w.library(
        r#"
pub interface Scored { pub func score(value: &Int) -> Int }
pub func evaluate(value: &Scored) -> Int { value.score(40) }
"#,
    );
    let app = w
        .consumer(
            r#"
import api.*

type Local implements Scored { pub func score(value: &Int) -> Int }
impl Local { func score(value: &Int) -> Int { value + 2 } }
func main() -> Int { evaluate(Local {}) }
"#,
        )
        .unwrap();
    assert_eq!(run(&app), Value::Integer(42));
}

#[test]
fn type_branch_in_library_recognizes_client_types() {
    let workspace = Workspace::new();
    workspace.library(
        r#"
pub interface Numbered { pub func number() -> Int [read self] }
pub func inspect<T>(value: &T) -> Int [read value] {
    branch value {
        is Numbered -> value.number()
        _ -> 0
    }
}
"#,
    );
    let compilation = workspace
        .consumer(
            r#"
import api.*

pub type Local implements Numbered { value: Int }
impl Local { pub func number() -> Int [read self] { self.value } }
func main() -> Int { inspect(Local { value: 42 }) }
"#,
        )
        .unwrap();
    assert_eq!(run(&compilation), Value::Integer(42));
}

#[test]
fn malformed_library_is_rejected() {
    let w = Workspace::new();
    let lib = w.library("pub func answer() -> Int { 42 }");
    let bytes = library::encode(&lib).unwrap();
    for length in [0, 8, 10, 14, bytes.len() - 1] {
        assert!(library::decode(&bytes[..length]).is_err());
    }
    let mut trailing = bytes.clone();
    trailing.push(0);
    assert!(library::decode(&trailing).is_err());
    let mut old_format = bytes.clone();
    old_format[8..10].copy_from_slice(&1u16.to_le_bytes());
    assert!(library::decode(&old_format).is_err());
    let mut lib = lib;
    lib.interface.modules[0].declarations.functions[0].body_is_recovery_stub = false;
    assert!(library::encode(&lib).is_err());
    lib.interface.modules[0].declarations.functions[0].body_is_recovery_stub = true;
    lib.interface.modules[0].declarations.functions[0].return_type =
        Some(foster::ast::TypeExpr::Unit);
    assert!(library::encode(&lib).is_err());
    let mut lib = library::decode(&bytes).unwrap();
    lib.interface.ownership_version += 1;
    assert!(library::encode(&lib).is_err());
}

#[test]
fn default_templates_preserve_explicit_ownership_and_reject_invalid_metadata() {
    let w = Workspace::new();
    let mut lib = w.library(
        r#"
pub interface Provider {
    pub func take(value: String) -> String [consume value]
}
impl Provider { pub func take(value: String) -> String [consume value] { value } }
"#,
    );
    let error = w
        .consumer(
            r#"
import api.*

type Local implements Provider {}
func main() -> String { let text = "owned"
    Local {}.take(text)
}
"#,
        )
        .unwrap_err()
        .to_string();
    assert!(error.contains("move"), "{error}");
    let template = lib
        .interface
        .contexts
        .values_mut()
        .find_map(|context| context.default_template.as_mut())
        .unwrap();
    template.parameters.clear();
    assert!(
        library::encode(&lib)
            .unwrap_err()
            .to_string()
            .contains("default adaptation template")
    );
}

fn cli(args: &[&str], path: &Path) -> std::process::Output {
    let output = Command::new(env!("CARGO_BIN_EXE_foster"))
        .args(args)
        .arg(path)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
}

#[test]
fn cli_builds_and_runs_after_library_source_is_removed() {
    let w = Workspace::new();
    let source = w.0.join("math.fos");
    fs::write(&source, "pub func twice(x: &Int) -> Int { x * 2 }").unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_foster"))
        .arg("build")
        .arg(&source)
        .args(["--library", "--package-name", "arithmetic", "-o"])
        .arg(w.0.join("example.flib"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    fs::remove_file(&source).unwrap();
    w.consumer("import api.*\n\nfunc main() -> Int { twice(21) }")
        .unwrap();
    cli(&["check"], &w.0);
    assert_eq!(
        String::from_utf8(cli(&["run"], &w.0).stdout)
            .unwrap()
            .trim(),
        "42"
    );
    cli(&["build"], &w.0);
    let bytecode = w.0.join("main.fbc");
    assert_eq!(
        String::from_utf8(cli(&["run"], &bytecode).stdout)
            .unwrap()
            .trim(),
        "42"
    );
    fs::remove_file(bytecode).unwrap();
    cli(&["pack"], &w.0);
    let archive = w.0.with_extension("fpk");
    assert_eq!(
        String::from_utf8(cli(&["run"], &archive).stdout)
            .unwrap()
            .trim(),
        "42"
    );
    fs::remove_file(archive).unwrap();
}

#[test]
fn ownership_and_effect_contracts_survive_import() {
    let w = Workspace::new();
    w.library(
        r#"
pub func preserve(value: &Int) -> &[value] Int { & value }
pub func observe(value: &Int) -> Int { value }
pub func append(values: &List<Int>) -> () { values.push(30) }
"#,
    );
    let valid=w.consumer("import api.*\n\nfunc main() -> Int { let values = [42]\nlet selected = preserve(values[0])\nobserve(selected) }").unwrap();
    assert_eq!(run(&valid), Value::Integer(42));
    let invalid=w.consumer("import api.*\n\nfunc main() -> Int { let values = [42]\nlet selected = preserve(values[0])\nappend(values)\nobserve(selected) }");
    assert_eq!(
        invalid.unwrap_err().code.as_deref(),
        Some(foster::ownership::diagnostics::INVALIDATED_LOAN)
    );
    let invalid=w.consumer("import api.*\n\nfunc pure(values: &List<Int>) -> () [read values] { append(values) }\nfunc main() -> Int { 0 }");
    assert!(invalid.unwrap_err().message.contains("undeclared effect"));
}

#[test]
fn imported_receiver_replacement_invalidates_named_field_borrows() {
    let w = Workspace::new();
    w.library(
        r#"
pub interface Reset { pub func reset(value: &Int) -> () [reshape self] }
pub type Item implements Reset { pub value: Int }
impl Item {
    pub func reset(value: &Int) -> () [reshape self] { self = Item { value } }
}
pub func update(item: &Reset, value: &Int) -> () { item.reset(value) }
"#,
    );
    let prefix = "import api\nimport api.Item\nfunc main() -> Int {\nlet item = Item { value: 1 }\nlet selected = & item.value\n";
    let valid = w
        .consumer(&format!(
            "{prefix}assert(selected == 1)\napi::update(item, 42)\nitem.value\n}}"
        ))
        .unwrap();
    assert_eq!(run(&valid), Value::Integer(42));
    let error = w
        .consumer(&format!("{prefix}api::update(item, 42)\nselected\n}}"))
        .unwrap_err();
    assert_eq!(
        error.code.as_deref(),
        Some(foster::ownership::diagnostics::INVALIDATED_LOAN),
        "{error:#?}"
    );
    assert!(
        error
            .notes
            .iter()
            .any(|note| note.contains("published effect `[reshape item]`")),
        "{error:#?}"
    );
}

#[test]
fn imported_nested_replacement_invalidates_child_borrows() {
    let w = Workspace::new();
    w.library(
        r#"
pub type Child { pub value: Int }
pub type Owner { pub child: Child, pub sibling: Int }
pub func replace(owner: &Owner) -> () { owner.child = Child { value: 42 } }
"#,
    );
    let prefix = "import api\nimport api.Child\nimport api.Owner\nfunc main() -> Int {\nlet owner = Owner { child: Child { value: 1 }, sibling: 7 }\nlet selected = & owner.child.value\n";
    let error = w
        .consumer(&format!("{prefix}api::replace(owner)\nselected\n}}"))
        .unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E0401"), "{error:#?}");
    assert!(
        error
            .notes
            .iter()
            .any(|note| note.contains("published") && note.contains("reshape owner.child")),
        "{error:#?}"
    );
    let valid = w.consumer(&format!("{prefix}assert(selected == 1)\nlet sibling = & owner.sibling\napi::replace(owner)\nassert(sibling == 7)\nowner.child.value\n}}")).unwrap();
    assert_eq!(run(&valid), Value::Integer(42));
}

#[test]
fn imported_structural_fields_preserve_write_obligations() {
    let workspace = Workspace::new();
    workspace.library(
        r#"
pub type Small { pub value: Int }
pub type Large { pub value: Int, pub extra: Int }
pub type View { pub child: Small, pub extra: Int }
pub func replace(owner: &View) -> () { owner.child = Small { value: 42 } }
"#,
    );
    let error = workspace
        .consumer(
            r#"
import api.*
type Owner { pub child: Large }
func main() -> Int {
    let owner = Owner { child: Large { value: 1, extra: 7 } }
    api::replace(owner)
    owner.child.extra
}
"#,
        )
        .unwrap_err();
    assert!(
        error.message.contains("requires its own identity"),
        "{error:#?}"
    );
    let valid = workspace
        .consumer(
            r#"
import api.*
type Owner = View
func main() -> Int {
    let owner = View { child: Small { value: 1 }, extra: 7 }
    api::replace(owner)
    assert(owner.extra == 7)
    owner.child.value
}
"#,
        )
        .unwrap();
    assert_eq!(run(&valid), Value::Integer(42));
}

#[test]
fn enum_payloads_are_relocated() {
    let w = Workspace::new();
    w.library("pub enum Choice<T> = Value(T) | Empty\npub func boxed(x: &Int) -> Choice<Int> { Choice.Value(x) }");
    let app=w.consumer("import api.*\n\nenum Earlier = A | B\nfunc main() -> Int { branch boxed(42) { Choice.Value(v) -> v\nChoice.Empty -> 0 } }").unwrap();
    assert_eq!(run(&app), Value::Integer(42));
}

#[test]
fn enum_parameters_are_relocated() {
    let w = Workspace::new();
    w.library("pub type Item { pub value: Int }\npub enum Choice<T> = Value(T, Item) | Empty\npub func boxed(x: &Int) -> Choice<Int> { Choice.Value(x, Item { value: 22 }) }");
    let app = w.consumer("import api.*\n\nenum Earlier = A | B\nfunc main() -> Int { branch boxed(20) { Choice.Value(a, { value: b }) -> a + b\nChoice.Empty -> 0 } }").unwrap();
    assert_eq!(run(&app), Value::Integer(42));
}

#[test]
fn list_constants_preserve_layouts_across_library_imports() {
    let w = Workspace::new();
    w.library("pub const ROWS = [\"abc\", \"def\"]\npub const GRID = [[20, 22], [1, 2]]");
    let app = w.consumer("import api.*\n\nfunc main() -> Int { let length = 0\nfor row in ROWS { length = length + row.length() }\nassert(length == 6)\nlet values = GRID[0]\nvalues[0] + values[1] }").unwrap();
    assert_eq!(run(&app), Value::Integer(42));
    foster::native::prepare(&app).unwrap();
}

#[test]
fn imported_code_builds_as_native() {
    let w = Workspace::new();
    w.library("func bump(x: &Int) -> Int { x + 1 }\npub func identity<T>(x: T) -> T [consume x] { x }\npub func multiplier(factor: &Int) -> func(&Int) -> Int { (x: &Int) -> factor * bump(x) }");
    w.consumer(
        "import api.*\n\nfunc main() -> Int { let f = multiplier(2)\nf(identity(20)) }",
    )
    .unwrap();
    cli(&["build", "--native"], &w.0);
    let output = Command::new(w.0.join(if cfg!(windows) { "main.exe" } else { "main" }))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8(output.stdout).unwrap().trim(), "42");
}

#[test]
fn core_byte_encodings_survive_library_imports() {
    let w = Workspace::new();
    w.library(
        "import core.int.*\nimport core.float.*\nimport core.bytes.*\npub func integer(value: &Int) -> Bytes { value.bytes() }\npub func vertex(value: &Float) -> Bytes { value.to_f32_le_bytes() }",
    );
    let app = w.consumer(
        "import api.*\n\nimport core.bytes.*\nfunc main() -> Int { assert(integer(42).hex() == \"2a00000000000000\")\nassert(vertex(1.0).hex() == \"0000803f\")\n42 }",
    ).unwrap();
    assert_eq!(run(&app), Value::Integer(42));
    foster::native::prepare(&app).unwrap();
}

#[test]
fn libraries_can_bundle_compiled_dependencies() {
    let w = Workspace::new();
    w.library(
        "pub type Box { pub value: Int }\npub func boxed(x: &Int) -> Box { Box { value: x } }",
    );
    let middle = w
        .consumer("import api.*\n\npub func answer() -> api::Box { boxed(42) }")
        .unwrap();
    let artifact = library::build(&middle).unwrap();
    fs::write(
        w.0.join("example.flib"),
        library::encode(&artifact).unwrap(),
    )
    .unwrap();
    // The consumer's own package identity must differ from the bundled middle package.
    fs::write(
        w.0.join("foster.toml"),
        "[package]\nname = 'application'\n[dependencies]\napi = { path = 'example.flib' }\n",
    )
    .unwrap();
    fs::write(
        w.0.join("src/main.fos"),
        "import api.*\n\nfunc main() -> Int { answer().value }",
    )
    .unwrap();
    let app = foster::check_project(&foster::project::Project::load(&w.0).unwrap()).unwrap();
    assert_eq!(run(&app), Value::Integer(42));
}

#[test]
fn composition_materialized_inside_a_library_is_retained() {
    let w = Workspace::new();
    w.library("pub interface Base { func value() -> Int [read self] \n    pub func score() -> Int\n}\nimpl Base { pub func score() -> Int { self.value() } }\npub type Derived implements Base { pub value: Int }\nimpl Derived { pub func value() -> Int { self.value } }\npub func derived() -> Derived { Derived { value: 42 } }");
    let app = w
        .consumer("import api.*\n\ntype New implements Base { pub extra: Int, pub value: Int }\nimpl New { func value() -> Int { self.value } }\nfunc main() -> Int { assert(derived().score() == 42)\nNew { extra: 99, value: 42 }.score() }")
        .unwrap();
    assert_eq!(run(&app), Value::Integer(42));
}

#[test]
fn wildcard_import_namespaces_survive_library_rebasing() {
    let w = Workspace::new();
    let root = w.0.join("library");
    fs::create_dir_all(root.join("src/models")).unwrap();
    fs::write(root.join("foster.toml"), "[package]\nname = 'models'\n").unwrap();
    fs::write(root.join("src/models/deep.fos"),
        "pub const BASE = 42\npub type Box { pub value: Int }\npub func answer() -> Int { 42 }").unwrap();
    fs::write(root.join("src/main.fos"),
        "import models.deep.*\npub const EXPECTED = deep::BASE\npub func boxed() -> deep::Box { assert(deep::answer() == answer())\nBox { value: answer() } }").unwrap();
    let compilation = foster::check_project(&foster::project::Project::load(&root).unwrap()).unwrap();
    fs::write(w.0.join("example.flib"), library::encode(&library::build(&compilation).unwrap()).unwrap()).unwrap();
    fs::remove_dir_all(&root).unwrap();
    // A wildcard must not re-export a nested module's type from its root.
    assert!(w.consumer("import api.*\nfunc hidden(value: &api::Box) -> Int { 42 }\nfunc main() -> Int { 42 }").is_err());
    let app = w.consumer("import api.*\nfunc main() -> Int { assert(EXPECTED == api::EXPECTED)\napi::boxed().value + boxed().value - EXPECTED }").unwrap();
    assert_eq!(run(&app), Value::Integer(42));
    foster::native::prepare(&app).unwrap();
}

#[test]
fn nested_modules_and_constants_survive_rebasing() {
    let w = Workspace::new();
    let root = w.0.join("library");
    fs::create_dir_all(root.join("src/models")).unwrap();
    fs::write(root.join("foster.toml"), "[package]\nname = 'models'\n").unwrap();
    fs::write(
        root.join("src/models/deep.fos"),
        "pub const answer = 42\npub type Box { pub value: Int }",
    )
    .unwrap();
    fs::write(root.join("src/main.fos"),"import models.deep as forms\nimport models.deep.Box\npub const answer = forms::answer\npub func boxed() -> forms::Box { Box { value: answer } }").unwrap();
    let compilation =
        foster::check_project(&foster::project::Project::load(&root).unwrap()).unwrap();
    fs::write(
        w.0.join("example.flib"),
        library::encode(&library::build(&compilation).unwrap()).unwrap(),
    )
    .unwrap();
    fs::remove_dir_all(&root).unwrap();
    let app = w
        .consumer("import api.*\n\nfunc main() -> Int { boxed().value }")
        .unwrap();
    assert_eq!(run(&app), Value::Integer(42));
}

#[test]
fn embedded_dependencies_are_linked_with_checked_descriptors() {
    let w = Workspace::new();
    w.library("import std.fs.*\n\npub func answer() -> Int { 42 }");
    let app = w
        .consumer("import api.*\n\nfunc main() -> Int { answer() }")
        .unwrap();
    assert_eq!(run(&app), Value::Integer(42));
}

#[test]
fn private_helpers_are_not_importable() {
    let w = Workspace::new();
    w.library("func secret() -> Int { 42 }\npub func answer() -> Int { secret() }");
    assert!(
        w.consumer("import api.*\n\nfunc main() -> Int { secret() }")
            .is_err()
    );
    assert!(
        w.consumer("import api.*\n\nfunc main() -> Int { api::secret() }")
            .is_err()
    );
}

#[test]
fn imported_interfaces_cannot_acquire_default_extensions() {
    let workspace = Workspace::new();
    workspace.library("pub interface Value { func value() -> Int }\nimpl Value { pub func value() -> Int { 42 } }");
    for method in [
        "pub func doubled() -> Int { self.value() * 2 }",
        "pub func value() -> Int { 0 }",
        "pub static func make() -> Int { 0 }",
    ] {
        let error = workspace
            .consumer(&format!(
                "import api.Value as Operation\nimpl Operation {{ {method} }}\nfunc main() {{}}"
            ))
            .unwrap_err();
        assert!(
            error.message.contains("declaring module")
                || error.message.contains("associated function"),
            "{error}"
        );
    }
}

#[test]
fn materialized_methods_keep_cross_module_receiver_types() {
    let w = Workspace::new();
    let root = w.0.join("library");
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(root.join("foster.toml"), "[package]\nname = 'composed'\n").unwrap();
    fs::write(
        root.join("src/tokens.fos"),
        "pub type Token { pub value: Int }",
    )
    .unwrap();
    fs::write(
        root.join("src/base.fos"),
        r#"
import tokens.*

pub interface Base { func value() -> Int [read self]
    pub func score() -> Int
    pub func closure() -> func(&tokens::Token) -> Int
}
impl Base {
    pub func score() -> Int { self.value() }
    pub func closure() -> func(&tokens::Token) -> Int {
        let offset = self.value()
        (token: &tokens::Token) -> token.value + offset
    }
}
"#,
    )
    .unwrap();
    fs::write(root.join("src/main.fos"),"import base\nimport base.Base\npub type Derived implements Base { pub value: Int }\nimpl Derived { pub func value() -> Int { self.value } }\npub func derived() -> Derived { Derived { value: 42 } }").unwrap();
    let compilation =
        foster::check_project(&foster::project::Project::load(&root).unwrap()).unwrap();
    fs::write(
        w.0.join("example.flib"),
        library::encode(&library::build(&compilation).unwrap()).unwrap(),
    )
    .unwrap();
    fs::remove_dir_all(&root).unwrap();
    let app = w
        .consumer("import api.*\n\nimport api.tokens\nimport api.tokens.Token\nimport api.base.Base\ntype New implements Base { pub extra: Int, pub value: Int }\nimpl New { func value() -> Int { self.value } }\nfunc main() -> Int { assert(derived().score() == 42)\nlet value = New { extra: 99, value: 42 }\nassert(value.closure()(Token { value: 0 }) == 42)\nvalue.score() }")
        .unwrap();
    assert_eq!(run(&app), Value::Integer(42));
}

#[test]
fn explicit_default_selections_survive_library_round_trips_and_new_receivers() {
    let workspace = Workspace::new();
    let library = workspace.library(
        r#"
pub interface First { func value() -> Int }
pub interface Second { func value() -> Int }
func donor() -> Int { 42 }
impl First { pub func value() -> Int { 1 } }
impl Second { pub func value() -> Int { donor() } }
pub interface Selected implements First, Second {}
impl Selected { use Second.value }
pub type Existing implements Selected {}
pub func existing() -> Int { Existing {}.value() }
pub func first(item: &First) -> Int { item.value() }
pub func second(item: &Second) -> Int { item.value() }
"#,
    );
    assert!(
        library
            .interface
            .modules
            .iter()
            .flat_map(|module| &module.declarations.implementations)
            .any(|implementation| !implementation.selections.is_empty())
    );
    for interfaces in ["First, Second", "Second, First"] {
        let source = format!(
            r#"
import api.*
import api.Selected as Preferred
import api.existing
import api.first
import api.second
type Local implements {interfaces} {{}}
impl Local {{ use Second.value }}
type Derived implements Preferred {{}}
func donor() -> Int {{ 999 }}
func main() -> Int {{ assert(existing() == 42)
let local = Local {{}}
let derived = Derived {{}}
assert(local.value() == 42)
assert(first(local) == 42)
assert(second(local) == 42)
assert(first(derived) == 42)
assert(second(derived) == 42)
derived.value() }}
"#
        );
        assert_eq!(
            run(&workspace.consumer(&source).unwrap()),
            Value::Integer(42)
        );
    }
}

#[test]
fn explicit_public_effects_survive_private_layout_changes_and_library_round_trips() {
    let workspace = Workspace::new();
    let source = r#"
import core.option.Option
pub type Store { storage: List<Int> }
func append(store: &Store, value: Int) -> () { store.storage.push(value) }
impl Store {
    pub static func new() -> Self { Store { storage: [] } }
    pub func add(value: Int) -> () [reshape self] { append(self, value) }
    pub func first() -> Option<&[self] Int> [read self] { self.storage.first() }
}
"#;
    let mut contracts = Vec::new();
    for field in ["storage", "renamed_storage"] {
        let library = workspace.library(&source.replace("storage", field));
        let add = library
            .interface
            .modules
            .iter()
            .flat_map(|m| &m.declarations.functions)
            .find(|f| f.name == "Store.add")
            .unwrap();
        contracts.push(add.effects.clone());
        let application = workspace.consumer("import api.Store\nfunc main() -> Int { let store = Store.new()\nstore.add(42)\nstore.first().map((value: &Int) -> value + 0).unwrap_or(0) }").unwrap();
        assert_eq!(run(&application), Value::Integer(42));
        foster::native::prepare(&application).unwrap();
        let error = workspace.consumer("import api.Store\nfunc main() -> Int { let store = Store.new()\nstore.add(42)\nlet borrowed = store.first()\nstore.add(1)\n(move borrowed).map((value: &Int) -> value + 0).unwrap_or(0) }").unwrap_err();
        assert_eq!(error.code.as_deref(), Some("E0401"), "{error:#?}");
    }
    assert_eq!(contracts[0], contracts[1]);
    assert!(
        contracts[0]
            .iter()
            .all(|effect| effect.target.children.is_empty())
    );
}
