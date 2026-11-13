// Link against the matching checkout's foster library and dependency directory.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let project = foster::project::Project::load(&args.next().expect("project"))?;
    let output = std::path::PathBuf::from(args.next().expect("output directory"));
    let compilation = foster::check_project(&project)?;
    let options = foster::native::CompileOptions { optimize: true };
    let prepared = foster::native::prepare_with_options(&compilation, options)?;
    std::fs::write(output.join("optimized.ir"), prepared.emit_ir())?;
    std::fs::write(
        output.join("verified-program.obj"),
        prepared.compile_object(options)?.bytes,
    )?;
    Ok(())
}
