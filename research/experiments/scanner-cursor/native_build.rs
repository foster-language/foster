// The same public compiler APIs used by the CLI, without embedded CLI tools.
use foster_compiler_core::package::{DependencySource, ProjectInputs, ProjectSource};
use std::path::PathBuf;

struct Project { root: PathBuf, taker: PathBuf }
impl ProjectInputs for Project {
    fn source(&self) -> ProjectSource {
        ProjectSource { name: "scanner-loop-sweep".into(), root: self.root.clone(), source_root: self.root.join("src"), entry: "main.fos".into() }
    }
    fn dependency_sources(&self) -> Result<Vec<DependencySource>, foster_compiler_core::error::FosterError> {
        Ok(vec![DependencySource { name: "taker".into(), project: Some(ProjectSource {
            name: "taker_foster".into(), root: self.taker.clone(), source_root: self.taker.join("src"), entry: "main.fos".into()
        }), artifact: None }])
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let root = PathBuf::from(args.next().expect("project")).canonicalize()?;
    let output = PathBuf::from(args.next().expect("executable"));
    let project = Project { root, taker: PathBuf::from("../taker_foster").canonicalize()? };
    let compilation = foster_compiler_core::check_project(&project)?;
    let options = foster_compiler_native::CompileOptions { optimize: true };
    let prepared = foster_compiler_native::prepare_with_options(&compilation, options)?;
    if std::env::var_os("SCANNER_EMIT_IR").is_some() {
        std::fs::write(output.with_extension("ir"), prepared.emit_ir())?;
    }
    prepared.build_executable(output, options)?;
    Ok(())
}
