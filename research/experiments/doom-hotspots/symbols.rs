fn main() -> Result<(), Box<dyn std::error::Error>> {
    let project = foster::project::Project::load(&std::env::args().nth(1).expect("project"))?;
    let compilation = foster::check_project(&project)?;
    let prepared = foster::native::prepare_with_options(
        &compilation,
        foster::native::CompileOptions { optimize: true },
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
    for (index, function) in prepared.functions().iter().enumerate() {
        let declaration = &compilation.hir.functions[function.source_function()];
        let module = &compilation.hir.modules[declaration.module];
        let path = module
            .source_path
            .as_ref()
            .map(|p| p.as_str())
            .unwrap_or("");
        let line = std::fs::read_to_string(path)
            .ok()
            .and_then(|s| {
                s.get(..declaration.span.start)
                    .map(|prefix| prefix.lines().count() + 1)
            })
            .unwrap_or(0);
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{:?}",
            first + index as u32,
            function.source_function().into_raw().into_u32(),
            function.ir().name,
            module.name,
            path,
            line,
            function.specialization()
        );
    }
    Ok(())
}
