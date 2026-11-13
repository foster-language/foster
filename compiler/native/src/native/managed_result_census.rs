//! Manual application census: the control disables only managed result slots.
use super::*;
use foster_compiler_core::package::{DependencySource, ProjectInputs, ProjectSource};
use std::path::PathBuf;

struct Project {
    name: &'static str,
    root: PathBuf,
    taker: PathBuf,
}
impl ProjectInputs for Project {
    fn source(&self) -> ProjectSource {
        ProjectSource {
            name: self.name.into(),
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

/// Build normal, uninstrumented timing images from one prepared program. The
/// existing test-only lowering switch disables call regions alone.
#[test]
#[ignore = "manual scanning ablation build; set FOSTER_CALL_REGION_SWEEP_DIR"]
fn build_call_region_length_sweep() {
    let output = PathBuf::from(
        std::env::var_os("FOSTER_CALL_REGION_SWEEP_DIR").expect("set sweep directory"),
    );
    let taker = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../taker_foster")
        .canonicalize()
        .unwrap();
    let compilation = foster_compiler_core::check_project(&Project {
        name: "scanner-loop-sweep",
        root: output.join("consumer"),
        taker,
    })
    .unwrap();
    let options = CompileOptions { optimize: true };
    let prepared = prepare_with_options(&compilation, options).unwrap();
    fs::write(output.join("optimized.ir"), prepared.emit_ir()).unwrap();
    let regions = super::super::call_regions::Analysis::analyze(&prepared);
    assert!(!regions.used.is_empty(), "no eligible call regions");
    for enabled in [false, true] {
        let directory = output.join(if enabled { "after" } else { "before" });
        fs::create_dir_all(&directory).unwrap();
        let physical = if enabled {
            prepared.physical_ir().unwrap()
        } else {
            physical::without_call_regions(&prepared, options).unwrap()
        };
        fs::write(directory.join("physical.ir"), physical.emit_ir()).unwrap();
        let artifact = physical.emit_object().unwrap();
        fs::write(directory.join("verified-program.obj"), &artifact.bytes).unwrap();
        link_executable(artifact, &directory.join("scanner.exe"), options).unwrap();
    }
}

#[test]
#[ignore = "manual summary-consumer ablation; set FOSTER_SUMMARY_SWEEP_DIR"]
fn build_summary_consumer_ablation() {
    let output =
        PathBuf::from(std::env::var_os("FOSTER_SUMMARY_SWEEP_DIR").expect("set sweep directory"));
    let taker = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../taker_foster")
        .canonicalize()
        .unwrap();
    let compilation = foster_compiler_core::check_project(&Project {
        name: "scanner-loop-sweep",
        root: output.join("consumer"),
        taker,
    })
    .unwrap();
    let options = CompileOptions { optimize: true };
    let prepared = prepare_with_options(&compilation, options).unwrap();
    fs::write(output.join("optimized.ir"), prepared.emit_ir()).unwrap();
    let mut expected = None;
    use super::super::function_summaries::RewriteOrder;
    for (name, references, failures, order) in [
        ("control", true, true, RewriteOrder::ReferenceFirst),
        (
            "no-reference-rewrite",
            false,
            true,
            RewriteOrder::ReferenceFirst,
        ),
        (
            "no-failure-rewrite",
            true,
            false,
            RewriteOrder::ReferenceFirst,
        ),
        (
            "no-summary-rewrites",
            false,
            false,
            RewriteOrder::ReferenceFirst,
        ),
        ("failure-first", true, true, RewriteOrder::FailureFirst),
        (
            "prune-before-references",
            true,
            true,
            RewriteOrder::PruneBeforeReferences,
        ),
        ("no-new-merges", true, true, RewriteOrder::NoNewMerges),
        (
            "no-reclamation-reuse",
            true,
            true,
            RewriteOrder::NoReclamationReuse,
        ),
    ] {
        let directory = output.join(name);
        fs::create_dir_all(&directory).unwrap();
        let physical =
            super::super::function_summaries::with_rewrites(references, failures, order, || {
                prepared.physical_ir()
            })
            .unwrap();
        let summaries = physical
            .functions()
            .iter()
            .map(|f| (f.id(), f.summary()))
            .collect::<Vec<_>>();
        if let Some(expected) = &expected {
            assert_eq!(&summaries, expected);
        } else {
            expected = Some(summaries);
        }
        fs::write(directory.join("physical.ir"), physical.emit_ir()).unwrap();
        let artifact = physical.emit_object().unwrap();
        fs::write(directory.join("program.obj"), &artifact.bytes).unwrap();
        link_executable(artifact, &directory.join("scanner.exe"), options).unwrap();
        eprintln!("built {name}");
    }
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
            name: "managed-result-census",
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
