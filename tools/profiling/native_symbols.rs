//! Standalone symbol-to-source mapping using the matching Foster library build.
//! Link against that build's libfoster rlib and dependency/native search paths.
//! Output is TSV: generated ID, source ID, name, specialization. Match every
//! generated ID against the diagnostic linker map before using the mapping.
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args().nth(1).expect("consumer project");
    let project = foster::project::Project::load(&path)?;
    let compilation = foster::check_project(&project)?;
    let prepared = foster::native::prepare_with_options(
        &compilation,
        foster::native::CompileOptions { optimize: true },
    )?;
    // Match reachable_instances: sorted specializations are allocated in order
    // above the highest optimized shared-program function ID.
    let shared = compilation.shared_program(true)?;
    let first = shared
        .program()
        .functions
        .keys()
        .map(|id| id.into_raw().into_u32())
        .max()
        .unwrap()
        + 1;
    for (index, function) in prepared.functions().iter().enumerate() {
        println!(
            "{}\t{}\t{}\t{:?}",
            first + index as u32,
            function.source_function().into_raw().into_u32(),
            function.ir().name,
            function.specialization()
        );
    }
    Ok(())
}
