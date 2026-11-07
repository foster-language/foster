//! Standalone RUSTC forwarding wrapper for Windows native profiling.
//! Build directly with rustc; ordinary compiler/runtime builds do not use it.
use std::{
    env,
    ffi::OsString,
    fs,
    path::Path,
    process::{Command, exit},
};

fn main() {
    let mut args: Vec<OsString> = env::args_os().skip(1).collect();
    if args.iter().any(|arg| {
        Path::new(arg)
            .file_name()
            .is_some_and(|name| name == "entry.rs")
    }) {
        let output = args
            .windows(2)
            .find(|pair| pair[0] == "-o")
            .map(|pair| Path::new(&pair[1]))
            .expect("native entry output");
        let directory = output.parent().expect("native output directory");
        let map = directory.join("native.map");
        for arg in &args {
            if let Some(object) = arg.to_str().and_then(|arg| arg.strip_prefix("link-arg="))
                && Path::new(object)
                    .file_name()
                    .is_some_and(|name| name == "program.obj")
            {
                fs::copy(object, directory.join("profile-program.obj"))
                    .expect("save native profiling object");
            }
        }
        args.push("-C".into());
        args.push(format!("link-arg=/MAP:{}", map.display()).into());
    }
    let rustc = env::var_os("FOSTER_PROFILE_RUSTC").unwrap_or_else(|| "rustc".into());
    let status = Command::new(rustc)
        .args(args)
        .status()
        .expect("run actual rustc");
    exit(status.code().unwrap_or(1));
}
