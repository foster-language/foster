use super::*;

#[test]
fn scalar_prefix_preserves_callback_aliases_unicode_and_failure_cleanup() {
    memory_effects_fixture(
        include_str!("../../../../tests/fixtures/programs/native_scalar_prefix.fos"),
        "check_prefix(\"aλ🙂\", 0, (c: &CodePoint) -> panic(\"effects stopped\"), count)",
        "100\n7\n42",
        "7\n42",
    );
}

#[test]
fn scalar_prefix_and_byte_slice_reject_split_scalars_and_clean_up() {
    let fixture = include_str!("../../../../tests/fixtures/programs/native_scalar_prefix.fos");
    for expression in [
        "text.byte_slice(0, 3)",
        "text.scalar_prefix_end(3, (c: &CodePoint) -> panic(\"unexpected predicate\"), count)",
    ] {
        let compilation = crate::compile(&fixture.replace("println(100)", expression)).unwrap();
        let error = crate::vm::run(&compilation).unwrap_err();
        assert!(error.message.starts_with("assertion failed"));
        assert!(!error.message.contains("unexpected predicate"));
        let options = CompileOptions { optimize: true };
        let artifact = prepare_with_options(&compilation, options)
            .unwrap()
            .compile_object(options)
            .unwrap();
        let source = super::scope_arenas_test::track_arena_allocations(entry_source(
            artifact.result,
            artifact.accepts_arguments,
            &artifact.runtime_strings,
            artifact.releases_result,
        ));
        let source = source.replace(
            "let value = unsafe { foster_native_entry() };",
            &format!(
                "let result=embedded_execution(||false,||unsafe{{foster_native_entry()}}); assert_eq!(result.unwrap_err(),{:?}); assert!(ARENA_LIVE.lock().unwrap().is_empty()); let value=42;",
                error.message
            ),
        );
        let temp = TemporaryDirectory::create().unwrap();
        let exe = temp
            .path
            .join(format!("scalar-bounds{}", std::env::consts::EXE_SUFFIX));
        link_source(artifact, &exe, options, &source, None).unwrap();
        let output = Command::new(exe).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&output.stdout)
                .replace('\r', "")
                .trim(),
            "7\n42"
        );
    }
}

#[test]
fn callable_cleanup_preserves_aliasing_capture_destruction_and_failure() {
    memory_effects_fixture(
        include_str!("../../../../tests/fixtures/programs/native_callable_cleanup.fos"),
        "bad()",
        "100\n9\n7\n42",
        "9\n7\n42",
    );
}

#[test]
fn binary32_appends_and_presized_packets_preserve_bytes_and_failure_cleanup() {
    memory_effects_fixture(
        include_str!("../../../../tests/fixtures/programs/native_binary32_append.fos"),
        "panic(\"effects stopped\")",
        "100\n7\n42",
        "7\n42",
    );
}

#[test]
fn borrowed_c_argument_bytes_preserve_binary_text_snapshots_and_failure_cleanup() {
    memory_effects_fixture(
        include_str!("../../../../tests/fixtures/programs/native_borrowed_c_argument_bytes.fos"),
        "panic(\"effects stopped\")",
        "100\n7\n42",
        "7\n42",
    );
}

#[test]
fn borrowed_bool_conditions_load_pointees_and_preserve_aliases_and_cleanup() {
    memory_effects_fixture(
        include_str!("../../../../tests/fixtures/programs/native_borrowed_bool_conditions.fos"),
        "require_all([true, false, true])",
        "100\n7\n42",
        "7\n42",
    );
}

