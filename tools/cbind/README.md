# Standalone C header importer

`cbind` is a Foster program. It invokes Clang, parses Clang's JSON AST with
`std.json`, maps C declarations, validates reviewed contracts, and generates and
builds C adapters and Foster bindings. Its native executable needs Clang and a
Windows x64 C linking toolchain at runtime; it needs neither PowerShell nor an
installed Foster compiler or Rust toolchain.

Build once from the repository root:

```powershell
cargo run --release --bin foster -- build tools/cbind --native --output target/cbind.exe
```

Then run the executable from any directory:

```powershell
./target/cbind.exe --header ./tests/fixtures/c_bridge/fixture.h `
  --source ./tests/fixtures/c_bridge/fixture.c `
  --function fixture_add --function fixture_float `
  --output ./target/imported/fixture.dll
```

For development, the same program runs with `foster run tools/cbind -- ...`.
`cbind --help` prints the command syntax. Options taking lists are repeated,
so paths containing spaces stay single arguments; comma-separated lists are not
interpreted.

The output includes `.fos`, `.dll`, `.schema`, and `.bridge.c` files. The
`.bindings.json`, `.import.h`, `.declarations.tsv`, `.ast.json`, and
`.unsupported.txt` intermediates make conversion inspectable. Use a dedicated
output basename: these generated files are replaced. The generated module
embeds a *module path* naming the bridge for the runtime: by default the
`--output` value exactly as given, normalized to forward slashes, so relative
outputs stay portable. Relative names resolve at run time against
`FOSTER_BRIDGE_DIR`, the current directory, and the executable directory,
trying the full name before the bare file name; absolute names load as given.
Pass `--module-path NAME` to control the embedded name explicitly (for
example, a path relative to the application root), and regenerate when the
bridge moves to a location the resolver cannot reach.
The first successful resolution of each name stays cached in the thread's bridge
registry; changing the working directory or `FOSTER_BRIDGE_DIR` afterwards does
not redirect it. Failed resolutions are retried on the next call.
Use a distinct bridge basename such as `raylib_bridge.dll`; dependent DLLs must
retain their original names beside the bridge.

On Windows x64, explicit `__cdecl` declarations (including API macros such as SDL's
`SDLCALL`) use the default calling convention. The importer recognizes Clang's
trailing cdecl attribute while checking the original parameter and result types.

A reviewed header operation can use `import` in place of a full signature.
Omitted value parameters and scalar returns use the discovered C types and names.
Annotate pointers by their exact native parameter names:

```json
{"name":"GetPosition","symbol":"get_position","import":{
  "parameters":{"window":"borrow","x":"out","y":"out"}
}}
```

`borrow` and `retain` select a registered pointer resource from its C type.
Use `returns:"owned"` for an owning pointer constructor. A `context` resource
adds a call-scoped, lifetime-only first parameter. An `optional_record` role
accepts a `const Record *` as a borrowed Foster `Option<Record>`. Each argument
has its own presence flag. Both input tags and present payloads are validated
before the C call. Direct manifests can use `{"optional_record":"Record"}`.

For functions returning allocated arrays, define a top-level `array_policies`
object in the header contracts:

```json
{"array_policies":{"ids":{"count":"count","release":"free_ids","null_result":"error"}},
 "operations":[{"name":"Devices","symbol":"devices","import":{"array_policy":"ids"}}]}
