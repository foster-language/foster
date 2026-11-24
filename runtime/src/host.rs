// Host ABI handles below are live Box allocations represented as machine words.
// Generated code owns responses/remotes/futures and pairs each with its release
// export exactly once. Accessors borrow those handles; they neither retain them
// nor validate arbitrary addresses. Calls that offload OS work first copy all
// native String/Bytes inputs into owned Rust values.
use may::sync::mpsc;
#[cfg(unix)]
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

// HostContext currently exposes blocking OS calls. Offload them so an actor
// waiting on filesystem/TCP work cannot pin a May scheduler worker. The closure
// owns its inputs; it never touches coroutine-local execution or Foster values.
// Main-thread callers can execute the same operation directly.
fn foster_host_blocking<T: Send + 'static>(operation: impl FnOnce() -> T + Send + 'static) -> T {
    if !may::coroutine::is_coroutine() {
        return operation();
    }
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("foster-host".into())
        .spawn(move || {
            let _ = sender.send(operation());
        })
        .unwrap_or_else(|error| {
            foster_remote_abort(&format!("cannot start host operation: {error}"))
        });
    receiver
        .recv()
        .unwrap_or_else(|_| foster_remote_abort("host operation terminated before replying"))
}

#[derive(Default)]
struct FosterHostResponse {
    ok: bool,
    integers: [i64; 2],
    text: String,
    bytes: Vec<u8>,
    strings: Vec<String>,
    error_operation: String,
    error_path: String,
    error_message: String,
    error_value: i64,
}

enum FosterHostValue {
    Unit,
    Integer(i64),
    Pair(i64, i64),
    Text(String),
    Bytes(Vec<u8>),
    Strings(Vec<String>),
}

impl FosterHostResponse {
    fn success(value: FosterHostValue) -> Self {
        let mut response = Self {
            ok: true,
            ..Self::default()
        };
        match value {
            FosterHostValue::Unit => {}
            FosterHostValue::Integer(value) => response.integers[0] = value,
            FosterHostValue::Pair(first, second) => response.integers = [first, second],
            FosterHostValue::Text(value) => response.text = value,
            FosterHostValue::Bytes(value) => response.bytes = value,
            FosterHostValue::Strings(value) => response.strings = value,
        }
        response
    }

    fn error(operation: &str, path: &str, value: i64, message: impl Into<String>) -> Self {
        Self {
            error_operation: operation.to_owned(),
            error_path: path.to_owned(),
            error_message: message.into(),
            error_value: value,
            ..Self::default()
        }
    }
}

fn foster_host_response(response: FosterHostResponse) -> usize {
    Box::into_raw(Box::new(response)) as usize
}

/// # Safety
/// `response` must point to a live, aligned response allocated by
/// `foster_host_response`. The caller-selected `'a` must end before release;
/// no mutation or release may occur while the returned shared borrow exists.
unsafe fn foster_host_response_ref<'a>(response: usize) -> &'a FosterHostResponse {
    // SAFETY: The caller upholds the Box allocation and shared-borrow contract.
    unsafe { &*(response as *const FosterHostResponse) }
}

fn foster_host_io(
    operation: &str,
    path: &str,
    result: std::io::Result<FosterHostValue>,
) -> FosterHostResponse {
    match result {
        Ok(value) => FosterHostResponse::success(value),
        Err(error) => FosterHostResponse::error(operation, path, 0, error.to_string()),
    }
}

fn foster_host_network(
    operation: &str,
    result: Result<FosterHostValue, String>,
) -> FosterHostResponse {
    match result {
        Ok(value) => FosterHostResponse::success(value),
        Err(error) => FosterHostResponse::error(operation, "", 0, error),
    }
}

static FOSTER_HOST: OnceLock<services::HostContext> = OnceLock::new();
/// Install a provider before runtime initialization. Existing contexts cannot be replaced.
pub fn foster_runtime_install_host(
    context: services::HostContext,
) -> Result<(), services::HostContext> {
    FOSTER_HOST.set(context)
}
fn foster_host() -> &'static services::HostContext {
    FOSTER_HOST
        .get_or_init(|| services::HostContext::new(std::env::current_dir().unwrap_or_default()))
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_initialize() -> u8 {
    foster_host();
    0
}

fn foster_host_directory() -> &'static Path {
    foster_host().working_directory()
}

fn foster_host_resolve(path: &str) -> PathBuf {
    foster_host().resolve_path(path)
}

fn foster_host_path_text(path: PathBuf) -> std::io::Result<String> {
    path.into_os_string().into_string().map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "path is not valid UTF-8")
    })
}

