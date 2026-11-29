fn main() {
    let seed = 41 + (std::env::args_os().count() - 1) as i64;
    let mut state = seed;
    let mut values: Vec<i64> = (0..64).collect();
    let mut total = 0i64;
    for _ in 0..20000000 {
        let slot = (state % 64) as usize;
        let before = values[slot];
        values[slot] = (before + state) % 2147483647;
        state = (state * 48271) % 2147483647;
        total += before;
    }
    println!("{total}");
}