```

The importer infers the element and count types, omits the native output count
from the Foster signature, and releases the allocation after copying. Include
the release function in discovery. With `null_result:"error"` a null result
fails even at zero count. With `"empty"` a null pointer and zero count produce
an empty list. A non-null zero-length allocation is released under either policy.

Without `--function`, the tool attempts the entire selected header: functions,
value records, enum values, and active object-like macro constants. The report
also accounts for unsupported type declarations, global variables, and macros.
`--function` requests a focused function import and omits constant discovery.
It remains an error to silently deliver an incomplete library: use
`--skip-unsupported` explicitly while working through the report.

Enum members, including aliases and flags, become integer constants such as
`KEY_SPACE`. Primitive macro values become `pub const` declarations, for example
`RAYLIB_VERSION` and `PI`. Value-record macros become factories such as
`rED() -> Color`, since Foster constant initializers do not support records.
The factories construct Foster values and do not call the DLL. Unsigned 64-bit
values use Foster's signed Int bit representation, as do bridge scalar slots.
The minimum Int value also uses a factory: Foster cannot spell its magnitude
as an integer literal in a constant initializer.

Clang evaluates C expressions in their actual target types; the tool does not
translate C expression syntax into Foster. It discovers active macros through
preprocessing, probes static initializers, and builds and runs a small native
constant exporter. This also happens with `--manifest-only`, which skips the
library build, not constant extraction. The `.preprocessed.h`, `.constants.c`,
and `.constants.exe` files expose this stage (the last successful batch when
unsupported macros require splitting). Function-like macros, nonconstant
expressions, non-finite numbers, and unsupported constant types are reported.
Empty preprocessing markers, including header guards, do not declare values.

Generated types uppercase their first letter; generated functions lowercase their first letter. The rest of each name is preserved, with no added `c_`, `C`, or `C_` prefixes. Constants and fields retain their C spelling. Native symbols and C types remain unchanged.

Parameter names and Clang-associated documentation comments are retained in the
manifest and generated Foster source. Names that collide with Foster keywords,
imported modules, or generated locals are disambiguated. Record field comments
appear in the record documentation, because Foster does not accept field doc
comments. These comments are descriptive; ownership contracts remain explicit.

The implementation uses subjectless branches with an implicit unit default for
optional actions; subject matches and value-producing branches remain exhaustive.
JSON strings use `std.json` escaping. Generated Foster string literals use the
language's own escapes and iterate Unicode scalars, preserving control characters
and combining marks without treating grapheme clusters as syntax characters.

Options:

- `--header FILE`: a header to import; repeat to include ownership adapters.
- `--source FILE`, `--library FILE`, `--include DIRECTORY`: sources, linkable
  libraries, and header search paths. Repeat for multiple values.
- `--function NAME`: select an exact C function; missing names are errors.
- `--c-string NAME:INDEX`: explicitly promise a selected `const char *` parameter
  is borrowed UTF-8 without retention. Indexes are zero-based.
- `--contracts FILE.json`: merge reviewed `operations`, `resources`, and `exclude`
  lists into header discovery. Referenced functions must exist in the selection.
- `--skip-unsupported`: allow a partial import and retain its diagnostics.
- `--manifest-only`: write the draft manifest without compiling a DLL.
- `--clang EXE`: compiler executable; defaults to `clang` on PATH.
- `--output FILE.dll`: required output basename.
- `--module-path NAME`: name embedded in the generated module; defaults to
  the `--output` value normalized to forward slashes.

Build a reviewed manifest without rediscovering headers:

```powershell
./target/cbind.exe --manifest ./tests/fixtures/c_bridge/bindings.json `
  --output ./target/imported/reviewed.dll
```

Paths inside reviewed manifests resolve relative to the manifest's directory.
Operations can borrow several owners using parameters such as
`{"resource":"Mesh"}` and `{"resource":"Material"}`. The host checks each
token's bridge, native kind, thread, and call lease before passing a pointer to C.
For boxed value resources, `"pointer":true` passes the address of the stored value.
Constructor parameters may use `"retained":true` to keep a parent alive until
the result is destroyed, or `"consume":true` to transfer its native allocation.
Retained parents cannot be explicitly closed or transferred while children exist.
Consuming calls require `move` at the Foster call site.
Owners of Foster callback registrations currently support ordinary borrowing,
but cannot be retained or transferred into another owner.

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

A copied record can specify `"foster_module":"lib"` to reuse that module's public
type instead of declaring another nominal record. Its C fields are still checked
and serialized against the manifest. This lets optional modules share the root
library's vectors and matrices.