fn foster_host_component(value: Option<&std::ffi::OsStr>) -> Result<String, String> {
    match value {
        Some(value) => value
            .to_str()
            .map(str::to_owned)
            .ok_or_else(|| "path component is not valid UTF-8".to_owned()),
        None => Ok(String::new()),
    }
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_call_nullary(operation: i64) -> usize {
    let response = foster_host_blocking(move || match operation {
        45 => foster_host_io(
            "current_directory",
            "",
            foster_host_path_text(foster_host_directory().to_path_buf()).map(FosterHostValue::Text),
        ),
        59 => match foster_host_wall_now() {
            Ok((seconds, nanos)) => {
                FosterHostResponse::success(FosterHostValue::Pair(seconds, nanos))
            }
            Err(error) => FosterHostResponse::error("wall_now", "", 0, error),
        },
        60 => match foster_host().monotonic_nanoseconds() {
            Ok(value) => FosterHostResponse::success(FosterHostValue::Integer(value)),
            Err(error) => FosterHostResponse::error("monotonic_now", "", 0, error),
        },
        _ => FosterHostResponse::error("host", "", operation, "unknown nullary host operation"),
    });
    foster_host_response(response)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_call_string(operation: i64, value: usize) -> usize {
    let value = unsafe { string_value(value) }.to_owned();
    let response = foster_host_blocking(move || {
        let value = value.as_str();
        match operation {
            26 => foster_host_io(
                "read_text",
                value,
                foster_host()
                    .files()
                    .read_to_string(foster_host_resolve(value))
                    .map(FosterHostValue::Text),
            ),
            28 => foster_host_io(
                "read_bytes",
                value,
                foster_host()
                    .files()
                    .read(foster_host_resolve(value))
                    .map(FosterHostValue::Bytes),
            ),
            30 => foster_host_list_directory(value),
            31 => FosterHostResponse::success(FosterHostValue::Integer(i64::from(
                foster_host().files().exists(foster_host_resolve(value)),
            ))),
            32 => FosterHostResponse::success(FosterHostValue::Integer(i64::from(
                foster_host().files().is_file(foster_host_resolve(value)),
            ))),
            33 => FosterHostResponse::success(FosterHostValue::Integer(i64::from(
                foster_host().files().is_dir(foster_host_resolve(value)),
            ))),
            34 => foster_host_io(
                "create_directory",
                value,
                foster_host()
                    .files()
                    .create_dir(foster_host_resolve(value))
                    .map(|()| FosterHostValue::Unit),
            ),
            35 => foster_host_io(
                "create_directory_all",
                value,
                foster_host()
                    .files()
                    .create_dir_all(foster_host_resolve(value))
                    .map(|()| FosterHostValue::Unit),
            ),
            36 => foster_host_io(
                "remove_file",
                value,
                foster_host()
                    .files()
                    .remove_file(foster_host_resolve(value))
                    .map(|()| FosterHostValue::Unit),
            ),
            37 => foster_host_io(
                "remove_directory",
                value,
                foster_host()
                    .files()
                    .remove_dir(foster_host_resolve(value))
                    .map(|()| FosterHostValue::Unit),
            ),
            41 => match Path::new(value).parent().map(Path::to_path_buf) {
                Some(path) => match foster_host_path_text(path) {
                    Ok(path) => FosterHostResponse::success(FosterHostValue::Text(path)),
                    Err(error) => FosterHostResponse::error("parent", value, 0, error.to_string()),
                },
                None => FosterHostResponse::success(FosterHostValue::Text(String::new())),
            },
            42 => match foster_host_component(Path::new(value).file_name()) {
                Ok(component) => FosterHostResponse::success(FosterHostValue::Text(component)),
                Err(error) => FosterHostResponse::error("file_name", value, 0, error),
            },
            43 => match foster_host_component(Path::new(value).extension()) {
                Ok(component) => FosterHostResponse::success(FosterHostValue::Text(component)),
                Err(error) => FosterHostResponse::error("extension", value, 0, error),
            },
            44 => foster_host_io(
                "canonicalize",
                value,
                foster_host()
                    .files()
                    .canonicalize(foster_host_resolve(value))
                    .and_then(foster_host_path_text)
                    .map(FosterHostValue::Text),
            ),
            58 => foster_host_file_length(value),
            _ => {
                FosterHostResponse::error("host", value, operation, "unknown string host operation")
            }
        }
    });
    foster_host_response(response)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_call_strings(operation: i64, first: usize, second: usize) -> usize {
    let first = unsafe { string_value(first) }.to_owned();
    let second = unsafe { string_value(second) }.to_owned();
    let response = foster_host_blocking(move || {
        let first = first.as_str();
        let second = second.as_str();
        match operation {
            27 => foster_host_io(
                "write_text",
                first,
                foster_host()
                    .files()
                    .write(foster_host_resolve(first), second.as_bytes())
                    .map(|()| FosterHostValue::Unit),
            ),
            38 => foster_host_io(
                "rename",
                first,
                foster_host()
                    .files()
                    .rename(foster_host_resolve(first), foster_host_resolve(second))
                    .map(|()| FosterHostValue::Unit),
            ),
            39 => foster_host_io(
                "copy_file",
                first,
                foster_host()
                    .files()
                    .copy(foster_host_resolve(first), foster_host_resolve(second))
                    .and_then(|size| {
                        i64::try_from(size)
                            .map(FosterHostValue::Integer)
                            .map_err(|_| std::io::Error::other("copied byte count exceeds Int"))
                    }),
            ),
            40 => match foster_host_path_text(Path::new(first).join(second)) {
                Ok(path) => FosterHostResponse::success(FosterHostValue::Text(path)),
                Err(error) => FosterHostResponse::error("join", first, 0, error.to_string()),
            },
            _ => FosterHostResponse::error(
                "host",
                first,
                operation,
                "unknown string-pair host operation",
            ),
        }
    });
    foster_host_response(response)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_call_string_ints(
    operation: i64,
    text: usize,
    first: i64,
    second: i64,
) -> usize {
    let text = unsafe { string_value(text) }.to_owned();
    let response = foster_host_blocking(move || {
        let text = text.as_str();
        match operation {
            46 => foster_host_network(
                "listen",
                foster_network_listen(text, first).map(FosterHostValue::Integer),
            ),
            47 => foster_host_network(
                "connect",
                foster_network_connect(text, first).map(FosterHostValue::Integer),
            ),
            56 => foster_host_read_range(text, first, second),
            _ => FosterHostResponse::error(
                "host",
                text,
                operation,
                "unknown string/integer host operation",
            ),
        }
    });
    foster_host_response(response)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_call_int(operation: i64, value: i64) -> usize {
    let response = foster_host_blocking(move || match operation {
        106 => foster_host_network(
            "drain",
            foster_host()
                .audio_drain(value)
                .map(|()| FosterHostValue::Unit),
        ),
        107 => foster_host_network(
            "close",
            foster_host()
                .audio_close(value)
                .map(|()| FosterHostValue::Unit),
        ),
        92 => foster_host_io(
            "stdin_read",
            "",
            foster_host().stdin_read(value).map(FosterHostValue::Bytes),
        ),
        48 => foster_host_network(
            "accept",
            foster_network_accept(value).map(FosterHostValue::Integer),
        ),
        54 => foster_host_network(
            "close_listener",
            foster_network_close_listener(value).map(|()| FosterHostValue::Unit),
        ),
        55 => foster_host_network(
            "close_connection",
            foster_network_close_connection(value).map(|()| FosterHostValue::Unit),
        ),
        61 => match foster_random_bytes(value) {
            Ok(bytes) => FosterHostResponse::success(FosterHostValue::Bytes(bytes)),
            Err(error) => FosterHostResponse::error("bytes", "", value, error),
        },
        _ => FosterHostResponse::error("host", "", operation, "unknown integer host operation"),
    });
    foster_host_response(response)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_call_ints(operation: i64, first: i64, second: i64) -> usize {
    let response = foster_host_blocking(move || match operation {
        104 => foster_host_network(
            "open",
            foster_host()
                .audio_open(first, second)
                .map(FosterHostValue::Integer),
        ),
        49 => foster_host_network(
            "read",
            foster_network_read(first, second).map(FosterHostValue::Text),
        ),
        51 => foster_host_network(
            "read_bytes",
            foster_network_read_bytes(first, second).map(FosterHostValue::Bytes),
        ),
        62 => foster_host_network(
            "wait_readable",
            foster_host()
                .wait_readable(first, second)
                .map(|ready| FosterHostValue::Integer(i64::from(ready))),
        ),
        63 => foster_host_network(
            "wait_writable",
            foster_host()
                .wait_writable(first, second)
                .map(|ready| FosterHostValue::Integer(i64::from(ready))),
        ),
        64 => foster_host_network(
            "wait_readable",
            foster_host()
                .wait_accept(first, second)
                .map(|ready| FosterHostValue::Integer(i64::from(ready))),
        ),
        53 => foster_host_network(
            "set_timeout",
            foster_network_set_timeout(first, second).map(|()| FosterHostValue::Unit),
        ),
        _ => {
            FosterHostResponse::error("host", "", operation, "unknown integer-pair host operation")
        }
    });
    foster_host_response(response)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_call_string_bytes(
    operation: i64,
    text: usize,
    data: usize,
    length: i64,
) -> usize {
    let text = unsafe { string_value(text) }.to_owned();
    let bytes = unsafe { foster_host_input_bytes(data, length) }.to_vec();
    let response = foster_host_blocking(move || {
        let text = text.as_str();
        let bytes = bytes.as_slice();
        match operation {
            29 => foster_host_io(
                "write_bytes",
                text,
                foster_host()
                    .files()
                    .write(foster_host_resolve(text), bytes)
                    .map(|()| FosterHostValue::Unit),
            ),
            57 => foster_host_append_bytes(text, bytes),
            _ => FosterHostResponse::error(
                "host",
                text,
                operation,
                "unknown string/bytes host operation",
            ),
        }
    });
    foster_host_response(response)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_call_int_bytes(
    operation: i64,
    handle: i64,
    data: usize,
    length: i64,
) -> usize {
    let bytes = unsafe { foster_host_input_bytes(data, length) }.to_vec();
    let response = foster_host_blocking(move || {
        let bytes = bytes.as_slice();
        match operation {
            105 => foster_host_network(
                "write",
                foster_host()
                    .audio_write(handle, bytes)
                    .map(|()| FosterHostValue::Unit),
            ),
            52 => foster_host_network(
                "write_bytes",
                foster_network_write_bytes(handle, bytes).map(|()| FosterHostValue::Unit),
            ),
            _ => FosterHostResponse::error(
                "host",
                "",
                operation,
                "unknown integer/bytes host operation",
            ),
        }
    });
    foster_host_response(response)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_call_int_string(operation: i64, handle: i64, text: usize) -> usize {
    let text = unsafe { string_value(text) }.to_owned();
    let response = foster_host_blocking(move || {
        let text = text.as_str();
        match operation {
            50 => foster_host_network(
                "write",
                foster_network_write_bytes(handle, text.as_bytes()).map(|()| FosterHostValue::Unit),
            ),
            _ => FosterHostResponse::error(
                "host",
                "",
                operation,
                "unknown integer/string host operation",
            ),
        }
    });
    foster_host_response(response)
}

/// # Safety
/// For nonempty input, `data` must cover `length` initialized bytes in one live
/// allocation, with length at most `isize::MAX`. The owner must remain alive and
/// the bytes unmodified for the caller-selected `'a`. Null/negative checks do
/// not validate the extent of an arbitrary allocation. Empty input ignores data.
unsafe fn foster_host_input_bytes<'a>(data: usize, length: i64) -> &'a [u8] {
    let length = usize::try_from(length).unwrap_or_else(|_| std::process::abort());
    if length == 0 {
        return &[];
    }
    if data == 0 {
        std::process::abort();
    }
    // SAFETY: Nonempty input satisfies the caller's extent/lifetime contract.
    unsafe { std::slice::from_raw_parts(data as *const u8, length) }
}

// Response accessors borrow a live response through foster_host_response_ref.
// String accessors return independent managed copies; scalar accessors copy words.
// None of them extend the response handle's lifetime.
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_require_ok(response: usize) -> u8 {
    let response = unsafe { foster_host_response_ref(response) };
    if !response.ok {
        foster_execution_failure(response.error_message.clone());
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_ok(response: usize) -> u8 {
    u8::from(unsafe { foster_host_response_ref(response).ok })
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_integer(response: usize, index: i64) -> i64 {
    let response = unsafe { foster_host_response_ref(response) };
    usize::try_from(index)
        .ok()
        .and_then(|index| response.integers.get(index))
        .copied()
        .unwrap_or_else(|| std::process::abort())
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_error_value(response: usize) -> i64 {
    unsafe { foster_host_response_ref(response).error_value }
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_string(response: usize, field: i64, index: i64) -> usize {
    let response = unsafe { foster_host_response_ref(response) };
    let value = match field {
        0 => &response.text,
        1 => &response.error_operation,
        2 => &response.error_path,
        3 => &response.error_message,
        4 => usize::try_from(index)
            .ok()
            .and_then(|index| response.strings.get(index))
            .unwrap_or_else(|| std::process::abort()),
        _ => std::process::abort(),
    };
    owned_string(value)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_bytes_length(response: usize) -> i64 {
    i64::try_from(unsafe { foster_host_response_ref(response).bytes.len() })
        .unwrap_or_else(|_| std::process::abort())
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_copy_bytes(response: usize, destination: usize) -> u8 {
    let bytes = unsafe { &foster_host_response_ref(response).bytes };
    if !bytes.is_empty() {
        if destination == 0 {
            std::process::abort();
        }
        // SAFETY: Native host lowering allocates destination for the length
        // queried from this live response. It is disjoint from the response Vec;
        // this call borrows the source only until the synchronous copy completes.
        unsafe {
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), destination as *mut u8, bytes.len())
        };
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_strings_length(response: usize) -> i64 {
    i64::try_from(unsafe { foster_host_response_ref(response).strings.len() })
        .unwrap_or_else(|_| std::process::abort())
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_host_release(response: usize) -> u8 {
    // SAFETY: Generated cleanup passes the original Box::into_raw pointer once,
    // after every accessor borrow ends, and never accesses this handle again.
    unsafe { drop(Box::from_raw(response as *mut FosterHostResponse)) };
    0
}

// Publish failure mutations at borrow release, before any callback can reenter.
// Keeping the value private prevents untracked writes to the native fast flag.
#[repr(C)]
struct NativeFailureSlot {
    native_poll: NativePollState,
    value: std::cell::RefCell<Option<String>>,
}

struct NativeFailureMut<'a> {
    value: std::cell::RefMut<'a, Option<String>>,
    pending: &'a std::cell::Cell<u8>,
}

impl std::ops::Deref for NativeFailureMut<'_> {
    type Target = Option<String>;
    fn deref(&self) -> &Self::Target {
        &self.value
    }
}
impl std::ops::DerefMut for NativeFailureMut<'_> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.value
    }
}
impl Drop for NativeFailureMut<'_> {
    fn drop(&mut self) {
        self.pending.set(u8::from(self.value.is_some()));
    }
}
impl NativeFailureSlot {
    #[cfg(test)]
    fn borrow(&self) -> std::cell::Ref<'_, Option<String>> {
        self.value.borrow()
    }
    fn borrow_mut(&self) -> NativeFailureMut<'_> {
        NativeFailureMut {
            value: self.value.borrow_mut(),
            pending: &self.native_poll.failure_pending,
        }
    }
    fn replace(&self, value: Option<String>) -> Option<String> {
        std::mem::replace(&mut *self.borrow_mut(), value)
    }
}

#[repr(C)]
struct FosterContext {
    failure: NativeFailureSlot,
    cancellation: std::cell::RefCell<Option<Arc<remote_lifecycle::Control>>>,
    cancellation_active: std::cell::Cell<bool>,
    cleanup: std::cell::RefCell<Vec<Option<String>>>,
    budget: std::cell::Cell<u16>,
    coroutine: bool,
}

const _: () = {
    assert!(std::mem::offset_of!(FosterContext, failure) == 0);
    assert!(std::mem::offset_of!(NativeFailureSlot, native_poll) == 0);
};

impl FosterContext {
    fn new() -> Self {
        let coroutine = may::coroutine::is_coroutine();
        let probe = EMBEDDING_CANCELLATION.with(|slot| slot.get().is_some());
        Self {
            failure: NativeFailureSlot {
                native_poll: NativePollState {
                    scheduling_flags: std::cell::Cell::new(
                        if coroutine { POLL_COROUTINE } else { 0 }
                            | if probe { POLL_PROBE } else { 0 },
                    ),
                    failure_pending: std::cell::Cell::new(0),
                },
                value: std::cell::RefCell::new(None),
            },
            cancellation: std::cell::RefCell::new(None),
            cancellation_active: std::cell::Cell::new(false),
            cleanup: std::cell::RefCell::new(Vec::new()),
            budget: std::cell::Cell::new(1024),
            coroutine,
        }
    }

    fn poll_flag(&self, mask: u8, enabled: bool) {
        let flags = self.failure.native_poll.scheduling_flags.get();
        self.failure.native_poll.scheduling_flags.set(if enabled {
            flags | mask
        } else {
            flags & !mask
        });
    }

    fn refresh_probe(&self) {
        self.poll_flag(
            POLL_PROBE,
            EMBEDDING_CANCELLATION.with(|slot| slot.get().is_some()),
        );
    }

    fn fail(&self, message: String) {
        let mut failure = self.failure.borrow_mut();
        if failure.is_none() {
            *failure = Some(message);
        }
    }

    fn set_cancellation(&self, control: Option<Arc<remote_lifecycle::Control>>) {
        let active = control.is_some();
        let previous = self.cancellation.replace(control);
        // Publish the bit and release the slot borrow before dropping the old
        // control: destroying its callback captures can reenter native code.
        self.cancellation_active.set(active);
        self.poll_flag(POLL_CONTROL, active);
        drop(previous);
    }

    fn pending(&self) -> u8 {
        // Mutations publish on borrow release, before native code can reenter.
        // Observation uses the same bit as generated code and has no callbacks.
        self.failure.native_poll.failure_pending.get()
    }

    fn poll(&self) {
        let cleaning = !self.cleanup.borrow().is_empty();
        // No RefCell borrow crosses the embedding callback: it may reenter
        // native code, nest an embedded execution, or report a failure itself.
        if !cleaning && EMBEDDING_CANCELLATION.with(|slot| slot.get().is_some_and(|probe| probe()))
        {
            self.fail("execution cancelled".into());
        }
        if !cleaning
            && let Some(error) = self
                .cancellation
                .borrow()
                .as_ref()
                .and_then(|control| control.error())
        {
            self.fail(error.to_string());
        }
    }

    #[inline]
    fn spend_actor_budget(&self) -> bool {
        let remaining = self.budget.get() - 1;
        self.budget
            .set(if remaining == 0 { 1024 } else { remaining });
        if remaining == 0 {
            self.yield_actor();
            return true;
        }
        false
    }

    #[cold]
    #[inline(never)]
    fn yield_actor(&self) {
        // A timer suspension also gives globally awakened actors a turn.
        may::coroutine::sleep(std::time::Duration::ZERO);
    }

    #[inline(always)]
    fn actor_budget_point(&self) {
        // Generated callers select this only for a coroutine with no control or
        // published probe. No callback can install a control before the yield.
        // Always consult the current worker's probe: prefix probe state can be
        // stale after migration. After yielding, also recheck installed control.
        let yielded = self.spend_actor_budget();
        if yielded || EMBEDDING_CANCELLATION.with(|slot| slot.get().is_some()) {
            self.poll();
        }
    }

    fn scheduling_point(&self) {
        if self.coroutine {
            self.spend_actor_budget();
        }
        if !self.cancellation_active.get()
            && EMBEDDING_CANCELLATION.with(|slot| slot.get().is_none())
        {
            // Probe state is checked on every poll: nested embedding/callback
            // scopes can activate it after this frame acquired its handle.
            // Failure observation is the caller's separate responsibility.
            return;
        }
        self.poll();
    }

    fn cancellation_point(&self) -> u8 {
        if self.pending() != 0 {
            return 1;
        }
        self.scheduling_point();
        self.pending()
    }
}

may::coroutine_local! {
    static FOSTER_CONTEXT: FosterContext = FosterContext::new()
}

fn with_failure<T>(work: impl FnOnce(&NativeFailureSlot) -> T) -> T {
    FOSTER_CONTEXT.with(|context| work(&context.failure))
}

fn with_cancellation<T>(work: impl FnOnce(&Option<Arc<remote_lifecycle::Control>>) -> T) -> T {
    FOSTER_CONTEXT.with(|context| work(&context.cancellation.borrow()))
}

fn set_cancellation(control: Option<Arc<remote_lifecycle::Control>>) {
    FOSTER_CONTEXT.with(|context| context.set_cancellation(control));
}

fn foster_execution_failure(message: String) {
    FOSTER_CONTEXT.with(|context| context.fail(message));
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_failure_pending() -> u8 {
    // Post-call checks must only observe failures raised by the call. Discovering
    // cancellation here could discard a successful owned result before its
    // caller has registered that result for cleanup.
    FOSTER_CONTEXT.with(FosterContext::pending)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_execution_state_v2() -> usize {
    // This versioned getter is also the link-time guard for direct prefix reads,
    // including failure-only paths with no scheduling calls.
    // May boxes each context, so map growth does not move it. The context
    // lives until the ordinary thread or coroutine exits. Generated code
    // keeps this borrowed handle only in its current native invocation: never
    // in an object, another execution context, or scheduler-thread TLS.
    FOSTER_CONTEXT.with(|context| std::ptr::from_ref(context) as usize)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_failure_pending_in(state: usize) -> u8 {
    // SAFETY: Compiler-only ABI: state was acquired in this invocation's context and
    // remains live across calls and coroutine suspension. No RefCell borrow is
    // held across a call; callbacks and cleanup can update the same slot.
    let context = unsafe { &*(state as *const FosterContext) };
    context.pending()
}

fn foster_poll_cancellation() {
    FOSTER_CONTEXT.with(FosterContext::poll);
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_begin_cleanup() -> u8 {
    FOSTER_CONTEXT.with(|context| {
        let pending = context.failure.borrow_mut().take();
        context.cleanup.borrow_mut().push(pending);
    });
    0
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_end_cleanup() -> u8 {
    FOSTER_CONTEXT.with(|context| {
        if let Some(Some(original)) = context.cleanup.borrow_mut().pop() {
            *context.failure.borrow_mut() = Some(original);
        }
    });
    0
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_cancellation_point() -> u8 {
    FOSTER_CONTEXT.with(FosterContext::cancellation_point)
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_cancellation_point_in(state: usize) -> u8 {
    // SAFETY: The compiler borrows this context only within the native
    // invocation that acquired it. Its coroutine owns the box across yields;
    // the handle never enters scheduler-thread TLS or another actor.
    unsafe { &*(state as *const FosterContext) }.cancellation_point()
}

// Scheduling/cancellation can publish a failure, but does not observe or return
// it. The caller separately checks the pending bit before and after this service.
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_schedule_v1(state: usize) -> u8 {
    // SAFETY: the invocation borrows its live, coroutine-owned execution context.
    let context = unsafe { &*(state as *const FosterContext) };
    // Keep dispatch behind the existing native entry, so generated bodies do
    // not acquire extra blocks or register pressure just to select a service.
    if context.failure.native_poll.scheduling_flags.get() == POLL_COROUTINE {
        context.actor_budget_point();
        0
    } else {
        context.scheduling_point();
        0
    }
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_actor_budget_v1(state: usize) -> u8 {
    // SAFETY: generated code checked the live context's coroutine-only flags.
    unsafe { &*(state as *const FosterContext) }.actor_budget_point();
    0
}

type FosterRemoteCallback = unsafe extern "C" fn(u64, usize, u8) -> u64;
type FosterReleaseCallback = unsafe extern "C" fn(usize) -> u8;

fn foster_remote_abort(message: &str) -> ! {
    eprintln!("error: {message}");
    std::process::exit(2);
}

/// Releases one owned ABI value with its compiler-selected destructor.
///
/// # Safety
/// A nonzero `release` must be an executable `FosterReleaseCallback` for this
/// value's representation and remain loaded through the call. `value` must own
/// the matching unreleased reference, with no conflicting accesses. The destructor
/// must be legal in the calling execution context. Zero release means no cleanup.
unsafe fn foster_release_word(value: u64, release: usize) {
    if release == 0 {
        return;
    }
    let value = usize::try_from(value).unwrap_or_else(|_| std::process::abort());
    // SAFETY: The caller supplies the exact function signature and owned value.
    let release: FosterReleaseCallback = unsafe { std::mem::transmute(release) };
    unsafe { release(value) };
}

// Owns a result until await transfers it by clearing `release`. Dropping an
// unobserved/cancelled completion instead invokes its matching destructor.
struct FosterRemoteCompletion {
    value: u64,
    release: usize,
}

impl Drop for FosterRemoteCompletion {
    fn drop(&mut self) {
        // SAFETY: Worker completion stores the generated result/destructor pair;
        // await disarms this guard before handing ownership to generated code.
        unsafe { foster_release_word(self.value, self.release) };
    }
}

struct FosterRemoteMessage {
    request: Option<u64>,
    callback: FosterRemoteCallback,
    arguments: Vec<u64>,
    result_release: usize,
    response: mpsc::Sender<Result<FosterRemoteCompletion, remote_lifecycle::RemoteError>>,
}

struct FosterRemote {
    control: Arc<remote_lifecycle::Control>,
    sender: mpsc::Sender<FosterRemoteMessage>,
    borrowed: bool,
    worker: Option<may::coroutine::JoinHandle<()>>,
}

struct FosterFuture {
    error: Mutex<Option<remote_lifecycle::RemoteError>>,
    receiver: Mutex<
        Option<mpsc::Receiver<Result<FosterRemoteCompletion, remote_lifecycle::RemoteError>>>,
    >,
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_remote_spawn(state: u64, release: usize, borrowed: u8) -> usize {
    // Native lowering transfers the actor state reference and matching release
    // thunk to this worker. Message callbacks serialize its access. For borrowed
    // state, Foster's lifetime rules keep backing storage alive through use;
    // borrowed calls wait for completion before their caller resumes.
    let (sender, receiver) = mpsc::channel::<FosterRemoteMessage>();
    let control = Arc::new(remote_lifecycle::Control::default());
    let worker_control = control.clone();
    let worker = may::go_with!(1024 * 1024, move || {
        set_cancellation(Some(worker_control.clone()));
        while let Ok(message) = receiver.recv() {
            if worker_control.error().is_some() || message.request.is_none() {
                // SAFETY: The generated callback consumes the owned argument
                // words even when execute=0; it must not execute the user method.
                unsafe { (message.callback)(state, message.arguments.as_ptr() as usize, 0) };
                continue;
            }
            let arguments = message.arguments.as_ptr() as usize;
            // SAFETY: Message storage keeps the packet live during the thunk;
            // callback matches this actor state and owns the packed arguments.
            let value = unsafe { (message.callback)(state, arguments, 1) };
            let failure = with_failure(|execution| execution.borrow_mut().take());
            if let Some(error) = failure {
                // Publish every outstanding failure before reclaiming queued arguments.
                worker_control.terminate(remote_lifecycle::RemoteError::Failed(error));
            } else {
                let completion = FosterRemoteCompletion {
                    value,
                    release: message.result_release,
                };
                if worker_control.complete(message.request.unwrap()) {
                    let _ = message.response.send(Ok(completion));
                }
            }
        }
        set_cancellation(None);
        // SAFETY: The worker is finished with its transferred state reference.
        // No message accesses it after this matching destructor runs.
        unsafe { foster_release_word(state, release) };
    });
    Box::into_raw(Box::new(FosterRemote {
        control,
        sender,
        borrowed: borrowed != 0,
        worker: Some(
            worker.unwrap_or_else(|error| {
                foster_remote_abort(&format!("cannot start actor: {error}"))
            }),
        ),
    })) as usize
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_remote_call(
    remote: usize,
    callback: usize,
    arguments: usize,
    argument_count: i64,
    blocking: u8,
    result_release: usize,
) -> usize {
    // SAFETY: Native lowering keeps the Box-backed remote handle live for this
    // call and supplies the generated request thunk with its exact C signature.
    let remote = unsafe { &*(remote as *const FosterRemote) };
    let callback: FosterRemoteCallback = unsafe { std::mem::transmute(callback) };
    let argument_count = usize::try_from(argument_count).unwrap_or_else(|_| std::process::abort());
    let arguments = if argument_count == 0 {
        Vec::new()
    } else {
        if arguments == 0 {
            std::process::abort();
        }
        // SAFETY: Lowering supplies an aligned, initialized packet of this many
        // u64 words. Copying preserves the words before the caller's stack frame
        // ends; ownership of their managed values transfers to the request thunk.
        unsafe { std::slice::from_raw_parts(arguments as *const u64, argument_count) }.to_vec()
    };
    let (response, receiver) = mpsc::channel();
    let cancelled = response.clone();
    let request = remote.control.register(move |error| {
        let _ = cancelled.send(Err(error));
    });
    remote
        .sender
        .send(FosterRemoteMessage {
            request,
            callback,
            arguments,
            result_release,
            response,
        })
        .unwrap_or_else(|_| foster_remote_abort("remote object is closed"));
    let receiver = if blocking != 0 || remote.borrowed {
        let completion = receiver
            .recv()
            .unwrap_or_else(|_| foster_remote_abort("remote object terminated before replying"));
        let (ready, receiver) = mpsc::channel();
        ready
            .send(completion)
            .unwrap_or_else(|_| std::process::abort());
        receiver
    } else {
        receiver
    };
    Box::into_raw(Box::new(FosterFuture {
        error: Mutex::new(None),
        receiver: Mutex::new(Some(receiver)),
    })) as usize
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_future_await(future: usize) -> u64 {
    // SAFETY: The generated caller borrows a live Box-backed future. Its release
    // cannot run during this call; the receiver mutex enforces one await.
    let future = unsafe { &*(future as *const FosterFuture) };
    let receiver = future
        .receiver
        .lock()
        .unwrap_or_else(|_| foster_remote_abort("future lock was poisoned"))
        .take()
        .unwrap_or_else(|| foster_remote_abort("future has already been awaited"));
    let outcome = loop {
        foster_poll_cancellation();
        if foster_rt_v5_failure_pending() != 0 {
            return 0;
        }
        match receiver.recv_timeout(std::time::Duration::from_millis(1)) {
            Ok(value) => break value,
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
            Err(_) => {
                break Err(remote_lifecycle::RemoteError::Failed(
                    "remote object terminated before replying".into(),
                ));
            }
        }
    };
    match outcome {
        Ok(mut completion) => {
            completion.release = 0;
            completion.value
        }
        Err(error) => {
            *future.error.lock().unwrap() = Some(error);
            0
        }
    }
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_future_error(future: usize) -> usize {
    // SAFETY: The future handle remains live through this borrowed error query.
    let future = unsafe { &*(future as *const FosterFuture) };
    future
        .error
        .lock()
        .unwrap()
        .take()
        .map_or(0, |error| match error {
            remote_lifecycle::RemoteError::Shutdown => 1,
            remote_lifecycle::RemoteError::Failed(message) => owned_string(&message),
        })
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_remote_release(remote: usize) -> u8 {
    // SAFETY: This consumes the sole Box handle after its accessor borrows end.
    // Worker state has separate ownership and is reclaimed by the worker itself.
    let remote = unsafe { Box::from_raw(remote as *mut FosterRemote) };
    let FosterRemote {
        control,
        sender,
        worker,
        borrowed: _,
    } = *remote;
    let idle = !control.has_pending();
    control.terminate(remote_lifecycle::RemoteError::Shutdown);
    drop(sender);
    // Worker storage belongs to the worker until its safe cancellation point.
    // Detaching here never waits for an arbitrary host operation to return.
    let current_actor = with_cancellation(|current| {
        current
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, &control))
    });
    if idle
        && let Some(worker) = worker
        && !current_actor
    {
        let _ = worker.join();
    }
    0
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_future_release(future: usize) -> u8 {
    // SAFETY: Generated cleanup consumes this Box::into_raw handle exactly once,
    // after await/error borrows end. Any queued completion retains its own guard.
    unsafe { drop(Box::from_raw(future as *mut FosterFuture)) };
    0
}

fn foster_host_list_directory(path: &str) -> FosterHostResponse {
    let result = foster_host()
        .files()
        .list(foster_host_resolve(path))
        .map(FosterHostValue::Strings);
    foster_host_io("list_directory", path, result)
}

fn foster_host_read_range(path: &str, offset: i64, maximum: i64) -> FosterHostResponse {
    let result = (|| {
        let offset = u64::try_from(offset).map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "file offset cannot be negative",
            )
        })?;
        let maximum = usize::try_from(maximum)
            .ok()
            .filter(|maximum| (1..=1024 * 1024).contains(maximum))
            .ok_or_else(|| {
                std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "read maximum must be between 1 and 1048576",
                )
            })?;
        foster_host()
            .files()
            .read_range(foster_host_resolve(path), offset, maximum)
            .map(FosterHostValue::Bytes)
    })();
    foster_host_io("read_range", path, result)
}

fn foster_host_append_bytes(path: &str, bytes: &[u8]) -> FosterHostResponse {
    let result = foster_host()
        .files()
        .append(foster_host_resolve(path), bytes)
        .map(|()| FosterHostValue::Integer(i64::try_from(bytes.len()).unwrap_or(i64::MAX)));
    foster_host_io("append_bytes", path, result)
}

fn foster_host_file_length(path: &str) -> FosterHostResponse {
    let result = foster_host()
        .files()
        .metadata(foster_host_resolve(path))
        .and_then(|metadata| {
            if !metadata.is_file() {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    "path is not a regular file",
                ));
            }
            i64::try_from(metadata.len())
                .map(FosterHostValue::Integer)
                .map_err(|_| {
                    std::io::Error::new(
                        std::io::ErrorKind::InvalidData,
                        "file length exceeds Foster Int",
                    )
                })
        });
    foster_host_io("file_length", path, result)
}

fn foster_host_wall_now() -> Result<(i64, i64), String> {
    foster_host().wall_now()
}

#[cfg(unix)]
fn foster_random_fill(output: &mut [u8]) -> Result<(), String> {
    std::fs::File::open("/dev/urandom")
        .and_then(|mut source| source.read_exact(output))
        .map_err(|error| format!("operating-system entropy is unavailable: {error}"))
}

#[cfg(windows)]
#[link(name = "bcrypt")]
unsafe extern "system" {
    #[link_name = "BCryptGenRandom"]
    fn foster_bcrypt_gen_random(
        algorithm: *mut std::ffi::c_void,
        output: *mut u8,
        output_length: u32,
        flags: u32,
    ) -> i32;
}

#[cfg(windows)]
fn foster_random_fill(output: &mut [u8]) -> Result<(), String> {
    const USE_SYSTEM_PREFERRED_RNG: u32 = 0x0000_0002;
    if output.is_empty() {
        return Ok(());
    }
    let output_length = u32::try_from(output.len())
        .map_err(|_| "operating-system entropy request exceeds the Windows API limit".to_owned())?;
    // SAFETY: The exclusive slice covers output_length writable bytes. A null
    // algorithm handle is required for this flag; BCrypt retains no buffer pointer.
    let status = unsafe {
        foster_bcrypt_gen_random(
            std::ptr::null_mut(),
            output.as_mut_ptr(),
            output_length,
            USE_SYSTEM_PREFERRED_RNG,
        )
    };
    if status >= 0 {
        Ok(())
    } else {
        Err(format!(
            "operating-system entropy is unavailable: BCryptGenRandom returned NTSTATUS 0x{:08x}",
            status as u32
        ))
    }
}

#[cfg(not(any(unix, windows)))]
fn foster_random_fill(_output: &mut [u8]) -> Result<(), String> {
    Err("operating-system entropy is unavailable on this target".to_owned())
}

fn foster_random_bytes(count: i64) -> Result<Vec<u8>, String> {
    let count = usize::try_from(count)
        .ok()
        .filter(|count| *count <= 1_048_576)
        .ok_or_else(|| "random byte count must be between 0 and 1048576".to_owned())?;
    let mut bytes = vec![0; count];
    foster_random_fill(&mut bytes)?;
    Ok(bytes)
}

fn foster_network_listen(address: &str, port: i64) -> Result<i64, String> {
    foster_host().listen(address, port)
}

fn foster_network_connect(address: &str, port: i64) -> Result<i64, String> {
    foster_host().connect(address, port)
}

fn foster_network_accept(handle: i64) -> Result<i64, String> {
    foster_host().accept(handle)
}

fn foster_network_read_bytes(handle: i64, maximum: i64) -> Result<Vec<u8>, String> {
    foster_host().read_bytes(handle, maximum)
}

fn foster_network_read(handle: i64, maximum: i64) -> Result<String, String> {
    foster_host().read(handle, maximum)
}

fn foster_network_write_bytes(handle: i64, bytes: &[u8]) -> Result<(), String> {
    foster_host().write_bytes(handle, bytes)
}

fn foster_network_set_timeout(handle: i64, milliseconds: i64) -> Result<(), String> {
    foster_host().set_timeout(handle, milliseconds)
}

fn foster_network_close_listener(handle: i64) -> Result<(), String> {
    foster_host().close_listener(handle)
}

fn foster_network_close_connection(handle: i64) -> Result<(), String> {
    foster_host().close_connection(handle)
}
