//! End-to-end coverage of Clang discovery, Foster mapping, and generated bindings.
#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn header_contracts_import_status_constructors() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory =
        std::env::temp_dir().join(format!("foster-status-header-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let manifest: serde_json::Value = serde_json::from_str(
        &fs::read_to_string(fixture.join("status_constructors.json")).unwrap(),
    )
    .unwrap();
    let contracts = directory.join("contracts.json");
    fs::write(&contracts, serde_json::json!({"resources":manifest["resources"],"operations":manifest["operations"],"callbacks":manifest["callbacks"]}).to_string()).unwrap();
    let output = directory.join("status_header.dll");
    let built = Command::new(cached_cbind(root))
        .arg("--header")
        .arg(fixture.join("status_constructors.h"))
        .arg("--source")
        .arg(fixture.join("status_constructors.c"))
        .arg("--contracts")
        .arg(contracts)
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let source = fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &fs::read_to_string(fixture.join("status_constructors.fos")).unwrap();
    assert_eq!(
        foster::vm::run(&foster::compile(&source).unwrap())
            .unwrap()
            .to_string(),
        "Result.Ok(42)"
    );
    let coverage: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output.with_extension("coverage.json")).unwrap())
            .unwrap();
    assert_eq!(coverage["counts"]["unsupported"], 0);
    let functions = coverage["functions"].as_array().unwrap();
    for symbol in [
        "status_destroy",
        "status_value_destroy",
        "status_alias_destroy",
        "status_valid",
        "status_value_valid",
    ] {
        assert_eq!(
            functions
                .iter()
                .find(|row| row["symbol"] == symbol)
                .unwrap()["status"],
            "managed",
            "{symbol}"
        );
    }
    assert_eq!(
        functions
            .iter()
            .find(|row| row["symbol"] == "status_open")
            .unwrap()["status"],
        "reviewed"
    );
    assert!(
        fs::read_to_string(output.with_extension("unsupported.txt"))
            .unwrap()
            .trim()
            .is_empty()
    );
}
#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn header_contracts_import_borrowed_resources_and_contexts() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory =
        std::env::temp_dir().join(format!("foster-borrowed-header-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let manifest: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture.join("borrowed_resources.json")).unwrap())
            .unwrap();
    let contracts = directory.join("contracts.json");
    fs::write(&contracts, serde_json::json!({"resources":manifest["resources"],"operations":manifest["operations"],"callbacks":manifest["callbacks"]}).to_string()).unwrap();
    let output = directory.join("borrowed_header.dll");
    let built = Command::new(cached_cbind(root))
        .arg("--header")
        .arg(fixture.join("borrowed_resources.h"))
        .arg("--source")
        .arg(fixture.join("borrowed_resources.c"))
        .arg("--contracts")
        .arg(contracts)
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let source = fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &fs::read_to_string(fixture.join("borrowed_resources.fos")).unwrap();
    assert_eq!(
        foster::vm::run(&foster::compile(&source).unwrap())
            .unwrap()
            .to_string(),
        "Result.Ok(42)"
    );
    let coverage: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output.with_extension("coverage.json")).unwrap())
            .unwrap();
    assert_eq!(coverage["counts"]["unsupported"], 0);
    let functions = coverage["functions"].as_array().unwrap();
    for symbol in [
        "parent_free",
        "snapshot_valid",
        "context_leave",
        "context_valid",
    ] {
        assert_eq!(
            functions
                .iter()
                .find(|row| row["symbol"] == symbol)
                .unwrap()["status"],
            "managed",
            "{symbol}"
        );
    }
    assert_eq!(
        functions
            .iter()
            .find(|row| row["symbol"] == "parent_child")
            .unwrap()["status"],
        "reviewed"
    );
    assert!(
        fs::read_to_string(output.with_extension("unsupported.txt"))
            .unwrap()
            .trim()
            .is_empty()
    );
}

