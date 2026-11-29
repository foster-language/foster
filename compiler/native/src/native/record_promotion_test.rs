use super::super::program::prepare_with_options;
use super::*;

pub(super) const LOOP: &str = r#"
type Item { value: Int, text: String }
func update(item: Item) -> Item { item.value = item.value + 1
    move item }
func main() -> Int {
    let item = Item { value: 40, text: "owned" }
    let index = 0
    while index < 2 { item = update(move item)
        index = index + 1 }
    item.value
}
"#;

#[test]
fn record_promotion_carries_scalar_fields_across_unique_updates_and_polls() {
    let c = crate::compile(LOOP).unwrap();
    let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
    let main = p.functions.iter().find(|f| f.ir.name == "main").unwrap();
    let name = format!(
        "foster_body_{}",
        main.instance.ir_function.into_raw().into_u32()
    );
    let count = |program: &PhysicalProgram| {
        let f = program
            .functions
            .iter()
            .find(|f| {
                program
                    .module
                    .declarations()
                    .get_function_decl(f.id)
                    .name
                    .as_deref()
                    == Some(name.as_str())
            })
            .unwrap();
        let mut fields = 0;
        let mut polls = 0;
        let mut stores = 0;
        for i in f
            .body
            .layout
            .blocks()
            .flat_map(|b| f.body.layout.block_insts(b))
        {
            use cranelift_codegen::ir::InstructionData as D;
            match f.body.dfg.insts[i] {
                D::Load { offset, .. } if i32::from(offset) == 40 => fields += 1,
                D::Load { .. }
                    if f.body.dfg.value_type(f.body.dfg.first_result(i)) == types::I16 =>
                {
                    polls += 1
                }
                D::Store { offset, .. } if i32::from(offset) == 40 => stores += 1,
                _ => {}
            }
        }
        (fields, polls, stores)
    };
    let optimized = p.physical_ir().unwrap();
    let control = without(|| p.physical_ir().unwrap());
    let a = count(&optimized);
    let b = count(&control);
    assert!(
        a.0 < b.0,
        "enabled={a:?}, disabled={b:?}\n{}",
        optimized.emit_ir()
    );
    assert_eq!(a.0, 0, "all successful-path field reads should use SSA");
    assert_eq!(a.1, b.1, "every original poll stays");
    assert_eq!(a.2, b.2, "every field store stays published");
}

#[test]
fn record_promotion_rejects_whole_and_field_borrows_even_after_cow() {
    for (borrow, observation) in [("& item", "alias.value"), ("& item.value", "alias")] {
        let source = format!(
            "type Item {{ value: Int, text: String }}\nfunc main() -> Int {{ let item = Item {{ value: 40, text: \"alias\" }}\nlet alias = {borrow}\nlet index = 0\nwhile index < 2 {{ item.value = item.value + 1\nassert({observation} == item.value)\nindex = index + 1 }}\nitem.value }}"
        );
        let c = crate::compile(&source).unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let enabled = p.physical_ir().unwrap().emit_ir();
        let disabled = without(|| p.physical_ir().unwrap()).emit_ir();
        assert_eq!(
            enabled.matches("load.i64").count(),
            disabled.matches("load.i64").count(),
            "{borrow}"
        );
    }
}

#[test]
fn record_promotion_keeps_unknown_owned_call_and_incoming_owner_fallbacks() {
    let opaque = LOOP.replace(
        "item.value = item.value + 1",
        "let alias = & item\nitem.value = item.value + 1\nassert(alias.value >= 0)",
    );
    let incoming = r#"
type Item { value: Int, text: String }
func choose(item: Item, flag: Bool) -> Int {
    let chosen = branch { flag -> move item
        else -> Item { value: 40, text: "local" } }
    chosen.value = chosen.value + 2
    chosen.value
}
func main() -> Int { choose(Item { value: 40, text: "incoming" }, true) }
"#;
    for source in [opaque.as_str(), incoming] {
        let c = crate::compile(source).unwrap();
        let p = prepare_with_options(&c, CompileOptions { optimize: true }).unwrap();
        let enabled = p.physical_ir().unwrap().emit_ir();
        let disabled = without(|| p.physical_ir().unwrap()).emit_ir();
        assert_eq!(
            enabled.matches("load.i64").count(),
            disabled.matches("load.i64").count()
        );
    }
}