#[test]
fn poll_registers_preserve_published_state_reentrant_mutation_and_cancellation_cleanup() {
    let compilation = crate::compile(include_str!(
        "../../../../tests/fixtures/programs/native_poll_registers.fos"
    ))
    .unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                .unwrap(),
            crate::vm::Value::Integer(200)
        );
        let options = CompileOptions { optimize };
        let prepared = prepare_with_options(&compilation, options).unwrap();
        let scan = prepared
            .functions
            .iter()
            .find(|f| f.ir.name == "scan")
            .unwrap()
            .instance
            .ir_function;
        let symbol = format!("foster_body_{}", scan.into_raw().into_u32());
        let mut outputs = Vec::new();
        for enabled in [false, true] {
            let mut physical = if enabled {
                prepared.physical_ir().unwrap()
            } else {
                super::super::physical::without_poll_registers(&prepared, options).unwrap()
            };
            let function = physical
                .functions
                .iter()
                .find(|f| {
                    physical
                        .module
                        .declarations()
                        .get_function_decl(f.id)
                        .name
                        .as_deref()
                        == Some(&symbol)
                })
                .unwrap();
            let signature = function.body.signature.clone();
            physical
                .module
                .declare_function(&symbol, Linkage::Export, &signature)
                .unwrap();
            let artifact = physical.emit_object().unwrap();
            let source = super::scope_arenas_test::track_arena_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ));
            let invocation = r#"
unsafe extern "C" { fn SCAN(end: usize, context: usize) -> i64; }
thread_local! {
    static POLL_SLOT: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static POLL_CHANGED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static POLL_TRACE: std::cell::RefCell<Vec<i64>> = const { std::cell::RefCell::new(Vec::new()) };
}
let mut end = -1i64;
let address = (&mut end as *mut i64) as usize;
POLL_SLOT.with(|s|s.set(address));
let result = unsafe { SCAN(address, foster_rt_v5_execution_state_v2()) };
assert_eq!((result, end), (200, 100));
assert!(ARENA_LIVE.lock().unwrap().is_empty());
end=-1;
let result=embedded_execution(|| {
    let address=POLL_SLOT.with(|s|s.get());
    let observed=unsafe{(address as *const i64).read()};
    POLL_TRACE.with(|t|t.borrow_mut().push(observed));
    if observed>=3 && !POLL_CHANGED.with(|s|s.replace(true)) { unsafe{(address as *mut i64).write(observed+14)}; }
    false
}, ||unsafe{SCAN(address,foster_rt_v5_execution_state_v2())});
assert!(POLL_CHANGED.with(|s|s.get()));
assert!(result.is_ok());
assert!(ARENA_LIVE.lock().unwrap().is_empty());
POLL_TRACE.with(|t|println!("changed {:?} {} {:?}",result,end,t.borrow()));
end=-1;
POLL_TRACE.with(|t|t.borrow_mut().clear());
let result=embedded_execution(|| {
    let address=POLL_SLOT.with(|s|s.get());
    let observed=unsafe{(address as *const i64).read()};
    POLL_TRACE.with(|t|t.borrow_mut().push(observed));
    observed>=10
}, ||unsafe{SCAN(address,foster_rt_v5_execution_state_v2())});
assert_eq!(result,Err("execution cancelled".into()));
assert!(ARENA_LIVE.lock().unwrap().is_empty());
POLL_TRACE.with(|t|println!("cancelled {} {:?}",end,t.borrow()));
POLL_SLOT.with(|s|s.set(0));
let value=42;
"#
            .replace("fn SCAN", &format!("#[link_name=\"{symbol}\"] fn SCAN"));
            let source =
                source.replace("let value = unsafe { foster_native_entry() };", &invocation);
            let temporary = TemporaryDirectory::create().unwrap();
            let exe = temporary.path.join(format!(
                "poll-registers-{optimize}-{enabled}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &exe, options, &source, None).unwrap();
            let output = Command::new(exe).output().unwrap();
            assert!(
                output.status.success(),
                "{optimize}/{enabled}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            outputs.push(output.stdout);
        }
        assert_eq!(
            outputs[0], outputs[1],
            "register promotion must preserve every callback-visible checkpoint and cleanup event"
        );
    }
}

#[test]
fn native_memory_effects_preserve_overlapping_arguments_callbacks_and_failure_cleanup() {
    memory_effects_fixture(
        include_str!("../../../../tests/fixtures/programs/native_memory_effects.fos"),
        "panic(\"effects stopped\")",
        "100\n7\n42",
        "7\n42",
    );
}

