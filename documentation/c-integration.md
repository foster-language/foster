# C integration

Foster calls C through explicitly compiled bridges on Windows x86-64. The same
bridge DLL and resource runtime serve VM bytecode and native executables.
`foster bridge` generates a C adapter and ordinary Foster bindings; no new Foster
declaration syntax is needed.

The generator is written in [Foster](../tools/cbind/src/bridge.fos): it validates
the manifest, computes its schema identifier, and emits both source files.
JSON decoding, filesystem operations, and Clang invocation are also Foster code.
The Rust compiler command only embeds and invokes that program. A separately
compiled `cbind.exe` runs without the Foster compiler. Native DLL loading, calls,
and resource storage remain in the runtime. JSON decoding rejects duplicate
object keys; the Foster validator rejects unknown fields and invalid contracts.

For existing headers, [tools/cbind](../tools/cbind/README.md) uses Clang and a
Foster generator to import supported scalar and value-struct functions and build the `.fos` module
and bridge in one command. It reports declarations that require explicit pointer
or resource contracts rather than inferring ownership from C types.

Binding manifests, C sources, headers, and DLLs are trusted native code. The
manifest author must accurately describe allocation, cleanup, and pointer
contracts. Normal Foster callers never receive a pointer or an editable resource
token. C functions must not unwind, use `longjmp` across Foster frames, invoke
unregistered callbacks, or retain temporary input pointers.

## Build and use

Use a Clang-compatible C compiler configured for Windows x86-64 (default: `clang`).

```powershell
cargo run --bin foster -- bridge tests/fixtures/c_bridge/bindings.json --output target/fixture.dll
```

The command produces:

- `fixture.dll`: the native bridge and supplied C sources/libraries.
- `fixture.bridge.c`: inspectable generated adapter.
- `fixture.fos`: typed Foster functions and private resource wrappers.
- `fixture.schema`: the binding contract identifier.

Copy the generated Foster module into the application's source tree and import
it by its file's module name. Its `c_` functions marshal arguments and return
`Result<T, CError>`. For example, the fixture exports `c_add`, `c_create`, `c_get`,
and `c_set`; its owner type is `NativeCounter`. `close()` attempts explicit
closing. An owner that remains live is destroyed when its Foster scope ends,
including an early return, loop transfer, `try` failure, or runtime assertion.

The generated bindings contain the bridge's module path and schema identifier.
Relative module paths resolve at run time against `FOSTER_BRIDGE_DIR`, the
current directory, and the executable directory, trying the full name before
the bare file name; absolute paths load as given. Regenerate bindings when the
bridge moves to a location the resolver cannot reach. Both native executables
and VM programs need the DLL at execution time; native builds do not currently
statically link third-party C code. Dependent DLLs resolve beside the bridge or
in System32, never by searching the working directory.

The first successful resolution of a bridge name is cached in the thread's
bridge registry. Later calls reuse that path without searching the filesystem,
even if the working directory or `FOSTER_BRIDGE_DIR` changes. Set the search
environment before first use. Failed resolutions are not cached and can be retried.

Building always invokes the compiler. There is no bridge cache to become stale
when a transitive header, compiler, source, or linked library changes. Running
an existing native executable or bytecode never invokes the bridge C compiler
implicitly. Building native code may compile mimalloc
when populating the native runtime cache; this is separate from bridge generation.

## Binding manifest

The JSON manifest has `abi: 1`, `headers`, and `operations`. Optional `sources`,
`include_directories`, and `libraries` are filesystem paths relative to the
manifest directory. Libraries are explicit linker input files, such as `.lib`
files. Optional `resources` declares opaque owning pointer types. Unknown fields,
duplicate names, invalid identifiers, and unsupported contracts are errors.

Operations optionally carry `parameter_names`, an array matching `parameters`
(empty strings retain generated names). Operations, records, fields, and constants
may carry a `documentation` string. The generated source preserves documentation
and disambiguates parameter names without changing the C call signature. Generated types uppercase their first letter; functions lowercase their first letter, preserving the remaining spelling. Fields and constants retain their names. C symbols and type names are unchanged.

The optional `constants` array contains `{ "name", "type", "value" }` entries.
Types use the scalar/record/array/enum notation below, plus `"string"` for literal strings.
Values are JSON numbers, booleans, strings, or objects matching the record's
fields. Primitive entries generate `pub const NAME`; record entries generate
`pub func nAME() -> Record` factories. Enum members use integer values so aliases
and flags remain usable. Constants are captured during header conversion and
embedded in the Foster module, with no DLL call on access. Full header discovery
also builds and executes a Clang constant exporter, including in manifest-only mode.
The minimum Int value is emitted as a factory as well, because Foster's literal
grammar cannot represent its positive magnitude in a constant initializer.

