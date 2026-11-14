//! Test-only implementations of the program-specific string hooks.
use super::*;

// An embedding application can supply its own allocator, independently of the
// allocator selected by the compiler's generated executable entry shim.
#[global_allocator]
static HOST_ALLOCATOR: std::alloc::System = std::alloc::System;

#[test]
fn actor_budget_preserves_exact_ticks_and_observes_current_worker_probe() {
    may::go!(|| {
        let state = foster_rt_v5_execution_state_v2();
        let budget = || FOSTER_CONTEXT.with(|c| c.budget.get());
        assert_eq!(budget(), 1024);
        for _ in 0..1023 {
            assert_eq!(foster_rt_v5_actor_budget_v1(state), 0);
        }
        assert_eq!(budget(), 1);
        assert_eq!(foster_rt_v5_actor_budget_v1(state), 0);
        assert_eq!(budget(), 1024);
        // A migration can leave the context's snapshot without the worker probe.
        EMBEDDING_CANCELLATION.with(|s| s.set(Some(|| true)));
        assert_eq!(foster_rt_v5_actor_budget_v1(state), 0);
        EMBEDDING_CANCELLATION.with(|s| s.set(None));
        assert_eq!(budget(), 1023);
        assert_eq!(foster_rt_v5_failure_pending_in(state), 1);
        assert_eq!(
            with_failure(|s| s.borrow_mut().take()).as_deref(),
            Some("execution cancelled")
        );
        assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
        fn install_cancelled_control() -> bool {
            let control = Arc::new(remote_lifecycle::Control::default());
            control.terminate(remote_lifecycle::RemoteError::Shutdown);
            set_cancellation(Some(control));
            false
        }
        EMBEDDING_CANCELLATION.with(|s| s.set(Some(install_cancelled_control)));
        assert_eq!(foster_rt_v5_actor_budget_v1(state), 0);
        EMBEDDING_CANCELLATION.with(|s| s.set(None));
        assert_eq!(foster_rt_v5_failure_pending_in(state), 1);
        set_cancellation(None);
        with_failure(|s| s.borrow_mut().take());
    })
    .join()
    .unwrap();
}

#[test]
fn failure_observation_neither_polls_cancellation_nor_spends_actor_budget() {
    may::go!(|| {
        static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        fn probe() -> bool {
            PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            false
        }
        let state = foster_rt_v5_execution_state_v2();
        let budget = || FOSTER_CONTEXT.with(|context| context.budget.get());
        assert_eq!(
            embedded_execution(probe, || {
                let initial = budget();
                for _ in 0..20 {
                    assert_eq!(foster_rt_v5_failure_pending(), 0);
                    assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
                }
                assert_eq!(budget(), initial);
                assert_eq!(PROBES.load(std::sync::atomic::Ordering::SeqCst), 0);
                assert_eq!(foster_rt_v5_schedule_v1(state), 0);
                assert_eq!(budget(), initial - 1);
                assert_eq!(PROBES.load(std::sync::atomic::Ordering::SeqCst), 1);
                foster_execution_failure("already failed".into());
                assert_eq!(foster_rt_v5_cancellation_point_in(state), 1);
                assert_eq!(budget(), initial - 1);
                assert_eq!(PROBES.load(std::sync::atomic::Ordering::SeqCst), 1);
                foster_rt_v5_begin_cleanup();
                assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
                assert_eq!(foster_rt_v5_schedule_v1(state), 0);
                assert_eq!(budget(), initial - 2);
                assert_eq!(PROBES.load(std::sync::atomic::Ordering::SeqCst), 1);
                foster_rt_v5_end_cleanup();
                assert_eq!(foster_rt_v5_failure_pending_in(state), 1);
                assert_eq!(
                    with_failure(|slot| slot.borrow_mut().take()).as_deref(),
                    Some("already failed")
                );
            }),
            Ok(())
        );
    })
    .join()
    .unwrap();
}

