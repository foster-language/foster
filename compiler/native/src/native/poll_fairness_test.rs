// Appended to the runtime, with a generated, branch-heavy infinite loop as entry.
static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static YIELDS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
static FINISHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static INACTIVE_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static STOP_INACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

unsafe extern "C" {
    fn foster_native_entry() -> i64;
}
unsafe extern "C" fn release(_: usize) -> u8 {
    0
}
unsafe extern "C" fn request(state: u64, _: usize, execute: u8) -> u64 {
    if execute == 0 {
        return 0;
    }
    if state == 0 {
        let result = unsafe { foster_native_entry() as u64 };
        FINISHED.store(true, std::sync::atomic::Ordering::SeqCst);
        result
    } else {
        42
    }
}

fn main() {
    may::config().set_workers(1);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(20));
        eprintln!("generated poll fairness/cancellation test timed out");
        std::process::abort();
    });
    foster_runtime_initialize(&[]);
    let spawn = |state| foster_rt_v5_remote_spawn(state, release as *const () as usize, 0);
    let call = |actor| foster_rt_v5_remote_call(actor, request as *const () as usize, 0, 0, 0, 0);
    let busy = spawn(0);
    let pending = call(busy);
    while !STARTED.load(std::sync::atomic::Ordering::SeqCst) {
        std::thread::yield_now();
    }
    // Enqueue AFTER the generated busy loop is polling. With one worker, only
    // its budget suspension can give this newly awakened actor a turn.
    let peer = spawn(1);
    let reply = call(peer);
    assert_eq!(foster_rt_v5_future_await(reply), 42);
    assert_eq!(foster_rt_v5_future_error(reply), 0);
    foster_rt_v5_future_release(reply);
    assert!(YIELDS.load(std::sync::atomic::Ordering::SeqCst) > 0);
    assert!(POLLS.load(std::sync::atomic::Ordering::SeqCst) >= 1024);
    foster_rt_v5_remote_release(busy);
    foster_rt_v5_future_await(pending);
    assert_eq!(foster_rt_v5_future_error(pending), 1);
    foster_rt_v5_future_release(pending);
    // Future error publication can precede physical worker completion. Verify
    // the generated loop itself has returned through its cancellation path.
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
    while !FINISHED.load(std::sync::atomic::Ordering::SeqCst) {
        assert!(
            std::time::Instant::now() < deadline,
            "generated loop did not stop after cancellation"
        );
        std::thread::yield_now();
    }
    foster_rt_v5_remote_release(peer);

    // A coroutine without actor control takes the inactive path, but must still
    // spend its scheduling budget. Only its yield can let this peer finish it.
    YIELDS.store(0, std::sync::atomic::Ordering::SeqCst);
    POLLS.store(0, std::sync::atomic::Ordering::SeqCst);
    let inactive = may::go!(|| {
        assert!(with_cancellation(|control| control.is_none()));
        assert_eq!(unsafe { foster_native_entry() }, 0);
        assert_eq!(
            with_failure(|slot| slot.borrow_mut().take()),
            Some("inactive peer completed".into())
        );
    });
    while !INACTIVE_STARTED.load(std::sync::atomic::Ordering::SeqCst) {
        std::thread::yield_now();
    }
    may::go!(|| STOP_INACTIVE.store(true, std::sync::atomic::Ordering::SeqCst))
        .join()
        .unwrap();
    inactive.join().unwrap();
    assert!(YIELDS.load(std::sync::atomic::Ordering::SeqCst) > 0);
    assert!(POLLS.load(std::sync::atomic::Ordering::SeqCst) >= 1024);
    println!("generated polls remain fair and cancellable");
}
