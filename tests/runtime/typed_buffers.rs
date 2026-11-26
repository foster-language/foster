#[test]
fn buffer_views_cannot_escape_the_owner() {
    let source = r#"
import core.buffer
import core.buffer.Buffer
import core.buffer.BufferView
func escaped(owner: &Buffer<Int>) -> BufferView<&[owner] Buffer<Int>> {
    let local = buffer::integers(4, 0)
    local.view(0, 4)
}

func main() -> Int {
    let owner = buffer::integers(4, 0)
    escaped(& owner).read(0)
}
"#;
    assert!(foster::compile(source).is_err());
}

#[test]
fn named_buffer_view_groups_preserve_owner_lifetimes() {
    let source =
        include_str!("../fixtures/programs/buffer_view_named_groups.fos").replace("\r\n", "\n");
    foster::compile(&source).unwrap();
    // A successful method match must not hide the live view's owner dependency.
    let moved = source
        .replace("assert(owner.read(0) == 7)", "let moved = move owner")
        .replace("    owner.read(1)\n", "    42\n");
    let error = foster::compile(&moved).unwrap_err();
    assert_eq!(error.code.as_deref(), Some("E0401"), "{error}");
    let wrong = format!(
        "{source}\nfunc wrong(owner: &Buffer<Int>, other: &Buffer<Int>, window: &BufferView<&[other] Buffer<Int>>) -> Int {{ inspect(owner, window) }}"
    );
    let error = foster::compile(&wrong).unwrap_err();
    assert!(
        error.message.contains("&[owner]") && error.message.contains("&[other]"),
        "{error}"
    );
}

#[test]
fn buffer_ownership_and_element_types_are_checked() {
    for body in [
        "let b = buffer::integers(4, 0)\nlet v = b.view(0, 4)\nlet moved = move b\nv.read(0)",
        "let b = buffer::integers(4, 0)\nlet v = b.view(0, 4)\nlet xs = b.into_list()\nv.read(0)",
        "let b = buffer::integers(4, 0)\nb.write(0, 1.5)\n0",
        "let b = buffer::integers(4, 0)\nb.copy()\n0",
        "let b = buffer::integers(4, 0)\nb.storage.clear()\n0",
    ] {
        let source = format!("import core.buffer\nfunc main() -> Int {{\n{body}\n}}");
        assert!(
            foster::compile(&source).is_err(),
            "unexpectedly compiled {body}"
        );
    }
}
#[test]
fn scalar_buffer_access_lowers_to_checked_indexing() {
    let compilation = foster::compile(
        r#"
import core.buffer
func main() -> Int {
    let values = buffer::integers(4, 0)
    values.write(3, 42)
    values.read(3)
}

"#,
    )
    .unwrap();
    let ir = foster::native::emit_ir(&compilation).unwrap();
    // Borrowed receivers may retain descriptor dispatch to read. Its implementation
    // must still use checked indexing, and scalar copying needs no dynamic dispatch.
    assert!(
        ir.contains("borrowed_field_index"),
        "missing checked read: {ir}"
    );
    let ir = ir
        .split("function main(")
        .nth(1)
        .unwrap()
        .split("\n}\n")
        .next()
        .unwrap();
    assert!(ir.contains("StoreIndex {"), "missing checked write: {ir}");
    assert!(
        !ir.contains("name: \"copy\""),
        "scalar copy dispatch remains: {ir}"
    );
}

#[test]
fn borrowed_buffer_reads_do_not_create_owned_backing_temporaries() {
    let compilation = foster::compile(include_str!(
        "../fixtures/programs/typed_buffer_read_cleanup.fos"
    ))
    .unwrap();
    let ir = foster::native::emit_ir(&compilation).unwrap();
    assert!(
        ir.contains("borrowed_field_index"),
        "missing borrowed checked read: {ir}"
    );
    assert!(
        !ir.contains("field: \"storage\", by_reference: false"),
        "owned backing temporary remains: {ir}"
    );
}

#[test]
fn byte_field_reads_borrow_the_record_storage() {
    let c = foster::compile(
        r#"
import core.bytes.Bytes
import core.byte
type Packet { payload: Bytes }
func octet(packet: &Packet, index: Int) -> Byte { packet.payload[index] }
func main() -> Int {
    let packet = Packet { payload: Bytes.from([Byte.unchecked(7)]) }
    octet(packet,0).int()
}
"#,
    )
    .unwrap();
    let ir = foster::native::emit_ir(&c).unwrap();
    assert!(ir.contains(".payload["), "{ir}");
}

#[test]
fn last_use_buffer_argument_transfers_its_owner_to_a_direct_helper() {
    let compilation = foster::compile(
        r#"
import core.bytes.Bytes
import core.byte
type Packet { payload: Bytes }
func peek(data: &Bytes, i: Int) -> Int { data[i].int() }
func inspect(packet: &Packet, i: Int) -> Int { peek(packet.payload,i) }
func main() -> Int {
    let packet = Packet { payload: Bytes.from([Byte.unchecked(7)]) }
    inspect(packet,0)
}
"#,
    )
    .unwrap();
    let text = foster::native::emit_ir(&compilation).unwrap();
    let body = text
        .split("function inspect(")
        .nth(1)
        .unwrap()
        .split("\n}")
        .next()
        .unwrap();
    assert!(body.contains("MoveOut { by_reference: false"), "{body}");
}

#[test]
fn consumed_buffers_become_growable_lists() {
    let source = r#"
import core.buffer
func main() -> Int {
    let empty = buffer::integers(0, 5).into_list()
    empty.push(7)
    let values = buffer::integers(2, 5).into_list()
    values.push(9)
    empty[0]+values[1]+values[2]
}
"#;
    let compilation = foster::compile(source).unwrap();
    let exe = std::env::temp_dir().join(format!(
        "foster-into-list-{}{}",
        std::process::id(),
        std::env::consts::EXE_SUFFIX
    ));
    foster::native::build_executable(
        &compilation,
        &exe,
        foster::native::CompileOptions { optimize: true },
    )
    .unwrap();
    let output = std::process::Command::new(&exe).output().unwrap();
    std::fs::remove_file(exe).unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "21");
}
