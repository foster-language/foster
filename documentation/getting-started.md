# Getting started with Foster

This guide starts with a small program and works up to records, borrowing, and
error handling. You can run each example on its own by replacing `src/main.fos`
in the project below.

## Run your first program

To build the compiler from a checkout, install a Rust toolchain, then run this
from the repository root:

```text
cargo build --release --bin foster
```

The executable is `target/release/foster`, or `target/release/foster.exe` on
Windows. Add that directory to your `PATH` so you can use `foster` from your
project directory.

Create a project:

```text
foster init hello-foster
cd hello-foster
foster run
```

You should see `Hello, Foster!`. The generated `src/main.fos` contains:

```foster
func main() -> () {
    println("Hello, Foster!")
}
```

Execution starts in `main`. `func` declares a function, braces enclose its body,
and `-> ()` says it returns no value. `println` writes a line to the terminal.

The other generated file, `foster.toml`, names the project and selects its source
directory. You can leave it alone while working through this guide.

## Keep track of values

Use `let` to introduce a local variable:

```foster
func main() -> () {
    let price = 12
    let quantity = 3
    let total = price * quantity
    println(total)

    quantity = 4
    assert(price * quantity == 48)
}
```

This prints `36`. The compiler infers the variables' types from their values;
these three are integers. A variable declared with `let` can be reassigned, as
`quantity` is here. Updating it does not recalculate `total`.
Try changing the first quantity to `4`; the printed total becomes `48`.

Newlines separate statements. Commas separate arguments and list elements.
`assert` stops the program if its condition is false, so it is useful for checking
an example as you change it.

## Write a function

Give parameters names and types, then put the result type after `->`:

```foster
func subtotal(price: Int, quantity: Int) -> Int {
    price * quantity
}

func main() -> () {
    assert(subtotal(12, 3) == 36)
}
```

The final expression supplies `subtotal`'s result. Use `return value` when you
need to return earlier. Common types include `Int`, `Float`, `Bool`, and `String`.

Functions declared `-> ()` discard their final result. Writing the result type
is a useful habit while learning: it makes clear what the caller receives.

## Make a decision

Use `if` to perform an action when a condition is true. Use `branch` to choose
between alternatives:

```foster
func delivery(total: Int) -> Int {
    branch {
        total >= 50 -> 0
        else -> 5
    }
}

func main() -> () {
    let total = 36
    if total < 50 {
        println("Delivery costs 5")
    }
    assert(delivery(total) == 5)
    assert(delivery(60) == 0)
}
```

`branch` checks its arms in order and chooses the first match. The `else` arm
covers everything left over. Here the branch produces the value returned by
`delivery`.

`else` belongs to `branch`; an `if` has only its conditional body. To perform one
action or another, put a block in each branch arm.

## Work with a list

Square brackets create a list. Its elements all have the same type:

```foster
import core.list.List

func main() -> () {
    let prices = [12, 8, 5]
    prices.push(10)

    let total = 0
    for price in prices {
        total = total + price
    }

    assert(total == 35)
    assert(prices.length() == 4)
}
```

The import makes the list API available. `push` adds an element, and `for` visits
each element in order. The loop leaves `prices` available afterward.

Call `.length()` to read the size and `.push(10)` to add an element. Methods use
parentheses even when they take no arguments, as in `.iterator()`.

Use `while condition { ... }` when the number of repetitions depends on a
condition. `break` exits a loop and `continue` starts its next iteration.

## Put related data in a record

A `type` declaration gives a record its fields. An `impl` block holds its methods:

```foster
type Basket {
    items: Int
}

impl Basket {
    func add(count: Int) -> () {
        self.items = self.items + count
    }
}

func main() -> () {
    let basket = Basket {
        items: 0
    }
    basket.add(3)
    assert(basket.items == 3)
}
```

`Basket { items: 0 }` constructs a basket. Inside `add`, `self` refers to the basket
on which the method was called. You do not add `self` to the parameter list.

