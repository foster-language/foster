use foster::vm::{CompileOptions, Value};

#[test]
fn agent_guide_examples_execute() {
    let guide = include_str!("../../documentation/writing-foster.md").replace("\r\n", "\n");
    let examples = guide.split("```foster\n").skip(1).collect::<Vec<_>>();
    assert!(
        !examples.is_empty(),
        "the agent guide must contain runnable examples"
    );
    for (index, example) in examples.iter().enumerate() {
        let source = example.split_once("```").expect("closed example fence").0;
        let compilation = foster::compile(source)
            .unwrap_or_else(|error| panic!("agent guide example {}: {error:?}", index + 1));
        for optimize in [false, true] {
            let result = foster::vm::run_with_options(&compilation, CompileOptions { optimize })
                .unwrap_or_else(|error| panic!("agent guide example {}: {error:?}", index + 1));
            assert_eq!(
                result,
                Value::Integer(42),
                "example {}, optimize={optimize}",
                index + 1
            );
        }
    }
}

#[test]
fn repository_examples_use_the_current_language() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut examples = walkdir::WalkDir::new(root.join("examples"))
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.into_path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "fos"))
        .filter(|path| {
            std::fs::read_to_string(path)
                .unwrap()
                .contains("func main(")
        })
        .collect::<Vec<_>>();
    examples.sort();
    assert!(!examples.is_empty());
    for example in examples {
        let target = if example.file_name().is_some_and(|name| name == "main.fos") {
            example.parent().unwrap()
        } else {
            example.as_path()
        };
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_foster"))
            .arg("check")
            .arg(target)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}:\n{}\n{}",
            example.display(),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
    }
}
