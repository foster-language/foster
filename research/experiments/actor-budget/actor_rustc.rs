//! Diagnostic wrapper: run the unchanged Taker entry inside one May coroutine.
//! No actor instrumentation or allocator substitution is added to measured code.
use std::{env, ffi::OsString, fs, path::Path, process::Command};

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    if let Some(entry) = args.iter().find(|arg| {
        Path::new(arg)
            .file_name()
            .is_some_and(|name| name == "entry.rs")
    }) {
        let source = fs::read_to_string(entry).expect("read generated entry");
        let needle = "let value = unsafe { foster_native_entry() };";
        assert_eq!(source.matches(needle).count(), 1);
        // Check the coroutine-local failure slot before its context is destroyed.
        // Taker's entry returns an integer, so no result storage crosses contexts.
        let source = source.replace(
            needle,
            r#"
        may::config().set_workers(1);
        let value = may::go!(|| {
            let result = unsafe { foster_native_entry() };
            foster_runtime_check_execution();
            result
        }).join().unwrap();
        "#,
        );
        fs::write(entry, source).expect("write actor entry");
    }
    let status = Command::new(env::var_os("FOSTER_ACTOR_REAL_RUSTC").expect("actual rustc"))
        .args(args)
        .status()
        .expect("run actual rustc");
    std::process::exit(status.code().unwrap_or(1));
}
