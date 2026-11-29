struct Item {
    value: i64,
    _text: String,
}
fn advance(mut item: Item) -> Item {
    item.value = (item.value * 48271) % 2147483647;
    item
}
fn main() {
    let seed = 41 + (std::env::args_os().count() - 1) as i64;
    let mut item = Item {
        value: seed,
        _text: "owned".to_owned(),
    };
    let mut total = 0i64;
    for _ in 0..20000000 {
        item = advance(item);
        total += item.value;
    }
    println!("{total}");
}
