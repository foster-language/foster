//! Assemble a reusable platform runtime and a small, program-specific entry shim.
use super::*;

#[cfg(test)]
#[path = "runtime_profile.rs"]
mod profiling;

#[cfg(test)]
#[path = "allocator_test.rs"]
mod allocator_test;

#[cfg(test)]
#[path = "inline_poll_test.rs"]
mod inline_poll_test;

#[cfg(test)]
#[path = "managed_result_census.rs"]
mod managed_result_census;

fn main_source(
    result: NativeType,
    accepts_arguments: bool,
    runtime_strings: &[String],
    releases_result: bool,
) -> String {
    let print = match result {
        NativeType::Unit => String::new(),
        NativeType::Bool => "foster_rt_v5_write_bool(value); foster_rt_v5_write_newline();".into(),
        NativeType::Int => "foster_rt_v5_write_int(value); foster_rt_v5_write_newline();".into(),
        NativeType::Float => {
            "foster_rt_v5_write_float(value); foster_rt_v5_write_newline();".into()
        }
        NativeType::CodePoint => {
            "foster_rt_v5_write_code_point(value); foster_rt_v5_write_newline();".into()
        }
        NativeType::Byte => "foster_rt_v5_write_byte(value); foster_rt_v5_write_newline();".into(),
        NativeType::String => {
            "foster_rt_v5_write_string(value); foster_rt_v5_write_newline();".into()
        }
        NativeType::Opaque | NativeType::Object(_) => {
            "foster_rt_v5_write_object(value); foster_rt_v5_write_newline();".into()
        }
    };
    let constants = runtime_strings
        .iter()
        .map(|value| format!("{value:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let result_type = match result {
        NativeType::Unit | NativeType::Bool | NativeType::Byte => "u8",
        NativeType::CodePoint => "u32",
        NativeType::Int => "i64",
        NativeType::String => "usize",
        NativeType::Float => "f64",
        NativeType::Opaque | NativeType::Object(_) => "usize",
    };
    let declaration = if accepts_arguments {
        format!(
            "unsafe extern \"C\" {{ fn foster_native_entry(arguments: usize) -> {result_type}; }}"
        )
    } else {
        format!("unsafe extern \"C\" {{ fn foster_native_entry() -> {result_type}; }}")
    };
    let invocation = if accepts_arguments {
        "unsafe extern \"C\" { fn foster_native_arguments(executable: usize, values: usize, length: i64) -> usize; }\n    let mut supplied = std::env::args_os();\n    let executable = owned_string(&supplied.next().map(unicode_argument).unwrap_or_default());\n    let values: Vec<usize> = supplied.map(unicode_argument).map(|text| owned_string(&text)).collect();\n    let arguments = unsafe { foster_native_arguments(executable, values.as_ptr() as usize, values.len() as i64) };\n    let value = unsafe { foster_native_entry(arguments) };"
    } else {
        "let value = unsafe { foster_native_entry() };"
    };
    let release_declaration = if releases_result {
        "unsafe extern \"C\" { fn foster_native_release_result(value: usize) -> u8; }"
    } else {
        ""
    };
    let release = if releases_result {
        "unsafe { foster_native_release_result(value); }"
    } else {
        ""
    };
    format!(
        r#"#[global_allocator]
static FOSTER_ALLOCATOR: NativeAllocator = NativeAllocator;

{declaration}
{release_declaration}

fn main() {{
    foster_runtime_initialize(&[{constants}]);
    {invocation}
    foster_runtime_check_execution();
    {print}
    {release}
    foster_runtime_check_execution();
}}
"#
    )
}

// Assemble the standalone runtime from the same sources checked as Rust crates.
// These replacements depend on exact source spellings, including include/use
// statements; edits to those statements must also update this assembly path.
// Safety comments in the embedded files describe both builds' shared ABI contract.
fn runtime_source() -> String {
    let source = include_str!("../../../../runtime/src/lib.rs")
        .replace("\r\n", "\n")
        .replace(
            "include!(\"poll_state.rs\");",
            include_str!("../../../../runtime/src/poll_state.rs"),
        )
        .replace(
            "use foster_host::process as process_runtime;",
            &format!(
                "mod process_runtime {{\n{}\n}}",
                include_str!("../../../../host/src/process.rs")
            ),
        )
        .replace(
            "include!(\"process.rs\");",
            include_str!("../../../../runtime/src/process.rs"),
        )
        .replace(
            "use foster_host::foreign as c_bridge;",
            &format!(
                "mod c_bridge {{\n{}\n}}",
                include_str!("../../../../host/src/foreign.rs")
                    .replace("\r\n", "\n")
                    .replace(
                        "#[path = \"callbacks.rs\"]\npub mod callbacks;",
                        &format!(
                            "pub mod callbacks {{\n{}\n}}",
                            include_str!("../../../../host/src/callbacks.rs")
                        ),
                    )
            ),
        )
        .replace(
            "include!(\"foreign.rs\");",
            include_str!("../../../../runtime/src/foreign.rs"),
        )
        .replace(
            "use foster_host::remote as remote_lifecycle;",
            &format!(
                "mod remote_lifecycle {{\n{}\n}}",
                include_str!("../../../../host/src/remote.rs")
            ),
        )
        .replace(
            "pub use foster_host as services;",
            &format!(
                "pub mod services {{\n{}\n}}",
                include_str!("../../../../host/src/lib.rs")
                    .replace("pub mod process;", "")
                    .replace("pub mod remote;", "")
                    .replace("pub mod foreign;", "")
                    .replace(
                        "mod audio;",
                        &format!(
                            "mod audio {{\n{}\n}}",
                            include_str!("../../../../host/src/audio.rs")
                        )
                    )
                    .replace(
                        "mod provider;",
                        &format!(
                            "mod provider {{\n{}\n}}",
                            include_str!("../../../../host/src/provider.rs")
                        )
                    )
                    .replace(
                        "mod readiness;",
                        &format!(
                            "mod readiness {{\n{}\n}}",
                            include_str!("../../../../host/src/readiness.rs")
                        )
                    )
            ),
        )
        .replace(
            "include!(\"host.rs\");",
            include_str!("../../../../runtime/src/host.rs"),
        )
        .replace(
            "include!(\"equality.rs\");",
            include_str!("../../../../runtime/src/equality.rs"),
        );
    let source = source.replace(
        "include!(\"version.rs\");",
        include_str!("../../../../runtime/src/version.rs"),
    );
    source + &abi::runtime_assertions()
}

// Allocation-census tests instrument a complete runtime, independently of the production cache.
#[cfg(test)]
fn entry_source(
    result: NativeType,
    accepts_arguments: bool,
    runtime_strings: &[String],
    releases_result: bool,
) -> String {
    runtime_source() + &main_source(result, accepts_arguments, runtime_strings, releases_result)
}

pub(super) fn link_executable(
    artifact: ObjectArtifact,
    output: &Path,
    options: CompileOptions,
) -> Result<(), FosterError> {
    let source = "use foster_native_runtime::*;\n".to_owned()
        + &main_source(
            artifact.result,
            artifact.accepts_arguments,
            &artifact.runtime_strings,
            artifact.releases_result,
        );
    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let library = crate::compiler::profile::measure("native.runtime_cache", || {
        runtime_cache::library(&rustc, &runtime_source(), options)
    })?;
    link_source(artifact, output, options, &source, Some(&library))
}

fn link_source(
    artifact: ObjectArtifact,
    output: &Path,
    options: CompileOptions,
    source: &str,
    library: Option<&Path>,
) -> Result<(), FosterError> {
    let output = absolute_path(output)?;
    if let Some(parent) = output.parent() {
        fs::create_dir_all(parent).map_err(|error| {
            native_error(format!(
                "cannot create output directory `{}`: {error}",
                parent.display()
            ))
        })?;
    }
    let temporary = TemporaryDirectory::create()?;
    let object = temporary.path.join(if cfg!(windows) {
        "program.obj"
    } else {
        "program.o"
    });
    let shim = temporary.path.join("entry.rs");
    fs::write(&object, artifact.bytes)
        .map_err(|error| native_error(format!("cannot write `{}`: {error}", object.display())))?;
    fs::write(&shim, source)
        .map_err(|error| native_error(format!("cannot write linker shim: {error}")))?;

    let rustc = std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into());
    let mut command = Command::new(&rustc);
    let dependency_library;
    let dependencies = if let Some(library) = library {
        library
    } else {
        dependency_library = runtime_cache::library(&rustc, &runtime_source(), options)?;
        &dependency_library
    };
    runtime_cache::link_dependencies(&mut command, dependencies)?;
    if let Some(library) = library {
        command
            .arg("--extern")
            .arg(format!("foster_native_runtime={}", library.display()));
    }
    command
        .arg("--edition=2024")
        .arg(&shim)
        .arg("-C")
        .arg(if options.optimize {
            "opt-level=2"
        } else {
            "opt-level=0"
        })
        .arg("-C")
        .arg(format!("link-arg={}", object.display()))
        .arg("-o")
        .arg(&output);
    let result = crate::compiler::profile::measure("native.linker", || command.output()).map_err(
        |error| {
            native_error(format!(
                "cannot run `{}` to link the executable: {error}",
                Path::new(&rustc).display()
            ))
        },
    )?;
    if !result.status.success() {
        let stderr = String::from_utf8_lossy(&result.stderr);
        return Err(native_error(format!(
            "native linker failed with {}{}{}",
            result.status,
            if stderr.trim().is_empty() { "" } else { ": " },
            stderr.trim()
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn managed_result_storage_callee_failure_after_construction_cleans_contents_only() {
        let program = r#"
type Child { value: Int }
impl Child { func deinit() -> () { assert(self.value == 42) } }
type Bundle { child: Child, tag: Int }
func make() -> Bundle {
    let index = 0
    while index < 1 { index = index + 1 }
    Bundle { child: Child { value: 42 }, tag: 42 }
}
func main() -> Int { let bundle = make()
bundle.tag }
"#;
        let compilation = crate::compile(program).unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let prepared = prepare_with_options(&compilation, options).unwrap();
            if optimize {
                let layouts = NativeLayouts {
                    metadata: &prepared.program.metadata,
                    logical: &prepared.layouts,
                    physical: &prepared.physical_layouts,
                };
                let fresh = prepared
                    .functions
                    .iter()
                    .filter_map(|f| {
                        super::super::result_storage::fresh(f, layouts)
                            .map(|r| (f.instance.ir_function, r))
                    })
                    .collect::<HashMap<_, _>>();
                let main = prepared
                    .functions
                    .iter()
                    .find(|f| f.ir.name == "main")
                    .unwrap();
                let placement = super::super::result_storage::Placement::analyze(main, &fresh);
                assert!(
                    placement
                        .calls
                        .values()
                        .any(|id| fresh[id].managed_contents),
                    "{}",
                    prepared.emit_ir()
                );
            }
            let artifact = prepared.compile_object(options).unwrap();
            let source = track_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("let pointer = unsafe { alloc_zeroed(layout) };", "let pointer = unsafe { alloc_zeroed(layout) }; if ARMED.swap(false, std::sync::atomic::Ordering::SeqCst) { foster_execution_failure(\"injected result failure\".into()); }")
                .replace("fn main() {", "static ARMED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);\nfn main() {")
                .replace("let value = unsafe { foster_native_entry() };", "ARMED.store(true, std::sync::atomic::Ordering::SeqCst); let value = unsafe { foster_native_entry() }; assert!(!ARMED.load(std::sync::atomic::Ordering::SeqCst));");
            let executable = temporary.path.join(format!(
                "managed-result-postconstruct-failure-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert_eq!(
                output.status.code(),
                Some(2),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(
                String::from_utf8_lossy(&output.stderr).contains("injected result failure"),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    fn managed_result_storage_reduces_allocations_and_preserves_cancellation() {
        check_placement_allocation_counts(
            include_str!("../../../../tests/fixtures/programs/native_managed_result_storage.fos"),
            14,
            7,
            "managed-result-storage",
        );
    }

    #[test]
    fn managed_result_storage_preserves_child_identity_borrows_and_escape_fallbacks() {
        check_contract_result_allocations(
            include_str!(
                "../../../../tests/fixtures/programs/native_managed_result_boundaries.fos"
            ),
            "20\n5\n4\n3\n42\n42",
            "managed-result-boundaries",
        );
    }

    #[test]
    fn managed_result_storage_preserves_string_list_and_variant_field_moves() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/native_managed_result_fields.fos"),
            "42",
            "managed-result-fields",
        );
    }

    #[test]
    fn managed_result_storage_reclaims_callee_and_caller_failures_without_freeing_slots() {
        let temporary = TemporaryDirectory::create().unwrap();
        for value in [0, 1, 42] {
            let expression = if value == 1 {
                "bundle.tag / (bundle.tag - 42)"
            } else {
                "bundle.tag"
            };
            let program = format!(
                r#"
type Child {{ value: Int }}
impl Child {{ func deinit() -> () {{ println(self.value)
assert(false, "child cleanup failed") }} }}
type Bundle {{ child: Child, tag: Int }}
func make(value: Int) -> Bundle {{
    let child = Child {{ value }}
    assert(value != 0, "before result construction")
    Bundle {{ child: move child, tag: 42 }}
}}
func main() -> Int {{ let bundle = make({value})
{expression} }}
"#
            );
            let compilation = crate::compile(&program).unwrap();
            let expected = if value == 0 {
                "before result construction"
            } else if value == 1 {
                "invalid integer division"
            } else {
                "child cleanup failed"
            };
            let vm_error = crate::vm::run(&compilation).unwrap_err().to_string();
            assert!(
                vm_error.contains(if value == 1 { "division" } else { expected }),
                "{vm_error}"
            );
            for optimize in [false, true] {
                let options = CompileOptions { optimize };
                let prepared = prepare_with_options(&compilation, options).unwrap();
                if optimize {
                    let layouts = NativeLayouts {
                        metadata: &prepared.program.metadata,
                        logical: &prepared.layouts,
                        physical: &prepared.physical_layouts,
                    };
                    let make = prepared
                        .functions
                        .iter()
                        .find(|f| f.ir.name == "make")
                        .unwrap();
                    assert!(
                        super::super::result_storage::fresh(make, layouts).is_some(),
                        "{}",
                        prepared.emit_ir()
                    );
                }
                let artifact = prepared.compile_object(options).unwrap();
                let source = track_allocations(entry_source(
                    artifact.result,
                    artifact.accepts_arguments,
                    &artifact.runtime_strings,
                    artifact.releases_result,
                ));
                let executable = temporary.path.join(format!(
                    "managed-result-failure-{value}-{optimize}{}",
                    std::env::consts::EXE_SUFFIX
                ));
                link_source(artifact, &executable, options, &source, None).unwrap();
                let output = Command::new(executable).output().unwrap();
                assert_eq!(
                    output.status.code(),
                    Some(2),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert!(
                    String::from_utf8_lossy(&output.stderr).contains(expected),
                    "{}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert_eq!(
                    String::from_utf8_lossy(&output.stdout).trim(),
                    value.to_string()
                );
            }
        }
    }

    #[test]
    fn fresh_result_storage_executes_and_reclaims_in_both_modes() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/native_result_storage.fos"),
            "42",
            "result-storage",
        );
        check_contract_result_allocations(
            include_str!(
                "../../../../tests/fixtures/programs/native_result_storage_boundaries.fos"
            ),
            "99\n42",
            "result-storage-boundaries",
        );
    }

    #[test]
    fn fresh_result_storage_eliminates_allocations_and_survives_cancellation() {
        check_stack_placement_allocations(
            include_str!("../../../../tests/fixtures/programs/native_result_storage.fos"),
            7,
            "result-storage",
        );
    }

    #[test]
    fn inline_aggregates_eliminate_allocations_and_preserve_actor_cancellation() {
        check_stack_placement_allocations(
            include_str!("../../../../tests/fixtures/programs/native_inline_aggregates.fos"),
            14,
            "inline-aggregate",
        );
    }

    #[test]
    fn inline_aggregate_boundaries_preserve_snapshots_borrows_moves_and_cleanup() {
        check_contract_result_allocations(
            include_str!(
                "../../../../tests/fixtures/programs/native_inline_aggregate_boundaries.fos"
            ),
            "99\n42",
            "inline-aggregate-boundaries",
        );
    }

    fn check_stack_placement_allocations(program: &str, allocations: usize, label: &str) {
        check_placement_allocation_counts(program, allocations, 0, label);
    }

    fn check_placement_allocation_counts(
        program: &str,
        allocations: usize,
        optimized_allocations: usize,
        label: &str,
    ) {
        let compilation = crate::compile(program).unwrap();
        assert_eq!(crate::vm::run(&compilation).unwrap().to_string(), "42");
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = track_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("let pointer = unsafe { alloc_zeroed(layout) };", "ALLOCATIONS.fetch_add(1, std::sync::atomic::Ordering::SeqCst); let pointer = unsafe { alloc_zeroed(layout) };")
                .replace("fn main() {", r#"
static ALLOCATIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn cancel() -> bool { PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= LIMIT.load(std::sync::atomic::Ordering::SeqCst) }
fn main() {
"#)
                .replace("let value = unsafe { foster_native_entry() };", &format!(r#"
let mut cancelled = 0;
let mut completed = 0;
for limit in (0..128).chain(std::iter::once(usize::MAX)) {{
    LIMIT.store(limit, std::sync::atomic::Ordering::SeqCst);
    PROBES.store(0, std::sync::atomic::Ordering::SeqCst);
    match embedded_execution(cancel, || unsafe {{ foster_native_entry() }}) {{
        Err(message) => {{ assert_eq!(message, "execution cancelled"); cancelled += 1; }}
        Ok(value) => {{ assert_eq!(value, 42); completed += 1; }}
    }}
    check_reclamation();
}}
assert!(cancelled > 2 && completed > 0);
ALLOCATIONS.store(0, std::sync::atomic::Ordering::SeqCst);
let value = unsafe {{ foster_native_entry() }};
assert_eq!(ALLOCATIONS.load(std::sync::atomic::Ordering::SeqCst), {});
check_reclamation();
ALLOCATIONS.store(0, std::sync::atomic::Ordering::SeqCst);
may::config().set_workers(1);
may::go!(|| {{
    for limit in [0, 1, 2, 3, 5, 8, 13, 21, usize::MAX] {{
        LIMIT.store(limit, std::sync::atomic::Ordering::SeqCst);
        PROBES.store(0, std::sync::atomic::Ordering::SeqCst);
        match embedded_execution(cancel, || unsafe {{ foster_native_entry() }}) {{
            Err(message) => assert_eq!(message, "execution cancelled"),
            Ok(value) => assert_eq!(value, 42),
        }}
        check_reclamation();
    }}
}}).join().unwrap();
ALLOCATIONS.store(0, std::sync::atomic::Ordering::SeqCst);
let actor = may::go!(|| {{
    let result = unsafe {{ foster_native_entry() }};
    foster_runtime_check_execution();
    result
}}).join().unwrap();
assert_eq!(actor, 42);
assert_eq!(ALLOCATIONS.load(std::sync::atomic::Ordering::SeqCst), {});
check_reclamation();
"#, if optimize { optimized_allocations } else { allocations }, if optimize { optimized_allocations } else { allocations }));
            let executable = temporary.path.join(format!(
                "{label}-cancel-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "optimized={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
        }
    }

    #[test]
    fn entry_poll_cancellation_releases_live_bindings_in_reverse_order() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/native_poll_order.fos"
        ))
        .unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = track_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("fn main() {", r#"
static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn cancel_at_loop() -> bool { PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= 1 }
fn main() {
"#)
                .replace("let value = unsafe { foster_native_entry() };", r#"
assert_eq!(embedded_execution(cancel_at_loop, || unsafe { foster_native_entry() }), Err("execution cancelled".into()));
assert_eq!(PROBES.load(std::sync::atomic::Ordering::SeqCst), 2, "cleanup must not invoke the probe");
check_reclamation();
let value = 42;
"#);
            let executable = temporary.path.join(format!(
                "entry-poll-order-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "optimized={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
                "3\n2\n1\n42\n"
            );
        }
    }

    #[test]
    fn owned_call_results_are_registered_before_cancellation_can_be_discovered() {
        let compilation = crate::compile("type Owner { value: Int, retained: String }\nfunc make() -> Owner { Owner { value: 42, retained: \"owned\" } }\nfunc main() -> Owner { make() }").unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            assert!(artifact.releases_result);
            let source = track_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("let pointer = unsafe { alloc_zeroed(layout) };", "let pointer = unsafe { alloc_zeroed(layout) }; REQUESTED.store(true, std::sync::atomic::Ordering::SeqCst);")
                .replace("fn main() {", r#"
static REQUESTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static DISCOVERED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
fn probe() -> bool {
    let requested = REQUESTED.load(std::sync::atomic::Ordering::SeqCst);
    if requested { DISCOVERED.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }
    requested
}
fn main() {
    EMBEDDING_CANCELLATION.with(|slot| slot.set(Some(probe)));
    FOSTER_CONTEXT.with(FosterContext::refresh_probe);
"#)
                .replace("check_reclamation();", "check_reclamation(); assert!(REQUESTED.load(std::sync::atomic::Ordering::SeqCst)); assert_eq!(DISCOVERED.load(std::sync::atomic::Ordering::SeqCst), 0);");
            let executable = temporary.path.join(format!(
                "owned-result-observation-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "optimized={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stdout).contains("42"));
        }
    }

    #[test]
    fn compiled_program_uses_installed_host_provider_and_preserves_cleanup() {
        let compilation = crate::compile(
            r#"
import core.result.*

import std.fs.*

import std.time.*

import std.net.tcp.*

func use_socket(socket: Connection) -> Int [consume socket] {
    assert(socket.wait_readable(0).unwrap_or(false))
    assert(socket.wait_writable(0).error?())
    1
}
func main() -> Int {
    let file = File.from("virtual-file")
    let bytes = branch file.read() { Result.Ok(value) -> value.length()
        Result.Error(_) -> -1 }
    let ready = branch tcp::connect("virtual", 1) { Result.Ok(socket) -> use_socket(move socket)
        Result.Error(_) -> -1 }
    assert(ContinuousClock.new().now().ticks() == 789, "provider monotonic clock")
    SystemClock.new().now().epoch_seconds() + bytes + ready
}
"#,
        )
        .unwrap();
        let prepared = prepare(&compilation).unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepared.compile_object(options).unwrap();
            let source = entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            );
            let source = source.replace("fn main() {", r#"
struct TestHost;
static CLOSED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
impl services::HostProvider for TestHost {
    fn filesystem(&self, request: services::FileRequest<'_>) -> std::io::Result<services::FileResponse> {
        match request {
            services::FileRequest::Read(path) => {
                assert!(path.is_absolute());
                Ok(services::FileResponse::Bytes(vec![1, 2, 3]))
            }
            _ => Err(std::io::Error::other("denied")),
        }
    }
    fn wall_now(&self) -> Result<(i64, i64), String> { Ok((38, 0)) }
    fn monotonic_nanoseconds(&self) -> Result<i64, String> { Ok(789) }
    fn network(&self, request: services::NetworkRequest<'_>) -> Result<services::NetworkResponse, String> {
        match request {
            services::NetworkRequest::Connect(_, _) => Ok(services::NetworkResponse::Handle(1)),
            services::NetworkRequest::WaitReadable(1, 0) => Ok(services::NetworkResponse::Ready(true)),
            services::NetworkRequest::CloseConnection(1) => {
                CLOSED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                Ok(services::NetworkResponse::Unit)
            }
            _ => Err("denied".into()),
        }
    }
}
fn main() {
    assert!(foster_runtime_install_host(services::HostContext::with_provider(".", std::sync::Arc::new(TestHost))).is_ok());
    assert!(foster_runtime_install_host(services::HostContext::new(".")).is_err());
"#).replace("foster_rt_v5_write_int(value);", "assert_eq!(CLOSED.load(std::sync::atomic::Ordering::SeqCst), 1); foster_rt_v5_write_int(value);");
            let source = track_allocations(source);
            let executable = temporary.path.join(format!(
                "provider-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "optimize={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
        }
    }

    use super::*;

    pub(super) fn track_allocations(source: String) -> String {
        let source = source
            .replace("fn main() {", r#"
static LIVE: std::sync::Mutex<std::collections::BTreeMap<usize, (i64, i64)>> = std::sync::Mutex::new(std::collections::BTreeMap::new());
static HOST_RESPONSES: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static LIVE_WORKERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
struct WorkerCensus;
impl Drop for WorkerCensus {
    fn drop(&mut self) { LIVE_WORKERS.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); }
}
fn check_reclamation() {
    // Test instrumentation waits for actual worker completion: owner cancellation
    // deliberately publishes futures before physical storage reclamation finishes.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while LIVE_WORKERS.load(std::sync::atomic::Ordering::SeqCst) != 0 {
        assert!(std::time::Instant::now() < deadline, "cancelled workers did not finish cleanup");
        std::thread::sleep(std::time::Duration::from_millis(1));
    }
    let live = LIVE.lock().unwrap();
    assert!(live.is_empty(), "native allocations leaked: {:?}", *live);
    assert_eq!(HOST_RESPONSES.load(std::sync::atomic::Ordering::SeqCst), 0, "host responses leaked");
}
fn main() {"#)
            .replace("let worker = may::go_with!(1024 * 1024, move || {", "LIVE_WORKERS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);\n    let worker = may::go_with!(1024 * 1024, move || {\n        let _census = WorkerCensus;")
            .replace("let pointer = unsafe { alloc_zeroed(layout) };", "let pointer = unsafe { alloc_zeroed(layout) };\n    assert!(LIVE.lock().unwrap().insert(pointer as usize, (size, align)).is_none());")
            .replace("unsafe { dealloc(pointer as *mut u8, layout) };", "assert_eq!(LIVE.lock().unwrap().remove(&pointer), Some((size, align)), \"allocation layout mismatch\");\n    unsafe { dealloc(pointer as *mut u8, layout) };")
            .replace("Box::into_raw(Box::new(response)) as usize", "{ HOST_RESPONSES.fetch_add(1, std::sync::atomic::Ordering::SeqCst); Box::into_raw(Box::new(response)) as usize }")
            .replace("unsafe { drop(Box::from_raw(response as *mut FosterHostResponse)) };", "HOST_RESPONSES.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);\n    unsafe { drop(Box::from_raw(response as *mut FosterHostResponse)) };")
            .replace("unsafe { foster_native_release_result(value); }", "unsafe { foster_native_release_result(value); }\n    check_reclamation();")
            .replace("std::process::exit(2);", "check_reclamation(); std::process::exit(2);");
        for injection in [
            "insert(pointer",
            "allocation layout mismatch",
            "fetch_add(1",
            "fetch_sub(1",
            "check_reclamation();",
        ] {
            assert!(
                source.contains(injection),
                "missing test instrumentation: {injection}"
            );
        }
        source
    }

    #[test]
    fn forwarded_contexts_follow_actor_stacks_and_isolate_failure() {
        let compilation = crate::compile(
            r#"
import core.result
import core.result.Result
func recurse(depth: &Int) -> Int {
    return 1 if depth == 0
    recurse(depth - 1) + 1
}
type Worker { value: Int }
impl Worker {
    func work() -> Int {
        let index = 0
        let total = 0
        while index < 2000 {
            total = recurse(self.value)
            index = index + 1
        }
        total
    }
    func fail() -> Int { panic("isolated actor failure") }
}
func main() -> Int {
    let good = remote Worker { value: 5 }
    let bad = remote Worker { value: 7 }
    let pending = good.work()
    let failed = bad.fail()
    branch (await failed) {
        Result.Error(_) -> ()
        Result.Ok(_) -> panic("expected actor failure")
    }
    assert((await pending).unwrap_or(0) == 6)
    assert((await good.work()).unwrap_or(0) == 6)
    42
}
"#,
        )
        .unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result)
                .replace("extern \"C\" fn foster_rt_v5_execution_state_v2() -> usize {", "extern \"C\" fn foster_rt_v5_execution_state_v2() -> usize { let pointer = FOSTER_CONTEXT.with(|c| std::ptr::from_ref(c) as usize); CONTEXTS.lock().unwrap().insert(pointer);")
                .replace("extern \"C\" fn foster_rt_v5_schedule_v1(state: usize) -> u8 {", "extern \"C\" fn foster_rt_v5_schedule_v1(state: usize) -> u8 { assert_eq!(state, FOSTER_CONTEXT.with(|c| std::ptr::from_ref(c) as usize));")
                .replace("fn main() {", "static CONTEXTS: std::sync::Mutex<std::collections::BTreeSet<usize>> = std::sync::Mutex::new(std::collections::BTreeSet::new());\nfn main() { may::config().set_workers(1); std::thread::spawn(|| { std::thread::sleep(std::time::Duration::from_secs(20)); std::process::abort(); });")
                .replace("extern \"C\" fn foster_rt_v5_failure_pending_in(state: usize) -> u8 {", "extern \"C\" fn foster_rt_v5_failure_pending_in(state: usize) -> u8 { assert_eq!(state, FOSTER_CONTEXT.with(|c| std::ptr::from_ref(c) as usize));")
                .replace("let value = unsafe { foster_native_entry() };", "let value = unsafe { foster_native_entry() }; assert!(CONTEXTS.lock().unwrap().len() >= 2);");
            let executable = temporary.path.join(format!(
                "context-actors-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "optimize={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
        }
    }

    #[test]
    fn static_recursive_calls_share_one_context_acquisition() {
        let compilation = crate::compile("func recurse(depth: &Int) -> Int { return 1 if depth == 0\nrecurse(depth - 1) + 1 }\nfunc main() -> Int { recurse(32) }").unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result)
                .replace("extern \"C\" fn foster_rt_v5_execution_state_v2() -> usize {", "extern \"C\" fn foster_rt_v5_execution_state_v2() -> usize { ACQUIRES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
                .replace("fn main() {", "static ACQUIRES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {")
                .replace("let value = unsafe { foster_native_entry() };", "ACQUIRES.store(0, std::sync::atomic::Ordering::Relaxed); let value = unsafe { foster_native_entry() }; assert_eq!(ACQUIRES.load(std::sync::atomic::Ordering::Relaxed), 1);");
            let executable = temporary.path.join(format!(
                "context-recursion-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "optimize={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "33");
        }
    }

    #[test]
    fn coalesced_polls_preserve_single_worker_fairness_and_cancellation() {
        let compilation = crate::compile("func main() -> Int { let phase = 0\nloop { phase = branch { phase == 2 -> 0\n_ -> phase + 1 } }\n42 }").unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            assert!(artifact.runtime_strings.is_empty());
            let source = runtime_source()
                .replace("fn scheduling_point(&self) {", "fn scheduling_point(&self) { STARTED.store(true, std::sync::atomic::Ordering::SeqCst); POLLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst); if self.coroutine && !self.cancellation_active.get() { INACTIVE_STARTED.store(true, std::sync::atomic::Ordering::SeqCst); if STOP_INACTIVE.load(std::sync::atomic::Ordering::SeqCst) { self.fail(\"inactive peer completed\".into()); } }")
                .replace("fn actor_budget_point(&self) {", "fn actor_budget_point(&self) { STARTED.store(true, std::sync::atomic::Ordering::SeqCst); POLLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst); INACTIVE_STARTED.store(true, std::sync::atomic::Ordering::SeqCst); if STOP_INACTIVE.load(std::sync::atomic::Ordering::SeqCst) { self.fail(\"inactive peer completed\".into()); }")
                .replace("may::coroutine::sleep(std::time::Duration::ZERO);", "YIELDS.fetch_add(1, std::sync::atomic::Ordering::SeqCst); may::coroutine::sleep(std::time::Duration::ZERO);")
                + include_str!("poll_fairness_test.rs");
            let executable = temporary.path.join(format!(
                "poll-fairness-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "optimize={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                "generated polls remain fair and cancellable"
            );
        }
    }

    #[test]
    fn scalar_branch_regions_reduce_dynamic_polls() {
        let source = include_str!("../../../../benchmarks/native_runtime/branch_counter.fos")
            .replace("100000", "1000");
        let compilation = crate::compile(&source).unwrap();
        let expected = crate::vm::run(&compilation).unwrap().to_string();
        let temporary = TemporaryDirectory::create().unwrap();
        let mut counts = Vec::new();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result)
                .replace("fn scheduling_point(&self) {", "fn scheduling_point(&self) { POLLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
                // Count logical polls through the slow path, rather than only
                // the subset needing runtime handling in ordinary execution.
                .replace("fn main() {", "static POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() { EMBEDDING_CANCELLATION.with(|s| s.set(Some(|| false))); FOSTER_CONTEXT.with(FosterContext::refresh_probe);")
                .replace("let value = unsafe { foster_native_entry() };", "POLLS.store(0, std::sync::atomic::Ordering::Relaxed); let value = unsafe { foster_native_entry() }; eprintln!(\"POLLS {}\", POLLS.load(std::sync::atomic::Ordering::Relaxed));");
            let executable = temporary.path.join(format!(
                "poll-count-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
            let stderr = String::from_utf8_lossy(&output.stderr);
            let count: usize = stderr
                .lines()
                .find_map(|l| l.strip_prefix("POLLS "))
                .unwrap()
                .parse()
                .unwrap();
            counts.push(count);
        }
        assert!(
            counts[1] >= 1000,
            "every loop iteration must still poll: {counts:?}"
        );
        assert!(
            counts[1] * 2 < counts[0],
            "expected substantial branch-poll reduction: {counts:?}"
        );
    }

    #[test]
    fn loop_polls_acquire_the_context_once_per_invocation() {
        let compilation = crate::compile("func main() -> Int { let index = 0\nlet total = 0\nwhile index < 1000 { total = total + index\nindex = index + 1 }\ntotal }").unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result)
                .replace("extern \"C\" fn foster_rt_v5_execution_state_v2() -> usize {", "extern \"C\" fn foster_rt_v5_execution_state_v2() -> usize { ACQUIRES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
                .replace("fn scheduling_point(&self) {", "fn scheduling_point(&self) { POLLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
                .replace("extern \"C\" fn foster_rt_v5_cancellation_point() -> u8 {", "extern \"C\" fn foster_rt_v5_cancellation_point() -> u8 { DIRECT_POLLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
                .replace("fn main() {", "static ACQUIRES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nstatic POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nstatic DIRECT_POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() { EMBEDDING_CANCELLATION.with(|s| s.set(Some(|| false))); FOSTER_CONTEXT.with(FosterContext::refresh_probe);")
                .replace("let value = unsafe { foster_native_entry() };", "ACQUIRES.store(0, std::sync::atomic::Ordering::Relaxed); POLLS.store(0, std::sync::atomic::Ordering::Relaxed); DIRECT_POLLS.store(0, std::sync::atomic::Ordering::Relaxed); let value = unsafe { foster_native_entry() }; assert_eq!(ACQUIRES.load(std::sync::atomic::Ordering::Relaxed), 1); assert_eq!(DIRECT_POLLS.load(std::sync::atomic::Ordering::Relaxed), 0); assert!(POLLS.load(std::sync::atomic::Ordering::Relaxed) >= 1000);");
            let executable = temporary.path.join(format!(
                "context-once-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "optimize={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "499500");
        }
    }

    #[test]
    fn cancellation_polls_reuse_failure_status_and_release_live_frames() {
        // Keep a managed owner live: plain scalar records are deliberately
        // removed across this loop by scalar replacement.
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/native_poll_cleanup.fos"
        ))
        .unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let prepared = prepare_with_options(&compilation, options).unwrap();
            let artifact = prepared.compile_object(options).unwrap();
            let source = track_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ));
            let source = source
                .replace("fn main() {", "fn main() { EMBEDDING_CANCELLATION.with(|s| s.set(Some(|| false))); FOSTER_CONTEXT.with(FosterContext::refresh_probe);")
                .replace("fn pending(&self) -> u8 {",
                    "fn pending(&self) -> u8 { QUERIES.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
                .replace("fn scheduling_point(&self) {", r#"
fn scheduling_point(&self) {
    let poll = POLLS.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
    if poll == 20 && std::env::var_os("FOSTER_TEST_POLL_FAILURE").is_some() {
        assert!(!LIVE.lock().unwrap().is_empty(), "expected a live record at failure");
        foster_execution_failure("injected poll failure".into());
    }
"#)
                .replace("let value = unsafe { foster_native_entry() };", r#"
QUERIES.store(0, std::sync::atomic::Ordering::Relaxed);
POLLS.store(0, std::sync::atomic::Ordering::Relaxed);
let value = unsafe { foster_native_entry() };
let polls = POLLS.load(std::sync::atomic::Ordering::Relaxed);
assert!(polls >= 20);
let queries = QUERIES.load(std::sync::atomic::Ordering::Relaxed);
// Body failures are observed directly; only boundary adapters may query Rust.
assert!(queries <= 2,
    "scheduling must not query failure: {queries} queries, {polls} service calls");
check_reclamation();
"#);
            let source = format!(
                "{source}\nstatic QUERIES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nstatic POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\n"
            );
            let executable = temporary.path.join(format!(
                "poll-status-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            for fail in [false, true] {
                let mut command = Command::new(&executable);
                if fail {
                    command.env("FOSTER_TEST_POLL_FAILURE", "1");
                }
                let output = command.output().unwrap();
                let stderr = String::from_utf8_lossy(&output.stderr);
                assert_eq!(
                    output.status.code(),
                    Some(if fail { 2 } else { 0 }),
                    "{stderr}"
                );
                if fail {
                    assert!(stderr.contains("injected poll failure"), "{stderr}");
                    assert!(output.stdout.is_empty());
                } else {
                    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "5000050000");
                }
            }
        }
    }

    fn check_contract_result_allocations(source: &str, expected: &str, label: &str) {
        let compilation = crate::compile(source).unwrap();
        check_compilation_allocations(&compilation, expected, label);
    }

    #[test]
    fn uniqueness_preserves_moves_borrowed_mutation_and_destructor_order() {
        let source = include_str!("../../../../tests/fixtures/programs/native_uniqueness.fos");
        let compilation = crate::compile(source).unwrap();
        for optimize in [false, true] {
            assert_eq!(
                vm::run_with_options(&compilation, vm::CompileOptions { optimize }).unwrap(),
                vm::Value::Integer(42)
            );
        }
        check_compilation_allocations(&compilation, "borrowed\nreturned\nmoved\n42", "uniqueness");
    }

    #[test]
    fn uniqueness_preserves_failure_and_cancellation_cleanup() {
        let program = r#"
type Item { value: Int, text: String }
impl Item { func deinit() -> () { assert(self.value >= 0) } }
func main() -> Int {
    let index = 0
    while index < 4 {
        let item = Item { value: 20, text: "owned" }
        item.value = 21
        let next = move item
        next.value = 42
        assert(true)
        index = index + 1
    }
    42
}
"#;
        let temporary = TemporaryDirectory::create().unwrap();
        for fail in [false, true] {
            let program = program.replace(
                "assert(true)",
                if fail {
                    "assert(false)"
                } else {
                    "assert(true)"
                },
            );
            let compilation = crate::compile(&program).unwrap();
            for optimize in [false, true] {
                let options = CompileOptions { optimize };
                let artifact = prepare_with_options(&compilation, options)
                    .unwrap()
                    .compile_object(options)
                    .unwrap();
                let source = track_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                    .replace("fn main() {", "static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nstatic LIMIT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn cancel() -> bool { PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst) >= LIMIT.load(std::sync::atomic::Ordering::SeqCst) }\nfn main() {")
                    .replace("let value = unsafe { foster_native_entry() };", &format!(r#"
let outcome = embedded_execution(|| false, || unsafe {{ foster_native_entry() }});
if {fail} {{ assert!(outcome.unwrap_err().contains("assertion")); }} else {{ assert_eq!(outcome, Ok(42)); }}
check_reclamation();
if !{fail} {{
    let mut cancelled = 0;
    for limit in (0..32).chain(std::iter::once(usize::MAX)) {{
        PROBES.store(0, std::sync::atomic::Ordering::SeqCst);
        LIMIT.store(limit, std::sync::atomic::Ordering::SeqCst);
        match embedded_execution(cancel, || unsafe {{ foster_native_entry() }}) {{
            Ok(value) => assert_eq!(value, 42),
            Err(message) => {{ assert_eq!(message, "execution cancelled"); cancelled += 1; }}
        }}
        check_reclamation();
    }}
    assert!(cancelled > 2);
}}
let value = 42;
"#));
                let executable = temporary.path.join(format!(
                    "uniqueness-cleanup-{fail}-{optimize}{}",
                    std::env::consts::EXE_SUFFIX
                ));
                link_source(artifact, &executable, options, &source, None).unwrap();
                let output = Command::new(executable).output().unwrap();
                assert!(
                    output.status.success(),
                    "fail={fail} optimize={optimize}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
            }
        }
    }

    #[test]
    fn inlined_borrowed_methods_preserve_native_storage_and_cleanup() {
        check_contract_result_allocations(
            r#"
type Item { value: Int, text: String }
impl Item { func scaled(scale: Int) -> Int { self.value * scale } }
func borrowed(item: &Item) -> Int { item.scaled(2) }
func main() -> Int {
    let item = Item { value: 20, text: "retained allocation" }
    assert(borrowed(item) == 40)
    item.value = 21
    item.scaled(2)
}
"#,
            "42",
            "inlined-borrowed-methods",
        );
    }

    #[test]
    fn scalar_replacement_removes_allocations_and_preserves_destructors() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/scalar_replacement.fos"
        ))
        .unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let expected_allocations = if optimize { 0 } else { 10 };
            let source = track_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("fn main() {", "static ALLOCATIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {")
                .replace("let pointer = unsafe { alloc_zeroed(layout) };", "let pointer = unsafe { alloc_zeroed(layout) }; ALLOCATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
                .replace("let value = unsafe { foster_native_entry() };", &format!("ALLOCATIONS.store(0, std::sync::atomic::Ordering::Relaxed); let value = unsafe {{ foster_native_entry() }}; assert_eq!(ALLOCATIONS.load(std::sync::atomic::Ordering::Relaxed), {expected_allocations}); check_reclamation();"));
            let executable = temporary.path.join(format!(
                "scalar-replacement-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
        }
        check_contract_result_allocations(
            "import core.string\ntype Item { value: Int }\nimpl Item { func deinit() -> () { println(\"drop plain\") } }\nfunc main() -> Int { let item = Item { value: 42 }\nitem.value }",
            "drop plain\n42",
            "scalar-replacement-destructor",
        );
    }

    #[test]
    fn cfg_scalar_replacement_removes_allocations_on_branches_and_backedges() {
        for (name, source, expected, unoptimized_allocations) in [
            (
                "branch",
                include_str!("../../../../benchmarks/native_runtime/record_cfg_branch.fos"),
                "70",
                10,
            ),
            (
                "loop",
                include_str!("../../../../benchmarks/native_runtime/record_cfg_loop.fos"),
                "85",
                10,
            ),
            (
                "merge",
                include_str!("../../../../benchmarks/native_runtime/record_cfg_merge.fos"),
                "70",
                10,
            ),
            (
                "swap",
                "type Pair { left: Int, right: Int }\nfunc main() -> Int { let a = Pair { left: 0, right: 1 }\nlet b = Pair { left: 40, right: 2 }\nlet i = 0\nwhile i < 3 { let temp = move a\na = move b\nb = move temp\ni = i + 1 }\na.left + a.right }",
                "42",
                2,
            ),
        ] {
            let compilation =
                crate::compile(&source.replace("index < 100000", "index < 10")).unwrap();
            let temporary = TemporaryDirectory::create().unwrap();
            for optimize in [false, true] {
                let options = CompileOptions { optimize };
                let artifact = prepare_with_options(&compilation, options)
                    .unwrap()
                    .compile_object(options)
                    .unwrap();
                let expected_allocations = if optimize { 0 } else { unoptimized_allocations };
                let source = track_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                    .replace("fn main() {", "static ALLOCATIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nfn main() {")
                    .replace("let pointer = unsafe { alloc_zeroed(layout) };", "let pointer = unsafe { alloc_zeroed(layout) }; ALLOCATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);")
                    .replace("let value = unsafe { foster_native_entry() };", &format!("ALLOCATIONS.store(0, std::sync::atomic::Ordering::Relaxed); let value = unsafe {{ foster_native_entry() }}; assert_eq!(ALLOCATIONS.load(std::sync::atomic::Ordering::Relaxed), {expected_allocations}); check_reclamation();"));
                let executable = temporary.path.join(format!(
                    "cfg-{name}-{optimize}{}",
                    std::env::consts::EXE_SUFFIX
                ));
                link_source(artifact, &executable, options, &source, None).unwrap();
                let output = Command::new(executable).output().unwrap();
                assert!(
                    output.status.success(),
                    "{name}/{optimize}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
            }
        }
    }

    #[test]
    fn scalar_replacement_failure_releases_retained_owners() {
        let compilation = crate::compile("type Keep { text: String }\ntype Pair { value: Int }\nfunc main() -> Int { let keep = Keep { text: \"live owner\" }\nlet pair = Pair { value: 1 }\nlet i = 0\nwhile i < 2 { pair.value = pair.value + 1\ni = i + 1 }\nkeep.text.length() + pair.value / 0 }").unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = track_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ));
            let executable = temporary.path.join(format!(
                "scalar-replacement-failure-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert_eq!(
                output.status.code(),
                Some(2),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stderr).contains("invalid integer division"));
        }
    }

    pub(super) fn check_compilation_allocations(
        compilation: &Compilation,
        expected: &str,
        label: &str,
    ) {
        let prepared = prepare(compilation).unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepared.compile_object(options).unwrap();
            let source = track_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ))
            .replace(
                "foster_runtime_check_execution();",
                "foster_runtime_check_execution(); check_reclamation();",
            );
            let executable = temporary.path.join(format!(
                "{label}-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "optimize={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), expected);
        }
    }

    #[test]
    fn contract_view_arguments_keep_fieldless_item_storage() {
        let compilation = foster_compiler_core::check_package(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/fixtures/contract_visibility"),
        )
        .unwrap();
        check_compilation_allocations(&compilation, "42", "contract-view-arguments");
    }

    #[test]
    fn contract_view_arguments_keep_wider_items_and_cleanup() {
        let source =
            include_str!("../../../../tests/fixtures/programs/native_contract_arguments.fos");
        let compilation = crate::compile(source).unwrap();
        for optimize in [false, true] {
            assert_eq!(
                vm::run_with_options(&compilation, vm::CompileOptions { optimize }).unwrap(),
                vm::Value::Integer(42)
            );
        }
        check_compilation_allocations(
            &compilation,
            "consumed\nfields\noriginal\n42",
            "contract-view-wider-arguments",
        );
    }

    #[test]
    fn contract_view_arguments_keep_callable_item_storage() {
        check_contract_result_allocations(
            r#"
interface View { func value() -> Int [read self] }
type Item implements View { pub extra: String, pub value: Int }
impl Item { func value() -> Int { self.value }
func deinit() -> () { println(self.extra) } }
func inspect(item: &View) -> Int { item.value() }
func main() -> Int {
    let callback = inspect
    callback(Item { extra: "original", value: 42 })
}
"#,
            "original\n42",
            "contract-view-callable-arguments",
        );
    }

    #[test]
    fn sequence_collection_contract_results_release_native_allocations() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/sequence_collections.fos"),
            "42",
            "collections",
        );
    }

    #[test]
    fn symbol_reborrows_preserve_storage_and_release_native_allocations() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/symbol_reborrows.fos"),
            "42",
            "symbol-reborrows",
        );
    }

    #[test]
    fn owned_contract_results_release_native_allocations() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/contract_owned_results.fos"),
            "viewed\ndrop wide\nreturned\ndrop pair\ndrop envelope\ndrop envelope\n42",
            "owned-contracts",
        );
    }

    #[test]
    fn contract_cleanup_obligations_preserve_native_allocations() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/contract_cleanup_obligations.fos"),
            "original\n42",
            "contract-cleanup-obligations",
        );
    }

    #[test]
    fn contract_method_dispatch_preserves_the_original_item_and_allocations() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/contract_method_dispatch.fos"),
            "42",
            "contract-method-dispatch",
        );
    }

    #[test]
    fn contract_method_effects_preserve_receiver_storage_and_cleanup() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/contract_method_effects.fos"),
            "original\nreplacement\n42",
            "contract-method-effects",
        );
    }

    #[test]
    fn uniform_cleanup_transfers_children_and_releases_remaining_fields() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/uniform_cleanup.fos"),
            "42",
            "uniform-cleanup",
        );
    }

    #[test]
    fn pruned_contract_branches_preserve_items_references_and_cleanup() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/constant_contract_branches.fos"),
            "42",
            "pruned-contracts",
        );
    }

    #[test]
    fn nested_contract_patterns_release_partial_bindings() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/native_pattern_ownership.fos"),
            "payload\ndrop wide\n42",
            "pattern-ownership",
        );
    }

    #[test]
    fn receiver_replacement_keeps_loaded_snapshots_borrowed() {
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/contract_reference_parameters.fos"),
            "42",
            "replacement-ownership",
        );
        check_contract_result_allocations(
            include_str!(
                "../../../../tests/fixtures/programs/native_reference_replacement_cleanup.fos"
            ),
            "1\n42\n42",
            "replacement-destructor",
        );
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/native_dispatch_ownership.fos"),
            "42",
            "dispatch-ownership",
        );
        check_contract_result_allocations(
            include_str!("../../../../tests/fixtures/programs/branch_coverage.fos"),
            "42",
            "local-replacement-ownership",
        );
    }

    #[test]
    fn prepared_returns_are_released_when_local_cleanup_fails() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/native_return_cleanup.fos"
        ))
        .unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = track_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ));
            let executable = temporary.path.join(format!(
                "return-cleanup-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert_eq!(
                output.status.code(),
                Some(2),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert!(String::from_utf8_lossy(&output.stderr).contains("local cleanup failed"));
        }
    }

    #[test]
    fn failed_caller_replacement_preserves_the_transferred_owner() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/native_reference_replacement_failure.fos"
        ))
        .unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepare_with_options(&compilation, options)
                .unwrap()
                .compile_object(options)
                .unwrap();
            let source = track_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ));
            let executable = temporary.path.join(format!(
                "replace-failure-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert_eq!(
                output.status.code(),
                Some(2),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "1\n7\n42");
            assert!(String::from_utf8_lossy(&output.stderr).contains("replacement cleanup failed"));
        }
    }

    #[test]
    fn mixed_interface_joins_preserve_dispatch_and_release_native_allocations() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/interface_join.fos"
        ))
        .unwrap();
        assert_eq!(
            crate::vm::run(&compilation).unwrap(),
            crate::vm::Value::Integer(42)
        );
        let prepared = prepare(&compilation).unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepared.compile_object(options).unwrap();
            let source = track_allocations(entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            ))
            .replace(
                "foster_runtime_check_execution();",
                "foster_runtime_check_execution(); check_reclamation();",
            );
            let executable = temporary.path.join(format!(
                "interface-join-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "optimize={optimize}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
        }
    }

    #[test]
    fn failures_release_native_frames_and_transferred_arguments() {
        let compilation = crate::compile(
            r#"
import core.string.*

import core.result.*

import core.list.*

import std.process.*

import std.path.*

import std.iter.*

import core.copy.Copy
pub type Box { text: String }
impl Box implements Copy { pub func copy() -> Self { Box { text: self.text.copy() } } }
func crash(kind: &String, text: &String) -> String {
    let keep = [Box { text: text + "nested" }]
    branch kind {
        "bounds" -> keep[9].text
        "arithmetic" -> keep[text.length() / 0].text
        "host" -> path::join(text, "child")
        _ -> {
            assert(false, text)
            keep[0].text
        }
    }
}
func reference(box: &Box, kind: &String) -> String {
    crash(kind, box.text)
}
func nested(items: &List<Box>, text: &String) -> String [reshape items] {
    items[0].text = text + "replacement"
    crash("assert", text)
}
func combine(box: &Box, text: &String) -> String { box.text + text }
func boxed(box: Box) -> Result<Box, String> { Result.Ok(box) }
func invoke(action: &func() -> String) -> String { action() }
func discard(text: &String, box: Box) -> String [consume box] { "discarded" }
func recursive(text: &String, depth: &Int) -> String {
    let held = Box { text: text + "recursive" }
    return crash("assert", held.text) if depth == 0
    recursive(held.text, depth - 1)
}
func fail(kind: &String, borrowed: &String, owned: Box) -> String [consume owned, suspend] {
    let local = [owned, Box { text: borrowed + "local" }]
    branch kind {
        "closure" -> {
            let captured = borrowed + "capture"
            let action = [move captured] () -> crash("assert", captured)
            invoke(action)
        }
        "refclosure" -> {
            let held = Box { text: borrowed + "reference capture" }
            let action = [& held] () -> crash("assert", held.text)
            action()
            "unreachable"
        }
        "update" -> {
            let saved = local[0].copy()
            local[0] = Box { text: borrowed + "changed" }
            assert(saved.text != local[0].text)
            crash(kind, local[0].text)
        }
        "nested-reference" -> {
            let snapshot = local.copy_iterator()
            let outcome_text = nested(& local, borrowed)
            snapshot.next()
            outcome_text
        }
        "reference" -> reference(& (Box { text: borrowed + "temporary" }), kind)
        "pending" -> {
            let peer = remote Worker { text: borrowed + "peer" }
            let pending = peer.echo(borrowed + "pending result")
            let value = crash(kind, borrowed)
            (await pending).unwrap_or(move value)
        }
        "partial" -> combine(Box { text: borrowed + "first argument" }, crash(kind, borrowed))
        "recursive" -> recursive(borrowed, 4)
        "match" -> {
            let outcome = boxed(local[0].copy())
            branch outcome {
                Result.Ok(box) -> crash(kind, box.text)
                Result.Error(message) -> message
            }
        }
        _ -> crash(kind, local[1].text)
    }
}
type Worker { text: String }
impl Worker {
    func fail(kind: &String, owned: Box) -> String [read self.text, consume owned, suspend] {
        fail(kind, self.text, move owned)
    }
    func echo(text: String) -> String [consume text] { text }
}
func main(args: &Arguments) -> String {
    let kind = args.values[1].copy()
    let text = "live caller"
    assert(discard(text, Box { text: "unused parameter" }) == "discarded")
    return fail(kind, text, Box { text: "owned argument" }) if args.values[0].copy() == "main"
    let index = 0
    loop {
        break if index == 8
        let worker = remote Worker { text: text + "receiver" }
        let failed = worker.fail(kind, Box { text: "remote argument" })
        let queued = worker.echo("queued argument")
        assert((await failed).error?())
        assert((await queued).error?())
        assert((await worker.echo("rejected argument")).error?())
        index = index + 1
    }
    text
}
"#,
        )
        .unwrap();
        let prepared = prepare(&compilation).unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepared.compile_object(options).unwrap();
            assert!(artifact.releases_result);
            let source = track_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("fn foster_host_response(response: FosterHostResponse) -> usize {", "fn foster_host_response(mut response: FosterHostResponse) -> usize {\n    if std::env::var_os(\"FOSTER_TEST_HOST_FAILURE\").is_some() { response.ok = false; response.error_message = \"injected host failure\".into(); }");
            assert!(source.contains("injected host failure"));
            let executable = temporary.path.join(format!(
                "failure-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let vm_program =
                vm::compile_with_options(&compilation, vm::CompileOptions { optimize }).unwrap();
            vm::verify(&vm_program).unwrap();
            for mode in ["main", "remote"] {
                for kind in [
                    "assert",
                    "bounds",
                    "arithmetic",
                    "closure",
                    "refclosure",
                    "update",
                    "reference",
                    "nested-reference",
                    "pending",
                    "partial",
                    "recursive",
                    "match",
                    "host",
                ] {
                    let expected = match kind {
                        "bounds" => "index",
                        "arithmetic" => "division",
                        "host" => "injected host failure",
                        "match" => "assertion failed: owned argument",
                        _ => "assertion failed: live caller",
                    };
                    if kind != "host" {
                        let arguments =
                            crate::entry::CommandArguments::new("cleanup", [mode, kind]);
                        let outcome = vm_program.clone().into_verified().and_then(|program| {
                            vm::Machine::new(&program).run_main_with_arguments(&arguments)
                        });
                        if mode == "main" {
                            let error = outcome.unwrap_err();
                            assert!(
                                error.to_string().contains(expected),
                                "VM {kind}, optimize={optimize}: {error}"
                            );
                        } else {
                            assert_eq!(
                                outcome.unwrap().to_string(),
                                "live caller",
                                "VM {kind}, optimize={optimize}"
                            );
                        }
                    }
                    let mut command = Command::new(&executable);
                    command.args([mode, kind]);
                    if kind == "host" {
                        command.env("FOSTER_TEST_HOST_FAILURE", "1");
                    }
                    let output = command.output().unwrap();
                    assert_eq!(
                        output.status.code(),
                        Some(if mode == "main" { 2 } else { 0 }),
                        "{mode}/{kind}, optimize={optimize}: {}",
                        String::from_utf8_lossy(&output.stderr)
                    );
                    if mode == "remote" {
                        assert_eq!(
                            String::from_utf8_lossy(&output.stdout).trim(),
                            "live caller"
                        );
                    } else {
                        assert!(output.stdout.is_empty());
                        let stderr = String::from_utf8_lossy(&output.stderr);
                        assert!(stderr.contains(expected), "{mode}/{kind}: {stderr}");
                    }
                }
            }
        }
    }

    #[test]
    fn remote_owner_shutdown_stops_running_work_and_reclaims_queued_messages() {
        let compilation = crate::compile("func main() -> Int { 0 }").unwrap();
        let prepared = prepare(&compilation).unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        let source = runtime_source()
            + r#"
static STARTED: (Mutex<bool>, std::sync::Condvar) = (Mutex::new(false), std::sync::Condvar::new());
static RELEASED: (Mutex<bool>, std::sync::Condvar) = (Mutex::new(false), std::sync::Condvar::new());
static QUEUED_CLEANUP: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

unsafe extern "C" fn release_state(_: usize) -> u8 {
    *RELEASED.0.lock().unwrap() = true;
    RELEASED.1.notify_all();
    0
}
unsafe extern "C" fn request(_: u64, arguments: usize, execute: u8) -> u64 {
    if execute == 0 {
        QUEUED_CLEANUP.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        return 0;
    }
    let kind = unsafe { *(arguments as *const u64) };
    if kind == 0 { return 7; }
    assert_eq!(kind, 1, "queued work ran after shutdown");
    *STARTED.0.lock().unwrap() = true;
    STARTED.1.notify_all();
    while foster_rt_v5_cancellation_point() == 0 {}
    0
}
fn wait(signal: &(Mutex<bool>, std::sync::Condvar)) {
    let (ready, timed) = signal.1.wait_timeout_while(signal.0.lock().unwrap(), std::time::Duration::from_secs(5), |ready| !*ready).unwrap();
    assert!(*ready && !timed.timed_out(), "worker failed to reach a cancellation boundary");
}
fn main() {
    foster_runtime_initialize(&[]);
    let remote = foster_rt_v5_remote_spawn(0, release_state as *const () as usize, 0);
    let invoke = |kind: u64, blocking| foster_rt_v5_remote_call(remote, request as *const () as usize, &kind as *const u64 as usize, 1, blocking, 0);
    let completed = invoke(0, 1);
    let running = invoke(1, 0);
    wait(&STARTED);
    let queued = invoke(2, 0);
    let discarded = invoke(3, 0);
    foster_rt_v5_future_release(discarded);
    foster_rt_v5_remote_release(remote);
    for future in [running, queued] {
        foster_rt_v5_future_await(future);
        assert_eq!(foster_rt_v5_future_error(future), 1);
        foster_rt_v5_future_release(future);
    }
    assert_eq!(foster_rt_v5_future_await(completed), 7);
    assert_eq!(foster_rt_v5_future_error(completed), 0);
    foster_rt_v5_future_release(completed);
    wait(&RELEASED);
    assert_eq!(QUEUED_CLEANUP.load(std::sync::atomic::Ordering::SeqCst), 2);
}
"#;
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepared.compile_object(options).unwrap();
            let executable = temporary.path.join(format!(
                "shutdown-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    #[test]
    fn virtual_threads_share_one_worker_and_suspend_native_stacks() {
        let compilation = crate::compile(include_str!(
            "../../../../tests/fixtures/programs/native_virtual_threads.fos"
        ))
        .unwrap();
        let prepared = prepare(&compilation).unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepared.compile_object(options).unwrap();
            let constants = artifact
                .runtime_strings
                .iter()
                .map(|value| format!("{value:?}"))
                .collect::<Vec<_>>()
                .join(", ");
            let source = runtime_source()
                + &include_str!("virtual_threads_test.rs").replace(
                    "foster_runtime_initialize(&[]);",
                    &format!("foster_runtime_initialize(&[{constants}]);"),
                );
            let executable = temporary.path.join(format!(
                "virtual-threads-{optimize}{}",
                std::env::consts::EXE_SUFFIX
            ));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&output.stdout).trim(),
                "virtual threads passed"
            );
        }
    }

    #[test]
    fn managed_text_and_arguments_release_all_native_allocations() {
        let compilation = crate::compile(
            r#"
import core.string.*

import core.option.*

import core.result.*

import core.list.*

import core.byte.*

import core.bytes.*

import std.process.*

import std.iter.*

type Box { text: String }
impl Box { func deinit() -> () { assert(self.text.length() >= 0, "nonnegative length in destructor") } }
type Token { symbol: Symbol }
type Echo { text: String }
func identity(text: &String) -> String { String.from_utf8(text.bytes()).unwrap_or("invalid") }
impl Echo {
    func read() -> String { identity(self.text) }
}
func main(args: &Arguments) -> String {
    return "" if args.values.empty?()
    assert(String.from_utf8(Bytes.from([Byte.unchecked(255)])).error?())
    let tokens = [Token { symbol: :ready }]
    assert(tokens[0].symbol == :ready, "symbol read")
    let text = args.values[0].copy()
    let box = Box { text: identity(text) }
    let cursor = [Box { text: identity(text) }, Box { text: "unvisited" }].into_iterator()
    branch cursor.next() {
        Option.Some(value) -> { assert(value.text == text, "list cursor text") }
        Option.None -> { assert(false) }
    }
    let letters = (text + "λ🙂").iterator()
    assert(letters.next() == Option.Some("λ"), "grapheme cursor text")
    let octets = (text + "λ").bytes().iterator()
    assert(octets.next() == Option.Some(Byte.unchecked(206)), "byte cursor text")
    let worker = remote Echo { text: identity(text) }
    let index = 0
    loop {
        break if index == 32
        let pending = worker.read()
        let text_copy = box.text + "🙂"
        let encoded = text_copy.bytes()
        assert(String.from_utf8(move encoded).unwrap_or("invalid") == text_copy, "UTF-8 round trip")
        let captured = [move text_copy] () -> text_copy
        assert(captured() == text + "🙂", "captured text")
        assert((await pending).unwrap_or("") == text, "remote text")
        index = index + 1
    }
    branch box.text {
        "λ" -> identity(box.text)
        "" -> identity(box.text)
        _ -> "wrong argument"
    }
}
"#,
        )
        .unwrap();
        let prepared = prepare(&compilation).unwrap();
        let temporary = TemporaryDirectory::create().unwrap();
        for optimize in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepared.compile_object(options).unwrap();
            assert!(artifact.releases_result);
            let source = entry_source(
                artifact.result,
                artifact.accepts_arguments,
                &artifact.runtime_strings,
                artifact.releases_result,
            );
            let source = track_allocations(source);
            let executable = temporary
                .path
                .join(format!("text-{optimize}{}", std::env::consts::EXE_SUFFIX));
            link_source(artifact, &executable, options, &source, None).unwrap();
            for argument in [None, Some(""), Some("λ")] {
                let output = Command::new(&executable).args(argument).output().unwrap();
                assert!(
                    output.status.success(),
                    "optimize={optimize}, argument={argument:?}: {}",
                    String::from_utf8_lossy(&output.stderr)
                );
                assert_eq!(
                    String::from_utf8_lossy(&output.stdout).trim(),
                    argument.unwrap_or("")
                );
            }
        }
    }
}