```json
{
  "abi": 1,
  "headers": ["counter.h"],
  "sources": ["counter.c"],
  "resources": [
    {
      "name": "Counter",
      "c_type": "Counter",
      "destroy": "counter_destroy",
      "close": "counter_close",
      "close_consumes_on_error": false
    }
  ],
  "operations": [
    {"name": "create", "symbol": "counter_create", "parameters": ["i64"], "result": "void", "creates": "Counter"},
    {"name": "get", "symbol": "counter_get", "result": "i64", "receiver": "Counter"}
  ]
}
```

`c_type` names a C typedef. A constructor has `creates`, `result: "void"`, and a C
return type of `Counter *`. Null reports an error. A non-null result transfers
exactly one owning allocation to Foster. Constructors with status/out-pointer
APIs can use a reviewed status/output-resource contract; see
[status-returning constructors](#status-returning-constructors-with-resource-outputs).

A receiver operation takes `Counter *` as its first C argument. It borrows the
object for the duration of the call and must not free or retain ownership of it.
Generated receiver methods conservatively require mutation access. Calls reject
an incompatible resource kind before passing any pointer to C.

`destroy` has signature `void counter_destroy(Counter *)` and must unconditionally
destroy a live object. It is the fallback cleanup used by `deinit`. Optional
`close` has signature `int counter_close(Counter *)`:

| Close outcome | Ownership |
| --- | --- |
| Zero | C has destroyed the object; clear the Foster token. |
| Nonzero, `close_consumes_on_error: false` | The object remains live; it can be retried or destroyed by `deinit`. |
| Nonzero, `close_consumes_on_error: true` | C has destroyed the object; report the error and clear the token. |

Without `close`, explicit closing invokes `destroy` and succeeds. Closing an
already closed wrapper succeeds; calling another operation on it returns an error.
Owned resources require an unconditional destructor. Borrowed views and context
scopes keep parents alive until their children are released; see
[borrowed native resources](#borrowed-native-resources-and-context-lifetimes).

## Values and wire contract

| Manifest type | Foster binding type | C contract |
| --- | --- | --- |
| `void` | `()` result only | No result payload. |
| `bool` | `Bool` | `_Bool`, only 0 or 1 accepted. |
| `i8`, `i16`, `i32`, `i64` | `Int` | Exact-width signed C integers; narrow inputs are range checked. |
| `u8`, `u16`, `u32`, `u64` | `Int` | Exact-width unsigned C integers; narrow inputs are range checked. U64 preserves all bits, so values above INT64_MAX appear negative in Foster. |
| `f32`, `f64` | `Float` | C float/double. Float32 narrows with a finite-overflow check and widens on return. |
| `{"record":"Color"}` | `Color` | Struct by value, copied field by field. Nested value records are supported. |
| `{"array":"f32","length":4}` | `List<Float>` | Fixed-size record field; exact length checked before C runs. May nest arrays or contain value records. |
| `{"enum":"Mode"}` | `Mode` (alias of `Int`) | Named C enum, preserving its C type and checking its integer range. |
| `char` | `Int` | Plain C char storage as a byte value 0–255, including standalone parameters/results and array fields. |
| `long`, `ulong` | `Int` | Exact C `long` / `unsigned long`, range checked using C target limits; 32-bit on Windows x64. |
| `bytes` parameter | `Bytes` | Two C parameters: `const uint8_t *`, `size_t`. Input is copied and valid only during the call. |
| `c_string` parameter | `String` | One `const char *`. Copied, NUL-terminated UTF-8; interior NUL and invalid encoding are rejected before C runs. |
| `bytes` result | `Bytes` | C returns `uint8_t *` and accepts a final `size_t *` output-length parameter. Required `release` names its deallocator. Foster copies the bytes, then releases the C allocation. |

A copied bytes result can be decoded with `String.from_utf8`. No unbounded
NUL-terminated output scan is performed. Buffers support embedded zero bytes;
an empty bytes result may have a null pointer. Nonempty null output is an error.
Input packets and output buffers are limited to 16 MiB. Oversized allocated
outputs are released before reporting failure.

The generated adapter assigns each C symbol to an exact function-pointer type;
header/signature disagreements fail compilation. The bridge ABI consists of
version/schema queries, operation metadata, call, close, and destroy exports.
Scalar slots are eight little-endian bytes. Signed integers use two's-complement
bits, floats use binary64 bits, and input buffers have an eight-byte length prefix.
C-string lengths include their terminating NUL. No native struct layout is shared.

An optional `records` array declares value structs, for example:

```json
{"name":"Color", "c_type":"struct Color", "fields":[
  {"name":"r", "type":"u8"}, {"name":"g", "type":"u8"},
  {"name":"b", "type":"u8"}, {"name":"a", "type":"u8"}
]}
```

Operation parameters/results refer to these with `{"record":"Color"}`. Record
`c_type` accepts a typedef or `struct Tag`. Each field must be a supported scalar
or another value record, a named enum, or a fixed-size array. Pointer fields,
unions, and bitfields are not imported. Generated C checks field types and uses the C compiler's native ABI,
including packed structs. Generated Foster records expose copied fields and
`copy()`. Keyword fields, `self`, `copy`, and fields ending with `_` gain an underscore suffix. Nesting is
limited to 32 record/array levels and a flattened record to 8191 scalar slots (65528 bytes).
Metadata bits 16..31 carry the fixed result byte count, so small returned structs
do not allocate the 16 MiB buffer used for variable-length byte results.

An optional `enums` array declares `{ "name":"Mode", "c_type":"enum Mode" }`;
`c_type` may also name an enum typedef. These produce transparent Foster aliases,
allowing flag combinations and unnamed values within the C representation's range.
Array dimensions must be positive integers. Every dimension contributes to the
nesting and slot limits. Array fields use owned lists and are deeply copied by
record `copy()` methods; character arrays preserve bytes, including embedded NULs.
Fixed-array encoders and decoders use generated loops in both C and Foster,
including nested arrays, arrays of records, output parameters, and callback
packets. Generated codec size follows the array's type shape rather than its
element count. Every dimension is still checked, and scalar range checks run
for every element. The field-order wire format and schema identity are unchanged;
the existing 32-level nesting and 8191-slot record limits still apply.
Fixed-size array types are not valid top-level operation parameters or results: C array parameters
decay to pointers and require explicit buffer contracts. Constant record values may
contain JSON arrays matching the declared dimensions.

The [foster-raylib](../../foster-raylib) repository (sibling of this one) exercises these bindings in a
graphics UI with a click counter, color slider, and animated rectangle.

Foster's private runtime intrinsics transport these packets as immutable `Bytes`
in both the VM and native backend. `CArguments` builds packets with `ByteBuffer`;
callbacks also accept and return binary packets. Scalar argument slots append in one bulk operation,
and snapshots copy only initialized bytes. Generated bindings reserve the known
wire size once for fixed scalar and value-record inputs. Dynamic inputs use the
same growable builder; `CArguments.with_capacity(bytes)` also supports handwritten
bindings. Reservation does not add padding or change the wire contract. The C-facing ABI uses byte pointers
and lengths, with no hexadecimal conversion. Error responses carry copied UTF-8 messages. Close responses
also carry an explicit consumed flag and signed status; ownership never depends
on guessing from the sign of an error code.

The bridge and wrapper schema identifiers must agree. This identifier detects
stale binding contracts; it is not an authenticity signature. Tokens are unique
within the process, never reused, and checked against resource kind and owning
thread. Internal runtime value sharing does not create another native owner.

Schema IDs use FNV-1a over the decoded JSON tree with sorted object keys and
ordered arrays. Whitespace and object-key order do not affect the ID. Explicit
optional fields remain part of the contract, so adding a default-valued field
can change it. Regenerate the bridge and bindings together after contract edits.

## Reviewed pointer and resource contracts

Header imports accept `--contracts FILE.json`. The file contains `operations`,
`resources`, optional `callbacks`, and an optional `exclude` array of function names. Operations use the
same schema as a manifest and replace discovered operations by name/symbol.
Ownership and retention must be reviewed; the importer cannot infer them from a
pointer type. The call-scoped contracts in the following table must not be
retained by C. Constructor buffers can explicitly opt into retained copies as
described below.

| Contract | Foster interface | C interface |
| --- | --- | --- |
| `{"out":"i32"}` | No input; returned output value | Zero-initialized `int32_t *` |
| `{"inout":{"record":"Point"}}` | Copied `Point` input and updated output | `Point *` to a temporary copy |
| `{"buffer":"u8","length":"i32"}` | `Bytes` input | `const uint8_t *`, `int32_t` element count |
| `{"buffer":"f32","length":"size"}` | `List<Float>` input | `const float *`, `size_t` element count |
| Buffer with `"mutable":true` | Input copy plus updated output | Writable temporary buffer |
| Buffer with `"output":true` | `Int` capacity input plus output | Zero-initialized writable buffer |

Buffer length types are `i32`, `u32`, or `size`. Byte, char, and void buffers use
`Bytes`; other supported scalar, enum, and value-record elements use `List<T>`.
Output-only buffers return the full capacity, including untouched zeroed elements;
use an explicit output parameter for a library's actual written count. Negative,
oversized, or unrepresentable inputs fail before calling C. All temporary native
allocations are freed on success and failure. Mutating a copy leaves the caller's
original Foster value unchanged. Array elements must be wrapped in a value record.

An input buffer may specify `"borrowed":true`, for example
`{"buffer":"f64","length":"size","borrowed":true}`. The generated function
takes `Buffer<Float>`; `i64` and `u64` take `Buffer<Int>`, and `u8` takes
`Buffer<Byte>`. Native calls borrow the initialized backing allocation without
serializing or copying its elements. VM calls stage a temporary C array. Both
keep the owner usable after return and reject mismatched element layouts.

Borrowed inputs are immutable and call-scoped: C must not write, free, or retain
the pointer. Only one borrowed input is supported per operation. Borrowed calls
cannot register callbacks, create resources, or have a resource receiver.
Other scalar arguments and results still use the ordinary wire packet. Narrow
integers, binary32 floats, records, mutable/output buffers, and retained buffers
require the existing copied contracts. The 16 MiB buffer limit also applies to
borrowed storage, including validation before C is invoked. Empty buffers are valid.
The adapter resolves storage from the active bridge call. Borrowed argument
packets contain no raw addresses, and Buffer has no public pointer accessor.

One output is returned directly. Multiple outputs produce `Result_<name>` with
`result` for a non-void C return and `outN` for each output parameter, where N is
its zero-based logical manifest parameter index. Components are copied and framed
with checked lengths; no native pointer is exposed.

A `c_string` result requires `max_length` (1 through 16777216, including the
terminator) and exactly one of `borrowed_result:true` or `release:"deallocator"`.
It copies through the first NUL within that bound, then validates UTF-8. Null and
unterminated strings are errors. Owned strings are released even on failure.
The bound limits scanning; the reviewed C contract must guarantee readable memory
through a terminator or that bound. A `bytes` result can select `length_type` for
its final output-length pointer and can declare `borrowed_result:true` instead of
a deallocator. Output allocation sizes remain bounded by the bridge packet limit.

A typed array result uses `{"buffer":"f32","length":"i32"}` in `result`.
Its C function returns an element pointer and takes a final output-count pointer:
for example, `float *load_samples(int32_t *count)`. `length` is the **element-count**
type (`i32`, `u32`, or `size`), not a byte count. Scalar, enum, and nonempty copyable value-record
elements become owned `List<T>` values; byte and plain-char arrays become `List<Int>`.
Use the existing `bytes` result for packed `Bytes`. Fixed-array elements must be
wrapped in a value record. Strings, native owners, callbacks, and untyped `void`
elements are not supported.

```json
{"name":"load_samples", "symbol":"load_samples",
 "result":{"buffer":"f32","length":"i32"}, "release":"unload_samples"}
```

The reviewed contract must guarantee that the returned pointer is readable for
the reported number of elements. Exactly one of `release` or `borrowed_result:true`
is required. A release function receives the original non-null element pointer
once after copying, including on count or output-capacity failure. Null pointers
are allowed only with a zero count; a non-null empty allocation is still released.
Counts must be nonnegative, and both native storage size and serialized output
must fit the 16 MiB limit. Records are copied field by field, including nested
fixed-array fields; native padding and alignment never enter Foster storage.

Borrowed array results are copied too and are never freed by the bridge. For a C
return type such as `const double *`, add `"const":true` inside the result object.
Const qualification does not determine ownership: either cleanup choice is valid
with a compatible C deallocator when owned. Returned storage must remain readable throughout
the call's copy. Input-only buffer flags (`mutable`, `output`, `borrowed`, `retained`) do not
apply to results. The count type belongs inside the result object; `length_type`
remains exclusive to `bytes` results. Other output parameters may coexist and use
the usual `Result_<name>` record, with `result` containing the copied list. APIs
without a final output-count parameter need an explicit C adapter.

Resource declarations can set `by_value:true` for owning C structs such as raylib
`Image`. The bridge boxes the returned struct and calls its by-value `destroy`
function exactly once before freeing the box. An optional `valid` predicate
rejects invalid constructors after calling their destructor. Such a destructor
must accept invalid/empty values. These owners cannot also specify a custom
fallible `close` contract. Operations normally pass the boxed value by value;
`receiver_pointer:true` passes its address for native mutation. Pointer owners
continue to pass their native pointer. Owners support explicit idempotent close
and scope cleanup through `CResource`; copying a value record never creates an owner.

### Constructor outputs and retained input copies

A `creates` operation may also declare `out`, `inout`, and mutable/output buffer
parameters. It returns `Result_<name>` with an owned `resource` field and the
usual `outN` fields, using logical manifest parameter indexes. Constructors
without outputs return the native owner directly. The low-level equivalents are
`CBridge.create_outputs` and `subscribe_outputs`, returning `CConstruction` with
`resource` and a framed `outputs` packet. The host adopts the resource before
reporting native or output-packet failures; generated wrappers own it before
decoding individual outputs, so errors destroy the partial result.

A constructor buffer parameter can use
`{"buffer":"u8","length":"i32","retained":true}`. It still borrows `Bytes`
at the Foster call site; typed buffers borrow `List<T>`. The bridge allocates an
independent native copy before calling C, including properly laid-out value
records and their fixed-array fields. C may retain that pointer until the
returned resource is destroyed, but must not write or free it. Foster inputs
can be changed or dropped as soon as the constructor returns.

Retained buffers require `creates` and cannot also be `borrowed`, `mutable`, or
`output`. Multiple retained inputs and empty buffers are supported. The native
destructor runs before the copies are freed. A failed, nonconsuming close keeps
them alive for retry; a consumed close releases them. Consuming a native owner
moves its retained copies to the newly created owner. Validation, allocation,
constructor, and output-capacity failures clean up the copies. The usual 16 MiB
native-storage and wire bounds apply. Retention is an explicit reviewed contract;
header discovery does not infer it from a pointer type.

See `contracts.json` and `resources.fos` in the [foster-raylib](../../foster-raylib) repository for an
Image creation, resize, PNG export/import, and cleanup example.

## Callbacks

A reviewed `callbacks` entry describes copied argument values, the handler method,
and delivery. Each corresponding operation parameter consumes two adjacent C
parameters: the function pointer and `void *context`. The callback itself takes
that context as its last parameter. For example:

```json
"callbacks": [
  {"name":"Visitor", "method":"visit", "parameters":["i32"],
   "result":"i32", "delivery":"direct", "failure":"zero"}
]
```

When importing a named C callback typedef, add `"c_type":"Visitor"` to its
callback definition. The importer verifies that the typedef was discovered and
the generated C checks its complete function-pointer type. This resolves the
typedef's unsupported-report entry as well as reviewed operations using it.

An operation parameter `{"callback":"Visitor"}` generates a generic Foster
handler parameter. The handler supplies `visit(value: Int) -> Int`; it can
mutate its own state. The wrapper borrows it until the C call returns. C must not
retain either the callback or its context after that call.

`{"callback":"Visitor", "retained":true}` requires an operation with `creates`
and an owning resource contract. Call the generated constructor with
`move handler`. The returned resource owns the handler, rejects borrowed captures,
and cannot cross a remote boundary. Its destructor must unregister and quiesce
native callbacks before returning. Explicit close and scope cleanup destroy the
native registration first, then release the handler. Failed registration releases
the handler too.

`"delivery":"direct"` invokes Foster only on the registering thread. Wrong-thread
and recursive calls fail without executing the handler. A non-void result requires
`"failure":"zero"`: C receives an all-zero value if the handler fails; the enclosing
wrapper or `check_callbacks()` reports the failure as `CError`. Foster failures do
not unwind across the C boundary.

`"delivery":"queued"` requires a retained, void-returning callback. C threads copy
events into a bounded queue (4096 events, 16 MiB total). Call
`registration.poll_callbacks()` on the owner thread to deliver the snapshot pending
at entry. Handler failures are reported after processing that snapshot; later events
remain for the next poll. Queue overflow is reported and the overflowing event is
not enqueued. This is explicit polling, not an implicit event loop.

Callbacks currently accept scalars, enums, and copied value records (including
array fields). Pointer arguments, borrowed callback buffers, context-free callbacks,
multiple callback pairs in one operation, and nested callable fields in retained
handlers are not supported. In particular, raylib's context-free audio callbacks
need an additional adapter contract; importing their declaration alone does not
make them safe to retain.

Generated DLLs export `foster_c_callbacks_init` only when needed. Runtime callback
ABI version 1 installs a packet dispatcher; opaque monotonic tokens identify
handlers. Neither a Foster object address nor a C function address enters Foster
source. Stale tokens fail instead of dereferencing released handler memory.

Generated packet adapters borrow their `Bytes` input and return owned `Bytes`.
The native boundary keeps the input owner live until the adapter returns and
releases it on success and failure. Custom packet adapters may also consume their
input; then the adapter owns its cleanup. Borrowed packet storage is call-scoped,
and replies transfer ownership back to the bridge.

The complete handler and registration example is in
[`tests/fixtures/c_bridge/callbacks.fos`](../tests/fixtures/c_bridge/callbacks.fos),
with its matching header and manifest alongside it. `tests/cbridge/c_callbacks.rs` runs
it on the VM and both native optimization modes.

## Generated scalar call stubs

Regenerating a bridge selects scalar stubs automatically for operations with up to
256 scalar or enum inputs and a scalar or void result. Constructors, resource
receivers, records, arrays, strings, buffers, output parameters and callbacks use
the ordinary packet path. No Foster syntax changes are needed.

Native lowering places scalar bits and kind tags in an aligned stack frame. The
versioned `foster_c_scalars_v1` entry checks argument counts, kinds and C ranges,
then calls the C symbol through its generated C signature. This avoids building,
growing and snapshotting a `CArguments` byte buffer. The compiler still constructs
the generated argument record, and results retain the checked response envelope;
this is not an allocation-free call or an exposed arbitrary function pointer.
The VM stages the same scalar cells and uses the same checked stub.

Handwritten bindings can use `CBridge.call_scalars(operation, values)`, where
`values` is `()` or a record containing at most 256 `Int`, `Float` or `Bool`
fields in lexical field-name order. Generated bindings use sortable slot names to
preserve manifest parameter order. Wrong shapes, counts, kinds and ranges return
`CError`. Libraries lacking scalar stubs must be regenerated and rebuilt before
using this method. Schema checking and rejection inside remote tasks still apply.

## Scope and limitations

Use generated bindings for ordinary application code. `std.ffi.CBridge`,
`CArguments`, `CValue`, and `CResource` also support handwritten binding wrappers.
Their fields are private; only the bridge runtime can adopt an allocation.

Calls are synchronous and are rejected inside remote tasks. Concrete resource
transfers are rejected by the type checker; VM transfer checks and native
specialization checks also cover resources hidden behind generic wrappers.

This implementation does not expose native memory as Foster references or buffers, and does not support arbitrary callback signatures, variadic functions, unions, bitfields or buffers of pointers,
transferring resource ownership outside reviewed constructors, unrestricted header importing, cross compilation, relocatable package
bundling, or Linux/macOS. These require additional contracts, rather than exposing
unchecked pointers through the initial API.

The executable fixture and VM/native parity tests live in
`tests/fixtures/c_bridge` and `tests/cbridge/c_integration.rs`. Struct import, nested and
packed layouts, range checks, and both native optimization modes are covered by
`tests/cbridge/c_header_tool.rs`.

## Built-in function coverage

Every header import writes `<output>.coverage.json` and `<output>.coverage.md`
beside its other artifacts, before enforcing unsupported-declaration errors.
This also applies to `--manifest-only` and `--skip-unsupported`. Reports are
regenerated from the selected headers and current reviewed contracts on each run.
`--function` restricts the inventory to that selection; included dependency headers
do not contribute functions. Repeated declarations count once by C symbol.

The JSON format has `version: 1`, `scope: "selected_header_functions"`, `counts`,
and a `functions` array. Each function has `symbol`, `status`, and `detail`:

- `generated`: an automatically mapped callable operation.
- `reviewed`: a callable operation supplied by reviewed contracts or explicit `--c-string` annotations, including adapters.
- `managed`: a resource destructor, close function, validity predicate, or copied-result deallocator used by the bridge.
- `excluded`: explicitly excluded without a callable or managed role.
- `unsupported`: no binding or managed role, with its diagnostic where available.

These categories are exclusive and sum to `total`. Callable operations take
precedence over lifecycle hooks, which take precedence over exclusions. Detail
names the Foster operation or resource hook; multiple bindings for one C symbol
are listed together. The JSON also retains the full unsupported-declaration
`diagnostics`, including types, globals, and constants. Those declarations are
not part of the function totals. Markdown provides the same counts and a function
table. Entries follow first declaration order for stable regeneration.

A `--manifest` build alone does not rediscover headers and does not emit a header
coverage inventory: a reviewed manifest cannot reveal omitted declarations.


## Flexible counts, string arrays, and resource projections

Array results keep `buffer` and `length` and can add either `count_position` or
`count`. `count_position` is the zero-based position of the hidden native count
pointer among the actual C arguments, including a receiver and expanded buffer
arguments. Without either option, the count pointer is appended.
`length` specifies its integer type (`i32`, `u32`, or `size`).

```json
{"name":"load", "symbol":"load", "parameters":["i32","i32"],
 "result":{"buffer":"i32","length":"i32","count_position":1},
 "release":"unload", "release_count":true}
```

This describes `int32_t *load(int32_t, int32_t *count, int32_t)` and cleanup with
`unload(pointer, count)`. `release_count:true` passes the original native count
as the second deallocator argument, including on output-copy failures. An owned
allocation must be releasable with its reported count. An independent count is
required to recover safely from a library that reports a corrupt count.

A derived `count` omits the hidden native count argument. It supports
`{"parameter":0}` for an integer argument, `{"parameter":0,"field":"width"}`
for a record/resource field, `{"receiver":"width"}`, `{"constant":4}`, and
`{"product":[...factors...]}`. Field paths contain dotted identifiers only.
Products contain 1..16 factors; native fields must be integral. Every factor and
multiplication is checked against the 16 MiB bound before the native call.
Derived result counts use this pre-call metadata and must describe the returned
allocation; use an output count pointer for a count produced by the call.

Input buffers may also specify `count`. Their normal native count argument is
omitted, and the provided list/byte length must equal the derived count. To pass
an existing native count elsewhere, declare it as an ordinary integer parameter
and reference it from `count`. This supports pointer/count arguments separated
by other C parameters. Length mismatches fail before calling C. Counts represent
elements for typed buffers and bytes for raw byte/char/void buffers.

`{"buffer":"c_string","length":"i32"}` takes a borrowed `List<String>` and
stages a native `char **` with independent NUL-terminated copies. Set
`string_const:true` on an input for `const char **`. Embedded NUL bytes are
rejected before the call. Native code must not free, retain, or replace the
staged pointers. These arrays cannot be mutable, output-only, borrowed native
storage, or retained inputs. A derived input `count` works here too.

The same buffer type in a result returns an owned `List<String>` and requires a
per-string `max_length` bound. Each string is copied and validated as UTF-8.
Empty strings and empty arrays are valid; null entries and unterminated strings
are errors. Choose either `borrowed_result:true` or `release`; an owned array's
release function must free the complete array and its strings, optionally taking
the native count through `release_count:true`. The array is released even if UTF-8
decoding or copying fails. Native storage, pointer counts, and aggregate copied
output are bounded. All returned pointers must be readable through their reported
counts and each string's terminator or declared scan bound.

A resource can own an entire native array without a handwritten container:

```json
{"name":"Animations", "c_type":"FosterAnimations", "by_value":true,
 "destroy":"UnloadAnimations",
 "collection":{"element":"Animation","length":"i32","count_position":0}}
```

Here `FosterAnimations` is a generated C container type; choose a name absent from
the headers. A `creates:"Animations"` operation calls a native function returning
`Animation *` with the configured count pointer (or derived collection `count`).
The owner contains both allocation and count. Closing it calls
`UnloadAnimations(Animation *, int32_t)` once and frees the generated container.
The native destructor owns cleanup of nested native allocations. Collections
require `by_value:true` and cannot add custom `valid` or fallible `close` hooks.
Collection constructors currently cannot retain input buffers or consume resource
arguments. The owner remains opaque and cannot expose a native pointer to Foster.

A parameter `{"resource":"Animations","element":true}` adds an adjacent Foster
`Int` index after the owner parameter. The bridge checks the live owner and index,
then passes just the selected native element by value to C. `pointer:true` passes
its address. Negative and out-of-range indexes fail before C runs. Elements are
borrowed for that call and cannot be retained or consumed independently. Whole
collection values can be projected. Ordinary native operations use checked
element parameters or a by-value wrapper declared in a reviewed C header.

An operation can specify `project` to generate an accessor instead of requiring
its `symbol` to exist in a header:

```json
{"name":"animation_frames", "symbol":"foster_animation_frames",
 "parameters":[{"resource":"Animations","element":true}], "result":"i32",
 "project":{"parameter":0,"field":"keyframeCount"}}
```

`project` selects either `parameter:N` (a resource or copied record) or
`receiver:true`, followed by a checked dotted `field` path. Native field types
are checked by the C compiler. Results may be copied scalars/records, copied
bounded strings, or copied arrays with derived counts. A whole collection's
`count` field can be projected using a receiver. Fixed array fields reject counts
that exceed their actual C capacity, and string scans are clamped to that capacity.
Copied-result projections expose no native storage.

To return an independently owned resource from a field, use `creates` together
with `project.copy:"NativeDeepCopy"`. The generated accessor invokes that native
copy function before adopting the result; the reviewed copy function must return
an independent allocation. This supports images and other owners nested inside
collection elements. Closing the collection then leaves the copied owner valid.
Header contracts accept generated projections, suppress owned collection element
records, and account for explicit copy hooks as managed coverage functions.


## Borrowed native resources and context lifetimes

A borrowed resource owns only its opaque Foster registration, never the native
allocation. Declare both its lifetime and its explicit close policy:

```json
{"name":"TextureView", "c_type":"Texture", "by_value":true,
 "borrowed":{"lifetime":"parent", "close":"invalidate"}}
```

A constructor must identify the logical resource parameter that supplies its
lifetime (the index includes other manifest parameters):

```json
{"name":"target_texture", "symbol":"GetTargetTexture",
 "parameters":[{"resource":"RenderTarget"}], "result":"void",
 "creates":"TextureView", "borrows":0, "preserves_views":true}
```

The host pins that parent and all its retained ancestors until the view is
closed or dropped. A view may outlive the parent's Foster binding. Nested views
and owners retaining a view preserve this dependency chain. Explicit parent
close, ownership transfer, and potentially invalidating operations fail while
views remain. Calls lease all ancestors, including across synchronous callbacks.
A by-value view copies a native header; its referenced storage remains shared.
It does not acquire the native destructor.

`close:"invalidate"` closes just the registration (and frees a boxed header),
releases its lifetime pins, and makes subsequent calls fail. Repeated successful
close succeeds. `close:"forbid"` rejects explicit close and leaves the view usable;
dropping the binding still releases its registration and lifetime pins. Borrowed
kinds cannot declare `destroy`, native `close`, collection ownership, or consuming
parameters. Borrowed constructors cannot register callbacks, consume resources,
or own retained input-buffer copies. Callback owners cannot supply a borrowed
result's lifetime.

All operations accepting a borrowed resource, including receivers and nested
view constructors, must declare `preserves_views:true`. This is a reviewed C
contract: every reachable native allocation and shared header must stay valid
and keep its identity/layout. Stable content updates can satisfy it; freeing,
reallocating, replacing backing storage, or leaving stale copied headers cannot.
Operations without this promise fail while their resource or any retained
ancestor has live views. The bridge cannot infer arbitrary native side effects;
all native APIs that can invalidate this storage must participate in the same
resource/context contracts.

Borrowed pointer kinds can use `const:true` to preserve native const qualifiers.
For an inline field, use `project:{"parameter":0,"field":"texture","address":true}`
to return its address, or omit `address` for a by-value view. The projection's
source must be the same resource as `borrows`; copied-record temporaries cannot
supply its lifetime. Borrowed projections need no deep-copy helper. A truly
process/bridge-image-lived getter can instead use `lifetime:"static"`, with no
`borrows` or projection. The bridge image stays loaded with the view; this does
not make context-owned global data static.

For libraries with global initialization/teardown, declare an owned scope:

```json
{"name":"Window", "c_type":"FosterWindow", "by_value":true,
 "context":true, "destroy":"CloseWindow", "valid":"IsWindowReady"}
```

The generator supplies the marker C type. Its constructor invokes a void native
initializer with the manifest arguments; `valid`, when supplied, is a zero-arg
boolean predicate. Cleanup invokes the zero-arg destructor. One scope of each
kind can be active per loaded bridge image, across threads. Failed initialization
runs cleanup and permits retry. Borrowed views pin the scope, delaying teardown
and preventing a second initialization even after its Foster binding is dropped.
A context parameter must be `{"resource":"Window","lifetime_only":true}`;
it resolves and leases the scope but contributes no C argument. The same option
can attach an ordinary resource's lifetime to a native global getter. Contexts
cannot be consumed. Annotate every relevant global operation with its scope.

Lifetime-aware bridges export `foster_c_resource_rules_v1` and require resource
resolver initialization version 2. Resource-kind flags describe borrowed,
close-forbidden, static, and context rules. Resolver action 4 records a borrowed
constructor's lifetime source. The host checks creation metadata against these
rules and rejects missing parents; an older resolver cannot silently bypass them.


## Status-returning constructors with resource outputs

A C API can return a status and write its resource through an output parameter.
Keep the logical `result:"void"` and `creates`, and add an explicit constructor
contract and one `out_resource` parameter in its native argument position:

```json
{"name":"open", "symbol":"NativeOpen",
 "parameters":["c_string", {"out_resource":"Connection"}, {"out":"i32"}],
 "result":"void", "creates":"Connection",
 "constructor":{"status":"i32", "success":0, "failure":"destroy"}}
```

For a pointer resource `Connection`, the exact native signature is
`int32_t NativeOpen(const char *, Connection **, int32_t *)`. For a
`by_value:true` resource, its output is `Connection *` pointing to a zeroed box.
Pointer outputs start as null. The output resource can appear anywhere in the
manifest parameter list; adjacent pointer/count and callback/context arguments
still expand normally. It contributes no Foster argument or copied output field.
The example returns an owner and `out2`; copied-output field numbers continue to
use logical manifest indexes. With no other outputs, the result is simply
`Result<NativeConnection, CError>`.

`constructor.status` is the native return type: `bool`, fixed-width integer types,
or Windows `long`/`ulong`. `success` is a matching JSON boolean or an integer within
that type's range and Foster's signed 64-bit integer range. Only equality with
this explicit value means success; no sign or truthiness convention is inferred.
A successful status with a null pointer output fails. The resource's optional
`valid` predicate still applies after success.

The required failure rule describes what the native function leaves behind:

- `destroy`: a non-null pointer output is passed to the resource destructor. A
  by-value output always receives native cleanup before its box is freed, so its
  destructor must accept zero-initialized and partially initialized failure values.
- `discard`: native code has already released any failure allocation or has
  transferred no ownership. The bridge ignores the output and frees only a
  by-value box. It does not inspect or destroy a possibly stale pointer output.

Neither rule adopts a failure result. On success the usual native destructor and
validity rules apply, independently of the failure policy. Retained input copies
remain live during partial-result destruction and attach to the owner only after
native success. Retained callback registrations are also supported; their cleanup
must unregister and quiesce callbacks before returning. Subsequent validation,
serialization, or Foster decoding failures release any adopted resource exactly
once. Borrowed resource outputs retain their declared lifetime/close rules.

This contract applies to one ordinary resource output. It cannot create context
markers or collection wrappers, use projections, or consume input resources;
those need separate native ownership/transfer rules. Header imports accept
these reviewed contracts and report their native symbols as reviewed coverage.

### Native status on ordinary operations

An operation with logical `result: "void"` can declare `"status": {"type": "i32", "success": 0}`.
The native return type and exact success value follow the constructor rules. Success returns
the usual copied outputs, or unit when there are none. On failure, both this contract and
status-returning constructors report the native code in `CError.status` and the bridge
diagnostic in `CError.message`. Boolean codes use 0 or 1. Unsigned 64-bit codes preserve
their bit pattern in Foster's signed `Int`. Outputs are available only on success.


At the bridge ABI boundary, call status 7 with an output length of exactly eight
bytes carries the native failure code in one little-endian slot. The host copies
that slot into response envelope tag 2, followed by the UTF-8 diagnostic.

For copied inputs, a reviewed non-const native pointer can receive a private writable
copy while the Foster argument stays immutable. Fixed-size pointer results can populate
a single-array-field record, and indexed collection projections can declare a zero
fallback. See the [cbind contract examples](../tools/cbind/README.md#native-qualifiers-and-fixed-size-copied-results).

Reviewed constructors can select per-instance cleanup for owned native values.
Collection accessors can copy entire elements, and struct projections can index
pointer fields using an explicit sibling count. See the
[cbind ownership and indexing contracts](../tools/cbind/README.md#per-constructor-cleanup-and-collection-access).
