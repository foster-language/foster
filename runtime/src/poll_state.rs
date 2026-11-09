// Version-two native polling prefix. Shared with the compiler's ABI declarations.
// The owning invocation's context remains live and is never accessed concurrently.
// Generated code may read flags, but must not hoist the read across runtime calls.
#[repr(C, align(2))]
pub struct NativePollState {
    pub scheduling_flags: std::cell::Cell<u8>,
    // Canonical 0/1, published when a failure-slot mutation borrow ends.
    pub failure_pending: std::cell::Cell<u8>,
}

// The whole initialized word is zero iff neither mechanism needs attention.
// Only testing for zero makes this combined fast check endian-independent.
pub const POLL_FLAGS_OFFSET: i32 = 0;
pub const FAILURE_PENDING_OFFSET: i32 =
    std::mem::offset_of!(NativePollState, failure_pending) as i32;
pub const POLL_COROUTINE: u8 = 1;
pub const POLL_CONTROL: u8 = 2;
pub const POLL_PROBE: u8 = 4;
pub const POLL_FAILURE: u8 = 8;

impl NativePollState {
    pub fn flags(&self) -> u8 {
        self.scheduling_flags.get()
            | if self.failure_pending.get() != 0 {
                POLL_FAILURE
            } else {
                0
            }
    }
}

const _: () = {
    assert!(std::mem::size_of::<NativePollState>() == 2);
    assert!(std::mem::offset_of!(NativePollState, scheduling_flags) == 0);
    assert!(FAILURE_PENDING_OFFSET == 1);
};