#[test]
fn scheduling_publishes_cancellation_for_separate_failure_observation() {
    std::thread::spawn(|| {
        let state = foster_rt_v5_execution_state_v2();
        assert_eq!(
            embedded_execution(
                || true,
                || {
                    assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
                    // The service returns no failure status, even when it publishes one.
                    assert_eq!(foster_rt_v5_schedule_v1(state), 0);
                    assert_eq!(foster_rt_v5_failure_pending_in(state), 1);
                }
            ),
            Err("execution cancelled".into())
        );
        assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
    })
    .join()
    .unwrap();
}

#[test]
fn inline_poll_prefix_tracks_failure_cleanup_probes_and_unwind() {
    std::thread::spawn(|| {
        let state = foster_rt_v5_execution_state_v2();
        let flags = || {
            // SAFETY: this invocation owns a live ordinary-thread context. The
            // generated fast path uses the same ABI prefix load.
            unsafe { (*(state as *const NativePollState)).flags() }
        };
        assert_eq!(flags(), 0);
        foster_execution_failure("original".into());
        assert_eq!(flags(), POLL_FAILURE);
        foster_rt_v5_begin_cleanup();
        assert_eq!(flags(), 0);
        foster_execution_failure("cleanup".into());
        assert_eq!(flags(), POLL_FAILURE);
        foster_rt_v5_end_cleanup();
        assert_eq!(flags(), POLL_FAILURE);
        assert_eq!(
            with_failure(|slot| slot.borrow_mut().take()).as_deref(),
            Some("original")
        );
        assert_eq!(flags(), 0);
        let unwind = std::panic::catch_unwind(|| {
            with_failure(|slot| {
                *slot.borrow_mut() = Some("unwind".into());
                panic!("after failure publication");
            });
        });
        assert!(unwind.is_err());
        assert_eq!(flags(), POLL_FAILURE);
        with_failure(|slot| {
            slot.replace(None);
        });
        assert_eq!(flags(), 0);
        with_failure(|slot| {
            *slot.borrow_mut() = Some("callback-visible".into());
            // Publication happens at the mutable borrow's end, before reentry.
            assert_eq!(flags(), POLL_FAILURE);
            assert_eq!(foster_rt_v5_cancellation_point_in(state), 1);
            slot.replace(None);
            assert_eq!(flags(), 0);
        });
        assert_eq!(
            embedded_execution(
                || false,
                || {
                    assert_eq!(flags(), POLL_PROBE);
                    assert_eq!(
                        embedded_execution(
                            || true,
                            || {
                                assert_eq!(flags(), POLL_PROBE);
                                assert_eq!(foster_rt_v5_cancellation_point_in(state), 1);
                                assert_eq!(flags(), POLL_PROBE | POLL_FAILURE);
                            }
                        ),
                        Err("execution cancelled".into())
                    );
                    assert_eq!(flags(), POLL_PROBE);
                }
            ),
            Ok(())
        );
        assert_eq!(flags(), 0);
        let control = Arc::new(remote_lifecycle::Control::default());
        set_cancellation(Some(control.clone()));
        assert_eq!(flags(), POLL_CONTROL);
        std::thread::spawn(move || control.terminate(remote_lifecycle::RemoteError::Shutdown))
            .join()
            .unwrap();
        assert_eq!(foster_rt_v5_cancellation_point_in(state), 1);
        assert_eq!(flags(), POLL_CONTROL | POLL_FAILURE);
        set_cancellation(None);
        with_failure(|slot| {
            slot.borrow_mut().take();
        });
        assert_eq!(flags(), 0);
    })
    .join()
    .unwrap();
}

#[test]
fn embedding_keeps_the_hosts_allocator_choice() {
    use std::alloc::GlobalAlloc;
    unsafe extern "C" {
        fn mi_is_in_heap_region(pointer: *const std::ffi::c_void) -> bool;
    }
    let layout = Layout::from_size_align(128, 64).unwrap();
    // SAFETY: allocations are checked before use and released with their paired
    // allocator and original layout. The query accepts any pointer value.
    unsafe {
        let mimalloc = NativeAllocator.alloc_zeroed(layout);
        assert!(!mimalloc.is_null());
        assert!(mi_is_in_heap_region(mimalloc.cast()));
        let host = foster_rt_v5_alloc(128, 64);
        assert_ne!(host, 0);
        assert!(!mi_is_in_heap_region(host as *const _));
        foster_rt_v5_dealloc(host, 128, 64);
        NativeAllocator.dealloc(mimalloc, layout);
    }
}

