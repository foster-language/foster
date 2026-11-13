fn main() -> Result<(), Box<dyn std::error::Error>> {
    let project = foster::project::Project::load(&std::env::args().nth(1).unwrap())?;
    let compilation = foster::check_project(&project)?;
    let options = foster::native::CompileOptions { optimize: true };
    let prepared = foster::native::prepare_with_options(&compilation, options)?;
    for function in prepared.functions() {
        if function.ir().name == "matching_prefix_end" || function.ir().name == "inline_range" {
            println!("{} {:?}", function.ir().name, function.logical_signature());
            for value in &function.ir().parameters { println!("  {:?}", function.ir().value_type(*value)); }
        }
    }
    Ok(())
}