#[cfg(all(windows, target_arch = "x86_64"))]
fn cached_cbind(root: &std::path::Path) -> std::path::PathBuf {
    use std::{
        fs,
        hash::{DefaultHasher, Hash, Hasher},
        io::Read,
        process::Command,
        time::{SystemTime, UNIX_EPOCH},
    };

    // Cache only the tool build; every invocation and generated binding remains under test.
    // Hash the compiler itself to invalidate embedded library and backend changes as well.
    let mut identity = DefaultHasher::new();
    "cbind-integration-cache-v1".hash(&mut identity);
    let mut compiler = fs::File::open(env!("CARGO_BIN_EXE_foster")).unwrap();
    let mut buffer = [0; 65536];
    loop {
        let count = compiler.read(&mut buffer).unwrap();
        if count == 0 {
            break;
        }
        identity.write(&buffer[..count]);
    }
    let sources = root.join("tools/cbind");
    let mut inputs = walkdir::WalkDir::new(&sources)
        .into_iter()
        .map(Result::unwrap)
        .filter(|entry| entry.file_type().is_file())
        .map(|entry| entry.into_path())
        .filter(|path| {
            matches!(
                path.extension().and_then(|value| value.to_str()),
                Some("fos" | "toml")
            )
        })
        .collect::<Vec<_>>();
    inputs.sort();
    for input in inputs {
        input.strip_prefix(&sources).unwrap().hash(&mut identity);
        fs::read(input).unwrap().hash(&mut identity);
    }
    let directory = root.join("target/cbind-test-cache");
    fs::create_dir_all(&directory).unwrap();
    let executable = directory.join(format!("{:016x}.exe", identity.finish()));
    if executable.is_file() {
        eprintln!("using cached native cbind tool");
        return executable;
    }
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let thread = std::thread::current().id();
    let temporary = directory.join(format!(
        "building-{}-{thread:?}-{nonce}.exe",
        std::process::id()
    ));
    let compiled = Command::new(env!("CARGO_BIN_EXE_foster"))
        .arg("build")
        .arg(&sources)
        .arg("--native")
        .arg("--output")
        .arg(&temporary)
        .output()
        .unwrap();
    assert!(
        compiled.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&compiled.stdout),
        String::from_utf8_lossy(&compiled.stderr)
    );
    // Publish completed builds only. Another test process may have won the same cache key.
    if let Err(error) = fs::rename(&temporary, &executable) {
        assert!(
            executable.is_file(),
            "cannot publish native cbind tool: {error}"
        );
        fs::remove_file(temporary).unwrap();
    }
    executable
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn header_contracts_import_typed_array_results() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory =
        std::env::temp_dir().join(format!("foster-array-header-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let contracts = directory.join("contracts.json");
    fs::write(
        &contracts,
        r#"{
        "operations":[{"name":"array_floats","symbol":"array_floats",
            "result":{"buffer":"f32","length":"u32"},"release":"array_release"}],
        "exclude":["array_release"]
    }"#,
    )
    .unwrap();
    let output = directory.join("array_header.dll");
    let built = Command::new(cached_cbind(root))
        .arg("--header")
        .arg(fixture.join("typed_arrays.h"))
        .arg("--source")
        .arg(fixture.join("typed_arrays.c"))
        .args(["--function", "array_floats", "--function", "array_release"])
        .arg("--contracts")
        .arg(contracts)
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let source = fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\nfunc main() -> Result<Int, CError> {\nlet values = try array_floats()\nassert(values.length() == 3 && values[0] == 0.25 && values[1] == -0.5)\nResult.Ok(42)\n}\n";
    let compiled = foster::compile(&source).unwrap();
    assert_eq!(
        foster::vm::run(&compiled).unwrap().to_string(),
        "Result.Ok(42)"
    );
    assert!(
        fs::read_to_string(output.with_extension("unsupported.txt"))
            .unwrap()
            .trim()
            .is_empty()
    );
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn foster_header_tool_builds_scalars_and_reports_unsupported_declarations() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let directory = std::env::temp_dir().join(format!("foster header tool {}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let tool = cached_cbind(root);
    let header = directory.join("sample header.h");
    let source = directory.join("sample source.c");
    let output = directory.join("sample.dll");
    fs::write(
        directory.join("dependency.h"),
        "#define DEPENDENCY_ONLY 91\nint dependency_only(void);\n",
    )
    .unwrap();
    fs::write(
        &header,
        r#"
#include <stdint.h>
#include "dependency.h"
typedef int32_t Count;
#define VERSION "6.0\nquoted \"value\""
#define UNICODE_TEXT "\"\xcc\x81\\\xcc\x81"
#define CONTROL_TEXT "\001\b\f"
#define WIDE_TEXT L"wide"
#define MASK ((1u << 5) | 3u)
#define MASK_ALIAS MASK
#define FRACTION (1.0 / 4.0)
#define WIDE_BITS 0xffffffffffffffffULL
#define MINIMUM (-9223372036854775807LL - 1LL)
#define LONG_MINIMUM (-2147483647L - 1L)
#define ULONG_MAXIMUM 4294967295UL
#define CHAR_BYTE ((char)255)
#define GONE 3
#undef GONE
#define CHANGED 1
#undef CHANGED
#define CHANGED 42
#define MARKER
#define NOT_CONSTANT header_zero()
typedef enum Mode { MODE_NEGATIVE = -3, MODE_NEXT, MODE_FLAG = 1 << 7, MODE_ALIAS = MODE_FLAG } Mode;
typedef enum { FLAG_HIGH = 0x80000000u } Flags;
typedef Mode ModeAlias;
#define DECLARE(name) Count __cdecl name(Count a, Count b)
DECLARE(header_add);
/// Returns zero without changing state.
int __cdecl header_zero(void);
int header_text(const char *text);
void *header_open(void);
int __cdecl header_log(const char *, ...);
int __cdecl header_callback(int (*callback)(int));
int __vectorcall header_vector(int);
long header_long(long);
typedef unsigned long NativeFlags;
NativeFlags header_ulong(NativeFlags value);
char header_char(char value);
long double unsupported_precision(long double value);
typedef struct Scalars { long count; NativeFlags flags; char byte; long history[2]; } Scalars;
Scalars header_scalars(Scalars value);
typedef struct Vec { float x, y; } Vec;
typedef struct Color { uint8_t r, g, b, a; } Color;
#define RED ((Color){ .r = 230, .g = 41, .b = 55, .a = 255 })
typedef struct { float width, height; } Rectangle;
typedef struct Packet {
    Vec point;
    Color tint;
    Rectangle bounds;
    _Bool enabled;
    int16_t delta;
    uint64_t bits;
    int type, c_type, copy;
} Packet;
#pragma pack(push, 1)
typedef struct Packed { uint8_t tag; double amount; } Packed;
#pragma pack(pop)
Packet header_roundtrip(Packet value);
Packed header_packed(Packed value);
int header_calls(void);
typedef struct Pointer { int *data; } Pointer;
typedef struct Array { int data[4]; float grid[2][2]; Vec points[2]; char name[4]; Mode mode; Flags flags; } Array;
#define ARRAY_VALUE ((Array){ .data = {1,2,3,4}, .grid = {{1,2},{3,4}}, .points = {{1,2},{3,4}}, .name = {'a',0,'b',(char)255}, .mode = MODE_NEGATIVE, .flags = FLAG_HIGH })
typedef struct Flexible { int count; int data[]; } Flexible;
typedef struct Bits { unsigned int value : 3; } Bits;
typedef union Union { int i; float f; } Union;
Pointer bad_pointer(Pointer value);
Array header_array(Array value);
ModeAlias header_mode(ModeAlias value);
Bits bad_bits(Bits value);
Union bad_union(Union value);
"#,
    )
    .unwrap();
    fs::write(&source, r#"
#include "sample header.h"
static int calls;
long header_long(long value) { calls++; return value; }
NativeFlags header_ulong(NativeFlags value) { calls++; return value; }
char header_char(char value) { calls++; return value; }
Scalars header_scalars(Scalars value) { calls++; return value; }
Count header_add(Count a, Count b) { return a+b; }
int header_zero(void) { return 0; }
int header_text(const char *text) { return text ? 42 : 0; }
Packet header_roundtrip(Packet value) { calls++; value.point.x += 2; value.tint.g = 42; value.bounds.width += 1.5f; return value; }
Packed header_packed(Packed value) { value.amount *= 2; return value; }
int header_calls(void) { return calls; }
Array header_array(Array value) { calls++; value.data[3] += 10; value.grid[1][0] += 0.5f; value.points[1].x += 2; return value; }
ModeAlias header_mode(ModeAlias value) { return value; }
"#).unwrap();
    let invoke = |extra: &[&str]| {
        Command::new(&tool)
            .current_dir(&directory)
            .arg("--header")
            .arg(&header)
            .arg("--output")
            .arg(&output)
            .arg("--source")
            .arg(&source)
            .args(extra)
            .output()
            .unwrap()
    };
    let rejected = invoke(&[]);
    assert!(
        !rejected.status.success(),
        "unsupported declarations must fail by default"
    );
    let report =
        fs::read_to_string(output.with_extension("unsupported.txt")).unwrap_or_else(|error| {
            panic!(
                "missing report: {error}; stdout: {}; stderr: {}",
                String::from_utf8_lossy(&rejected.stdout),
                String::from_utf8_lossy(&rejected.stderr)
            )
        });
    let coverage: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output.with_extension("coverage.json")).unwrap())
            .unwrap();
    let entries = coverage["functions"].as_array().unwrap();
    assert_eq!(
        coverage["counts"]["total"].as_u64().unwrap() as usize,
        entries.len()
    );
    assert!(entries.iter().any(
        |entry| entry["symbol"] == "unsupported_precision" && entry["status"] == "unsupported"
    ));
    assert!(
        !entries
            .iter()
            .any(|entry| entry["symbol"] == "dependency_only")
    );
    assert!(
        fs::read_to_string(output.with_extension("coverage.md"))
            .unwrap()
            .contains("| unsupported_precision | unsupported |")
    );
    for symbol in [
        "header_open",
        "header_text",
        "header_log",
        "header_callback",
        "header_vector",
        "unsupported_precision",
        "bad_pointer",
        "Flexible",
        "bad_bits",
        "bad_union",
        "DECLARE",
        "NOT_CONSTANT",
        "WIDE_TEXT",
    ] {
        assert!(report.contains(symbol), "{report}");
    }
    assert!(
        !report.contains("dependency_only"),
        "included headers must not be imported"
    );
    for symbol in [
        "header_long",
        "header_ulong",
        "header_char",
        "header_scalars",
    ] {
        assert!(!report.contains(symbol), "{report}");
    }
    let selected = invoke(&[
        "--function",
        "header_add",
        "--function",
        "header_text",
        "--c-string",
        "header_text:0",
        "--manifest-only",
    ]);
    assert!(
        selected.status.success(),
        "{}",
        String::from_utf8_lossy(&selected.stderr)
    );
    let selected_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output.with_extension("bindings.json")).unwrap())
            .unwrap();
    assert_eq!(selected_json["operations"].as_array().unwrap().len(), 2);
    assert_eq!(selected_json["operations"][1]["parameters"][0], "c_string");
    let invalid_string = invoke(&[
        "--function",
        "header_add",
        "--c-string",
        "header_add:0",
        "--manifest-only",
    ]);
    assert!(!invalid_string.status.success());
    let missing_compiler = invoke(&["--clang", "foster-cbind-missing-compiler"]);
    assert!(!missing_compiler.status.success());
    let built = invoke(&["--skip-unsupported"]);
    assert!(
        built.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let manifest_text = fs::read_to_string(output.with_extension("bindings.json")).unwrap();
    let manifest = foster::foreign::Manifest::parse(&manifest_text).unwrap();
    let document: serde_json::Value = serde_json::from_str(&manifest_text).unwrap();
    assert_eq!(document["operations"].as_array().unwrap().len(), 11);
    let constants = document["constants"].as_array().unwrap();
    let constant = |name: &str| constants.iter().find(|c| c["name"] == name).unwrap();
    assert_eq!(constant("MODE_NEXT")["value"], -2);
    assert_eq!(constant("MODE_ALIAS")["value"], 128);
    assert_eq!(constant("MASK_ALIAS")["value"], 35);
    assert_eq!(constant("CHANGED")["value"], 42);
    assert_eq!(constant("RED")["value"]["g"], 41);
    assert_eq!(constant("LONG_MINIMUM")["type"], "long");
    assert_eq!(constant("ULONG_MAXIMUM")["type"], "ulong");
    assert_eq!(constant("CHAR_BYTE")["type"], "char");
    assert!(
        !constants
            .iter()
            .any(|c| ["DEPENDENCY_ONLY", "GONE", "MARKER"].contains(&c["name"].as_str().unwrap()))
    );
    // The standalone tool also builds reviewed contracts, resolving their paths
    // beside the manifest even when invoked from another working directory.
    let mut reviewed = document.clone();
    reviewed["sources"] = serde_json::json!(["sample source.c"]);
    reviewed["headers"] = serde_json::json!(["sample.import.h"]);
    let reviewed_path = directory.join("reviewed.json");
    fs::write(&reviewed_path, serde_json::to_string(&reviewed).unwrap()).unwrap();
    let reviewed_build = Command::new(&tool)
        .current_dir(root)
        .arg("--manifest")
        .arg(&reviewed_path)
        .arg("--output")
        .arg(directory.join("reviewed.dll"))
        .output()
        .unwrap();
    assert!(
        reviewed_build.status.success(),
        "{}",
        String::from_utf8_lossy(&reviewed_build.stderr)
    );
    let mut generated = fs::read_to_string(output.with_extension("fos")).unwrap();
    assert!(
        generated.contains("header_add(a: &Int, b: &Int)"),
        "{generated}"
    );
    assert!(generated.contains("Returns zero without changing state."));
    assert!(generated.contains("pub type Mode = Int"));
    assert!(generated.contains("pub type ModeAlias = Int"));
    assert!(generated.contains("pub type Flags = Int"));
    assert!(generated.contains("pub grid: List<List<Float>>"));
    generated.push_str(
        r#"
func main() -> Result<Int, CError> {
    assert(LONG_MINIMUM == -2147483648 && ULONG_MAXIMUM == 4294967295 && CHAR_BYTE == 255)
    let scalar_before = try header_calls()
    assert((try header_long(-2147483648)) == -2147483648)
    assert((try header_long(2147483647)) == 2147483647)
    assert((try header_ulong(4294967295)) == 4294967295)
    assert((try header_ulong(0)) == 0)
    assert((try header_char(255)) == 255)
    assert((try header_char(0)) == 0)
    for invalid in [-2147483649, 2147483648] {
        branch header_long(invalid) { Result.Ok(_) -> panic("long overflow reached C") Result.Error(_) -> () }
    }
    for invalid in [-1, 4294967296] {
        branch header_ulong(invalid) { Result.Ok(_) -> panic("unsigned long overflow reached C") Result.Error(_) -> () }
    }
    for invalid in [-1, 256] {
        branch header_char(invalid) { Result.Ok(_) -> panic("char overflow reached C") Result.Error(_) -> () }
    }
    let scalars = Scalars { count: -2147483648, flags: 4294967295, byte: 255, history: [-2147483648, 2147483647] }
    let returned_scalars = try header_scalars(scalars)
    assert(returned_scalars.count == scalars.count && returned_scalars.flags == scalars.flags)
    assert(returned_scalars.byte == 255 && returned_scalars.history == scalars.history)
    scalars.history = [0, 2147483648]
    branch header_scalars(scalars) { Result.Ok(_) -> panic("long array overflow reached C") Result.Error(_) -> () }
    assert((try header_calls()) == scalar_before + 7)
    assert(MASK == 35 && MASK_ALIAS == 35)
    assert(MODE_NEGATIVE == -3 && MODE_NEXT == -2 && MODE_ALIAS == 128)
    assert(FRACTION == 0.25 && WIDE_BITS == -1 && CHANGED == 42)
    assert(mINIMUM() == -9223372036854775807 - 1)
    assert(VERSION == "6.0\nquoted \"value\"")
    assert(UNICODE_TEXT == "\"́\\́")
    assert(CONTROL_TEXT.bytes().hex() == "01080c")
    let red = rED()
    assert(red.r == 230 && red.g == 41 && red.b == 55 && red.a == 255)
    let before = try header_calls()
    let array = aRRAY_VALUE()
    let copied_array = array.copy()
    let array_result = try header_array(array)
    assert(array_result.data == [1,2,3,14])
    assert(array_result.grid[1][0] == 3.5 && array_result.points[1].x == 5.0)
    assert(array_result.name == [97,0,98,255])
    assert(array_result.mode == -3 && array_result.flags == FLAG_HIGH)
    assert(copied_array.data[3] == 4 && copied_array.grid[1][0] == 3.0)
    let mode = MODE_NEGATIVE
    assert((try header_mode(mode)) == -3)
    array.data = [1,2,3]
    branch header_array(array) { Result.Ok(_) -> panic("short array reached C") Result.Error(_) -> () }
    array.data = [1,2,3,4,5]
    branch header_array(array) { Result.Ok(_) -> panic("long array reached C") Result.Error(_) -> () }
    array.data = [1,2,3,4]
    array.grid = [[1.0,2.0],[3.0]]
    branch header_array(array) { Result.Ok(_) -> panic("short nested array reached C") Result.Error(_) -> () }
    array.grid = [[1.0,2.0],[3.0,4.0]]
    array.name = [0,1,2,256]
    branch header_array(array) { Result.Ok(_) -> panic("invalid char byte reached C") Result.Error(_) -> () }
    array.name = [0,1,2,3]
    array.flags = 4294967296
    branch header_array(array) { Result.Ok(_) -> panic("enum overflow reached C") Result.Error(_) -> () }
    let packet = Packet {
        point: Vec { x: 1.25, y: -2.5 }
        tint: Color { r: 255, g: 0, b: 128, a: 255 }
        bounds: Rectangle { width: 10.0, height: 20.0 }
        enabled: true
        delta: -123
        bits: -1
        type_: 1
        c_type: 2
        copy_: 3
    }
    let changed = try header_roundtrip(packet)
    assert(changed.point.x == 3.25 && changed.point.y == -2.5)
    assert(changed.tint.r == 255 && changed.tint.g == 42 && changed.tint.b == 128)
    assert(changed.bounds.width == 11.5 && changed.bounds.height == 20.0)
    assert(changed.enabled && changed.delta == -123 && changed.bits == -1)
    assert(changed.type_ == 1 && changed.c_type == 2 && changed.copy_ == 3)
    assert(packet.point.x == 1.25 && packet.tint.g == 0)
    let copied = changed.copy()
    assert(copied.point.x == 3.25)
    packet.tint.r = 256
    branch header_roundtrip(packet) {
        Result.Ok(_) -> panic("out of range struct field reached C")
        Result.Error(_) -> ()
    }
    assert((try header_calls()) == before + 2)
    let packed = try header_packed(Packed { tag: 7, amount: 10.25 })
    assert(packed.tag == 7 && packed.amount == 20.5)
    header_add(20, 22)
}
"#,
    );
    let compilation = foster::compile(&generated).unwrap();
    assert_eq!(
        foster::vm::run(&compilation).unwrap().to_string(),
        "Result.Ok(42)"
    );
    for optimize in [false, true] {
        let executable = directory.join(format!("structs-{optimize}.exe"));
        foster::native::build_executable(
            &compilation,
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
    let path = output.to_str().unwrap();
    assert!(
        foster::foreign::runtime::exchange(path, &manifest.identity(), 2, 0, false, &[])
            .starts_with(&[1])
    );
    let missing = invoke(&["--function", "missing_function"]);
    assert!(!missing.status.success(), "misspelled selections must fail");
    let mut wrong: serde_json::Value = serde_json::from_str(&manifest_text).unwrap();
    let color = wrong["records"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|r| r["name"] == "Color")
        .unwrap();
    color["fields"][0]["type"] = serde_json::json!("i32");
    let wrong_path = directory.join("wrong.json");
    fs::write(&wrong_path, serde_json::to_string(&wrong).unwrap()).unwrap();
    let error = foster::foreign::build(
        &wrong_path,
        &directory.join("wrong.dll"),
        std::path::Path::new("clang"),
        "wrong.dll",
    )
    .unwrap_err();
    assert!(error.contains("C field type mismatch"), "{error}");

    let mut wrong_array = document.clone();
    let array = wrong_array["records"]
        .as_array_mut()
        .unwrap()
        .iter_mut()
        .find(|record| record["name"] == "Array")
        .unwrap();
    array["fields"][0]["type"]["length"] = serde_json::json!(3);
    wrong_array["constants"] = serde_json::json!([]);
    fs::write(&wrong_path, serde_json::to_string(&wrong_array).unwrap()).unwrap();
    let error = foster::foreign::build(
        &wrong_path,
        &directory.join("wrong-array.dll"),
        std::path::Path::new("clang"),
        "wrong-array.dll",
    )
    .unwrap_err();
    assert!(
        error.contains("C field type mismatch: Array.data"),
        "{error}"
    );

    // A header need not declare any functions to produce a usable Foster module.
    let constants_header = directory.join("constants only.h");
    fs::write(
        &constants_header,
        r#"
#define ANSWER (6 * 7)
#define BINARY "a\0b"
#define UNICODE "caf\xc3\xa9"
enum { FIRST = -4, SECOND };
"#,
    )
    .unwrap();
    let constants_output = directory.join("constants.dll");
    let built = Command::new(&tool)
        .arg("--header")
        .arg(&constants_header)
        .arg("--output")
        .arg(&constants_output)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let mut source = fs::read_to_string(constants_output.with_extension("fos")).unwrap();
    source.push_str("\nfunc main() -> Int {\nassert(SECOND == -3)\nassert(BINARY.bytes().length() == 3 && BINARY.bytes()[1].int() == 0)\nassert(UNICODE == \"café\")\nANSWER\n}\n");
    let compilation = foster::compile(&source).unwrap();
    assert_eq!(foster::vm::run(&compilation).unwrap().to_string(), "42");
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn header_contracts_import_constructor_outputs_and_retained_copies() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory =
        std::env::temp_dir().join(format!("foster-retained-header-{}", std::process::id()));
    fs::create_dir_all(&directory).unwrap();
    let mut contracts: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture.join("retained_inputs.json")).unwrap())
            .unwrap();
    contracts.as_object_mut().unwrap().remove("abi");
    contracts.as_object_mut().unwrap().remove("headers");
    contracts.as_object_mut().unwrap().remove("sources");
    contracts.as_object_mut().unwrap().remove("records");
    let contracts_path = directory.join("contracts.json");
    fs::write(&contracts_path, serde_json::to_string(&contracts).unwrap()).unwrap();
    let output = directory.join("retained_header.dll");
    let built = Command::new(cached_cbind(root))
        .arg("--header")
        .arg(fixture.join("retained_inputs.h"))
        .arg("--source")
        .arg(fixture.join("retained_inputs.c"))
        .arg("--contracts")
        .arg(&contracts_path)
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let coverage: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output.with_extension("coverage.json")).unwrap())
            .unwrap();
    let entries = coverage["functions"].as_array().unwrap();
    assert!(
        entries
            .iter()
            .any(|entry| entry["symbol"] == "store_new" && entry["status"] == "reviewed")
    );
    assert!(
        entries
            .iter()
            .any(|entry| entry["symbol"] == "store_destroy" && entry["status"] == "managed")
    );
    assert_eq!(coverage["counts"]["unsupported"], 0);
    let source = fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &fs::read_to_string(fixture.join("retained_inputs.fos")).unwrap();
    let compiled = foster::compile(&source).unwrap();
    assert_eq!(
        foster::vm::run(&compiled).unwrap().to_string(),
        "Result.Ok(42)"
    );
    assert!(
        fs::read_to_string(output.with_extension("unsupported.txt"))
            .unwrap()
            .trim()
            .is_empty()
    );
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn header_contracts_generate_owned_collections_and_checked_accessors() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory = root.join("target/flexible-header-test");
    fs::create_dir_all(&directory).unwrap();
    let mut contracts: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture.join("flexible_arrays.json")).unwrap())
            .unwrap();
    for field in ["abi", "headers", "sources", "records"] {
        contracts.as_object_mut().unwrap().remove(field);
    }
    contracts["exclude"] = serde_json::json!(["free_ints", "strings_free", "text_free"]);
    contracts["array_policies"] = serde_json::json!({
        "ids": {"count":"count", "release":"release_ids", "null_result":"error"}
    });
    for op in contracts["operations"].as_array_mut().unwrap() {
        match op["symbol"].as_str() {
            Some("optional_shapes") => {
                *op = serde_json::json!({
                    "name":"optional_shapes", "symbol":"optional_shapes",
                    "import":{"parameters":{"first":"optional_record","second":"optional_record"}}
                })
            }
            Some("enumerated_ids") => {
                *op = serde_json::json!({
                    "name":"enumerated_ids", "symbol":"enumerated_ids", "import":{"array_policy":"ids"}
                })
            }
            _ => {}
        }
    }
    let contracts_path = directory.join("contracts.json");
    fs::write(&contracts_path, contracts.to_string()).unwrap();
    let output = directory.join("flexible_header.dll");
    let built = Command::new(cached_cbind(root))
        .arg("--header")
        .arg(fixture.join("flexible_arrays.h"))
        .arg("--source")
        .arg(fixture.join("flexible_arrays.c"))
        .arg("--contracts")
        .arg(&contracts_path)
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        built.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&built.stdout),
        String::from_utf8_lossy(&built.stderr)
    );
    let source = fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &fs::read_to_string(fixture.join("flexible_arrays.fos")).unwrap();
    let compiled = foster::compile(&source).unwrap();
    assert_eq!(
        foster::vm::run(&compiled).unwrap().to_string(),
        "Result.Ok(42)"
    );
    assert!(
        fs::read_to_string(output.with_extension("unsupported.txt"))
            .unwrap()
            .trim()
            .is_empty()
    );
    let coverage: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output.with_extension("coverage.json")).unwrap())
            .unwrap();
    assert!(
        coverage["functions"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["symbol"] == "part_clone" && entry["status"] == "managed")
    );
    // Misspelled annotations must not fall back to an inferred pointer direction.
    for (symbol, spec) in [
        (
            "optional_shapes",
            serde_json::json!({"parameters":{"firzt":"optional_record","second":"optional_record"}}),
        ),
        (
            "optional_shapes",
            serde_json::json!({"parameters":{"first":"out","second":"optional_record"}}),
        ),
        (
            "enumerated_ids",
            serde_json::json!({"array_policy":"missing"}),
        ),
    ] {
        let mut invalid = contracts.clone();
        let ops = invalid["operations"].as_array_mut().unwrap();
        let op = ops.iter_mut().find(|op| op["symbol"] == symbol).unwrap();
        op["import"] = spec;
        let path = directory.join("invalid-partial.json");
        fs::write(&path, invalid.to_string()).unwrap();
        let rejected = Command::new(cached_cbind(root))
            .arg("--header")
            .arg(fixture.join("flexible_arrays.h"))
            .arg("--contracts")
            .arg(&path)
            .arg("--manifest-only")
            .arg("--output")
            .arg(directory.join("invalid-partial.dll"))
            .output()
            .unwrap();
        assert!(
            !rejected.status.success(),
            "accepted invalid partial contract for {symbol}"
        );
    }
}

