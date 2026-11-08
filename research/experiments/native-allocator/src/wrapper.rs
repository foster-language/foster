//! RUSTC forwarding shim used only by this experiment.
use std::{
    env,
    ffi::OsString,
    fs,
    path::Path,
    process::{Command, exit},
};
fn main() {
    let mut args: Vec<OsString> = env::args_os().skip(1).collect();
    if let Some(entry) = args
        .iter()
        .position(|a| Path::new(a).file_name().is_some_and(|n| n == "entry.rs"))
    {
        let output = args.windows(2).find(|a| a[0] == "-o").unwrap()[1].clone();
        let directory = Path::new(&output).parent().unwrap();
        let source = fs::read_to_string(&args[entry]).unwrap();
        assert_eq!(
            source.matches("fn main() {").count(),
            1,
            "unexpected entry shim"
        );
        fs::write(directory.join("original-entry.rs"), &source).unwrap();
        fs::write(
            &args[entry],
            format!(
                "extern crate foster_allocator_experiment;\n{}",
                source.replacen(
                    "fn main() {",
                    "fn main() { foster_allocator_experiment::initialize();",
                    1
                )
            ),
        )
        .unwrap();
        for arg in &mut args {
            if let Some(object) = arg
                .to_str()
                .and_then(|a| a.strip_prefix("link-arg="))
                .filter(|a| a.ends_with("program.obj"))
            {
                fs::copy(object, directory.join("generated-program.obj")).unwrap();
                if let Some(canonical) = env::var_os("FOSTER_ALLOCATOR_OBJECT") {
                    *arg = format!("link-arg={}", Path::new(&canonical).display()).into();
                }
            }
        }
        args.extend([
            OsString::from("--extern"),
            format!(
                "foster_allocator_experiment={}",
                env::var("FOSTER_ALLOCATOR_LIB").unwrap()
            )
            .into(),
            "-L".into(),
            format!("dependency={}", env::var("FOSTER_ALLOCATOR_DEPS").unwrap()).into(),
            "-C".into(),
            format!("link-arg=/MAP:{}", directory.join("native.map").display()).into(),
        ]);
        fs::write(directory.join("link-arguments.txt"), format!("{args:#?}")).unwrap();
    }
    let status =
        Command::new(env::var_os("FOSTER_PROFILE_RUSTC").unwrap_or_else(|| "rustc".into()))
            .args(args)
            .status()
            .unwrap();
    exit(status.code().unwrap_or(1));
}
