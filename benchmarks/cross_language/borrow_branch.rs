struct Item {
    value: i64,
    _text: String,
}
fn observe(item: &Item, flag: bool) -> i64 {
    if flag { item.value + 1 } else { item.value }
}
fn main() {
    let seed = 41 + (std::env::args_os().count() - 1) as i64;
    let mut state = seed;
    let item = Item {
        value: seed,
        _text: "owned".to_owned(),
    };
    let mut total = 0i64;
    for _ in 0..20000000 {
        state = (state * 48271) % 2147483647;
        total += observe(&item, state % 2 == 0);
    }
    println!("{total}");
}
