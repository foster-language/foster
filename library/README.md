# Foster standard library

If you are learning the language, work through [Getting started](../documentation/getting-started.md)
first. This page covers choosing and using library APIs.

The standard library provides text, collections, iteration, error values, time,
randomness, and host I/O. Foundational types live under `core`; general-purpose
facilities live under `std`. Import modules explicitly: Foster has no prelude
that imports their declarations for you. Import-free programs have only the minimal
bootstrap surface. Imports expose public declarations and bind the final module
component for qualification; see [import syntax](../documentation/language-design.md#source-files-and-modules).

Start with the [core overview](core.fos) for foundational values and contracts,
or the [standard overview](std.fos) for collections, algorithms, and host services.

For C libraries, use generated bindings backed by `std.ffi`; the
[C integration guide](../documentation/c-integration.md) describes bridge builds, supported
wire types, and owning resource wrappers on Windows x86-64.

PCM speaker playback is provided by [`std.audio`](std/audio.fos); see the
[sine-wave example](../examples/audio_output.fos). It requires a working default
audio device. Linux builds need the ALSA development package (`libasound2-dev`
on Ubuntu); no external player or codec is needed.

The `.fos` files here are the authoritative implementation and API documentation.
Their Markdown comments appear in generated pages and LSP hovers. Installed
compilers embed checked declarations and compiled generic code, plus source text for
diagnostics and navigation, so consumers do not need a checkout. The bundles are rebuilt
with the toolchain when compiler or library source changes.

## Types and interfaces

Concrete `type` declarations define storage and identity. `interface` declarations define
public functions. Compatible public methods satisfy an interface automatically.
A `type Name implements Interface { ... }` declaration or `impl Name implements Interface` clause
checks an explicit promise; declaration-side composition also supplies defaults.
Stored fields are not interface requirements.
Interface methods are declared operations and can be overridden.
Shared algorithms are ordinary module functions taking the interfaces they need;
they do not participate in default selection. Factories belong to concrete storage
types, such as `ListMap.empty()` and `HashMap.empty(hash)`.
Interface arguments and results preserve the original value and its ownership.
Interface-list order never selects a default. If distinct inherited defaults share a
signature, define a local method or select one with `use Interface.method` inside an
`impl` block. All interface calls then use that same selected method. Repeated inheritance
of the same default through a diamond is unambiguous. See the
[default selection example](../examples/default_selection.fos).

## Parameter conventions

Read-only scalar arguments use value parameters: `Int`, `Float`, `Bool`, `Byte`,
`CodePoint`, and `Symbol`. Counts, indexes, bounds, seeds, ports, and numeric
conversions do not borrow caller storage. Passing these values preserves the source.
Ordinary method receivers borrow automatically.

Borrow ownership-bearing data for inspection with `&T`; use `T` when transferring ownership.
Use a scalar reference when its storage matters, such as an output parameter.
Generic callbacks retain their declared modes even when instantiated with scalars:
`List.map` borrows each element, and hash collections require `func(&K) -> Int`.
Consequently the `double` example below and `hashing::integer` borrow their inputs.
Scalar-specific callbacks, such as `String.scalar_take_while`, receive values.


## Collection ownership

Stored collections borrow for inspection. `borrow`, `first`, `last`, and `find` return
references tied to source storage. `push`, `put`, and `insert` consume inserted values;
`remove` and `pop` mutate the receiver and return owned elements. None means absence.

`iterator()` borrows elements. `into_iterator()` consumes a collection and transfers its
elements. `copy_iterator()` creates an independent snapshot and requires Copy at compile
time. Other copying methods use the same explicit naming and static constraints, such as
`copy_at`, `copy_head`, `copy_rest`, `copy_filter`, and `copy_slice`. Borrowed aggregation needs no Copy capability.

Iterator consumers and lazy adaptors are module functions, such as
`iter::collect(cursor)` and `mapping::map(move cursor, transform)` after importing
`std.iter` and `std.iter.map as mapping`. Their `borrow_` variants preserve a
borrowing cursor's source loans and stricter mutation effects.


## A small library example

Save this as `main.fos` and run `foster run main.fos`:

```foster
import core.list
import core.list.List

import core.option
import core.option.Option


func double(value: &Int) -> Int { value * 2 }

func main() -> Int {
    let doubled = [10, 20, 30].map(double)
    assert(doubled.copy_first() == Option.Some(20))
    0
}
```

A module import binds its namespace: `import core.option` supports
`option::Option`. Add `import core.option.Option` for the unqualified type name,
or use `import module.*` for all immediate public types, functions without `self`,
and constants. A named function uses the same form, such as `import std.io.copy`.
Named imports can use `as`; wildcards stay shallow and exclude instance methods and enum cases.
Receiver methods serve operations such as `text.slice(0, 3)`; module functions
serve algorithms such as `sha256::digest(bytes)` and `io::copy(reader, writer)`.

Generate the API reference from the repository root:

```powershell
foster documentation library --output library/documentation
foster documentation library --output library/documentation --serve
```

The site shows the public API by default. Add `--include-private` when generating an
internal reference with private declarations and members.

The site is written to `library/documentation`. Edit source comments and
regenerate; do not maintain generated HTML by hand.

The [Library documentation workflow](../.github/workflows/library-documentation.yml)
generates and deploys the reference to GitHub Pages on pushes to `main`. Pull requests
build the reference without deploying. You can also run the workflow manually on
`main` from GitHub's Actions tab.

For initial setup, select **Settings → Pages → Build and deployment → Source →
GitHub Actions** in the repository. The deployment uses the `github-pages`
environment and reports the live URL in the workflow run. The generated site uses
relative links, so it works beneath the repository's Pages path.

Start with this guide to choose an API, then use module pages for precise signatures,
ownership, bounds, and errors. Expand **How to read this reference** on a module page
for the visibility and effect notation. Public and private labels apply to each
member independently; a public type does not expose its private fields. Overloads
share a navigation entry but retain separate signatures and descriptions.

## Find an API

| Task | Modules |
| --- | --- |
| Unicode text, builders, text cursors | [core.string](core/string.fos), [core.code_point](core/code_point.fos) |
| Bytes and binary construction | [core.byte](core/byte.fos), [core.bytes](core/bytes.fos), [core.bytes.buffer](core/bytes/buffer.fos) |
| Lists and eager algorithms | [core.list](core/list.fos), [core.range](core/range.fos), [std.sequence](std/sequence.fos) |
| Lazy traversal | [std.iter](std/iter.fos), adaptors [map](std/iter/map.fos), [filter](std/iter/filter.fos), [take](std/iter/take.fos), [skip](std/iter/skip.fos) |
| Checkpoints and lookahead | [std.cursor](std/cursor.fos) |
| Maps and sets | [std.collections.map](std/collections/map.fos), [set](std/collections/set.fos), [hash_map](std/collections/hash_map.fos), [hash_set](std/collections/hash_set.fos), [hashing](std/collections/hashing.fos) |
| Collection contracts and ordered access | [std.collections](std/collections.fos), [stack](std/collections/stack.fos), [queue](std/collections/queue.fos), [deque](std/collections/deque.fos) |
| Optional values and failures | [core.option](core/option.fos), [core.result](core/result.fos), [core.remote_error](core/remote_error.fos) |
| Scalar helpers | [core.int](core/int.fos), [core.float](core/float.fos), [core.bool](core/bool.fos), [core.symbol](core/symbol.fos) |
| Common contracts | [core.copy](core/copy.fos), [core.drop](core/drop.fos), [core.ordering](core/ordering.fos), [core.functions](core/functions.fos) |
| Files and resource locations | [std.fs](std/fs.fos), [std.path](std/path.fos), [std.uri](std/uri.fos), [std.resource](std/resource.fos) |
| Streams, standard input, and TCP | [std.io](std/io.fos), [std.net.tcp](std/net/tcp.fos) |
| Application-supplied file and network providers | [std.host](std/host.fos), [provider guide](../documentation/host-providers.md) |
| Futures, subprocesses, and process inputs | [core.future](core/future.fos), [std.process](std/process.fos), [std.env](std/env.fos) |
| Time and calendars | [std.time](std/time.fos), [civil](std/time/civil.fos), [zone](std/time/zone.fos), [format](std/time/format.fos) |
| Random values | [std.random](std/random.fos), [generator](std/random/generator.fos), [distribution](std/random/distribution.fos), [secure](std/random/secure.fos), [sequence](std/random/sequence.fos) |
| Configuration | [std.toml](std/toml.fos) |
| JSON trees, parsing, and serialization | [std.json](std/json.fos), [usage guide](../documentation/json.md) |
| SHA-256 digests | [std.crypto.sha256](std/crypto/sha256.fos) |

For terminal input or redirected pipes, use `std.io.Stdin.new()`. Its `read_line()`
returns `Result<Option<String>, IoError>`: an empty line is `Some("")`, while EOF is
`None`. `read(maximum)` reads raw bytes and works with `std.io.read_all`.
See [the standard input example](../examples/standard_input.fos) for a line echo command.

[core.unicode](core/unicode.fos) and its generated tables support the public text
APIs. Applications generally use `String` and `CodePoint` methods instead.
See [Unicode maintenance](../tools/unicode/README.md) for provenance and regeneration.

## Ownership and errors

Read the signature as well as the summary. A consuming operation transfers
ownership; use `move` when passing an existing binding. Map updates mutate the existing collection. `Map.borrow` returns a reference to the stored value; `None` means the key is absent.
References permit mutation and must not outlive or survive reshaping the collection. `Map.remove` mutates the map and transfers the selected value
without copying it or consuming the other entries. `contains_key?` borrows the map.

`List.borrow(index)` returns a reference or None for an invalid index; `List.remove(index)`
transfers the element, preserves order, and takes O(n) time. Neither requires Copy.

`List.copy_at`, `copy_first`, and `copy_last` return independent element copies
and require Copy at compile time. `None` means an invalid index or an empty list.
Direct indexing and checked slices have preconditions; they are not fallible lookup APIs.

Fallible operations return `Result<T, E>`. Use `try` to forward the same error
type; use `branch`, `map_error`, or recovery methods to choose another policy.
`Option<T>` represents absence without an explanation. Eager fallback arguments
are evaluated before a call; `_else` callbacks defer computation until needed.

```foster
import core.byte


import core.result
import core.result.Result


func main() -> Int {
    branch Byte.from(256) {
        Result.Ok(_) -> { assert(false, "256 cannot fit in a byte") }
        Result.Error(error) -> { assert(error.value == 256) }
    }
    0
}
```

## Text positions and cursors

New to Unicode terminology? [Unicode text in Foster](../documentation/unicode.md) explains
code points, grapheme clusters, bytes, case folding, and the purpose of the data tables.

| API | Position unit | Invalid bounds |
| --- | --- | --- |
| `String.length()`, `String.slice` | Extended grapheme clusters | Slice bounds are clamped |
| `String.scalar_length()`, `scalar_slice` | Unicode scalars | Slice bounds are clamped |
| `String.byte_length()` | UTF-8 bytes | No bounds argument |
| `StringCursor.checkpoint`, `text_span` | UTF-8 bytes | Split scalars and invalid ranges are rejected |
| `Bytes.length()`, `Bytes.slice` | Bytes | Slice bounds assert |
| `List.length()`, `List.slice` | Elements | Slice bounds assert |

`List.slice` returns a borrowed range view without requiring element `Copy`.
Iterate the view or call `borrow(index)` to access references into the source,
including for non-Copy elements in a list borrowed from a map. View indexes start at zero.
The view and its cursor cannot outlive or survive reshaping the source list.
Use `List.copy_slice` for an independent list; this method is available only when
the element type satisfies `Copy`, even when the selected range is empty. Both range
methods assert unless `0 <= start <= end <= length`. A slice iteration yields references;
`copy_slice` invokes the element's copying method to create independent owned elements.

A scalar is not necessarily a displayed character: combining marks and emoji
sequences can contain several scalars. String counting, slicing, iteration, head/rest,
first/last, reversal, and splitting on an empty separator keep extended grapheme clusters
together. Cluster values are strings: `"é".length() == 1`, while
`"é".scalar_length() == 2` and `"é".byte_length() == 3`.
Use `code_points()`, `scalar_head`, `scalar_rest`, `scalar_slice`, and `scalar_take_while`
when working with Unicode scalars explicitly. Unicode casing can also change length.
Full `lower`, `upper`, and `case_fold` return strings; `CodePoint`'s `simple_*`
methods return one scalar. Casing uses Unicode 17.0.0 without normalization or
language-specific tailoring. `ascii_lower` and `ascii_upper` affect ASCII only.

Use `StringCursor.from(text)` for repeated scanning without constructing suffix
strings. `Cursor<T>` describes the yielded item type, independently of the offset
unit. Failed restores leave the reader unchanged; invalid spans return `None`.
Spans materialize their result without advancing. Checkpoints are plain offsets:
callers must keep them with the same source snapshot, because the cursor cannot
recognize an offset copied from an unrelated source.

## Choosing a collection

Use `std.collections.Sized` when a consumer needs only `length()` and `empty?()`.
`Collection<T>` combines sizing with borrowed inspection and consuming traversal.
Its required storage operations are `length()`, `iterator()`, and `into_iterator()`.
An `implements Collection<T>` promise inherits `empty?()` from `Sized` and default
`first()`, `last()`, `find()`, `map()`, and `fold()` methods from `Collection`.
Defaults borrow elements and require no Copy capability. They follow iteration
order; `find` stops at the first match, and `map` and `fold` call their callbacks
once per element. The default `last` traverses the collection. Concrete methods
can override defaults to use storage shortcuts; List keeps its direct implementations,
and the standard collection wrappers retain their endpoint shortcuts. Hash collections
also keep cached-size checks and direct bucket traversals for find and fold. Explicit
public effect bounds describe receiver or parameter storage; private helper effects
and unannotated function inference retain their precision.

```foster
import std.collections.Collection
import std.iter.BorrowIterator
import std.iter.Iterator

pub type Bag<T> implements Collection<T> { values: List<T> }
impl Bag<T> {
    pub func length() -> Int { self.values.length() }
    pub func iterator() -> BorrowIterator<&[self] T> { self.values.iterator() }
    pub func into_iterator() -> Iterator<T> [consume self] {
        (move self.values).into_iterator()
    }
}
type Item { value: Int }
func main() -> Int {
    let bag = Bag { values: [Item { value: 20 }, Item { value: 22 }] }
    assert(!bag.empty?())
    assert(bag.first().map((item: &Item) -> item.value).unwrap_or(0) == 20)
    bag.fold(0, (total: Int, item: &Item) -> total + item.value)
}
```

Matching public methods still satisfy interfaces structurally; inheriting default
bodies requires an `implements` promise. Shared algorithms remain ordinary functions.

Its `iterator()` yields references to stored elements; `into_iterator()` transfers
owned elements. Use `std.iter.Iterable<T>` for generated values, including strings
and bytes. Explicit `copy_iterator()` methods require `Copy` for the elements
being copied.
Use `std.collections.map.MapLookup<K, V>` for borrowed keyed access and
`KeyMembership<K>` when only key presence matters. A lookup reference permits
value mutation and remains tied to the provider's storage; it does not copy the value.
Use `std.collections.set.Membership<T>` for value presence. `Map` and `Set`
compose these capabilities with collection and update operations.
`std.resource.Sized<E>` is a separate contract for a fallible resource byte length.
For application networking, `std.host.Connector<C>` opens outgoing connections and
`ListenerProvider<L>` binds listeners; `NetworkProvider<C, L>` composes both.

`ListMap.empty()` and `ListSet.empty()` construct insertion-ordered list implementations with
linear membership searches. Hash collections use caller-supplied hashes and have
expected constant-time bucket lookup, with a linear worst case. Equal keys must
have equal hashes, and stored keys' hashes must remain stable. Hash iteration
order is unspecified. See [hash collections](../documentation/hash-collections.md).

Use collection methods for `map`, `first`, `last`, `fold`, and `find`.
`std.sequence` supplies shared algorithms such as `filter`, `take`, and `count`.
List and sequence transformations are eager. Iterator adaptors defer work until
items are requested; terminal operations advance the remaining iterator. Use
`StringBuilder` or `ByteBuffer` for incremental construction. `copy_snapshot` preserves
a byte buffer; `freeze` consumes it. Capacity methods are hints, not promises about
reserved allocation size.

Option/Result transformations and extraction consume their wrapper and transfer
payloads. Status queries borrow it. Use `as_ref()` to apply the same operations to
borrowed payloads; the original wrapper remains available. `copy_option()` and
`copy_result()` create independent wrappers only when every payload type supports
`Copy`. Eager fallbacks are evaluated even when unused; lazy fallbacks run only
for absence or error. See [the ownership examples](../documentation/writing-foster.md#option-and-result-ownership).

## Host behavior and limits

- Filesystem, TCP, clock reads, and operating-system entropy use the host runtime.
  Text algorithms, collections, calendar arithmetic, parsing, and SHA-256 are Foster code.
  `RuntimeHost` uses the installed runtime provider; applications can instead pass
  their own `FileProvider` or `NetworkProvider`. Rust embedding configuration is
  described in the [provider guide](../documentation/host-providers.md).
- Whole-file I/O allocates in proportion to input. Stream helpers stop at the
  first error without rolling back earlier I/O. `File.flush` is a no-op, not a
  durability guarantee.
- Paths use host-platform rules. Canonicalization accesses the filesystem; URI
  construction performs no network I/O and does not parse every URI component.
- Use monotonic clocks for elapsed time. Civil spans are not elapsed durations.
  Time-zone contracts allow custom providers. Regional IANA rules are supplied by the
  optional [tzdata package](../packages/tzdata/README.md), separately from the embedded library.
- Seeded generators have explicit reproducibility guarantees. Secure entropy
  APIs produce unpredictable tokens; collection hashes are not cryptographic digests.
- Numeric helpers retain their documented edge behavior. `Float.compare` returns
  `Equal` for unordered comparisons involving NaN; it is not a total ordering.

## Contributing and verification

Follow the [documentation standard](DOCUMENTATION.md). Public comments describe
observable behavior, ownership, bounds, errors, units, and relevant limitations.
When a method is declared in a type and implemented separately, keep both comments
consistent. Keep private implementation notes out of public summaries.

Use mutable `let` bindings and explicit ownership transfers. Keep public effect
bounds precise; do not broaden field permissions just to shorten a signature.
Private helpers may infer effects where an explicit bound adds no useful contract.

From the repository root:

```powershell
foster test library
foster test tests/foster
foster documentation library --output library/documentation
```

Portable tests live beside their implementations. Rust integration tests cover
host resources and check that every library function has documentation. Comment
coverage alone does not establish correctness: compile and run examples and
review their claims against implementations and boundary tests.


## Fixed-length typed buffers

Use `core.buffer` for initialized scalar storage whose allocation stays fixed.
`integers`, `floats`, and `bytes` construct owned buffers of `Int`, `Float`, and
`Byte`. Native storage is contiguous, with eight-byte Int/Float elements and
one-byte Byte elements. A view borrows its owner and writes through to it.

```foster
import core.buffer

func main() -> Int {
    let samples = buffer::floats(4, 0.0)
    let channel = samples.view(1, 3)
    channel.write(0, 0.5)
    assert(samples.read(1) == 0.5)
    let pixels = buffer::integers(2, 0)
    pixels.write(1, 42)
    pixels.read(1)
}
```

Indexes and view ranges are checked. Buffers do not grow, expose addresses, or
implement Copy; scope exit releases their storage. The current C bridge continues
to use copied wire arguments; buffer views do not yet bypass that bridge.