#[test]
fn inactive_poll_skips_control_and_cleanup_borrows_but_observes_failure() {
    let context = FosterContext::new();
    assert!(!context.coroutine);
    assert!(EMBEDDING_CANCELLATION.with(|slot| slot.get().is_none()));
    // A slow poll would panic on either borrow. The inactive path needs neither.
    let _control = context.cancellation.borrow_mut();
    let _cleanup = context.cleanup.borrow_mut();
    assert_eq!(context.cancellation_point(), 0);
    context.fail("pending failure".into());
    assert_eq!(context.cancellation_point(), 1);
}

#[test]
fn cached_inactive_context_observes_control_installation_and_removal() {
    std::thread::spawn(|| {
        let state = foster_rt_v5_execution_state_v2();
        assert_eq!(foster_rt_v5_cancellation_point_in(state), 0);
        let control = Arc::new(remote_lifecycle::Control::default());
        set_cancellation(Some(control.clone()));
        control.terminate(remote_lifecycle::RemoteError::Shutdown);
        // Post-call reads cannot discover new cancellation.
        assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
        assert_eq!(foster_rt_v5_cancellation_point_in(state), 1);
        with_failure(|slot| {
            slot.borrow_mut().take();
        });
        set_cancellation(None);
        FOSTER_CONTEXT.with(|context| {
            assert!(!context.cancellation_active.get());
            let _control = context.cancellation.borrow_mut();
            let _cleanup = context.cleanup.borrow_mut();
            assert_eq!(foster_rt_v5_cancellation_point_in(state), 0);
        });
    })
    .join()
    .unwrap();
}

#[test]
fn cached_inactive_context_observes_nested_probe_activation_and_restoration() {
    std::thread::spawn(|| {
        static PROBES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        fn probe() -> bool {
            PROBES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            false
        }
        let state = foster_rt_v5_execution_state_v2();
        assert_eq!(foster_rt_v5_cancellation_point_in(state), 0);
        assert_eq!(
            embedded_execution(probe, || {
                assert_eq!(foster_rt_v5_cancellation_point_in(state), 0);
                assert_eq!(PROBES.load(std::sync::atomic::Ordering::SeqCst), 1);
                assert_eq!(
                    embedded_execution(
                        || true,
                        || {
                            assert_eq!(foster_rt_v5_cancellation_point_in(state), 1);
                        }
                    ),
                    Err("execution cancelled".into())
                );
                assert_eq!(foster_rt_v5_cancellation_point_in(state), 0);
                assert_eq!(PROBES.load(std::sync::atomic::Ordering::SeqCst), 2);
                foster_rt_v5_begin_cleanup();
                assert_eq!(foster_rt_v5_cancellation_point_in(state), 0);
                assert_eq!(PROBES.load(std::sync::atomic::Ordering::SeqCst), 2);
                foster_rt_v5_end_cleanup();
            }),
            Ok(())
        );
        assert!(EMBEDDING_CANCELLATION.with(|slot| slot.get().is_none()));
        FOSTER_CONTEXT.with(|context| {
            let _cleanup = context.cleanup.borrow_mut();
            assert_eq!(foster_rt_v5_cancellation_point_in(state), 0);
        });
    })
    .join()
    .unwrap();
}