#[cfg(all(windows, target_arch = "x86_64"))]
#[test]
fn shared_import_rules_and_tagged_union_outputs() {
    use std::{fs, process::Command};
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let fixture = root.join("tests/fixtures/c_bridge");
    let directory = root.join("target/tagged-header-test");
    fs::create_dir_all(&directory).unwrap();
    let output = directory.join("tagged.dll");
    let native = directory.join("native.dll");
    let linked = Command::new("clang")
        .arg("-shared").arg(fixture.join("tagged_calls.c")).arg("-o").arg(&native)
        .args(["-Wl,/export:lib_twice,/export:lib_width,/export:lib_caption,/export:lib_name,/export:lib_skip,/export:lib_wrapped=read_sample,/export:lib_drop=widget_drop"])
        .output().unwrap();
    assert!(
        linked.status.success(),
        "{}",
        String::from_utf8_lossy(&linked.stderr)
    );
    let mut package: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture.join("tagged_calls.json")).unwrap())
            .unwrap();
    package["exports"] = serde_json::json!({"prefix":"lib_","adapters":{"read_sample":"lib_wrapped"},"managed":{"widget_drop":"lib_drop"}});
    let package_path = directory.join("package.json");
    fs::write(&package_path, package.to_string()).unwrap();
    let umbrella = directory.join("umbrella.h");
    fs::write(&umbrella, "#include <tagged_calls.h>\n").unwrap();
    let generated = Command::new(cached_cbind(root))
        .arg("--header")
        .arg(&umbrella)
        .arg("--include")
        .arg(&fixture)
        .arg("--preprocess")
        .arg("--exports")
        .arg(&native)
        .arg("--source")
        .arg(fixture.join("tagged_calls.c"))
        .arg("--contracts")
        .arg(&package_path)
        .args([
            "--function",
            "read_sample",
            "--function",
            "require_sample",
            "--function",
            "sum_samples",
        ])
        .arg("--output")
        .arg(&output)
        .output()
        .unwrap();
    assert!(
        generated.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&generated.stdout),
        String::from_utf8_lossy(&generated.stderr)
    );
    let inventory: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(output.with_extension("exports.json")).unwrap())
            .unwrap();
    assert_eq!(
        inventory,
        serde_json::json!({"direct":["lib_caption","lib_name","lib_twice","lib_width"],"adapted":["lib_wrapped"],"managed":["lib_drop"],"remaining":["lib_skip"]})
    );
    let public = fs::read_to_string(output.with_extension("fos")).unwrap();
    assert!(
        public.contains("pub type Reading")
            && public.contains("pub type Nested")
            && !public.contains("pub type Ignored")
    );
    let preview: Vec<serde_json::Value> =
        serde_json::from_str(&fs::read_to_string(output.with_extension("bulk.json")).unwrap())
            .unwrap();
    let names: std::collections::BTreeSet<_> = preview
        .iter()
        .map(|row| row["symbol"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["lib_twice", "lib_width", "lib_name", "lib_caption"]
            .into_iter()
            .collect()
    );
    let program = fs::read_to_string(output.with_extension("fos")).unwrap()
        + "\n"
        + &fs::read_to_string(fixture.join("tagged_calls.fos")).unwrap();
    assert_eq!(
        foster::vm::run(&foster::compile(&program).unwrap())
            .unwrap()
            .to_string(),
        "Result.Ok(42)"
    );
    let contracts: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fixture.join("tagged_calls.json")).unwrap())
            .unwrap();
    for (case, expected) in [
        ("overlap", "overlapping bulk rules"),
        ("bound", "invalid max_length"),
    ] {
        let mut invalid = contracts.clone();
        if case == "overlap" {
            invalid["bulk_imports"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({"name":"duplicate","names":["lib_twice"]}));
        } else {
            invalid["bulk_imports"][2]["string_result"]["max_length"] = 0.into();
        }
        let path = directory.join(format!("{case}.json"));
        fs::write(&path, invalid.to_string()).unwrap();
        let run = Command::new(cached_cbind(root))
            .arg("--header")
            .arg(fixture.join("tagged_calls.h"))
            .arg("--contracts")
            .arg(path)
            .arg("--manifest-only")
            .arg("--output")
            .arg(directory.join(format!("{case}.dll")))
            .output()
            .unwrap();
        let diagnostic = format!(
            "{}{}",
            String::from_utf8_lossy(&run.stdout),
            String::from_utf8_lossy(&run.stderr)
        );
        assert!(
            !run.status.success() && diagnostic.contains(expected),
            "{diagnostic}"
        );
    }
}