`foster bridge` remains a compiler command that dispatches to the same Foster
implementation; its Rust adapter only embeds and invokes the Foster program.
No C binding policy, JSON decoder, artifact writing, or Clang orchestration is
implemented in that adapter.

The tool captures up to 64 MiB per subprocess output stream and accepts JSON
nesting up to 256 containers. Exceeding either limit is an error. It launches
executables directly with separate arguments, without a command shell.

Only external function declarations belonging to the explicitly requested headers are selected.
Included headers contribute typedef definitions, not additional functions. Macros
and conditional declarations use Clang's preprocessing results. Duplicate function
declarations produce one binding. Typedef chains resolve to supported scalar types:
`_Bool`, plain char, signed/unsigned char, short, int, long, long long, float,
double, and void results (including unsigned integer variants).
Complete structs containing supported scalars or other supported structs are
imported automatically, including typedef aliases, anonymous typedef structs,
and packed structs. Both arguments and results are supported. A C `Color`
becomes a public `Color` Foster record with a `copy()` method and public fields.
Ordinary field names are preserved. Foster keywords, `self`, `copy`, and names
ending with `_` gain an underscore suffix to avoid name collisions.

The C compiler handles native layout, padding, and calling conventions. Generated
bridges copy each field through checked scalar slots, never reinterpret Foster
memory as a C struct. C compile-time checks verify each declared field type.
Records are limited to 32 nesting levels and 8191 scalar slots.

Fixed-size array fields become `List<T>`, including nested arrays and arrays of
value records. Each dimension must have exactly its declared length when passed
to C; mismatches return `CError` before invoking the C function. Returned arrays
are owned copies, and record `copy()` methods copy every element. Plain `char`
array elements use byte values 0–255, preserving embedded NULs without assuming
text encoding. C compile-time checks verify element types and every dimension.
Fixed-array serialization generates loops rather than one statement per element
in both C and Foster. This keeps large and nested array codecs compact, including
callback packets, while preserving field order, dimension checks, scalar range
checks, wire format, schema identity, and the existing record limits.