#[test]
fn replacing_control_publishes_presence_before_reentrant_capture_drops() {
    std::thread::spawn(|| {
        struct Reenter {
            state: usize,
            active: bool,
            drops: Arc<std::sync::atomic::AtomicUsize>,
        }
        impl Drop for Reenter {
            fn drop(&mut self) {
                FOSTER_CONTEXT.with(|context| {
                    assert_eq!(context.cancellation_active.get(), self.active);
                    assert_eq!(
                        context.failure.native_poll.flags() & POLL_CONTROL != 0,
                        self.active
                    );
                    assert!(context.cancellation.try_borrow().is_ok());
                });
                assert_eq!(foster_rt_v5_cancellation_point_in(self.state), 0);
                self.drops.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            }
        }
        let state = foster_rt_v5_execution_state_v2();
        let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let control = |active| {
            let guard = Reenter {
                state,
                active,
                drops: drops.clone(),
            };
            let control = Arc::new(remote_lifecycle::Control::default());
            control.register(move |_| drop(guard)).unwrap();
            control
        };
        set_cancellation(Some(control(true)));
        set_cancellation(Some(control(false)));
        assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 1);
        set_cancellation(None);
        assert_eq!(drops.load(std::sync::atomic::Ordering::SeqCst), 2);
    })
    .join()
    .unwrap();
}

#[test]
fn inactive_cleanup_polls_preserve_the_first_failure() {
    std::thread::spawn(|| {
        let state = foster_rt_v5_execution_state_v2();
        foster_execution_failure("original failure".into());
        foster_rt_v5_begin_cleanup();
        assert_eq!(foster_rt_v5_cancellation_point_in(state), 0);
        foster_execution_failure("cleanup failure".into());
        assert_eq!(foster_rt_v5_cancellation_point_in(state), 1);
        foster_rt_v5_end_cleanup();
        assert_eq!(foster_rt_v5_cancellation_point_in(state), 1);
        assert_eq!(
            with_failure(|slot| slot.borrow_mut().take()),
            Some("original failure".into())
        );
        assert_eq!(foster_rt_v5_cancellation_point_in(state), 0);
    })
    .join()
    .unwrap();
}

#[test]
fn embedded_execution_recovers_failures_and_scopes_cancellation() {
    assert_eq!(
        embedded_execution(
            || true,
            || {
                foster_poll_cancellation();
                42
            }
        ),
        Err("execution cancelled".into())
    );
    assert_eq!(foster_rt_v5_failure_pending(), 0);
    assert_eq!(embedded_execution(|| false, || 42), Ok(42));
    assert!(EMBEDDING_CANCELLATION.with(|slot| slot.get().is_none()));
    assert_eq!(
        embedded_execution(
            || false,
            || {
                foster_execution_failure("formatter failed".into());
            }
        ),
        Err("formatter failed".into())
    );
    assert_eq!(foster_rt_v5_failure_pending(), 0);
}

#[test]
fn cancellation_is_discovered_at_cleanup_safe_polls() {
    let control = Arc::new(remote_lifecycle::Control::default());
    control.terminate(remote_lifecycle::RemoteError::Shutdown);
    set_cancellation(Some(control));

    // A successful call's result is not yet registered in the caller's cleanup
    // set when this status check runs.
    assert_eq!(foster_rt_v5_failure_pending(), 0);
    foster_rt_v5_begin_cleanup();
    assert_eq!(foster_rt_v5_cancellation_point(), 0);
    foster_rt_v5_end_cleanup();
    assert_eq!(foster_rt_v5_cancellation_point(), 1);
    assert_eq!(foster_rt_v5_failure_pending(), 1);

    set_cancellation(None);
    with_failure(|slot| slot.borrow_mut().take());
}

#[test]
fn nested_execution_restores_failure_state_after_errors_and_panics() {
    let result = embedded_execution(
        || false,
        || {
            foster_execution_failure("outer".into());
            assert_eq!(embedded_execution(|| false, || 7), Ok(7));
            assert_eq!(foster_rt_v5_failure_pending(), 1);
            assert_eq!(
                embedded_execution(|| false, || foster_execution_failure("inner".into())),
                Err("inner".into())
            );
            let panic = std::panic::catch_unwind(|| {
                embedded_execution(
                    || false,
                    || {
                        foster_execution_failure("unwound".into());
                        panic!("embedded work panicked");
                    },
                )
            });
            assert!(panic.is_err());
            with_failure(|slot| assert_eq!(slot.borrow().as_deref(), Some("outer")));
        },
    );
    assert_eq!(result, Err("outer".into()));
    assert_eq!(foster_rt_v5_failure_pending(), 0);
}

