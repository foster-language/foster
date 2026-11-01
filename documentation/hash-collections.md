# Hash collections

`HashMap` and `HashSet` are implemented in Foster, over ordinary lists. They compose the
storage-free `Map` and `Set` contracts, respectively. `ListMap` and `ListSet` provide insertion-ordered
implementations of those same contracts. Hash collection iteration order is unspecified.

`Map.empty()`, `Set.empty()`, and `Set.from(values)` remain available as factories returning
`ListMap` and `ListSet`. A `Map<K, V>` or `Set<T>` annotation accepts either implementation;
mutating updates through these contracts preserve the collection binding. Use `ListMap`
or `ListSet` annotations when callers specifically require the list-backed representation.

```foster
import core.option
import core.option.Option

import std.collections.hash_map
import std.collections.hash_map.HashMap

import std.collections.hash_set
import std.collections.hash_set.HashSet

import std.collections.hashing

func main() -> Int {
    let scores = HashMap.empty(hashing::text)
    scores.put("Ada", 42)
    scores.put("Lin", 7)
    assert(scores.contains_key?("Ada"))
    assert(scores.remove("Lin") == Option.Some(7))
    let languages = HashSet.from(["Foster", "Rust", "Foster"], hashing::text)
    assert(languages.length() == 2)
    branch scores.borrow("Ada") {
        Option.Some(score) -> score
        Option.None -> 0
    }
}
```

Pass a stable `func(K) -> Int` to `empty`, or to `HashSet.from(values, hasher)`. Equal keys
under Foster's `==` must produce equal hashes. Any signed hash is accepted, including the
minimum Int. Custom record keys can use a closure that hashes their equality-relevant fields.
Hasher behavior and key equality must remain stable while keys are stored. The supplied
hashing helpers are deterministic and are not designed to resist adversarial collision attacks.

Both contracts compose `Collection`, exposing `length()`, `empty?()`, and `iterator()`.
HashMap additionally provides `contains_key?`, `put`, `remove`, `borrow`, `keys`, and `values`.
HashSet provides `contains?`, `insert`, `remove`, and `values`. Insertion mutates the
collection and consumes supplied elements. Removal returns the original stored element
(or map value), leaving the remaining collection usable. Map `borrow` returns
`Option<ref[self] V>`; None means the key is absent. Values need not support Copy.

Ordinary iterator() borrows stored elements. Its cursor and results cannot outlive or
survive reshaping the source. into_iterator() consumes the collection and transfers its
elements. copy_iterator() explicitly copies elements into an independent snapshot;
HashMap requires Copy for both keys and values, while HashSet requires Copy for values.
copy_keys() and copy_values() constrain only the component they copy. None means absence,
never a missing copying capability. Borrowed references to keys must preserve the
key equality and hash while the key remains in the collection.

The table starts with eight buckets and doubles above a 75% load factor. Hash collisions are
resolved by equality checks within a bucket. Key search and updates have expected constant cost
with well-distributed hashes, and linear worst-case cost when hashes collide. Growth rehashes
all entries. Live snapshots can add copy-on-write costs to updates. Removal rebuilds its
collision chain and does not shrink the table. Table loops are iterative rather than recursive.
Lookup does not invoke Copy. Borrowing iterator creation retains a source loan and
stores an index; it does not collect an owned snapshot of keys or entries. Explicit copy
iteration performs the element copying before traversal.
