//! Capture the emitted Foster object; optionally run its scalar entry in one coroutine.
use std::{env, ffi::OsString, fs, path::Path, process::Command};

fn main() {
    let args: Vec<OsString> = env::args_os().skip(1).collect();
    if let Some(entry) = args
        .iter()
        .find(|a| Path::new(a).file_name().is_some_and(|n| n == "entry.rs"))
    {
        let output = args
            .windows(2)
            .find(|p| p[0] == "-o")
            .map(|p| Path::new(&p[1]))
            .expect("output");
        let directory = output.parent().unwrap();
        let mut source = fs::read_to_string(entry).expect("entry source");
        if env::var("FOSTER_RESEARCH_ACTOR").as_deref() == Ok("1") {
            let needle = "let value = unsafe { foster_native_entry() };";
            assert_eq!(source.matches(needle).count(), 1);
            source = source.replace(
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
            fs::write(entry, &source).expect("actor entry");
        }
        fs::write(directory.join("entry-source.rs"), source).expect("retain entry");
        for arg in &args {
            if let Some(object) = arg.to_str().and_then(|a| a.strip_prefix("link-arg="))
                && Path::new(object)
                    .file_name()
                    .is_some_and(|n| n == "program.obj")
            {
                fs::copy(object, directory.join("program.obj")).expect("retain object");
            }
        }
        if let Some(library) = args.windows(2).find_map(|p| {
            (p[0] == "--extern")
                .then(|| p[1].to_str()?.strip_prefix("foster_native_runtime="))
                .flatten()
        }) {
            fs::write(directory.join("runtime-library.txt"), library).expect("runtime archive");
        }
    }
    let status = Command::new(env::var_os("FOSTER_RESEARCH_RUSTC").expect("actual rustc"))
        .args(args)
        .status()
        .expect("rustc");
    std::process::exit(status.code().unwrap_or(1));
}