#[cfg(test)]
#[path = "scope_arenas_test.rs"]
mod scope_arenas_test;

#[cfg(test)]
#[path = "loop_cleanup_test.rs"]
mod loop_cleanup_test;

#[cfg(test)]
#[path = "byte_span_test.rs"]
mod byte_span_test;

#[cfg(test)]
#[path = "callable_specialization_test.rs"]
mod callable_specialization_test;

#[cfg(test)]
#[path = "borrowed_callable_test.rs"]
mod borrowed_callable_test;

#[cfg(test)]
#[path = "call_regions_test.rs"]
mod call_regions_test;

#[cfg(test)]
#[path = "bulk_copy_test.rs"]
mod bulk_copy_test;

#[cfg(test)]
#[path = "references_test.rs"]
mod references_test;

#[cfg(test)]
#[path = "collection_shape_test.rs"]
mod collection_shape_test;

#[cfg(test)]
#[path = "owned_forwarding_test.rs"]
mod owned_forwarding_test;

#[cfg(test)]
#[path = "unique_callees_test.rs"]
mod unique_callees_test;

#[cfg(test)]
#[path = "index_ranges_test.rs"]
mod index_ranges_test;

#[cfg(test)]
#[path = "borrowed_callees_test.rs"]
mod borrowed_callees_test;

#[cfg(test)]
#[path = "quotient_products_runtime_test.rs"]
mod quotient_products_runtime_test;

#[cfg(test)]
#[path = "record_promotion_runtime_test.rs"]
mod record_promotion_runtime_test;