Reviewed pointer-returning functions can also return copied typed lists. Specify
`"result":{"buffer":"f32","length":"i32"}` and `"release":"unload_samples"`
for a C function returning `float *` with a final `int32_t *` element-count output.
Scalars, enums, and copyable value records are supported; integer byte/char arrays
return `List<Int>`. Use `bytes` for packed `Bytes`. Owned allocations are released
after copying, including validation failures; `borrowed_result:true` copies without
freeing. Use `"const":true` in the result for const-qualified C pointers, independently
of ownership. Counts
and native/wire sizes are checked before copying. See
[typed array result contracts](../../documentation/c-integration.md#reviewed-pointer-and-resource-contracts)
and the executable `tests/fixtures/c_bridge/typed_arrays` fixture files.

Named enums and enum typedefs generate transparent aliases such as
`pub type KeyboardKey = Int`. Enum values remain `KEY_*` constants. Enum
parameters and fields preserve the actual C enum type in the bridge and reject
values outside its integer representation. Unnamed numeric values and combined
flags are allowed; the binding does not invent a closed Foster enum.

Plain `char`, `long`, and `unsigned long` retain their exact C types in bridge
signatures and fields, rather than substituting same-width integer types. All
three use Foster `Int`: char preserves byte values 0–255, and long inputs are
checked against the C target's limits (32-bit long on Windows x64). The same
rules apply to constants, array fields, reviewed output/buffer parameters, and
callbacks. No additional Foster primitive types are needed. Extended types such
as `long double`, complex numbers, and 128-bit integers remain unsupported.

Unannotated pointers, flexible or zero-length arrays, unions, bitfields, unreviewed callbacks,
variadics, static/inline functions, old-style prototypes, and unknown types are reported.
By default any unsupported declaration stops the build after writing the report
and draft manifest. Header types cannot establish retention, ownership, destructor,
or error-handling contracts. Add reviewed operations/resources/callbacks with `--contracts`
following [C integration](../../documentation/c-integration.md), or build a maintained
manifest directly. Resource contracts remove their copyable value records,
dependent records, and unreviewed operations using those records. Destructors and
validity functions are handled by the owner rather than exposed as raw operations.
The [foster-raylib contracts](../../../foster-raylib/contracts.json) (sibling repository) cover file strings,
binary data, and owned Images, including pointer-based image mutation.
The importer does not guess these contracts or modify an existing Foster module.

Callback/context pairs can be reviewed with `callbacks` definitions and callback
operation parameters. Add `c_type` for named callback typedefs so their report
entries are resolved after C type validation. For a complete executable fixture:

```powershell
./target/cbind.exe --header ./tests/fixtures/c_bridge/callbacks.h `
  --source ./tests/fixtures/c_bridge/callbacks.c `
  --contracts ./tests/fixtures/c_bridge/callbacks.contracts.json `
  --output ./target/imported/callbacks.dll
```

The generated methods support borrowed synchronous handlers, owned registrations,
and explicitly polled background notifications; see
[callback contracts](../../documentation/c-integration.md#callbacks) for lifetime and signature limits.

See the [foster-raylib repository](../../../foster-raylib/README.md) (sibling of this one) for a working graphics
UI built from the real raylib header, including returned `Color`/`Vector2` values
and by-value `Rectangle` parameters. Resource IDs stored in integer fields still
need library-specific ownership rules; a structurally copyable record does not
prove that duplicating the underlying native resource is valid.

Validation:

```powershell
./target/release/foster.exe check tools/cbind
./target/release/foster.exe test tools/cbind
./target/release/foster.exe fmt tools/cbind --check
cargo test --release --lib foreign::bridge::tests
cargo test --release --test c_header_tool --test c_integration --test c_pointer_contracts --test c_callbacks
```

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
A field projection can specify a native boolean predicate with
`"guard":"is_valid"`. The generated accessor evaluates it on the selected input
and returns a zero-initialized scalar or record when the predicate fails.

Use `guard_field` in place of a predicate to test a field on the same
input, for example `{"parameter":0,"field":"frames","guard_field":"image.data"}`.
An indexed projection can set `map:true` to copy the selected element's
same-named fields into a result record. It can also select an `element_field`
and apply a native `copy` to create an independent resource. Bounds are checked
before reading the element or invoking its copy function.

An owning by-value struct may declare `owned_fields`. Each entry names its
top-level `field`, a nonzero `live_field` within it (or the field itself), and
its native `release` function. The resource's `destroy` names the generated
cleanup function. An assembling projection uses the same ownership contract:

```json
{"call":"make_pair","guard":"valid_inputs","assemble":{
  "result":"first",
  "arguments":[{"parameter":0,"field":"items"},{"out":"second"},{"parameter":0,"field":"count"}],
  "metadata":[{"target":"count","parameter":0,"field":"count"}]
}}
```

The native return and each output address must initialize distinct owned fields.
A false guard skips the call. If any component is missing after the native call,
the bridge releases every live component and returns a zero-initialized struct.
The resource's normal validity predicate, when supplied, rejects that empty
value. Without a predicate the caller receives a closable empty owner. Integer
metadata is copied only after all components have been acquired.

Use `"project":{"call":"lookup","native_result":"Entry"}` to call a native
function once and copy its result into a reviewed record. Each destination
field selects the identically named, identically typed native field.
Add `"field":"image","copy":"clone_image"` and `creates` to return an
independently owned field from the same native call.

A collection with `"element_destroy":"release_item","live_field":"storage"`
uses the element's nonzero field to identify slots it must destroy before
releasing the outer array (`destroy_count:false`). An operation with
`"project":{"parameter":0,"take":true}` takes the collection and an i32 index
and creates an owned element with matching cleanup. It clears the slot after
allocating the new owner. Invalid indexes and empty slots return a bridge error.

Use collection element `c_string` for owned counted arrays of NUL-terminated
strings. Its counted destructor releases an adopted array. A constructor with
`copy_strings:true` instead copies a borrowed array into bridge-owned storage.
Both forms bound the pointer table and string bytes together to 16 MiB.
A `spread:true` collection parameter passes the items pointer followed by its
count for the duration of the native call. Indexed string projections accept
`"out_of_range":"empty"` to return an empty string for an invalid index.

Copied-result projections expose no native storage.

To return an independently owned resource from a field, use `creates` together
with `project.copy:"NativeDeepCopy"`. The generated accessor invokes that native
copy function before adopting the result; the reviewed copy function must return
an independent allocation. This supports images and other owners nested inside
collection elements. Closing the collection then leaves the copied owner valid.
Header contracts accept generated projections, suppress owned collection element
records, and account for explicit copy hooks as managed coverage functions.


### Native qualifiers and fixed-size copied results

A copied input buffer defaults to a const native pointer. Set `"const": false` on
an input-only buffer when the native prototype takes writable storage. The bridge
passes a private writable copy and discards any changes. `"mutable": true`
continues to return the modified copy as an output. `"nonempty": true` rejects
a zero element count before calling C, including for retained input copies.

A copied `c_string` with `borrowed_result: true` defaults to native `const char *`.
Use `"result_const": false` for a library-owned `char *`. Both declarations
return an independent Foster string after the same bounded read and UTF-8 checks.

A typed buffer result can name a Foster record using `into_record`. For example,
`{"buffer":"u32","length":"i32","count":{"constant":4},"into_record":"Digest"}`
returns a `Digest` whose single field has type `{"array":"u32","length":4}`.
The field name comes from the record. Element types and lengths must agree.
The usual result ownership contract controls copying and release.

A collection may use `"declared": true` when its wrapper is already defined in
a reviewed C header. The bridge checks the types of its `items` pointer and
`count` field at C compile time. A native helper may accept that wrapper by
value for the duration of its call. The collection resource owns the array.

On a single-element numeric or boolean field projection, `"out_of_range":"zero"`
inside `project` returns zero or false when the index is outside the collection.
An invalid owner still fails. Other element operations retain their index checks.

### Per-constructor cleanup and collection access

An owned by-value resource can list `"alternate_destroy":["ReleaseAlias"]` alongside its
default `destroy`. A constructor selects a listed function with `"destroy":"ReleaseAlias"`.
The bridge stores that function with the individual value and uses it on explicit close,
drop, failed validity checks, and status-constructor failure with `failure:"destroy"`.
Retained parents and backing buffers stay alive through cleanup. These resources cannot
be passed as consuming inputs because the native recipient would lose the cleanup choice.

A collection normally calls its destructor with the pointer and count. Set
`"destroy_count":false` inside `collection` for a typed pointer-only deallocator or
a `void (*)(void *)` deallocator. To copy an entire scalar or plain record, pass
the collection as an element parameter and use `"project":{"parameter":0,"element":true}`.
Adding `"out_of_range":"zero"` returns a zero scalar or zero-initialized record.

An owned struct can expose a checked element of a pointer field with
`"project":{"parameter":0,"field":"paths","index":1,"count_field":"count"}`.
Parameter zero supplies the owner and parameter one supplies the integer index.
The bridge checks the pointer, count, and index before indexing. The default failure
is a bridge error. Scalar and record results also support the zero fallback. String
elements use the usual borrowed string copy, scan bound and UTF-8 validation.
The C header must declare a pointer and an integral count. A valid native count
must describe the accessible allocation.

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

### Shared rules, counted inputs, and tagged outputs

A partial import can select a named `import_rules` entry with `"rule":"name"`.
Its parameter roles combine with operation-specific roles. Duplicate roles and
unknown parameter names are errors. Set `success` in a rule to the exact native
success value to expose copied outputs only on success. Each operation opts in
by name. A role such as `"points":{"count":"count"}` pairs a const element
pointer with the immediately following signed or unsigned 32-bit count. The
Foster caller supplies one list and the generated bridge derives its length.

A reviewed operation can reference a named `tagged_outputs` mapping using
`tagged_output`. The native function returns a boolean and fills its first
argument, a pointer to the mapping's `native` type. The remaining arguments
follow the ordinary contract. The logical result is a copied value record.
The discriminator field path `tag` is copied to `destination`. Each entry in
`cases` lists native tag constants and maps destination fields to numeric
source field paths for those tags. Unmatched tags preserve the discriminator
and leave the payload zeroed. Every operation chooses `on_false` explicitly:
`zero` returns a zeroed record and `error` reports the false native status.
See the [tested contracts](../../tests/fixtures/c_bridge/tagged_calls.json).

### Bulk header imports

Use `bulk_imports` in a header contracts file to select reviewed families. A
rule matches an exact native name in `names` or a native prefix in `prefixes`.
`exclude` removes individual names from that rule. `strip_prefix` sets the
public spelling. By default only scalar and enum signatures match, including
a void result. Add `resource` to require a first argument of the registered
native pointer type and borrow it for the call. All remaining arguments must
still be scalars or enums.

```json
{"bulk_imports":[
  {"name":"arithmetic","prefixes":["lib_math_"],"strip_prefix":"lib_"},
  {"name":"window setters","prefixes":["lib_set_window_"],"resource":"Window","strip_prefix":"lib_"},
  {"name":"window title","names":["lib_window_title"],"resource":"Window","strip_prefix":"lib_",
   "string_result":{"max_length":4096,"null":"error"}}
]}
```

A string rule accepts a borrowed `const char *` result. The bridge scans at most
`max_length` bytes and copies the UTF-8 string. Choose `null: "empty"` to
return an empty string for a null pointer or `null: "error"` to report failure.
Owned strings, borrowed resources returned by a call, consuming operations,
and status conversions can use explicit operation contracts. Explicit
operations and lifecycle hooks take precedence. Overlapping rule matches fail.

A bulk import selects its matches, explicit contracts and hooks, and additional
`--function` selections. Header generation also writes `.bulk.json`, including
with `--manifest-only`. This preview lists the rule and native symbol for each
match so a package can review changes when updating a header.

### Importing a public API and reporting binary export coverage

Use `--preprocess` for umbrella headers. cbind runs Clang's preprocessor with
the same Windows target and include paths, then discovers declarations in the
flattened header. This includes declarations from transitive headers. Bridge
compilation and constant evaluation use the original headers and macros.

A `public_api` object in the contracts selects the package interface:

```json
{
  "public_api": {
    "records": ["LibPoint"],
    "aliases": {"LibPoint": "Point"},
    "strip_prefix": "Lib",
    "constants": ["LIB_RGBA32", "LIB_DEFAULT_FLAGS"]
  },
  "exports": {
    "prefix": "Lib_",
    "adapters": {"OpenDefault": "Lib_Open"},
    "managed": {"CloseContext": "Lib_Shutdown"}
  }
}
```

The selected operations, callbacks, constants, and record fields bring in the
value records and enums they reference. Use `records` and `enums` to expose
additional roots. An alias overrides prefix stripping for the public Foster
name while preserving the original C type. Operations are ordered by public
name. Optional `trailing_operations` lists native symbols to place last in
the specified order. Paths in this package manifest are relative to its output
directory when the files share a volume.

The optional constant allowlist works with bulk and exact function selection.
Clang checks each name as a static expression and evaluates its value for the
target. An empty list selects no constants. A missing or unsupported requested
constant fails the import.

Pass `--exports path/to/library.dll` to inventory named Windows DLL exports
with `llvm-readobj --coff-exports`. `exports.prefix` limits the export set.
cbind accounts for direct calls and known lifecycle hooks. Adapter and managed
mappings associate internal C helpers with their underlying DLL symbols.
The four disjoint groups are written to `.exports.json` or the path specified
by `--export-inventory`. The existing selected-header coverage reports continue
to describe the importer diagnostics. Both inventories work with `--manifest-only`.
