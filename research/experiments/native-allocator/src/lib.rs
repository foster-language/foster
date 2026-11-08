//! Opt-in final-link allocator selection; never linked by production builds.
#[cfg(feature = "mimalloc")]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;
#[cfg(not(feature = "mimalloc"))]
#[global_allocator]
static ALLOCATOR: std::alloc::System = std::alloc::System;

pub fn initialize() {}

#[cfg(test)]
mod tests {
    use std::alloc::{Layout, alloc_zeroed, dealloc, realloc};

    #[test]
    fn zeroing_alignment_and_reallocation() {
        for align in [8, 64, 4096] {
            for size in [1, 37, 257, 65537] {
                // SAFETY: every allocation is checked, accessed within its layout,
                // and released with the layout of the final successful resize.
                unsafe {
                    let layout = Layout::from_size_align(size, align).unwrap();
                    let p = alloc_zeroed(layout);
                    assert!(!p.is_null());
                    assert_eq!(p as usize % align, 0);
                    assert!(std::slice::from_raw_parts(p, size).iter().all(|&b| b == 0));
                    p.write_bytes(0x6d, size);
                    let q = realloc(p, layout, size + 8192);
                    assert!(!q.is_null());
                    assert_eq!(q as usize % align, 0);
                    assert!(
                        std::slice::from_raw_parts(q, size)
                            .iter()
                            .all(|&b| b == 0x6d)
                    );
                    let grown = Layout::from_size_align(size + 8192, align).unwrap();
                    let shrunk = realloc(q, grown, 1);
                    assert!(!shrunk.is_null());
                    assert_eq!(shrunk as usize % align, 0);
                    assert_eq!(*shrunk, 0x6d);
                    dealloc(shrunk, Layout::from_size_align(1, align).unwrap());
                }
            }
        }
    }

    #[test]
    fn free_after_allocating_thread_exits() {
        let blocks = std::thread::spawn(|| {
            (1..100)
                .map(|n| {
                    let layout = Layout::from_size_align(n * 17, 64).unwrap();
                    // SAFETY: initialize the checked allocation before transferring ownership.
                    let p = unsafe { alloc_zeroed(layout) };
                    assert!(!p.is_null());
                    unsafe {
                        p.write_bytes(0x3a, layout.size());
                    }
                    (p as usize, layout)
                })
                .collect::<Vec<_>>()
        })
        .join()
        .unwrap();
        std::thread::spawn(move || {
            for (address, layout) in blocks {
                // SAFETY: this thread has exclusive ownership of each live block.
                unsafe {
                    let p = address as *mut u8;
                    assert!(
                        std::slice::from_raw_parts(p, layout.size())
                            .iter()
                            .all(|&b| b == 0x3a)
                    );
                    dealloc(p, layout);
                }
            }
        })
        .join()
        .unwrap();
    }
}
