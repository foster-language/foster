use foster::foreign::Manifest;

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
        r#"{"name":"f","symbol":"f","result":{"buffer":"i32","length":"i32"},"release":"free","length_type":"i32"}"#,
        r#"{"name":"f","symbol":"f","parameters":[{"buffer":"i32","length":"i32","const":true}],"result":"void"}"#,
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
