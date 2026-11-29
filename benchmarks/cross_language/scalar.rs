fn main() {
    let seed = 41 + (std::env::args_os().count() - 1) as i64;
    let mut state = seed;
    let mut total = 0i64;
    for _ in 0..20000000 {
        state = (state * 48271) % 2147483647;
        total += state;
    }
    println!("{total}");
}
