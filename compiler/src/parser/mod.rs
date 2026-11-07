use crate::ast::*;
use crate::error::FosterError;
use crate::lexer::{Token, TokenKind};

mod cursor;
mod declarations;
mod expressions;
mod interpolation;
mod iteration;

pub fn parse(tokens: Vec<Token>) -> Result<Program, FosterError> {
    Parser::new(tokens).program()
}

/// Parse as much of a source module as possible for interactive tooling.
///
/// A damaged top-level declaration is represented by a recovery node and excluded from the
/// returned program. Parsing resumes at the next declaration boundary, allowing later declarations
/// to be lowered and type checked independently.
pub fn parse_recovering(tokens: Vec<Token>) -> RecoveringParse {
    Parser::new(tokens).program_recovering()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RecoveryKind {
    Declaration,
    Expression,
    Statement,
    Type,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecoveryNode {
    pub kind: RecoveryKind,
    pub range: std::ops::Range<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RecoveringParse {
    pub program: Program,
    pub diagnostics: Vec<FosterError>,
    pub recovery_nodes: Vec<RecoveryNode>,
}

struct Parser {
    tokens: Vec<Token>,
    current: usize,
    suppress_record_literal: bool,
    iteration_span: Option<std::ops::Range<usize>>,
}

struct ParsedEffects {
    explicit: bool,
    effects: Vec<Effect>,
    spans: Vec<std::ops::Range<usize>>,
    suspend_span: Option<std::ops::Range<usize>>,
}

impl Parser {
    fn new(tokens: Vec<Token>) -> Self {
        Self {
            tokens,
            current: 0,
            suppress_record_literal: false,
            iteration_span: None,
        }
    }

    fn spanned(&self, start: usize, expression: Expr) -> Expr {
        Expr::Spanned {
            expression: Box::new(expression),
            span: start..self.tokens[self.current.saturating_sub(1)].range.end,
        }
    }

    fn spanned_pattern(&self, start: usize, pattern: Pattern) -> Pattern {
        Pattern::Spanned {
            pattern: Box::new(pattern),
            span: start..self.tokens[self.current.saturating_sub(1)].range.end,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effect_paths_distinguish_symbolic_regions_and_fields() {
        let program = crate::parse("func update(owner: &Int) -> () [mut owner.items, reshape owner$items.name, read owner($items.name, items)] {} ").unwrap();
        let effects = &program.functions[0].effects;
        assert_eq!(effects[0].target.to_string(), "owner.items");
        assert_eq!(effects[1].target.to_string(), "owner$items.name");
        assert_eq!(effects[2].target.to_string(), "owner$items.name");
        assert_eq!(effects[3].target.to_string(), "owner.items");
        assert!(!effects[0].target.covers(&effects[1].target));
        for source in [
            "func f() -> () [read $unknown] {}",
            "func f(x: &Int) -> () [read x$unknown] {}",
        ] {
            assert!(crate::parse(source).is_err());
        }
    }

    #[test]
    fn type_method_declarations_are_public_and_impl_methods_are_private_by_default() {
        let program = crate::parse(
            r#"
type Contract {
    hidden: Int
    func answer() -> Int
    static func make() -> Self
    pub func explicit() -> Int
}
enum Choice = One { func answer() -> Int }
impl Contract {
    func answer() -> Int { self.hidden }
    static func make() -> Contract { Contract { hidden: 42 } }
    pub func explicit() -> Int { 42 }
}
func local() -> Int { 42 }
"#,
        )
        .unwrap();
        assert!(
            program.records[0]
                .methods
                .iter()
                .all(|method| method.public)
        );
        assert!(program.variants[0].methods[0].public);
        assert!(!program.records[0].public);
        assert!(!program.records[0].fields[0].public);
        for function in &program.functions {
            assert_eq!(function.public, function.name == "Contract.explicit");
        }
    }

    #[test]
    fn default_public_contract_methods_work_across_modules() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../tests/fixtures/contract_visibility");
        let compilation = crate::check_package(&root).unwrap();
        for optimize in [false, true] {
            assert_eq!(
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
        for expression in ["Item {}.answer_internal()", "Item.build_private()"] {
            let main = root.join("main.fos");
            let overlays = std::collections::HashMap::from([(
                camino::Utf8PathBuf::from_path_buf(main).unwrap(),
                format!("import api.Item\nfunc main() {{ {expression} }}"),
            )]);
            let package = crate::package::Package::load_with_overlays(&root, &overlays).unwrap();
            let Err(error) = crate::compiler::check(package) else {
                panic!("impl-only methods must remain private across modules");
            };
            assert!(error.message.contains("is private"), "{error:?}");
        }
        let Err(error) = crate::compile(
            "pub type Contract { func answer() -> Int }\nimpl Contract { func answer() -> Int { 42 } }\nfunc main() -> Int { Contract {}.answer() }",
        ) else {
            panic!("instantiating a public type requires public implementations");
        };
        assert!(
            error
                .message
                .contains("requires method `answer` to be public"),
            "{error:?}"
        );
    }

    #[test]
    fn comma_separated_lists_allow_newlines_at_their_boundaries() {
        let source = r#"
enum Pair = Values(
    Int
    , Int
)
type Fields {
    left: Int
    , right: Int
}
func sum(
    left: &Int
    , right: &Int
) -> Int { left + right }
func main() -> Int {
    let values = [
        20 // a comment before the comma
        ,

        22
    ]
    let fields = Fields {
        left: values[0]
        , right: values[1]
    }
    let {
        left
        , right
    } = fields
    let action = [
        copy left
        , copy right
    ] (
    ) -> {
        let first = left
        first + right
    }
    assert(
        action() == 42
        , "multiline captures must preserve their values"
    )
    branch Pair.Values(
        left
        , right
    ) {
        Pair.Values(
            a
            , b
        ) -> sum(
            a
            , b
        )
    }
}
"#;
        assert_eq!(crate::run(source).unwrap(), crate::vm::Value::Integer(42));
        assert!(
            crate::parse_recovering(source)
                .unwrap()
                .diagnostics
                .is_empty()
        );
    }

    #[test]
    fn multiline_type_parameter_argument_and_effect_lists_parse() {
        crate::parse(
            r#"
type Pair<
    T
    , U
> { left: T, right: U }
impl Pair<
    T
    , U
> {
    func pick(input: &T
    ) -> T [
        read self
        , read input
    ] { input }
}
interface Contract {
    func apply<
        T
        , U
    > (value: &Pair<
            T
            , U
        >
    ) -> ()
}
func apply<
    T
    , U
>(
    callback: &func(
        &T
        , &U
    ) -> ()
    , left: &T
    , right: &U
) -> () { callback(left, right) }
func main() -> Int {
    let callback = (
        left: &Int
        , right: &Int
    ) -> left + right
    callback(20, 22)
}
"#,
        )
        .unwrap();
    }

    #[test]
    fn multiline_lists_still_require_commas_and_blocks_keep_statement_boundaries() {
        for source in [
            "func main() { let values = [1\n2] }",
            "func f(a: &Int, b: &Int) {}\nfunc main() { f(1\n2) }",
            "func main(a: &Int\nb: Int) {}",
            "type Pair<T\nU> { a: T, b: U }",
        ] {
            assert!(crate::parse(source).is_err(), "{source}");
        }
        let source = "func main() -> Int {\nlet a = 20\nlet b = 22\na + b\n}";
        let program = crate::parse(source).unwrap();
        assert_eq!(program.functions[0].body.len(), 3);
        assert_eq!(crate::run(source).unwrap(), crate::vm::Value::Integer(42));
    }

    #[test]
    fn empty_multiline_lists_and_delimited_unit_remain_valid() {
        crate::parse("func main(\n) -> (\n) {\nlet values = [\n]\nprintln(\n)\n(\n)\n}").unwrap();
        assert!(crate::parse("enum Empty = Case(\n)\n").is_err());
    }

    #[test]
    fn copy_is_an_identifier_outside_capture_mode_position() {
        let tokens = crate::lexer::lex("copy").unwrap();
        assert_eq!(tokens[0].kind, TokenKind::Ident("copy".into()));
        let source = "func copy(value: &Int) -> Int { value + 1 }\nfunc keep(copy: &Int) -> Int { copy }\nfunc main() -> Int {\nlet calls = [copy(20)]\nlet copy = calls[0]\nlet values = [copy, copy + 1]\nlet captured = [copy copy] () -> copy\nkeep(values[0]) + captured()\n}";
        assert_eq!(crate::run(source).unwrap(), crate::vm::Value::Integer(42));
        crate::parse("func main(copy: &Int) { let values = [copy] }").unwrap();
    }

    #[test]
    fn copy_capture_mode_can_follow_other_capture_modes() {
        crate::parse("func main() { let action = [move item, copy count, & other] () -> count }")
            .unwrap();
    }

    #[test]
    fn recovery_keeps_later_declarations_and_reports_independent_errors() {
        let source = "func broken_expression() -> Int { let value = }\n\
                      type Broken { value: }\n\
                      func healthy() -> Int { 42 }\n";
        let parsed = crate::parse_recovering(source).unwrap();

        assert_eq!(parsed.diagnostics.len(), 2, "{:?}", parsed.diagnostics);
        assert_eq!(parsed.recovery_nodes.len(), 2);
        assert!(
            parsed
                .program
                .functions
                .iter()
                .any(|function| function.name == "healthy")
        );
        assert!(
            parsed
                .recovery_nodes
                .iter()
                .any(|node| node.kind == RecoveryKind::Expression)
        );
        assert!(
            parsed
                .recovery_nodes
                .iter()
                .any(|node| node.kind == RecoveryKind::Type)
        );
    }

    #[test]
    fn recovery_always_advances_on_unexpected_top_level_tokens() {
        let source = "}\n}\nfunc healthy() -> Int { 42 }\n";
        let parsed = crate::parse_recovering(source).unwrap();

        assert_eq!(parsed.diagnostics.len(), 1);
        assert_eq!(parsed.program.functions.len(), 1);
        assert_eq!(parsed.program.functions[0].name, "healthy");
    }

    #[test]
    fn strict_parser_still_rejects_a_damaged_module() {
        let source = "func broken() -> Int { let value = }\nfunc healthy() -> Int { 42 }\n";
        assert!(crate::parse(source).is_err());
    }
}

#[cfg(test)]
mod declaration_syntax_tests {
    #[test]
    fn declarations_have_bodies_and_aliases_have_equals() {
        let program = crate::parse(
            r#"
interface Named { func name() -> String }
interface Labeled implements Named {}
type User<T> implements Labeled { value: T }
type Empty {}
type Identifier = Int
type Combined = Named & Labeled
enum Outcome = Found(Int) | Missing
intrinsic type Raw<T>
"#,
        )
        .unwrap();
        assert_eq!(program.records.len(), 5);
        assert_eq!(program.variants.len(), 3);
        let user = program
            .records
            .iter()
            .find(|record| record.name == "User")
            .unwrap();
        assert_eq!(user.parameters, ["T"]);
        assert_eq!(user.compositions.len(), 1);
        assert_eq!(user.fields[0].name, "value");
    }

    #[test]
    fn equals_cannot_introduce_storage_or_interface_declarations() {
        for source in [
            "type User = {}",
            "type User = & Named {}",
            "interface Named = {}",
            "interface Named = & Parent {}",
            "interface Alias = Named",
        ] {
            let error = crate::parse(source).unwrap_err();
            assert!(
                error.message.contains("reserved for type aliases"),
                "{source}: {error}"
            );
        }
        assert!(crate::parse("type Identifier Int").is_err());
    }
}

#[cfg(test)]
mod composition_body_tests {
    #[test]
    fn implements_lists_precede_declaration_bodies() {
        let program = crate::parse(
            r#"
interface First {}
interface Second implements First
    { func value() -> Int }
type Item<T>
    implements First, Second
    { value: T }
enum Outcome = One | Two
    implements First
    { func value() -> Int }
enum Plain = One { func value() -> Int }
type Empty implements First {}
"#,
        )
        .unwrap();
        assert_eq!(program.records.len(), 4);
        assert_eq!(program.records[2].compositions.len(), 2);
        assert_eq!(program.records[2].fields.len(), 1);
        assert_eq!(program.variants.len(), 2);
        assert_eq!(program.variants[0].compositions.len(), 1);
        assert_eq!(program.variants[0].methods.len(), 1);
        assert_eq!(program.variants[1].methods.len(), 1);
    }

    #[test]
    fn obsolete_and_malformed_interface_lists_are_rejected() {
        for source in [
            "type Item & First {}",
            "interface Second & First {}",
            "enum Outcome = One & First {}",
            "impl Item : First {}",
            "type Item implements First & Second {}",
            "impl Item implements First & Second {}",
            "type Item implements {}",
            "interface Second implements First, {}",
            "enum Outcome = One implements First, {}",
            "impl Item implements {}",
            "type Item implements First & {}",
            "interface Second implements First & {}",
            "enum Outcome = One implements First & {}",
            "enum Outcome = One & {}",
            "type Item & {}",
            "type Item implements First &\n{}",
        ] {
            assert!(crate::parse(source).is_err(), "{source}");
        }
    }
}

#[cfg(test)]
mod implements_list_tests {
    #[test]
    fn lists_keep_generic_arguments_and_impl_constraints_distinct() {
        let program = crate::parse(
            "type Item<T> implements First<T, Int>, Second {}\nimpl Item<T & Copy> implements First<T, Int>, Second {}",
        ).unwrap();
        assert_eq!(program.records[0].compositions.len(), 2);
        assert_eq!(program.implementations[0].interfaces.len(), 2);
        assert_eq!(program.implementations[0].parameters, ["T"]);
    }
}

#[cfg(test)]
mod default_selection_tests {
    #[test]
    fn use_directives_belong_to_implementation_blocks() {
        let program = crate::parse("type Item<T> {}\nimpl Item<T> { use module::Provider<T>.value\nfunc own() -> Int { 1 } }").unwrap();
        assert_eq!(program.implementations[0].selections.len(), 1);
        assert_eq!(program.implementations[0].selections[0].method, "value");
        assert_eq!(program.functions.len(), 1);
    }
}
