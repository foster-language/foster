#[test]
fn observation_methods_preserve_interface_dispatch_and_owned_results() {
    let compilation = crate::compile(include_str!(
        "../../../tests/fixtures/programs/computed_observations.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let value =
            crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                .unwrap();
        assert_eq!(value.to_string(), "42");
    }
}
