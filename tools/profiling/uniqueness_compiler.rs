//! Minimal native-build driver for paired compiler-library measurements.
//! Accepts the build arguments used by benchmarks/harnesses/uniqueness.cjs.
use std::{env, fs, path::PathBuf};

fn main() {
    let args = env::args().skip(1).collect::<Vec<_>>();
    assert_eq!(args.len(), 5, "expected build INPUT --native -o OUTPUT");
    assert_eq!(args[0], "build");
    assert_eq!(args[2], "--native");
    assert_eq!(args[3], "-o");
    let source = fs::read_to_string(&args[1]).unwrap();
    let compilation = foster_compiler::compile(&source).unwrap();
    foster_compiler::native::build_executable(
        &compilation,
        PathBuf::from(&args[4]),
        foster_compiler::native::CompileOptions { optimize: true },
    )
    .unwrap();
}