The method borrows the basket and changes its `items` field. The compiler infers
that mutation from the body; this method needs no effect annotation.

These declarations are private to their module. When you split a program across
files, use `pub` on declarations, methods, and fields that another module needs
to access. Making a type public does not expose its fields.

## Borrow a value or pass it on

A function that takes `&String` borrows its input. A function that takes `String`
takes ownership of it:

```foster
import core.string.String

func name_length(name: &String) -> Int {
    name.length()
}

func consume_name(name: String) -> Int {
    name.length()
}

func main() -> () {
    let name = "Ada"
    assert(name_length(name) == 3)

    let saved = name.copy()
    assert(consume_name(move name) == 3)
    assert(saved == "Ada")
}
```

The call to `name_length` borrows automatically, so `name` remains available.
`consume_name` takes ownership even though its body only reads the string. The
`move` at the call transfers the existing value; using `name` afterward would be
an error unless you assign it a new value.

Here `.copy()` makes a separate owned value before the move. Copying must be
supported by the type. Simple values such as `Int` and `Bool` copy automatically
and need no `move` at calls.

Borrowing does not imply read-only access in Foster: the basket method above
borrows its receiver and mutates it. The compiler checks mutation and whether
it could invalidate another reference. [Ownership and borrowing](ownership.md)
covers the rules for keeping references to fields or list elements.

## Handle an error

An enum lists a set of alternatives. The library's `Result<T, E>` enum contains
either `Ok(T)` for success or `Error(E)` for failure. This example defines an error
for an empty order:

```foster
import core.result.Result

enum OrderError = Empty

func order_total(items: Int) -> Result<Int, OrderError> {
    branch {
        items == 0 -> Result.Error(OrderError.Empty)
        else -> Result.Ok(items * 12)
    }
}

func with_delivery(items: Int) -> Result<Int, OrderError> {
    let total = try order_total(items)
    Result.Ok(total + 5)
}

func main() -> () {
    branch with_delivery(3) {
        Result.Ok(total) -> {
            assert(total == 41)
        }
        Result.Error(_) -> panic("expected an order total")
    }
    assert(with_delivery(0).error?())
}
```

`try` takes the successful value out of a result. On failure it returns the error
from the enclosing function, skipping the rest of that function. Both functions
must return a `Result` with the same error type.

The branch in `main` matches the result's case and binds its payload. `_` ignores
a payload. The final assertion checks that the empty order takes the error path.
The `?` in `.error?()` is part of the method's name; `try` handles propagation.

Imports go at the top of the file. `import core.result.Result` brings in the
`Result` type. To find another operation, use the [library guide](../library/README.md)
or its API documentation. Module functions use `module::function(...)`, while
methods and enum cases use dots, as in `basket.add(3)` and `Result.Ok(41)`.

## Add a test

Put a named test beside the function it checks:

```foster
func subtotal(price: Int, quantity: Int) -> Int {
    price * quantity
}

test "three items at twelve each cost thirty-six" {
    assert(subtotal(12, 3) == 36)
}

func main() -> () {
    assert(subtotal(12, 3) == 36)
}
```

Run `foster test` from the project directory. It discovers test declarations
across the project and reports any failed assertions. `foster run` calls `main`
without running the tests.

Two other commands are useful as you edit:

```text
foster check
foster fmt
```

`check` reports errors without running the program. `fmt` formats your source;
use `foster fmt --check` to check formatting without changing files.

## Where to go next

The [examples directory](../examples/README.md) has larger programs, including a
JSON parser and a command-line application. For a particular syntax question,
use the [language reference](language-design.md).

When a program needs callbacks, read [closures](closures.md), especially the
capture rules: a closure can take ownership of values it captures. For a public
API shared by several types, read about [interfaces](language-design.md#types-interfaces-composition-and-intersections).
Explicit storage groups and effect bounds become useful when those APIs return
borrowed values or let callbacks change borrowed state.

The compiler checks every Foster example in this guide in both optimization
modes as part of the documentation tests.
