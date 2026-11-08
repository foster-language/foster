use super::*;

#[test]
fn native_executables_select_mimalloc_for_cached_and_instrumented_runtimes() {
    let compilation = crate::compile("func main() -> Int { 42 }").unwrap();
    let prepared = prepare(&compilation).unwrap();
    let temporary = TemporaryDirectory::create().unwrap();
    for optimize in [false, true] {
        for assembled in [false, true] {
            let options = CompileOptions { optimize };
            let artifact = prepared.compile_object(options).unwrap();
            let source = if assembled {
                entry_source(
                    artifact.result,
                    artifact.accepts_arguments,
                    &artifact.runtime_strings,
                    artifact.releases_result,
                )
            } else {
                "use foster_native_runtime::*;\n".to_owned()
                    + &main_source(
                        artifact.result,
                        artifact.accepts_arguments,
                        &artifact.runtime_strings,
                        artifact.releases_result,
                    )
            };
            let source = source.replace(
                "fn main() {",
                &format!("{}\nfn main() {{ verify_allocator();", PROBE),
            );
            let executable = temporary.path.join(format!(
                "allocator-{optimize}-{assembled}{}",
                std::env::consts::EXE_SUFFIX
            ));
            let library = if assembled {
                None
            } else {
                Some(
                    runtime_cache::library(
                        &std::env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()),
                        &runtime_source(),
                        options,
                    )
                    .unwrap(),
                )
            };
            link_source(artifact, &executable, options, &source, library.as_deref()).unwrap();
            let output = Command::new(executable).output().unwrap();
            assert!(
                output.status.success(),
                "optimized={optimize}, assembled={assembled}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
        }
    }
}

// Query the allocator itself rather than merely checking the generated source.
// Both ordinary Rust allocations and the native slot ABI must reach mimalloc.
const PROBE: &str = r#"
unsafe extern "C" { fn mi_is_in_heap_region(p: *const std::ffi::c_void) -> bool; }
unsafe extern "C" {
    #[link_name = "foster_rt_v5_alloc"]
    fn test_native_alloc(size: i64, align: i64) -> usize;
    #[link_name = "foster_rt_v5_dealloc"]
    fn test_native_dealloc(pointer: usize, size: i64, align: i64) -> u8;
}
fn verify_allocator() {
    use std::alloc::{alloc_zeroed, realloc, dealloc, Layout};
    let blocks = std::thread::spawn(|| {
        let mut blocks = Vec::new();
        for align in [8, 64, 4096] {
            for size in [1, 37, 257, 65537] {
                // SAFETY: every checked pointer is used within its live layout,
                // resized with that layout, and ultimately freed exactly once.
                unsafe {
                    let layout = Layout::from_size_align(size, align).unwrap();
                    let p = alloc_zeroed(layout);
                    assert!(!p.is_null());
                    assert!(mi_is_in_heap_region(p.cast()));
                    assert_eq!(p as usize % align, 0);
                    assert!(std::slice::from_raw_parts(p, size).iter().all(|&b| b == 0));
                    p.write_bytes(0x6d, size);
                    let q = realloc(p, layout, size + 8192);
                    assert!(!q.is_null());
                    assert_eq!(q as usize % align, 0);
                    assert!(std::slice::from_raw_parts(q, size).iter().all(|&b| b == 0x6d));
                    let shrunk = realloc(q, Layout::from_size_align(size + 8192, align).unwrap(), 1);
                    assert!(!shrunk.is_null());
                    assert_eq!(*shrunk, 0x6d);
                    assert_eq!(shrunk as usize % align, 0);
                    blocks.push((shrunk as usize, Layout::from_size_align(1, align).unwrap(), false));
                    let slot = test_native_alloc(size as i64, align as i64);
                    assert!(mi_is_in_heap_region(slot as *const _));
                    assert_eq!(slot % align, 0);
                    assert!(std::slice::from_raw_parts(slot as *const u8, size).iter().all(|&b| b == 0));
                    blocks.push((slot, layout, true));
                }
            }
        }
        blocks
    }).join().unwrap();
    // The allocating thread has exited; ownership moves to another thread.
    std::thread::spawn(move || {
        for (p, layout, native) in blocks {
            // SAFETY: this thread exclusively owns each live allocation.
            unsafe {
                if native { test_native_dealloc(p, layout.size() as i64, layout.align() as i64); }
                else { dealloc(p as *mut u8, layout); }
            }
        }
    }).join().unwrap();
}
"#;