#[test]
fn transitive_function_summaries_preserve_recursive_aliases_callbacks_and_cleanup() {
    memory_effects_fixture(
        include_str!("../../../../tests/fixtures/programs/native_function_summaries.fos"),
        "failure_outer()",
        "100\n7\n42",
        "7\n42",
    );
}

#[test]
fn storage_effects_preserve_field_and_argument_aliases_reclamation_and_failure_cleanup() {
    memory_effects_fixture(
        include_str!("../../../../tests/fixtures/programs/native_storage_effects.fos"),
        "panic(\"effects stopped\")",
        "100\n7\n42",
        "7\n42",
    );
}

#[test]
fn reference_liveness_preserves_loop_replacement_reentry_and_nested_failure_cleanup() {
    memory_effects_fixture(
        include_str!("../../../../tests/fixtures/programs/native_reference_liveness.fos"),
        "panic(\"effects stopped\")",
        "1\n2\n100\n3\n4\n42",
        "1\n2\n3\n42",
    );
}

fn memory_effects_fixture(
    fixture: &str,
    failure_call: &str,
    success_output: &str,
    failure_output: &str,
) {
    for optimize in [false, true] {
        for failure in [false, true] {
            let source = if failure {
                fixture.replace("println(100)", failure_call)
            } else {
                fixture.into()
            };
            let compilation = crate::compile(&source).unwrap();
            let vm =
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize });
            if failure {
                assert_eq!(vm.unwrap_err().message, "assertion failed: effects stopped");
            } else {
                assert_eq!(vm.unwrap(), crate::vm::Value::Integer(42));
            }
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = super::scope_arenas_test::track_arena_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ));
            let invocation = if failure {
                "let result=embedded_execution(||false,||unsafe{foster_native_entry()}); assert_eq!(result.unwrap_err(),\"assertion failed: effects stopped\"); assert!(ARENA_LIVE.lock().unwrap().is_empty()); let value=42;"
            } else {
                "let value=unsafe{foster_native_entry()}; assert!(ARENA_LIVE.lock().unwrap().is_empty());"
            };
            let source =
                source.replace("let value = unsafe { foster_native_entry() };", invocation);
            let temp = TemporaryDirectory::create().unwrap();
            let exe = temp.path.join(format!(
                "memory-effects-{optimize}-{failure}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &exe, options, &source, None).unwrap();
            let output = Command::new(exe).output().unwrap();
            assert!(
                output.status.success(),
                "{optimize}/{failure}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout)
                    .replace('\r', "")
                    .trim(),
                if failure {
                    failure_output
                } else {
                    success_output
                }
            );
        }
    }
}

#[test]
fn managed_aliases_preserve_binding_reads_and_destruction_order() {
    let fixture = include_str!("../../../../tests/fixtures/programs/native_managed_aliases.fos");
    for optimize in [false, true] {
        for failure in [false, true] {
            let source = if failure {
                fixture.replace("println(100)", "panic(\"alias stopped\")")
            } else {
                fixture.into()
            };
            let compilation = crate::compile(&source).unwrap();
            let vm =
                crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize });
            if failure {
                assert_eq!(vm.unwrap_err().message, "assertion failed: alias stopped");
            } else {
                assert_eq!(vm.unwrap(), crate::vm::Value::Integer(42));
            }
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = super::scope_arenas_test::track_arena_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ));
            let invocation = if failure {
                "let result=embedded_execution(||false,||unsafe{foster_native_entry()}); assert_eq!(result.unwrap_err(),\"assertion failed: alias stopped\"); assert!(ARENA_LIVE.lock().unwrap().is_empty()); let value=42;"
            } else {
                "let value=unsafe{foster_native_entry()}; assert!(ARENA_LIVE.lock().unwrap().is_empty());"
            };
            let source =
                source.replace("let value = unsafe { foster_native_entry() };", invocation);
            let temp = TemporaryDirectory::create().unwrap();
            let exe = temp.path.join(format!(
                "managed-alias-{optimize}-{failure}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &exe, options, &source, None).unwrap();
            let out = Command::new(exe).output().unwrap();
            assert!(
                out.status.success(),
                "{optimize}/{failure}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&out.stdout)
                    .replace('\r', "")
                    .trim(),
                if failure {
                    "10\n32\n42"
                } else {
                    "10\n100\n32\n42"
                }
            );
        }
    }
}

