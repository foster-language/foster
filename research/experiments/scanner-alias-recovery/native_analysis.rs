// Link exactly as tools/profiling/native_symbols.rs, against the matching build.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let project = foster::project::Project::load(&args.next().expect("project"))?;
    let output = std::path::PathBuf::from(args.next().expect("output directory"));
    let compilation = foster::check_project(&project)?;
    let options = foster::native::CompileOptions { optimize: true };
    let prepared = foster::native::prepare_with_options(&compilation, options)?;
    std::fs::write(output.join("optimized.ir"), prepared.emit_ir())?;
    std::fs::write(
        output.join("physical.ir"),
        prepared.physical_ir()?.emit_ir(),
    )?;
    let shared = compilation.shared_program(true)?;
    let first = shared
        .program()
        .functions
        .keys()
        .map(|id| id.into_raw().into_u32())
        .max()
        .unwrap()
        + 1;
    let mut symbols = String::new();
    for (index, f) in prepared.functions().iter().enumerate() {
        use std::fmt::Write;
        writeln!(
            symbols,
            "{}\t{}\t{}\t{:?}",
            first + index as u32,
            f.source_function().into_raw().into_u32(),
            f.ir().name,
            f.specialization()
        )?;
    }
    std::fs::write(output.join("symbols.tsv"), symbols)?;
    std::fs::write(
        output.join("verified-program.obj"),
        prepared.compile_object(options)?.bytes,
    )?;
    Ok(())
}
