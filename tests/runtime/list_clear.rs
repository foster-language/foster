#[test]
fn clearing_invalidates_live_slices_and_element_references() {
    for body in [
        "let values = [42]\nlet view = values.slice(0, 1)\nvalues.clear()\nview.length()",
        "let values = [42]\nlet element = & values[0]\nvalues.clear()\nelement + 0",
        "let values = [42]\nlet view = values.slice(0, 1)\nlet cursor = (move view).iterator()\nvalues.clear()\ncursor.next()\n0",
    ] {
        let source = format!("import core.list.List\nfunc main() -> Int {{\n{body}\n}}");
        foster::compile(&source.replace("values.clear()", "()"))
            .expect("the same borrow must work before clearing its owner");
        let error = foster::compile(&source).unwrap_err();
        assert!(
            error.message.contains("borrow") || error.message.contains("reference"),
            "{error}"
        );
    }
}