#[test]
fn readonly_scalar_parameters_observe_alias_writes_like_the_vm() {
    let fixture =
        include_str!("../../../../tests/fixtures/programs/native_readonly_scalar_aliases.fos");
    let compilation = crate::compile(fixture).unwrap();
    for optimize in [false, true] {
        assert_eq!(
            crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                .unwrap(),
            crate::vm::Value::Integer(42)
        );
        let options = CompileOptions { optimize };
        let artifact = prepare_with_options(&compilation, options)
            .unwrap()
            .compile_object(options)
            .unwrap();
        let source = super::scope_arenas_test::track_arena_allocations(entry_source(
            artifact.result,
            artifact.accepts_arguments,
            &artifact.runtime_strings,
            artifact.releases_result,
        ));
        let source = source.replace(
            "let value = unsafe { foster_native_entry() };",
            "let value = unsafe { foster_native_entry() }; assert!(ARENA_LIVE.lock().unwrap().is_empty());",
        );
        let temp = TemporaryDirectory::create().unwrap();
        let exe = temp.path.join(format!(
            "readonly-alias-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &exe, options, &source, None).unwrap();
        let output = Command::new(exe).output().unwrap();
        assert!(
            output.status.success(),
            "optimize={optimize}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
    }
}

#[test]
fn dead_reference_loads_preserve_edges_homes_and_exceptional_owners() {
    let mut values = ir::ValueBuilder::default();
    let pointer = values.allocate(NativeType::Opaque, None);
    let dead_pointer = values.allocate(NativeType::Opaque, None);
    let dead_integer = values.allocate(NativeType::Int, None);
    let hinted = values.allocate(NativeType::Int, Some(7));
    let exceptional = values.allocate(NativeType::Opaque, None);
    let edge = values.allocate(NativeType::Int, None);
    let poll = values.allocate(NativeType::Bool, None);
    let store = values.allocate(NativeType::Unit, None);
    let unknown = values.allocate(NativeType::Bool, None);
    let result = values.allocate(NativeType::Int, None);
    let call = |destination, helper, parameters: Vec<NativeType>, ty, arguments| {
        ir::Instruction::RuntimeCall {
            destination,
            helper,
            signature: ir::Signature {
                parameters,
                result: ty,
            },
            arguments,
        }
    };
    let mut function = ir::Function {
        name: "reference_liveness".into(),
        signature: ir::Signature {
            parameters: vec![NativeType::Opaque],
            result: NativeType::Int,
        },
        parameters: vec![pointer],
        captures: vec![],
        entry_seeds: vec![],
        entry: ir::Block(0),
        entry_arguments: vec![],
        values: values.finish(),
        blocks: vec![
            ir::BlockData {
                parameters: vec![],
                instructions: vec![
                    call(
                        dead_pointer,
                        abi::REF_LOAD_PTR,
                        vec![NativeType::Opaque],
                        NativeType::Opaque,
                        vec![pointer],
                    ),
                    call(
                        dead_integer,
                        abi::REF_LOAD_I64,
                        vec![NativeType::Opaque],
                        NativeType::Int,
                        vec![dead_pointer],
                    ),
                    call(
                        hinted,
                        abi::REF_LOAD_I64,
                        vec![NativeType::Opaque],
                        NativeType::Int,
                        vec![pointer],
                    ),
                    call(
                        exceptional,
                        abi::REF_LOAD_PTR,
                        vec![NativeType::Opaque],
                        NativeType::Opaque,
                        vec![pointer],
                    ),
                    call(
                        edge,
                        abi::REF_LOAD_I64,
                        vec![NativeType::Opaque],
                        NativeType::Int,
                        vec![pointer],
                    ),
                    call(
                        poll,
                        abi::CANCELLATION_POINT,
                        vec![],
                        NativeType::Bool,
                        vec![],
                    ),
                    call(
                        store,
                        abi::REF_STORE_I64,
                        vec![NativeType::Opaque, NativeType::Int],
                        NativeType::Unit,
                        vec![pointer, edge],
                    ),
                    call(
                        unknown,
                        abi::FAILURE_PENDING,
                        vec![],
                        NativeType::Bool,
                        vec![],
                    ),
                ]
                .into_iter()
                .enumerate()
                .map(|(i, op)| op.with_span(i..i + 1))
                .collect(),
                terminator: ir::Terminator::Jump {
                    target: ir::Block(1),
                    arguments: vec![edge],
                },
                terminator_span: 8..9,
            },
            ir::BlockData {
                parameters: vec![result],
                instructions: vec![],
                terminator: ir::Terminator::Return(result),
                terminator_span: 9..10,
            },
        ],
    };
    function.verify(&HashMap::new()).unwrap();
    let mut cleanup = FailureCleanup::default();
    cleanup.values.insert((0, 5), vec![exceptional]);
    cleanup.values.insert((0, 7), vec![exceptional]);
    super::super::reference_liveness::run(&mut function, &mut cleanup);
    function.verify(&HashMap::new()).unwrap();
    assert_eq!(
        function.blocks[0]
            .instructions
            .iter()
            .map(|i| i.span.start)
            .collect::<Vec<_>>(),
        vec![2, 3, 4, 5, 6, 7]
    );
    assert_eq!(cleanup.values[&(0, 3)], vec![exceptional]);
    assert_eq!(cleanup.values[&(0, 5)], vec![exceptional]);
    assert_eq!(cleanup.values.len(), 2);
    assert!(function.entry_seeds.contains(&dead_pointer));
    assert!(function.entry_seeds.contains(&dead_integer));
    assert_eq!(function.values.hint(hinted.index()), Some(7));
}

#[test]
fn primitive_references_preserve_width_aliases_callbacks_and_cleanup() {
    let fixture =
        include_str!("../../../../tests/fixtures/programs/native_primitive_references.fos");
    for optimize in [false, true] {
        let compilation = crate::compile(fixture).unwrap();
        assert_eq!(
            crate::vm::run_with_options(&compilation, crate::vm::CompileOptions { optimize })
                .unwrap(),
            crate::vm::Value::Integer(42)
        );
        for failure in [false, true] {
            let source = if failure {
                fixture.replace("println(100)", "panic(\"reference stopped\")")
            } else {
                fixture.into()
            };
            let compilation = crate::compile(&source).unwrap();
            let options = CompileOptions { optimize };
            let prepared = prepare_with_options(&compilation, options).unwrap();
            let artifact = prepared.compile_object(options).unwrap();
            // No primitive-reference runtime helper may remain imported, even
            // in unoptimized code or erased/borrowed callable adapters.
            assert!(
                !artifact
                    .bytes
                    .windows(b"foster_rt_v5_ref_load_".len())
                    .any(|w| w == b"foster_rt_v5_ref_load_")
            );
            assert!(
                !artifact
                    .bytes
                    .windows(b"foster_rt_v5_ref_store_".len())
                    .any(|w| w == b"foster_rt_v5_ref_store_")
            );
            let source = super::scope_arenas_test::track_arena_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ));
            let invocation = if failure {
                "let result=embedded_execution(||false,||unsafe{foster_native_entry()}); assert_eq!(result.unwrap_err(),\"assertion failed: reference stopped\"); assert!(ARENA_LIVE.lock().unwrap().is_empty()); let value=42;"
            } else {
                "let value=unsafe{foster_native_entry()}; assert!(ARENA_LIVE.lock().unwrap().is_empty());"
            };
            let source =
                source.replace("let value = unsafe { foster_native_entry() };", invocation);
            let temp = TemporaryDirectory::create().unwrap();
            let exe = temp.path.join(format!(
                "references-{optimize}-{failure}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &exe, options, &source, None).unwrap();
            let out = Command::new(exe).output().unwrap();
            assert!(
                out.status.success(),
                "{optimize}/{failure}: {}",
                String::from_utf8_lossy(&out.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&out.stdout)
                    .replace('\r', "")
                    .trim(),
                if failure { "7\n9\n42" } else { "7\n100\n9\n42" }
            );
        }
    }
}

#[test]
fn primitive_references_preserve_loop_owners_until_thread_and_actor_cancellation() {
    let fixture =
        include_str!("../../../../tests/fixtures/programs/native_primitive_references.fos");
    let source = fixture.replace(
        "    println(100)\n",
        "    println(100)\n    let index = 0\n    loop { index = index + 1 }\n",
    );
    assert_ne!(source, fixture);
    let compilation = crate::compile(&source).unwrap();
    for optimize in [false, true] {
        let options = CompileOptions { optimize };
        let artifact = prepare_with_options(&compilation, options)
            .unwrap()
            .compile_object(options)
            .unwrap();
        let source = super::scope_arenas_test::track_arena_allocations(entry_source(
            artifact.result,
            artifact.accepts_arguments,
            &artifact.runtime_strings,
            artifact.releases_result,
        ));
        let source = source
            .replace("pub extern \"C\" fn foster_rt_v5_write_int(value: i64) -> u8 {", "pub extern \"C\" fn foster_rt_v5_write_int(value: i64) -> u8 { if value==100 { assert!(!DEAD.load(ORDER)); STARTED.store(true,ORDER); } if value==9 { DEAD.store(true,ORDER); }")
            .replace("fn scheduling_point(&self) {", "fn scheduling_point(&self) { let cleaning = !self.cleanup.borrow().is_empty(); if self.coroutine && !cleaning && STARTED.load(ORDER) { assert!(!DEAD.load(ORDER),\"owner destroyed before cancellation\"); if PROBES.fetch_add(1,ORDER)>=LIMIT.load(ORDER) { with_cancellation(|control|control.as_ref().unwrap().terminate(remote_lifecycle::RemoteError::Shutdown)); } }")
            .replace("fn main() {", r#"
const ORDER:std::sync::atomic::Ordering=std::sync::atomic::Ordering::SeqCst;
static STARTED:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
static DEAD:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
static PROBES:std::sync::atomic::AtomicUsize=std::sync::atomic::AtomicUsize::new(0);
static LIMIT:std::sync::atomic::AtomicUsize=std::sync::atomic::AtomicUsize::new(0);
fn cancel() -> bool {
    if !STARTED.load(ORDER) { return false; }
    assert!(!DEAD.load(ORDER),"owner destroyed before cancellation");
    PROBES.fetch_add(1,ORDER)>=LIMIT.load(ORDER)
}
fn main() {
may::config().set_workers(1);
std::thread::spawn(|| {std::thread::sleep(std::time::Duration::from_secs(20)); std::process::abort();});
"#)
            .replace("let value = unsafe { foster_native_entry() };", r#"
let run=|| {
    let actor=may::coroutine::is_coroutine();
    for limit in [0,3,31] {
        STARTED.store(false,ORDER); DEAD.store(false,ORDER); PROBES.store(0,ORDER); LIMIT.store(limit,ORDER);
        if actor {set_cancellation(Some(Arc::new(remote_lifecycle::Control::default())));}
        let result=if actor {embedded_execution(||false,||unsafe{foster_native_entry()})}
            else {embedded_execution(cancel,||unsafe{foster_native_entry()})};
        assert_eq!(result.unwrap_err(),if actor {"remote owner shut down before the request completed"} else {"execution cancelled"});
        assert!(DEAD.load(ORDER));
        assert!(ARENA_LIVE.lock().unwrap().is_empty());
        set_cancellation(None);
    }
};
run(); may::go!(run).join().unwrap(); let value=42;
"#);
        let temp = TemporaryDirectory::create().unwrap();
        let exe = temp.path.join(format!(
            "references-cancel-{optimize}{}",
            std::env::consts::EXE_SUFFIX
        ));
        link_source(artifact, &exe, options, &source, None).unwrap();
        let out = Command::new(exe).output().unwrap();
        assert!(
            out.status.success(),
            "{optimize}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(
            String::from_utf8_lossy(&out.stdout)
                .replace('\r', "")
                .trim(),
            "7\n100\n9\n".repeat(6) + "42"
        );
    }
}
