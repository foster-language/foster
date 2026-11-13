use super::*;

fn has_indirect_fallback(body: &PhysicalFunction, physical: &PhysicalProgram) -> bool {
    if body.ir().display().to_string().contains("call_indirect") {
        return true;
    }
    body.ir().dfg.ext_funcs.values().any(|imported| {
        let cranelift_codegen::ir::ExternalName::User(name) = imported.name else {
            return false;
        };
        let id = FuncId::from_u32(body.ir().params.user_named_funcs()[name].index);
        physical
            .module
            .declarations()
            .get_function_decl(id)
            .name
            .as_deref()
            .is_some_and(|name| name.starts_with("foster_snapshot_call_"))
            && physical.functions().iter().any(|helper| {
                helper.id() == id && helper.ir().display().to_string().contains("call_indirect")
            })
    })
}

#[test]
fn reference_adapters_inline_pure_scalar_bodies_and_keep_fallbacks() {
    let compilation = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_callable_adapters.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        let program =
            crate::vm::compile_with_options(&compilation, crate::vm::CompileOptions { optimize })
                .unwrap()
                .into_verified()
                .unwrap();
        for values in [vec![], vec!["other".to_owned()]] {
            let arguments = crate::entry::CommandArguments::new("adapters", values);
            assert_eq!(
                crate::vm::Machine::new(&program)
                    .run_main_with_arguments(&arguments)
                    .unwrap(),
                crate::vm::Value::Integer(42)
            );
        }
    }
    let options = CompileOptions { optimize: true };
    let prepared = prepare_with_options(&compilation, options).unwrap();
    let borrowing = prepared
        .functions
        .iter()
        .find(|function| function.ir.name == "borrow_select")
        .unwrap();
    assert!(
        matches!(
            borrowing.ir.value_type(borrowing.ir.parameters[1]),
            NativeType::Object(_)
        ),
        "returned borrows must preserve the caller's original storage"
    );
    assert!(
        borrowing
            .scalar_snapshots
            .values()
            .all(|value| !matches!(borrowing.ir.value_type(*value), NativeType::Object(_))),
        "a pointer argument must never become a private scalar snapshot"
    );
    let loop_function = prepared
        .functions
        .iter()
        .find(|function| function.ir.name == "count_characters")
        .unwrap();
    let loop_body = &loop_function.ir;
    let mut loop_snapshots = 0;
    for entry in loop_body
        .blocks
        .iter()
        .flat_map(|block| &block.instructions)
    {
        if let ir::Instruction::Portable(Instruction::MakeWholeReference {
            destination,
            object,
            ..
        }) = &entry.instruction
        {
            assert_eq!(
                loop_function.scalar_snapshots.get(destination),
                Some(object)
            );
            assert_eq!(loop_body.value_type(*object), NativeType::CodePoint);
            let home = loop_body.values.hint(object.index()).unwrap();
            assert_eq!(
                loop_body
                    .values
                    .hints()
                    .filter(|hint| **hint == Some(home))
                    .count(),
                1,
                "callable ABI snapshot must not memory-back loop-carried scalar versions"
            );
            loop_snapshots += 1;
        }
    }
    assert_eq!(loop_snapshots, 1);
    for enabled in [false, true] {
        let physical = if enabled {
            prepared.physical_ir().unwrap()
        } else {
            super::super::physical::without_callable_specialization(&prepared, options).unwrap()
        };
        let prefix = "foster_loop_";
        let versioned = physical
            .functions()
            .iter()
            .filter(|function| {
                let name = physical
                    .module
                    .declarations()
                    .get_function_decl(function.id())
                    .name
                    .as_deref()
                    .unwrap_or("");
                name.starts_with(prefix) && !name.ends_with("_generic")
            })
            .collect::<Vec<_>>();
        assert_eq!(
            !versioned.is_empty(),
            enabled,
            "bounded predicate loops were not versioned"
        );
        for body in versioned {
            assert!(!body.ir().display().to_string().contains("call_indirect"));
            for (_, imported) in &body.ir().dfg.ext_funcs {
                if let cranelift_codegen::ir::ExternalName::User(name) = imported.name {
                    let id = FuncId::from_u32(body.ir().params.user_named_funcs()[name].index);
                    let name = physical
                        .module
                        .declarations()
                        .get_function_decl(id)
                        .name
                        .as_deref()
                        .unwrap_or("");
                    assert!(
                        !name.starts_with("foster_callable_"),
                        "predicate guard remains inside versioned loop"
                    );
                }
            }
        }
        for (name, operation) in [("apply_integer", "sadd_overflow"), ("apply_float", "fadd")] {
            let function = prepared
                .functions
                .iter()
                .find(|f| f.ir.name == name)
                .unwrap();
            let original = function.ir.values.hint(function.ir.parameters[1].index());
            let mut snapshots = 0;
            for entry in function
                .ir
                .blocks
                .iter()
                .flat_map(|block| &block.instructions)
            {
                if let ir::Instruction::Portable(Instruction::MakeWholeReference {
                    destination,
                    object,
                    ..
                }) = &entry.instruction
                {
                    assert_eq!(function.scalar_snapshots.get(destination), Some(object));
                    let home = function.ir.values.hint(object.index()).unwrap();
                    assert_ne!(
                        Some(home),
                        original,
                        "ABI snapshot exposed the original binding in {name}"
                    );
                    assert_eq!(
                        function
                            .ir
                            .values
                            .hints()
                            .filter(|hint| **hint == Some(home))
                            .count(),
                        1,
                        "ABI snapshot memory-backs other SSA values in {name}"
                    );
                    snapshots += 1;
                }
            }
            assert_eq!(snapshots, 1, "scalar snapshot missing in {name}");
            let symbol = format!(
                "foster_body_{}",
                function.instance.ir_function.into_raw().into_u32()
            );
            let body = physical
                .functions()
                .iter()
                .find(|f| {
                    physical
                        .module
                        .declarations()
                        .get_function_decl(f.id())
                        .name
                        .as_deref()
                        == Some(symbol.as_str())
                })
                .unwrap();
            let text = body.ir().display().to_string();
            if name == "apply_float" {
                assert!(
                    !text.contains("load.f64"),
                    "ABI-only scalar snapshot was reloaded from memory"
                );
            }
            assert!(
                has_indirect_fallback(body, &physical),
                "fallback missing in {name}"
            );
            assert!(
                !text.contains("stack_addr"),
                "snapshot address escaped helper in {name}"
            );
            assert_eq!(
                text.contains(operation),
                enabled,
                "adapter body was not inlined in {name}"
            );
        }
        let helpers = physical
            .functions()
            .iter()
            .filter(|function| {
                physical
                    .module
                    .declarations()
                    .get_function_decl(function.id())
                    .name
                    .as_deref()
                    .is_some_and(|name| name.starts_with("foster_snapshot_call_"))
            })
            .collect::<Vec<_>>();
        assert!(
            !helpers.is_empty(),
            "scalar snapshot fallback helpers missing"
        );
        for helper in helpers {
            let text = helper.ir().display().to_string();
            assert!(
                text.contains("stack_addr") && text.contains("call_indirect"),
                "fallback helper must adapt storage and invoke the original ABI"
            );
        }
        let artifact = physical.emit_object().unwrap();
        let source = super::scope_arenas_test::track_arena_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
            .replace("let value = unsafe { foster_native_entry(arguments) };", "let value = unsafe { foster_native_entry(arguments) }; assert!(ARENA_LIVE.lock().unwrap().is_empty());");
        let temporary = TemporaryDirectory::create().unwrap();
        let executable = temporary.path.join(format!(
            "adapters-{enabled}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &executable, options, &source, None).unwrap();
        for args in [vec![], vec!["other"]] {
            let out = Command::new(&executable).args(args).output().unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "42");
        }
    }
}

