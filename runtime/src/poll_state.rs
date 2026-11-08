// Version-one native polling prefix. Shared with the compiler's ABI declarations.
// The owning invocation's context remains live and is never accessed concurrently.
// Generated code may read flags, but must not hoist the read across runtime calls.
#[repr(C)]
pub struct NativePollState {
    pub flags: std::cell::Cell<u8>,
}

pub const POLL_FLAGS_OFFSET: i32 = std::mem::offset_of!(NativePollState, flags) as i32;
pub const POLL_COROUTINE: u8 = 1;
pub const POLL_CONTROL: u8 = 2;
pub const POLL_PROBE: u8 = 4;
pub const POLL_FAILURE: u8 = 8;
