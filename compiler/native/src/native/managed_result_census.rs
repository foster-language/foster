//! Manual application census: the control disables only managed result slots.
use super::*;
use foster_compiler_core::package::{DependencySource, ProjectInputs, ProjectSource};
use std::path::PathBuf;

struct Project {
    root: PathBuf,
    taker: PathBuf,
}
impl ProjectInputs for Project {
    fn source(&self) -> ProjectSource {
        ProjectSource {
            name: "managed-result-census".into(),
            root: self.root.clone(),
            source_root: self.root.join("src"),
            entry: "main.fos".into(),
        }
    }
    fn dependency_sources(&self) -> Result<Vec<DependencySource>, FosterError> {
        Ok(vec![DependencySource {
            name: "taker".into(),
            project: Some(ProjectSource {
                name: "taker_foster".into(),
                root: self.taker.clone(),
                source_root: self.taker.join("src"),
                entry: "main.fos".into(),
            }),
            artifact: None,
        }])
    }
}

#[test]
#[ignore = "manual Taker allocation census; requires sibling taker_foster and native linking"]
fn managed_result_taker_allocation_census() {
    census(false);
}

#[test]
#[ignore = "manual Taker call-region allocation census; requires sibling taker_foster and native linking"]
fn call_region_taker_allocation_census() {
    census(true);
}

fn census(call_regions: bool) {
    let temporary = TemporaryDirectory::create().unwrap();
    fs::create_dir(temporary.path.join("src")).unwrap();
    let taker = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../taker_foster")
        .canonicalize()
        .unwrap();
    let output = PathBuf::from(
        std::env::var_os("FOSTER_MANAGED_RESULT_CENSUS_DIR").expect("set census output directory"),
    );
    fs::create_dir_all(&output).unwrap();
    let imports = include_str!("../../../../benchmarks/taker/main.fos")
        .split("func numbers")
        .next()
        .unwrap();
    let scan = "abcdefghijklmnopqrstuvwxyz".repeat(9) + "abcdefghijklmnopqrstuv";
    let mut rows = Vec::new();
    for (name, parser, text, string, expected) in [
        (
            "literal16",
            "string(\"abcdefghijklmnop\")",
            "abcdefghijklmnop",
            true,
            16,
        ),
        ("integer9", "long_value()", "123456789", false, 123456789),
        (
            "scan256",
            "take_while((c: &CodePoint) -> c >= 'a' && c <= 'z')",
            scan.as_str(),
            true,
            256,
        ),
        (
            "trimmed_integer",
            "trim_whitespace(long_value())",
            " \t123456789\r\n ",
            false,
            123456789,
        ),
    ] {
        let value = format!(
            "value(parse_all(parser, text)){}",
            if string { ".byte_length()" } else { "" }
        );
        let program = format!(
            "{imports}\nfunc main() -> Int {{\nlet parser = {parser}\nlet text = {text:?}\nlet total = 0\nlet index = 0\nwhile index < 1000 {{ total = total + {value}\nindex = index + 1 }}\ntotal\n}}\n"
        );
        fs::write(temporary.path.join("src/main.fos"), &program).unwrap();
        fs::write(output.join(format!("{name}.fos")), program).unwrap();
        let compilation = foster_compiler_core::check_project(&Project {
            root: temporary.path.clone(),
            taker: taker.clone(),
        })
        .unwrap();
        let options = CompileOptions { optimize: true };
        let prepared = prepare_with_options(&compilation, options).unwrap();
        let regions = super::super::call_regions::Analysis::analyze(&prepared);
        let region_sites = prepared
            .functions
            .iter()
            .flat_map(|f| {
                regions
                    .sites
                    .get(&f.instance.ir_function)
                    .into_iter()
                    .flatten()
                    .map(|v| serde_json::json!({"caller":f.ir.name,"value":v.index()}))
            })
            .collect::<Vec<_>>();
        let layouts = NativeLayouts {
            metadata: &prepared.program.metadata,
            logical: &prepared.layouts,
            physical: &prepared.physical_layouts,
        };
        let fresh = prepared
            .functions
            .iter()
            .filter_map(|f| result_storage::fresh(f, layouts).map(|r| (f.instance.ir_function, r)))
            .collect::<HashMap<_, _>>();
        let mut sites = Vec::new();
        for f in &prepared.functions {
            let placement = result_storage::Placement::analyze(f, &fresh);
            for target in placement.calls.values() {
                if fresh[target].managed_contents {
                    let callee = prepared
                        .functions
                        .iter()
                        .find(|f| f.instance.ir_function == *target)
                        .unwrap();
                    sites.push(serde_json::json!({"caller":f.ir.name,"callee":callee.ir.name}));
                }
            }
        }
        for managed in [false, true] {
            let physical = if call_regions {
                if managed {
                    prepared.physical_ir().unwrap()
                } else {
                    physical::without_call_regions(&prepared, options).unwrap()
                }
            } else if managed {
                physical::without_call_regions(&prepared, options).unwrap()
            } else {
                physical::without_managed_results(&prepared, options).unwrap()
            };
            let artifact = physical.emit_object().unwrap();
            let source = tests::track_allocations(entry_source(artifact.result, artifact.accepts_arguments, &artifact.runtime_strings, artifact.releases_result))
                .replace("let pointer = unsafe { alloc_zeroed(layout) };", "REQUESTS.fetch_add(1, std::sync::atomic::Ordering::SeqCst); BYTES.fetch_add(size as u64, std::sync::atomic::Ordering::SeqCst); let pointer = unsafe { alloc_zeroed(layout) };")
                .replace("fn main() {", "static REQUESTS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);\nstatic BYTES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);\nfn main() {")
                .replace("let value = unsafe { foster_native_entry() };", "REQUESTS.store(0, std::sync::atomic::Ordering::SeqCst); BYTES.store(0, std::sync::atomic::Ordering::SeqCst); let value = unsafe { foster_native_entry() }; eprintln!(\"REQUESTS {}\", REQUESTS.load(std::sync::atomic::Ordering::SeqCst)); eprintln!(\"BYTES {}\", BYTES.load(std::sync::atomic::Ordering::SeqCst)); check_reclamation();");
            let executable =
                output.join(format!("{name}-{managed}{}", std::env::consts::EXE_SUFFIX));
            link_source(artifact, &executable, options, &source, None).unwrap();
            let result = Command::new(executable).output().unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
            assert_eq!(
                String::from_utf8_lossy(&result.stdout).trim(),
                (1000_i64 * expected).to_string()
            );
            let stderr = String::from_utf8_lossy(&result.stderr);
            let counter = |prefix| {
                stderr
                    .lines()
                    .find_map(|line| line.strip_prefix(prefix))
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
            };
            rows.push(serde_json::json!({"workload":name,"managedResultStorage":call_regions || managed,"callRegions":call_regions && managed,"iterations":1000,"requestsIncludingParserSetup":counter("REQUESTS "),"requestedBytesIncludingParserSetup":counter("BYTES "),"managedPlacementSites":sites,"callRegionSites":region_sites}));
            fs::write(
                output.join("counts.json"),
                serde_json::to_string_pretty(&rows).unwrap(),
            )
            .unwrap();
        }
    }
}