#[test]
fn known_callables_preserve_targets_captures_polls_and_failure_cleanup() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static POLLS: AtomicUsize = AtomicUsize::new(0);
    fn cancel() -> bool {
        POLLS.fetch_add(1, Ordering::Relaxed) > 30
    }
    let prefix = "type Token { value: Int }\nimpl Token { func deinit() -> () { println(77) } }\nfunc apply(parser: &func(&Int) -> Int, value: &Int) -> Int { parser(value) }\n";
    let predicate_definitions =
        include_str!("../../../../tests/fixtures/programs/native_callable_adapters.fos")
            .split("func main(")
            .next()
            .unwrap();
    let cases = [
        (
            "success",
            include_str!("../../../../tests/fixtures/programs/native_known_callables.fos")
                .to_owned(),
            None,
            false,
            "10\n77\n11\n42",
        ),
        (
            "overflow",
            format!(
                "{prefix}func factory(offset: &Int) -> func(&Int) -> Int {{ (value: &Int) -> value + offset }}\nfunc main() -> Int {{ let held = Token {{ value: 40 }}\nlet parser = factory(9223372036854775807)\nlet result = apply(parser, 1)\nprintln(held.value)\nresult }}"
            ),
            Some("integer overflow"),
            false,
            "77\n42",
        ),
        (
            "cancel",
            format!(
                "{prefix}func factory(offset: &Int) -> func(&Int) -> Int {{ (value: &Int) -> value + offset }}\nfunc main() -> Int {{ let held = Token {{ value: 40 }}\nlet parser = factory(1)\nlet index = 0\nwhile index < 10000 {{ index = apply(parser, index) }}\nprintln(held.value)\n42 }}"
            ),
            Some("execution cancelled"),
            true,
            "77\n42",
        ),
        (
            "predicate-loop-cancel",
            format!(
                "{predicate_definitions}\n{prefix}func main() -> Int {{ let held = Token {{ value: 40 }}\nlet count = count_characters((c: &CodePoint) -> c >= 'a' && c <= 'z', 1000000)\nprintln(held.value)\ncount }}"
            ),
            Some("execution cancelled"),
            true,
            "77\n42",
        ),
        (
            "managed-failure",
            format!(
                "{prefix}func factory() -> func(&Int) -> Int {{ let held = Token {{ value: 40 }}\n(value: &Int) -> {{ assert(false, \"callback failed\")\nvalue + held.value }} }}\nfunc main() -> Int {{ let parser = factory()\napply(parser, 2) }}"
            ),
            Some("assertion failed: callback failed"),
            false,
            "77\n42",
        ),
    ];
    let temporary = TemporaryDirectory::create().unwrap();
    for (name, source, error, cancelled, stdout) in cases {
        let compilation = crate::compile(&source).unwrap();
        for optimize in [false, true] {
            POLLS.store(0, Ordering::Relaxed);
            let program = crate::vm::compile_with_options(
                &compilation,
                crate::vm::CompileOptions { optimize },
            )
            .unwrap()
            .into_verified()
            .unwrap();
            let mut machine = crate::vm::Machine::new(&program);
            if cancelled {
                machine = machine.with_cancellation_probe(cancel);
            }
            let result = machine.run_main();
            if error.is_some() {
                assert!(result.is_err(), "VM {name}");
            } else {
                assert_eq!(result.unwrap(), crate::vm::Value::Integer(42));
            }
        }
        let options = CompileOptions { optimize: true };
        let prepared = prepare_with_options(&compilation, options).unwrap();
        if name == "success" || name == "overflow" || name == "cancel" {
            assert!(
                prepared
                    .functions
                    .iter()
                    .any(super::super::callable_specialization::inlineable),
                "no scalar callable qualifies in {name}"
            );
        }
        let mut counts = Vec::new();
        for enabled in [false, true] {
            let physical = if enabled {
                prepared.physical_ir().unwrap()
            } else {
                super::super::physical::without_callable_specialization(&prepared, options).unwrap()
            };
            if name == "predicate-loop-cancel" {
                assert_eq!(
                    physical.functions().iter().any(|function| physical
                        .module
                        .declarations()
                        .get_function_decl(function.id())
                        .name
                        .as_deref()
                        .is_some_and(
                            |name| name.starts_with("foster_loop_") && !name.ends_with("_generic")
                        )),
                    enabled
                );
            }
            if name == "success" {
                let apply = prepared
                    .functions
                    .iter()
                    .find(|f| f.ir.name == "apply")
                    .unwrap();
                let symbol = format!(
                    "foster_body_{}",
                    apply.instance.ir_function.into_raw().into_u32()
                );
                let body = physical
                    .functions()
                    .iter()
                    .find(|f| {
                        physical
                            .module
                            .declarations()
                            .get_function_decl(f.id())
                            .name
                            .as_deref()
                            == Some(symbol.as_str())
                    })
                    .unwrap();
                let text = body.ir().display().to_string();
                assert!(
                    has_indirect_fallback(body, &physical),
                    "generic fallback was removed"
                );
                assert_eq!(
                    text.contains("ssub_overflow"),
                    enabled,
                    "scalar callback was not inlined into apply"
                );
            }
            let artifact = physical.emit_object().unwrap();
            let source = super::scope_arenas_test::track_arena_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("fn scheduling_point(&self) {", "fn scheduling_point(&self) { SERVICES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
                .replace("fn main() {", "static SERVICES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nstatic PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {");
            let expectation = if let Some(error) = error {
                format!("assert_eq!(result.unwrap_err(), {error:?}); let value = 42;")
            } else {
                "let value = result.unwrap();".to_owned()
            };
            let source = source.replace("let value = unsafe { foster_native_entry() };", &format!("let result = embedded_execution(|| {cancelled} && PROBES.fetch_add(1, std::sync::atomic::Ordering::Relaxed) > 30, || unsafe {{ foster_native_entry() }}); {expectation} assert!(ARENA_LIVE.lock().unwrap().is_empty()); eprintln!(\"SERVICES={{}}\", SERVICES.load(std::sync::atomic::Ordering::Relaxed));"));
            let executable = temporary.path.join(format!(
                "known-callables-{name}-{enabled}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            let stderr = String::from_utf8_lossy(&output.stderr);
            assert!(
                output.status.success(),
                "{name}, enabled={enabled}, status={}: {stderr}",
                output.status
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout)
                    .replace('\r', "")
                    .trim(),
                stdout,
                "{name}, enabled={enabled}"
            );
            counts.push(
                stderr
                    .lines()
                    .find_map(|line| line.strip_prefix("SERVICES="))
                    .unwrap()
                    .parse::<usize>()
                    .unwrap(),
            );
        }
        assert_eq!(counts[0], counts[1], "poll frequency changed for {name}");
    }
}