#[test]
fn cleanup_preserves_the_first_failure_through_nested_scopes() {
    let result = embedded_execution(
        || false,
        || {
            foster_execution_failure("first".into());
            foster_execution_failure("ignored".into());
            foster_rt_v5_begin_cleanup();
            assert_eq!(foster_rt_v5_failure_pending(), 0);
            foster_execution_failure("cleanup".into());
            foster_rt_v5_begin_cleanup();
            assert_eq!(foster_rt_v5_failure_pending(), 0);
            foster_execution_failure("nested cleanup".into());
            foster_rt_v5_end_cleanup();
            with_failure(|slot| assert_eq!(slot.borrow().as_deref(), Some("cleanup")));
            foster_rt_v5_end_cleanup();
        },
    );
    assert_eq!(result, Err("first".into()));
    assert_eq!(foster_rt_v5_failure_pending(), 0);
}

#[test]
fn ordinary_threads_have_independent_failure_state() {
    let result = embedded_execution(
        || false,
        || {
            foster_execution_failure("caller".into());
            let other = std::thread::spawn(|| {
                assert_eq!(foster_rt_v5_failure_pending(), 0);
                let result = embedded_execution(
                    || false,
                    || foster_execution_failure("other thread".into()),
                );
                assert_eq!(foster_rt_v5_failure_pending(), 0);
                result
            });
            assert_eq!(other.join().unwrap(), Err("other thread".into()));
        },
    );
    assert_eq!(result, Err("caller".into()));
}

#[test]
fn coroutine_failures_survive_yields_without_leaking_to_other_contexts() {
    let result = embedded_execution(
        || false,
        || {
            foster_execution_failure("ordinary thread".into());
            let workers: Vec<_> = (0..32)
                .map(|index| {
                    may::go!(move || {
                        assert!(may::coroutine::is_coroutine());
                        let state = foster_rt_v5_execution_state_v2();
                        assert_eq!(foster_rt_v5_failure_pending(), 0);
                        assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
                        let expected = format!("actor {index}");
                        foster_execution_failure(expected.clone());
                        for _ in 0..32 {
                            may::coroutine::yield_now();
                            assert_eq!(foster_rt_v5_failure_pending_in(state), 1);
                            assert_eq!(foster_rt_v5_execution_state_v2(), state);
                            with_failure(|slot| {
                                assert_eq!(slot.borrow().as_deref(), Some(expected.as_str()));
                            });
                        }
                        foster_rt_v5_begin_cleanup();
                        may::coroutine::yield_now();
                        assert_eq!(foster_rt_v5_failure_pending(), 0);
                        assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
                        foster_execution_failure("cleanup".into());
                        foster_rt_v5_end_cleanup();
                        assert_eq!(foster_rt_v5_failure_pending_in(state), 1);
                        assert_eq!(
                            with_failure(|slot| slot.borrow_mut().take()),
                            Some(expected)
                        );
                    })
                })
                .collect();
            for worker in workers {
                worker.join().unwrap();
            }
            may::go!(|| assert_eq!(foster_rt_v5_failure_pending(), 0))
                .join()
                .unwrap();
        },
    );
    assert_eq!(result, Err("ordinary thread".into()));
    assert_eq!(foster_rt_v5_failure_pending(), 0);
}

