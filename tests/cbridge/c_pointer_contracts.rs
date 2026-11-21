use foster::foreign::Manifest;

#[test]
fn status_constructor_contracts_require_output_success_and_cleanup_rules() {
    let original: serde_json::Value = serde_json::from_str(include_str!(
        "../fixtures/c_bridge/status_constructors.json"
    ))
    .unwrap();
    Manifest::parse(&original.to_string()).unwrap();
    for mutation in [
        "unlisted_destroy",
        "no_contract",
        "no_output",
        "two_outputs",
        "wrong_kind",
        "no_success",
        "no_cleanup",
        "unknown_cleanup",
        "float_status",
        "integer_bool",
        "bool_integer",
        "overflow",
        "negative_unsigned",
        "not_constructor",
        "native_result",
        "nested_output",
        "consume",
        "project",
    ] {
        let mut manifest = original.clone();
        let operation = &mut manifest["operations"][0];
        match mutation {
            "unlisted_destroy" => operation["destroy"] = serde_json::json!("status_alias_destroy"),
            "no_contract" => {
                operation.as_object_mut().unwrap().remove("constructor");
            }
            "no_output" => operation["parameters"][1] = serde_json::json!("i32"),
            "two_outputs" => {
                operation["parameters"][2] = serde_json::json!({"out_resource":"StatusOwner"})
            }
            "wrong_kind" => {
                operation["parameters"][1]["out_resource"] = serde_json::json!("StatusValue")
            }
            "no_success" => {
                operation["constructor"]
                    .as_object_mut()
                    .unwrap()
                    .remove("success");
            }
            "no_cleanup" => {
                operation["constructor"]
                    .as_object_mut()
                    .unwrap()
                    .remove("failure");
            }
            "unknown_cleanup" => operation["constructor"]["failure"] = serde_json::json!("guess"),
            "float_status" => operation["constructor"]["status"] = serde_json::json!("f32"),
            "integer_bool" => operation["constructor"]["status"] = serde_json::json!("bool"),
            "bool_integer" => operation["constructor"]["success"] = serde_json::json!(true),
            "overflow" => operation["constructor"]["success"] = serde_json::json!(2147483648i64),
            "negative_unsigned" => {
                operation["constructor"]["status"] = serde_json::json!("u32");
                operation["constructor"]["success"] = serde_json::json!(-1);
            }
            "not_constructor" => {
                operation.as_object_mut().unwrap().remove("creates");
            }
            "native_result" => operation["result"] = serde_json::json!("i32"),
            "nested_output" => {
                operation["parameters"][0] =
                    serde_json::json!({"out":{"out_resource":"StatusOwner"}})
            }
            "consume" => {
                operation["parameters"][0] =
                    serde_json::json!({"resource":"StatusOwner","consume":true})
            }
            "project" => operation["project"] = serde_json::json!({"parameter":0,"field":"value"}),
            _ => unreachable!(),
        }
        assert!(
            Manifest::parse(&manifest.to_string()).is_err(),
            "{mutation}"
        );
    }
    for invalid in [
        serde_json::json!({"type": "bool", "success": 1}),
        serde_json::json!({"type": "i8", "success": 128}),
        serde_json::json!({"type": "i32"}),
    ] {
        let mut manifest = original.clone();
        let operation = manifest["operations"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|op| op["name"] == "status_checked")
            .unwrap();
        operation["status"] = invalid;
        assert!(Manifest::parse(&manifest.to_string()).is_err());
    }
    for (ty, value) in [
        ("i8", -128i64),
        ("u8", 255),
        ("i16", -32768),
        ("u16", 65535),
        ("i32", -2147483648),
        ("u32", 4294967295),
        ("i64", i64::MIN),
        ("u64", i64::MAX),
        ("long", -2147483648),
        ("ulong", 4294967295),
    ] {
        let mut manifest = original.clone();
        manifest["operations"][0]["constructor"]["status"] = serde_json::json!(ty);
        manifest["operations"][0]["constructor"]["success"] = serde_json::json!(value);
        Manifest::parse(&manifest.to_string()).unwrap();
    }
    for ty in [
        serde_json::json!({"out_resource":"StatusOwner"}),
        serde_json::json!({"array":{"out_resource":"StatusOwner"},"length":1}),
    ] {
        let mut manifest = original.clone();
        let value = if ty.get("array").is_some() {
            serde_json::json!([0])
        } else {
            serde_json::json!(0)
        };
        manifest["constants"] =
            serde_json::json!([{"name":"INVALID_OUTPUT","type":ty,"value":value}]);
        assert!(Manifest::parse(&manifest.to_string()).is_err());
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn status_constructors_adopt_outputs_and_clean_up_failures() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory =
        std::env::temp_dir().join(format!("foster-status-constructors-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let dll = directory.join("status_constructors.dll");
    let output = foster::foreign::build(
        &fixture.join("status_constructors.json"),
        &dll,
        std::path::Path::new("clang"),
        &dll.to_string_lossy().replace('\\', "/"),
    )
    .unwrap();
    let source = std::fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &std::fs::read_to_string(fixture.join("status_constructors.fos")).unwrap();
    let compiled = foster::compile(&source).unwrap();
    assert_eq!(
        foster::vm::run(&compiled).unwrap().to_string(),
        "Result.Ok(42)"
    );
    for optimize in [false, true] {
        let executable = directory.join(format!("status-constructors-{optimize}.exe"));
        foster::native::build_executable(
            &compiled,
            &executable,
            foster::native::CompileOptions { optimize },
        )
        .unwrap();
        let run = std::process::Command::new(executable).output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "Result.Ok(42)");
    }
}
#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn borrowed_resources_pin_parents_and_enforce_close_rules() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory =
        std::env::temp_dir().join(format!("foster-borrowed-resources-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let dll = directory.join("borrowed_resources.dll");
    let output = foster::foreign::build(
        &fixture.join("borrowed_resources.json"),
        &dll,
        std::path::Path::new("clang"),
        &dll.to_string_lossy().replace('\\', "/"),
    )
    .unwrap();
    let source = std::fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &std::fs::read_to_string(fixture.join("borrowed_resources.fos")).unwrap();
    let compiled = foster::compile(&source).unwrap();
    assert_eq!(
        foster::vm::run(&compiled).unwrap().to_string(),
        "Result.Ok(42)"
    );
    for optimize in [false, true] {
        let executable = directory.join(format!("borrowed-resources-{optimize}.exe"));
        foster::native::build_executable(
            &compiled,
            &executable,
            foster::native::CompileOptions { optimize },
        )
        .unwrap();
        let run = std::process::Command::new(executable).output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "Result.Ok(42)");
    }
    // Lifetime contracts must reject a resolver that cannot enforce their rules.
    let harness = directory.join("lifetime_protocol.c");
    std::fs::write(
        &harness,
        r#"
#include <stdint.h>
#include <assert.h>
typedef int32_t (*Resolver)(uint64_t,int64_t,uint32_t,uint32_t,void**);
int32_t foster_c_resources_init(uint64_t,Resolver);
uint32_t foster_c_resource_rules_v1(uint32_t);
int main(void) {
    assert(foster_c_resources_init(1,0) != 0);
    assert(foster_c_resources_init(2,0) == 0);
    assert(foster_c_resource_rules_v1(1) == 0);
    assert(foster_c_resource_rules_v1(2) == 1);
    assert(foster_c_resource_rules_v1(3) == 1);
    assert(foster_c_resource_rules_v1(4) == 3);
    assert(foster_c_resource_rules_v1(5) == 7);
    assert(foster_c_resource_rules_v1(6) == 8);
    return 0;
}
"#,
    )
    .unwrap();
    let executable = directory.join("lifetime_protocol.exe");
    let built = std::process::Command::new("clang")
        .arg("-std=c11")
        .arg(output.with_extension("bridge.c"))
        .arg(fixture.join("borrowed_resources.c"))
        .arg(harness)
        .arg("-I")
        .arg(&fixture)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    assert!(std::process::Command::new(executable)
        .status()
        .unwrap()
        .success());
}

#[test]
fn borrowed_resource_contracts_require_explicit_lifetime_and_close_rules() {
    let original: serde_json::Value =
        serde_json::from_str(include_str!("../fixtures/c_bridge/borrowed_resources.json")).unwrap();
    Manifest::parse(&original.to_string()).unwrap();
    for mutation in [
        "missing_lifetime",
        "missing_close",
        "destroy",
        "missing_parent",
        "scalar_parent",
        "unsafe_call",
        "consume",
        "static_parent",
        "context_pointer",
        "context_consume",
        "context_receiver",
        "context_close",
        "projection_temporary",
        "constructor_consume",
        "constructor_retained_buffer",
        "constructor_callback",
        "invalid_lifetime",
        "invalid_close",
    ] {
        let mut manifest = original.clone();
        match mutation {
            "missing_lifetime" => {
                manifest["resources"][1]["borrowed"]
                    .as_object_mut()
                    .unwrap()
                    .remove("lifetime");
            }
            "missing_close" => {
                manifest["resources"][1]["borrowed"]
                    .as_object_mut()
                    .unwrap()
                    .remove("close");
            }
            "destroy" => manifest["resources"][1]["destroy"] = serde_json::json!("parent_free"),
            "missing_parent" => {
                manifest["operations"][3]
                    .as_object_mut()
                    .unwrap()
                    .remove("borrows");
            }
            "scalar_parent" => {
                manifest["operations"][3]["parameters"][0] = serde_json::json!("i32")
            }
            "unsafe_call" => {
                manifest["operations"][7]["preserves_views"] = serde_json::json!(false)
            }
            "consume" => {
                manifest["operations"][7]["parameters"][0]["consume"] = serde_json::json!(true)
            }
            "static_parent" => manifest["operations"][11]["borrows"] = serde_json::json!(0),
            "context_pointer" => {
                manifest["operations"][14]["parameters"][0]["lifetime_only"] =
                    serde_json::json!(false)
            }
            "context_consume" => {
                manifest["operations"][14]["parameters"][0]["consume"] = serde_json::json!(true)
            }
            "context_receiver" => {
                manifest["operations"][1]["receiver"] = serde_json::json!("Context")
            }
            "context_close" => {
                manifest["resources"][5]["close"] = serde_json::json!("context_leave")
            }
            "projection_temporary" => {
                manifest["operations"][15]["parameters"][0]["lifetime_only"] =
                    serde_json::json!(true)
            }
            "constructor_consume" => manifest["operations"][3]["parameters"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({"resource":"Parent","consume":true})),
            "constructor_retained_buffer" => manifest["operations"][3]["parameters"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({"buffer":"u8","length":"i32","retained":true})),
            "constructor_callback" => manifest["operations"][3]["parameters"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({"callback":"Probe"})),
            "invalid_lifetime" => {
                manifest["resources"][1]["borrowed"]["lifetime"] = serde_json::json!("inferred")
            }
            "invalid_close" => {
                manifest["resources"][1]["borrowed"]["close"] = serde_json::json!("destroy")
            }
            _ => unreachable!(),
        }
        assert!(
            Manifest::parse(&manifest.to_string()).is_err(),
            "{mutation}"
        );
    }
}

#[test]
fn ffi_packet_validation_tests_run_in_library_context() {
    // Imported bundles omit library test declarations. Load the library sources
    // in their package context so this check actually executes the packet tests.
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("library");
    let compilation = foster::check_package(root).unwrap();
    let program = foster::vm::compile(&compilation).unwrap();
    let machine = foster::vm::Machine::new(&program.clone().into_verified().unwrap());
    let mut count = 0;
    for test in &compilation.hir.tests {
        let function = &compilation.hir.functions[*test];
        if compilation.hir.modules[function.module].name == "std.ffi" {
            machine.run_function(*test).unwrap();
            count += 1;
        }
    }
    assert_eq!(count, 3);
}

#[test]
fn pointer_contracts_require_bounds_directions_and_cleanup() {
    for operation in [
        r#"{"name":"f","symbol":"f","result":"c_string","borrowed_result":true}"#,
        r#"{"name":"f","symbol":"f","result":"c_string","max_length":10}"#,
        r#"{"name":"f","symbol":"f","result":"bytes","release":"free","borrowed_result":true}"#,
        r#"{"name":"f","symbol":"f","result":{"out":"i32"}}"#,
        r#"{"name":"f","symbol":"f","result":"void","parameters":[{"out":"void"}]}"#,
        r#"{"name":"f","symbol":"f","result":"void","parameters":[{"buffer":"u8","length":"i16"}]}"#,
        r#"{"name":"f","symbol":"f","result":"c_string","borrowed_result":true,"max_length":16777217}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":"i32","length":"i32"}}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":"f32","length":"i32"},"release":"free","borrowed_result":true}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":"i32","length":"i16"},"release":"free"}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":"void","length":"i32"},"release":"free"}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":"c_string","length":"i32"},"release":"free"}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":{"resource":"Owner"},"length":"i32"},"release":"free"}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":{"array":"i32","length":2},"length":"i32"},"release":"free"}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":"i32","length":"i32","mutable":true},"release":"free"}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":"i32","length":"i32","output":true},"release":"free"}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":"i32","length":"i32","borrowed":true},"release":"free"}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":"i32","length":"i32","retained":true},"release":"free"}"#,
        r#"{"name":"f","symbol":"f","result":{"buffer":"i32","length":"i32"},"release":"free","length_type":"i32"}"#,
        r#"{"name":"f","symbol":"f","parameters":[{"buffer":"i32","length":"i32","mutable":true,"const":true}],"result":"void"}"#,
    ] {
        let source = format!(r#"{{"abi":1,"headers":[],"operations":[{operation}]}}"#);
        assert!(Manifest::parse(&source).is_err(), "{operation}");
    }
    assert!(Manifest::parse(r#"{"abi":1,"headers":[],"records":[{"name":"Empty","c_type":"Empty","fields":[]}],"operations":[{"name":"f","symbol":"f","result":{"buffer":{"record":"Empty"},"length":"i32"},"release":"free"}]}"#).is_err());
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn compact_fixed_arrays_preserve_wire_validation_and_callbacks() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory =
        std::env::temp_dir().join(format!("foster-compact-arrays-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let output = foster::foreign::build(
        &fixture.join("compact_arrays.json"),
        &directory.join("compact_arrays.dll"),
        std::path::Path::new("clang"),
        &directory
            .join("compact_arrays.dll")
            .to_string_lossy()
            .replace('\\', "/"),
    )
    .unwrap();
    let source = fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &fs::read_to_string(fixture.join("compact_arrays.fos")).unwrap();
    assert!(
        source.len() < 40000,
        "array declarations must not expand into thousands of statements"
    );
    let compiled = foster::compile(&source).unwrap();
    assert_eq!(
        foster::vm::run(&compiled).unwrap().to_string(),
        "Result.Ok(42)"
    );
    for optimize in [false, true] {
        let executable = directory.join(format!("compact-arrays-{optimize}.exe"));
        foster::native::build_executable(
            &compiled,
            &executable,
            foster::native::CompileOptions { optimize },
        )
        .unwrap();
        let run = Command::new(executable).output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "Result.Ok(42)");
    }
    let harness = directory.join("compact_wire.c");
    fs::write(&harness, r#"
#include <stdint.h>
#include <stddef.h>
#include <string.h>
#include <assert.h>
#include "compact_arrays.h"
int32_t foster_c_call(uint32_t,void *,const uint8_t *,uint64_t,uint8_t *,uint64_t,uint64_t *,void **);
static void set(uint8_t *p,uint64_t value) { for(int i=0;i<8;++i) p[i]=(uint8_t)(value>>(i*8)); }
static uint64_t get(const uint8_t *p) { uint64_t value=0; for(int i=0;i<8;++i) value|=(uint64_t)p[i]<<(i*8); return value; }
int main(void) {
    uint8_t input[4098*8],out[4098*8]; uint64_t length; void *created;
    set(input,11); for(int i=0;i<4096;++i) set(input+(i+1)*8,(uint64_t)i); set(input+4097*8,99);
    set(input+4095*8,(uint64_t)(int64_t)-17);
    assert(foster_c_call(0,NULL,input,sizeof input,out,sizeof out,&length,&created)==0);
    assert(length==sizeof out && created==NULL && compact_calls()==1);
    assert(get(out)==11 && get(out+4097*8)==99);
    for(int i=0;i<4096;++i) {
        uint64_t expected=i==4095 ? 4137 : i==4094 ? (uint64_t)(int64_t)-17 : (uint64_t)i;
        assert(get(out+(i+1)*8)==expected);
    }
    assert(foster_c_call(0,NULL,input,sizeof input-1,out,sizeof out,&length,&created)==2);
    set(input+4096*8,UINT64_C(2147483648));
    assert(foster_c_call(0,NULL,input,sizeof input,out,sizeof out,&length,&created)==3);
    set(input+4096*8,4095);
    assert(foster_c_call(0,NULL,input,sizeof input,out,sizeof out-1,&length,&created)==5);
    assert(compact_calls()==1);
    return 0;
}
"#).unwrap();
    let executable = directory.join("compact_wire.exe");
    let built = Command::new("clang")
        .arg("-std=c11")
        .arg(output.with_extension("bridge.c"))
        .arg(fixture.join("compact_arrays.c"))
        .arg(harness)
        .arg("-I")
        .arg(&fixture)
        .arg("-o")
        .arg(&executable)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let checked = Command::new(executable).output().unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn typed_array_results_copy_values_and_release_native_allocations() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory =
        std::env::temp_dir().join(format!("foster-typed-array-results-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let output = foster::foreign::build(
        &fixture.join("typed_arrays.json"),
        &directory.join("typed_arrays.dll"),
        std::path::Path::new("clang"),
        &directory
            .join("typed_arrays.dll")
            .to_string_lossy()
            .replace('\\', "/"),
    )
    .unwrap();
    let source = fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &fs::read_to_string(fixture.join("typed_arrays.fos")).unwrap();
    assert!(source.contains("Result<List<Float>, CError>"));
    assert!(source.contains("Result<List<ArrayRecord>, CError>"));
    assert!(source.contains("pub type Result_array_with_output"));
    let compiled = foster::compile(&source).unwrap();
    assert_eq!(
        foster::vm::run(&compiled).unwrap().to_string(),
        "Result.Ok(42)"
    );
    // Call the generated ABI with deliberately undersized output storage. This
    // exercises cleanup after a native allocation and after partial framing.
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture.join("typed_arrays.json")).unwrap())
            .unwrap();
    let operations = manifest["operations"].as_array().unwrap();
    for (operation, field, value) in [
        ("array_floats", "length", serde_json::json!("i32")),
        ("array_ints", "buffer", serde_json::json!("u32")),
        ("array_const_owned", "const", serde_json::json!(false)),
    ] {
        let mut wrong = manifest.clone();
        let operation = wrong["operations"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|op| op["name"] == operation)
            .unwrap();
        operation["result"][field] = value;
        // The copied manifest lives in a temporary directory; preserve header
        // and fixture resolution while checking the actual C pointer signature.
        wrong["headers"] = serde_json::json!([fixture.join("typed_arrays.h")]);
        wrong["sources"] = serde_json::json!([fixture.join("typed_arrays.c")]);
        let wrong_path = directory.join("wrong-array.json");
        fs::write(&wrong_path, serde_json::to_string(&wrong).unwrap()).unwrap();
        let error = foster::foreign::build(
            &wrong_path,
            &directory.join("wrong.dll"),
            std::path::Path::new("clang"),
            "wrong.dll",
        )
        .unwrap_err();
        assert!(error.contains("incompatible function pointer"), "{error}");
    }
    let ints_op = operations
        .iter()
        .position(|op| op["name"] == "array_ints")
        .unwrap();
    let outputs_op = operations
        .iter()
        .position(|op| op["name"] == "array_with_output")
        .unwrap();
    let harness = directory.join("array_capacity.c");
    fs::write(&harness, format!(r#"
#include <stdint.h>
#include <stddef.h>
#include <assert.h>
#include <string.h>
#include "typed_arrays.h"
int32_t foster_c_call(uint32_t,void *,const uint8_t *,uint64_t,uint8_t *,uint64_t,uint64_t *,void **);
int main(void) {{
    uint8_t out[80]; uint64_t length=99; void *created=(void *)1;
    memset(out,0xa5,sizeof out);
    assert(foster_c_call({ints_op},NULL,NULL,0,out,16,&length,&created)==5);
    assert(length==0 && created==NULL && array_releases()==1);
    for (int i=0;i<80;++i) assert(out[i]==0xa5);
    assert(foster_c_call({ints_op},NULL,NULL,0,out,64,&length,&created)==0);
    assert(length==40 && array_releases()==2);
    assert(out[0]==32 && out[8]==3 && out[16]==236 && out[23]==255 && out[32]==42);
    memset(out,0xa5,sizeof out);
    assert(foster_c_call({outputs_op},NULL,NULL,0,out,40,&length,&created)==5);
    assert(length==0 && array_releases()==3);
    for (int i=40;i<80;++i) assert(out[i]==0xa5);
    assert(foster_c_call({ints_op},NULL,NULL,0,out,7,&length,&created)==1);
    assert(array_releases()==3);
    return 0;
}}
"#)).unwrap();
    let harness_exe = directory.join("array_capacity.exe");
    let built = Command::new("clang")
        .arg("-std=c11")
        .arg(output.with_extension("bridge.c"))
        .arg(fixture.join("typed_arrays.c"))
        .arg(&harness)
        .arg("-I")
        .arg(&fixture)
        .arg("-o")
        .arg(&harness_exe)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let checked = Command::new(harness_exe).output().unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    for optimize in [false, true] {
        let executable = directory.join(format!("typed-arrays-{optimize}.exe"));
        foster::native::build_executable(
            &compiled,
            &executable,
            foster::native::CompileOptions { optimize },
        )
        .unwrap();
        let run = Command::new(executable).output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "Result.Ok(42)");
    }
}

#[test]
fn callback_owners_cannot_outlive_their_foster_callback_registration() {
    for mode in ["retained", "consume"] {
        let source = format!(
            r#"{{"abi":1,"headers":[],
                "callbacks":[{{"name":"Event","method":"event","parameters":[],"result":"void","delivery":"queued"}}],
                "resources":[{{"name":"Subscription","c_type":"Subscription","destroy":"unsubscribe"}},{{"name":"Held","c_type":"Held","destroy":"destroy_held"}}],
                "operations":[
                    {{"name":"subscribe","symbol":"subscribe","parameters":[{{"callback":"Event","retained":true}}],"result":"void","creates":"Subscription"}},
                    {{"name":"hold","symbol":"hold","parameters":[{{"resource":"Subscription","{mode}":true}}],"result":"void","creates":"Held"}}
                ]}}"#
        );
        assert!(Manifest::parse(&source).is_err(), "{mode}");
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn copied_pointers_outputs_and_value_resources_work_on_vm_and_native() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory =
        std::env::temp_dir().join(format!("foster-pointer-contracts-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    // The fixture directory is temporary, so the generated module keeps the
    // absolute path; relative names resolve against the run's directories.
    let output = foster::foreign::build(
        &fixture.join("pointers.json"),
        &directory.join("pointers.dll"),
        std::path::Path::new("clang"),
        &directory
            .join("pointers.dll")
            .to_string_lossy()
            .replace('\\', "/"),
    )
    .unwrap();
    let source = fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &fs::read_to_string(fixture.join("pointers.fos")).unwrap();
    assert!(source.contains("pub type Result_parse_outputs {"));
    assert!(!source.contains("pub type CResult_"));
    let compiled = foster::compile(&source).unwrap();
    assert_eq!(
        foster::vm::run(&compiled).unwrap().to_string(),
        "Result.Ok(42)"
    );
    for optimize in [false, true] {
        let executable = directory.join(format!("pointers-{optimize}.exe"));
        foster::native::build_executable(
            &compiled,
            &executable,
            foster::native::CompileOptions { optimize },
        )
        .unwrap();
        let run = Command::new(executable).output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "Result.Ok(42)");
    }
}

#[test]
fn retained_buffers_require_copied_constructor_inputs() {
    assert!(Manifest::parse(r#"{"abi":1,"headers":[],"resources":[{"name":"Owner","c_type":"Owner","destroy":"destroy"}],"records":[{"name":"Result_f","c_type":"Result_f","fields":[]}],"operations":[{"name":"f","symbol":"f","parameters":[{"out":"i32"}],"result":"void","creates":"Owner"}]}"#).is_err());

    for flags in [
        r#""retained":true"#,
        r#""retained":true,"borrowed":true"#,
        r#""retained":true,"mutable":true"#,
        r#""retained":true,"output":true"#,
    ] {
        let source = format!(
            r#"{{"abi":1,"headers":[],"operations":[{{"name":"f","symbol":"f","parameters":[{{"buffer":"u8","length":"i32",{flags}}}],"result":"void"}}]}}"#
        );
        assert!(Manifest::parse(&source).is_err(), "{flags}");
    }
    for flag in ["borrowed", "mutable", "output"] {
        let source = format!(
            r#"{{"abi":1,"headers":[],"resources":[{{"name":"Owner","c_type":"Owner","destroy":"destroy"}}],"operations":[{{"name":"f","symbol":"f","parameters":[{{"buffer":"u8","length":"i32","retained":true,"{flag}":true}}],"result":"void","creates":"Owner"}}]}}"#
        );
        assert!(Manifest::parse(&source).is_err(), "{flag}");
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn constructor_outputs_and_retained_inputs_work_on_vm_and_native() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory =
        std::env::temp_dir().join(format!("foster-retained-inputs-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let dll = directory.join("retained_inputs.dll");
    let output = foster::foreign::build(
        &fixture.join("retained_inputs.json"),
        &dll,
        std::path::Path::new("clang"),
        &dll.to_string_lossy().replace('\\', "/"),
    )
    .unwrap();
    let source = fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &fs::read_to_string(fixture.join("retained_inputs.fos")).unwrap();
    assert!(source.contains("pub resource: NativeStore"));
    // Intercept only bridge allocations. Native fixture allocations keep using
    // libc; their destructors read the retained buffers before bridge cleanup.
    let harness = directory.join("backing_cleanup.c");
    let bridge_path = output
        .with_extension("bridge.c")
        .to_string_lossy()
        .replace('\\', "/");
    fs::write(
        &harness,
        format!(
            r#"
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <assert.h>
static void *allocations[128]; static int outstanding, fail_after=-1;
static void *track_calloc(size_t n,size_t size) {{
    if(fail_after==0) return NULL;
    if(fail_after>0) fail_after--;
    void *p=calloc(n,size); assert(p); allocations[outstanding++]=p; return p;

}}
static void *track_malloc(size_t size) {{ return track_calloc(1,size); }}
static void track_free(void *p) {{
    if(!p) return;
    int i=0; while(i<outstanding && allocations[i]!=p) i++;
    assert(i<outstanding); allocations[i]=allocations[--outstanding]; free(p);
}}
#define calloc track_calloc
#define malloc track_malloc
#define free track_free
#include "{bridge_path}"
#undef calloc
#undef malloc
#undef free
static void *source_owner;
static int32_t resolve(uint64_t schema,int64_t token,uint32_t kind,uint32_t action,void **out) {{
    assert(schema==foster_c_schema() && token==1 && kind==1 && action<=3);
    *out=source_owner; return 0;
}}
static void put(uint8_t *p,uint64_t x) {{ memcpy(p,&x,8); }}
int main(void) {{
    uint8_t input[65]={{0}},out[80]; uint64_t length; void *created;
    put(input,1); input[8]=42; put(input+9,1); put(input+17,1);
    double a=2,b=3; memcpy(input+25,&a,8); memcpy(input+33,&b,8);
    put(input+41,0); put(input+49,10); put(input+57,3);
    for(int allocation=0;allocation<5;allocation++) {{
        fail_after=allocation;
        assert(foster_c_call(0,NULL,input,65,out,80,&length,&created)==5);
        assert(!created && !length && !outstanding && stores_live()==0);
    }}
    fail_after=-1;
    assert(foster_c_call(0,NULL,input,65,out,8,&length,&created)==5);
    assert(created && !length && outstanding==4 && stores_live()==1);
    foster_c_destroy(1,created); assert(!outstanding && stores_live()==0);
    put(input+41,2);
    assert(foster_c_call(0,NULL,input,65,out,80,&length,&created)==4);
    assert(!created && !outstanding && stores_live()==0);
    put(input+41,1);
    assert(foster_c_call(0,NULL,input,65,out,80,&length,&created)==4);
    assert(!created && !outstanding);
    put(input+41,0); put(input+17,256);
    assert(foster_c_call(0,NULL,input,65,out,80,&length,&created)==3);
    assert(!created && !outstanding && stores_live()==0);
    put(input+17,1);
    assert(foster_c_call(0,NULL,input,65,out,80,&length,&created)==0);
    assert(created && length==43 && outstanding==4);
    uint8_t consumed=99;
    assert(foster_c_close(1,created,&consumed)==7 && !consumed && outstanding==4);
    assert(foster_c_close(1,created,&consumed)==0 && consumed && !outstanding);
    assert(stores_live()==0);
    assert(foster_c_call(0,NULL,input,65,out,80,&length,&created)==0);
    source_owner=created;
    assert(!foster_c_resources_init(1,resolve));
    uint8_t token[8]; put(token,1);
    assert(foster_c_call(2,NULL,token,8,out,80,&length,&created)==0);
    assert(created && length==16 && outstanding==5 && stores_live()==1);
    foster_c_destroy(2,created); assert(!outstanding && stores_live()==0);
    return 0;
}}
"#
        ),
    )
    .unwrap();
    let harness_exe = directory.join("backing_cleanup.exe");
    let built = Command::new("clang")
        .arg("-std=c11")
        .arg(&harness)
        .arg(fixture.join("retained_inputs.c"))
        .arg("-I")
        .arg(&fixture)
        .arg("-o")
        .arg(&harness_exe)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let checked = Command::new(&harness_exe).output().unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );

    let compiled = foster::compile(&source).unwrap();
    assert_eq!(
        foster::vm::run(&compiled).unwrap().to_string(),
        "Result.Ok(42)"
    );
    for optimize in [false, true] {
        let executable = directory.join(format!("retained-{optimize}.exe"));
        foster::native::build_executable(
            &compiled,
            &executable,
            foster::native::CompileOptions { optimize },
        )
        .unwrap();
        let run = Command::new(executable).output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "Result.Ok(42)");
    }
    // A damaged bridge packet must not strand an already-adopted native owner.
    let damaged_c = directory.join("damaged.c");
    let bridge_c = fs::read_to_string(output.with_extension("bridge.c")).unwrap();
    fs::write(
        &damaged_c,
        bridge_c.replacen("*length=used;", "*length=8;", 1),
    )
    .unwrap();
    let damaged_dll = directory.join("damaged.dll");
    let built = Command::new("clang")
        .args(["-std=c11", "-shared"])
        .arg(&damaged_c)
        .arg(fixture.join("retained_inputs.c"))
        .arg("-I")
        .arg(&fixture)
        .arg("-o")
        .arg(&damaged_dll)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let damaged_module = fs::read_to_string(output.with_extension("fos"))
        .unwrap()
        .replace(
            &dll.to_string_lossy().replace('\\', "/"),
            &damaged_dll.to_string_lossy().replace('\\', "/"),
        );
    let damaged_source = damaged_module
        + r#"
func main() -> Result<Int, CError> {
    assert(store_new("*".bytes(), [], 0, 0, 0).error?())
    assert((try stores_live()) == 0 && (try stores_destroyed()) == 1)
    Result.Ok(42)
}
"#;
    let compiled = foster::compile(&damaged_source).unwrap();
    assert_eq!(
        foster::vm::run(&compiled).unwrap().to_string(),
        "Result.Ok(42)"
    );
    for optimize in [false, true] {
        let executable = directory.join(format!("damaged-{optimize}.exe"));
        foster::native::build_executable(
            &compiled,
            &executable,
            foster::native::CompileOptions { optimize },
        )
        .unwrap();
        let run = Command::new(executable).output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "Result.Ok(42)");
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn flexible_counts_strings_and_owned_projections_work_in_both_backends() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory = root.join("target/flexible-array-tests");
    fs::create_dir_all(&directory).unwrap();
    let dll = directory.join("flexible_arrays.dll");
    let output = foster::foreign::build(
        &fixture.join("flexible_arrays.json"),
        &dll,
        std::path::Path::new("clang"),
        &dll.to_string_lossy().replace('\\', "/"),
    )
    .unwrap();
    let source = fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &fs::read_to_string(fixture.join("flexible_arrays.fos")).unwrap();
    let compiled = foster::compile(&source).unwrap();
    assert_eq!(
        foster::vm::run(&compiled).unwrap().to_string(),
        "Result.Ok(42)"
    );
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture.join("flexible_arrays.json")).unwrap())
            .unwrap();
    let operation = |name: &str| {
        manifest["operations"]
            .as_array()
            .unwrap()
            .iter()
            .position(|item| item["name"] == name)
            .unwrap()
    };
    let join_op = operation("strings_join");
    let strings_op = operation("strings_load");
    let sized_op = operation("array_sized");
    let shape_op = operation("sum_shaped");
    let children_op = operation("children_load");
    let optional_op = operation("optional_shapes");
    let bridge_path = output
        .with_extension("bridge.c")
        .to_string_lossy()
        .replace('\\', "/");
    let harness = directory.join("flexible_cleanup.c");
    fs::write(
        &harness,
        format!(
            r#"
#include <stdlib.h>
#include <stdint.h>
#include <string.h>
#include <assert.h>
static void *allocated[64]; static int outstanding, fail_after=-1;
static void *track_calloc(size_t n,size_t size) {{
    if(fail_after==0) return NULL;
    if(fail_after>0) fail_after--;
    void *p=calloc(n,size); assert(p); allocated[outstanding++]=p; return p;
}}
static void *track_malloc(size_t n) {{ return track_calloc(1,n); }}
static void track_free(void *p) {{
    if(!p) return;
    int i=0; while(i<outstanding && allocated[i]!=p) i++;
    assert(i<outstanding); allocated[i]=allocated[--outstanding]; free(p);
}}
#define calloc track_calloc
#define malloc track_malloc
#define free track_free
#include "{bridge_path}"
#undef calloc
#undef malloc
#undef free
static void put(uint8_t *p,int64_t n) {{ memcpy(p,&n,8); }}
int main(void) {{
    uint8_t input[40]={{0}},out[128]; uint64_t length; void *created;
    put(input,2); put(input+8,2); input[16]='a'; put(input+18,2); input[26]='b';
    int calls=array_calls();
    for(int failure=0;failure<3;failure++) {{
        fail_after=failure;
        assert(foster_c_call({join_op},NULL,input,28,out,128,&length,&created)==5);
        assert(!outstanding && !created && !length && array_calls()==calls);
    }}
    fail_after=-1;
    assert(foster_c_call({join_op},NULL,input,28,out,8,&length,&created)==5);
    assert(!outstanding && !created && !length && strings_releases()==1);
    assert(foster_c_call({join_op},NULL,input,28,out,128,&length,&created)==0);
    assert(!outstanding && length==11 && strings_releases()==2);
    input[27]='x'; calls=array_calls();
    assert(foster_c_call({join_op},NULL,input,28,out,128,&length,&created)==2);
    assert(!outstanding && array_calls()==calls);
    memset(input,0,sizeof input);
    assert(foster_c_call({strings_op},NULL,input,8,out,8,&length,&created)==5);
    assert(!outstanding && !created && strings_releases()==3);
    put(input,3);
    assert(foster_c_call({sized_op},NULL,input,8,out,8,&length,&created)==5);
    assert(!created && !outstanding && array_releases()==1);
    put(input,-1); calls=array_calls();
    assert(foster_c_call({sized_op},NULL,input,8,out,128,&length,&created)==3);
    assert(!outstanding && array_calls()==calls);
    put(input,1); put(input+8,3); put(input+16,2); put(input+24,10); put(input+32,12);
    assert(foster_c_call({shape_op},NULL,input,40,out,128,&length,&created)==3);
    assert(!outstanding && array_calls()==calls);
    put(input,2);
    assert(foster_c_call({optional_op},NULL,input,8,out,128,&length,&created)==2);
    put(input,1);
    assert(foster_c_call({optional_op},NULL,input,16,out,128,&length,&created)==2);
    put(input,0); put(input+8,0);
    assert(foster_c_call({optional_op},NULL,input,24,out,128,&length,&created)==2);
    assert(array_calls()==calls);
    put(input,20); fail_after=0;
    assert(foster_c_call({children_op},NULL,input,8,out,128,&length,&created)==5);
    assert(!created && !outstanding && array_calls()==calls && owned_parts()==0);
    fail_after=-1;
    assert(foster_c_call({children_op},NULL,input,8,out,128,&length,&created)==0);
    assert(created && !length && outstanding==1 && owned_parts()==2);
    foster_c_destroy(2,created);
    assert(!outstanding && owned_parts()==0 && array_releases()==2);
    return 0;
}}
"#
        ),
    )
    .unwrap();
    let harness_exe = directory.join("flexible_cleanup.exe");
    let built = Command::new("clang")
        .arg("-std=c11")
        .arg(&harness)
        .arg(fixture.join("flexible_arrays.c"))
        .arg("-I")
        .arg(&fixture)
        .arg("-o")
        .arg(&harness_exe)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}",
        String::from_utf8_lossy(&built.stderr)
    );
    let checked = Command::new(&harness_exe).output().unwrap();
    assert!(
        checked.status.success(),
        "{}",
        String::from_utf8_lossy(&checked.stderr)
    );
    for optimize in [false, true] {
        let executable = directory.join(format!("flexible-{optimize}.exe"));
        foster::native::build_executable(
            &compiled,
            &executable,
            foster::native::CompileOptions { optimize },
        )
        .unwrap();
        let run = Command::new(executable).output().unwrap();
        assert!(
            run.status.success(),
            "{}",
            String::from_utf8_lossy(&run.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "Result.Ok(42)");
    }
    // A numeric conversion would compile in ordinary C. Projections must still
    // reject a manifest that claims a different native field type.
    let mut wrong = manifest.clone();
    wrong["headers"] = serde_json::json!([fixture.join("flexible_arrays.h")]);
    wrong["sources"] = serde_json::json!([fixture.join("flexible_arrays.c")]);
    let item = wrong["operations"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|item| item["name"] == "child_value")
        .unwrap();
    item["result"] = serde_json::json!("f32");
    let wrong_path = directory.join("wrong-projection.json");
    fs::write(&wrong_path, wrong.to_string()).unwrap();
    let error = foster::foreign::build(
        &wrong_path,
        &directory.join("wrong-projection.dll"),
        std::path::Path::new("clang"),
        "wrong-projection.dll",
    )
    .unwrap_err();
    assert!(error.contains("projected field type mismatch"), "{error}");
}

#[test]
fn flexible_contracts_reject_ambiguous_counts_and_unsafe_projection_ownership() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let source =
        std::fs::read_to_string(root.join("tests/fixtures/c_bridge/flexible_arrays.json")).unwrap();
    let original: serde_json::Value = serde_json::from_str(&source).unwrap();
    for (operation, field, value) in [
        ("fixed_words", "count", serde_json::json!({"constant": 3})),
        ("fixed_words", "into_record", serde_json::json!("InlineData")),
        ("array_middle", "count_position", serde_json::json!(-1)),
        ("array_middle", "count_position", serde_json::json!(500)),
        ("array_sized", "count", serde_json::json!({"parameter":999})),
        ("array_sized", "count", serde_json::json!({"product":[]})),
        (
            "array_sized",
            "count",
            serde_json::json!({"parameter":0,"field":"x);abort();("}),
        ),
        (
            "array_sized",
            "count",
            serde_json::json!({"constant":1,"parameter":0}),
        ),
        ("array_sized", "count_position", serde_json::json!(0)),
        ("strings_load", "max_length", serde_json::json!(0)),
    ] {
        let mut manifest = original.clone();
        let item = manifest["operations"]
            .as_array_mut()
            .unwrap()
            .iter_mut()
            .find(|item| item["name"] == operation)
            .unwrap();
        item["result"][field] = value;
        assert!(
            Manifest::parse(&manifest.to_string()).is_err(),
            "{operation}.{field}"
        );
    }
    for mutation in [
        "retained_strings",
        "mutable_strings",
        "consumed_element",
        "collection_by_value",
        "copy_missing",
        "projection_code",
        "bad_index",
        "bad_count_field",
        "element_and_field",
        "duplicate_output",
        "uninitialized_component",
        "metadata_overwrites_component",
        "invalid_guard_field",
    ] {
        let mut manifest = original.clone();
        match mutation {
            "collection_by_value" => {
                manifest["resources"][1]["by_value"] = serde_json::json!(false)
            }
            _ => {
                let name = match mutation {
                    "retained_strings" | "mutable_strings" => "strings_join",
                    "consumed_element" => "child_sum",
                    "bad_index" | "bad_count_field" => "pixel_item",
                    "element_and_field" => "integer_item",
                    "duplicate_output"
                    | "uninitialized_component"
                    | "metadata_overwrites_component" => "pair_new",
                    "invalid_guard_field" => "pair_count",
                    _ => "child_part",
                };
                let item = manifest["operations"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|item| item["name"] == name)
                    .unwrap();
                match mutation {
                    "retained_strings" => {
                        item["parameters"][0]["retained"] = serde_json::json!(true)
                    }
                    "mutable_strings" => item["parameters"][0]["mutable"] = serde_json::json!(true),
                    "consumed_element" => {
                        item["parameters"][0]["consume"] = serde_json::json!(true)
                    }
                    "bad_index" => item["project"]["index"] = serde_json::json!(0),
                    "bad_count_field" => item["project"]["count_field"] = serde_json::json!("x[0]"),
                    "element_and_field" => item["project"]["field"] = serde_json::json!("field"),
                    "duplicate_output" => {
                        item["project"]["assemble"]["arguments"][1]["out"] =
                            serde_json::json!("first")
                    }
                    "uninitialized_component" => {
                        item["project"]["assemble"]["arguments"] =
                            serde_json::json!([{"parameter":0}])
                    }
                    "metadata_overwrites_component" => {
                        item["project"]["assemble"]["metadata"][0]["target"] =
                            serde_json::json!("second")
                    }
                    "invalid_guard_field" => {
                        item["project"]["guard_field"] = serde_json::json!("first.value()")
                    }
                    "copy_missing" => {
                        item["project"].as_object_mut().unwrap().remove("copy");
                    }
                    _ => item["project"]["field"] = serde_json::json!("part;abort()"),
                }
            }
        }
        assert!(
            Manifest::parse(&manifest.to_string()).is_err(),
            "{mutation}"
        );
    }
}
