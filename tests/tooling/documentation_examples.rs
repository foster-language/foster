//! Run the examples published in the introductory and time guides.

#[test]
fn getting_started_examples_execute() {
    let guide = include_str!("../../documentation/getting-started.md").replace("\r\n", "\n");
    let examples = guide.split("```foster\n").skip(1).collect::<Vec<_>>();
    assert!(
        !examples.is_empty(),
        "the introduction must contain examples"
    );
    for (index, example) in examples.iter().enumerate() {
        let source = example.split_once("```").expect("closed Foster fence").0;
        let compilation = foster::compile(source)
            .unwrap_or_else(|error| panic!("introductory example {}: {error:?}", index + 1));
        for optimize in [false, true] {
            let result =
                foster::vm::run_with_options(&compilation, foster::vm::CompileOptions { optimize })
                    .unwrap_or_else(|error| {
                        panic!("introductory example {}: {error:?}", index + 1)
                    });
            assert_eq!(result, foster::vm::Value::Unit, "example {}", index + 1);
        }
    }
}

#[test]
fn time_guide_examples_execute() {
    let guide = include_str!("../../documentation/time.md").replace("\r\n", "\n");
    let mut source = String::new();
    let mut calls = Vec::new();
    for (index, block) in guide.split("```foster\n").skip(1).enumerate() {
        let code = block.split_once("```").expect("closed Foster fence").0;
        if code.trim_start().starts_with("import ") || code.trim_start().starts_with("func ") {
            source.push_str(code);
            source.push('\n');
        } else {
            let name = format!("time_example_{index}");
            source.push_str(&format!("func {name}() -> () {{\n{code}\n()\n}}\n"));
            calls.push(format!("{name}()"));
        }
    }
    assert!(!calls.is_empty(), "the time guide must contain examples");
    source.push_str(&format!(
        "func main() -> () {{\n{}\n()\n}}",
        calls.join("\n")
    ));
    let compilation = foster::compile(&source).expect("time guide examples must compile");
    foster::vm::run(&compilation).expect("time guide assertions must pass");
}