#[test]
fn cached_failure_state_survives_map_growth_and_nested_execution() {
    std::thread::spawn(|| {
        // Grow May's map with unrelated keys after acquiring the boxed context.
        may::coroutine_local! { static GROWTH_A: u8 = 1 }
        may::coroutine_local! { static GROWTH_B: u8 = 2 }
        may::coroutine_local! { static GROWTH_C: u8 = 3 }
        may::coroutine_local! { static GROWTH_D: u8 = 4 }
        let state = foster_rt_v5_execution_state_v2();
        GROWTH_A.with(|_| ());
        GROWTH_B.with(|_| ());
        GROWTH_C.with(|_| ());
        GROWTH_D.with(|_| ());
        assert_eq!(foster_rt_v5_execution_state_v2(), state);
        assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
        let result = embedded_execution(
            || false,
            || {
                foster_execution_failure("outer".into());
                assert_eq!(foster_rt_v5_failure_pending_in(state), 1);
                let inner = embedded_execution(
                    || false,
                    || {
                        assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
                        foster_execution_failure("inner".into());
                        assert_eq!(foster_rt_v5_failure_pending_in(state), 1);
                    },
                );
                assert_eq!(inner, Err("inner".into()));
                assert_eq!(foster_rt_v5_failure_pending_in(state), 1);
                foster_rt_v5_begin_cleanup();
                assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
                foster_execution_failure("cleanup".into());
                foster_rt_v5_end_cleanup();
            },
        );
        assert_eq!(result, Err("outer".into()));
        assert_eq!(foster_rt_v5_failure_pending_in(state), 0);
    })
    .join()
    .unwrap();
}

#[test]
fn cancellation_probe_can_reenter_execution_and_cleanup() {
    fn probe() -> bool {
        assert_eq!(foster_rt_v5_failure_pending(), 0);
        assert_eq!(
            embedded_execution(
                || false,
                || {
                    foster_execution_failure("inner probe".into());
                    foster_rt_v5_begin_cleanup();
                    assert_eq!(foster_rt_v5_cancellation_point(), 0);
                    foster_rt_v5_end_cleanup();
                }
            ),
            Err("inner probe".into())
        );
        assert_eq!(foster_rt_v5_failure_pending(), 0);
        true
    }
    assert_eq!(
        embedded_execution(probe, || {
            let state = foster_rt_v5_execution_state_v2();
            assert_eq!(foster_rt_v5_cancellation_point_in(state), 1);
        }),
        Err("execution cancelled".into())
    );
    assert_eq!(foster_rt_v5_failure_pending(), 0);
}

#[test]
fn context_polls_keep_actor_failures_isolated_across_scheduler_yields() {
    let actors: Vec<_> = (0..16)
        .map(|index| {
            may::go!(move || {
                let control = Arc::new(remote_lifecycle::Control::default());
                set_cancellation(Some(control.clone()));
                let state = foster_rt_v5_execution_state_v2();
                for _ in 0..2048 {
                    assert_eq!(foster_rt_v5_cancellation_point_in(state), 0);
                }
                let error = remote_lifecycle::RemoteError::Failed(format!("actor {index}"));
                let expected = error.to_string();
                control.terminate(error);
                foster_rt_v5_begin_cleanup();
                for _ in 0..1024 {
                    assert_eq!(foster_rt_v5_cancellation_point_in(state), 0);
                }
                foster_rt_v5_end_cleanup();
                assert_eq!(foster_rt_v5_execution_state_v2(), state);
                assert_eq!(foster_rt_v5_cancellation_point_in(state), 1);
                with_failure(|slot| assert_eq!(slot.borrow().as_deref(), Some(expected.as_str())));
            })
        })
        .collect();
    for actor in actors {
        actor.join().unwrap();
    }
    assert_eq!(foster_rt_v5_cancellation_point(), 0);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn foster_native_string(data: usize, length: i64) -> usize {
    // The runtime passes validated UTF-8 and an in-bounds byte count.
    let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, length as usize) };
    Box::into_raw(Box::new(std::str::from_utf8(bytes).unwrap().to_owned())) as usize
}
#[unsafe(no_mangle)]
unsafe extern "C" fn foster_native_string_data(value: usize) -> usize {
    unsafe { (&*(value as *const String)).as_ptr() as usize }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn foster_native_string_length(value: usize) -> i64 {
    unsafe { (&*(value as *const String)).len() as i64 }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn foster_native_string_share(value: usize) -> usize {
    // The test stub has no managed storage to share; a clone is equivalent.
    let text = unsafe { &*(value as *const String) };
    Box::into_raw(Box::new(text.clone())) as usize
}

#[test]
fn text_adapter_preserves_utf8_through_program_hooks() {
    let value = owned_string("Aλ🙂");
    // The test owns this handle until the final release.
    assert_eq!(unsafe { string_value(value) }, "Aλ🙂");
    unsafe { drop(Box::from_raw(value as *mut String)) };
}

#[test]
fn response_handle_preserves_binary_payload_and_is_released() {
    let handle = foster_host_response(FosterHostResponse::success(FosterHostValue::Bytes(vec![
        0, 255, 65,
    ])));
    assert_eq!(foster_rt_v5_host_ok(handle), 1);
    // The handle was allocated immediately above and remains live until release.
    assert_eq!(
        unsafe { &foster_host_response_ref(handle).bytes },
        &[0, 255, 65]
    );
    foster_rt_v5_host_release(handle);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn foster_native_bytes(data: usize, length: i64) -> usize {
    let bytes = unsafe { std::slice::from_raw_parts(data as *const u8, length as usize) };
    Box::into_raw(Box::new(bytes.to_vec())) as usize
}
#[unsafe(no_mangle)]
unsafe extern "C" fn foster_native_bytes_data(value: usize) -> usize {
    unsafe { (&*(value as *const Vec<u8>)).as_ptr() as usize }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn foster_native_bytes_length(value: usize) -> i64 {
    unsafe { (&*(value as *const Vec<u8>)).len() as i64 }
}
#[test]
fn binary_adapter_preserves_every_byte_without_utf8_validation() {
    let bytes: Vec<u8> = (0..=255).collect();
    let value = owned_bytes(&bytes);
    assert_eq!(unsafe { bytes_value(value) }, bytes);
    unsafe { drop(Box::from_raw(value as *mut Vec<u8>)) };
}

#[test]
fn callback_packet_ownership_is_released_once_on_success_and_failure() {
    thread_local! {
        static RELEASES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
    unsafe extern "C" fn release_packet(value: usize) -> u8 {
        RELEASES.with(|count| count.set(count.get() + 1));
        unsafe { drop(Box::from_raw(value as *mut Vec<u8>)) };
        0
    }
    unsafe extern "C" fn release_environment(_: usize) -> u8 {
        0
    }
    unsafe extern "C" fn callback(mode: usize, argument: usize) -> usize {
        let borrowed = mode & 1 != 0;
        let input = if borrowed {
            unsafe { *(argument as *const usize) }
        } else {
            argument
        };
        assert_eq!(unsafe { bytes_value(input) }, &[0, 255, 42]);
        if !borrowed {
            unsafe {
                release_packet(input);
            }
        }
        if mode & 2 != 0 {
            with_failure(|failure| *failure.borrow_mut() = Some("callback failed".into()));
            0
        } else {
            owned_bytes(&[42, 255, 0])
        }
    }
    for borrowed_packet in [false, true] {
        for fails in [false, true] {
            RELEASES.with(|count| count.set(0));
            with_failure(|failure| *failure.borrow_mut() = Some("outer failure".into()));
            let callback = NativeCallback {
                code: callback,
                environment: usize::from(borrowed_packet) | (usize::from(fails) << 1),
                owner: 0,
                release: release_environment,
                release_packet,
                borrowed_packet,
            };
            let result = callback.call(&[0, 255, 42]);
            if fails {
                assert_eq!(result.unwrap_err(), "callback failed");
            } else {
                assert_eq!(result.unwrap(), [42, 255, 0]);
            }
            assert_eq!(
                RELEASES.with(|count| count.get()),
                if fails { 1 } else { 2 }
            );
            assert_eq!(
                with_failure(|failure| failure.borrow_mut().take()).as_deref(),
                Some("outer failure")
            );
        }
    }
}
