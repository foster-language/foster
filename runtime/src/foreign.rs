// Compiler-facing C bridge boundary. String/Bytes handles are borrowed only until
// the synchronous exchange returns. The bridge receives copied packets or scoped
// immutable buffers; returned packets are copied into new owned native Bytes.
// Callback addresses and release functions are compiler-generated ABI entry
// points, not user-supplied integers that runtime checks can validate.
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_exchange_scalars(
    path: usize,
    schema: usize,
    operation: i64,
    data: usize,
    count: i64,
) -> usize {
    if may::coroutine::is_coroutine() {
        return owned_bytes(&c_bridge::remote_error());
    }
    if !(0..=256).contains(&count) || (count != 0 && (data == 0 || !data.is_multiple_of(8))) {
        return owned_bytes(&c_bridge::response(Err(
            "C scalar arguments require a record of at most 256 Int, Float or Bool fields".into(),
        )));
    }
    // SAFETY: Lowering supplies initialized repr(C) Scalar cells in a call-scoped
    // stack frame, readable for `count` elements. The checks above bound the
    // extent and alignment; they do not establish provenance. Nothing retains
    // this slice after exchange_scalars returns. Empty packets avoid raw slicing.
    let values = if count == 0 {
        &[]
    } else {
        unsafe { std::slice::from_raw_parts(data as *const c_bridge::Scalar, count as usize) }
    };
    owned_bytes(&c_bridge::exchange_scalars(
        unsafe { string_value(path) },
        unsafe { string_value(schema) },
        operation,
        values,
    ))
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_exchange(
    path: usize,
    schema: usize,
    operation: i64,
    token: i64,
    create: u8,
    payload: usize,
) -> usize {
    if may::coroutine::is_coroutine() {
        return owned_bytes(&c_bridge::remote_error());
    }
    owned_bytes(&c_bridge::exchange(
        unsafe { string_value(path) },
        unsafe { string_value(schema) },
        operation,
        token,
        create != 0,
        unsafe { bytes_value(payload) },
    ))
}

#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_exchange_buffer(
    path: usize,
    schema: usize,
    operation: i64,
    payload: usize,
    data: usize,
    length: i64,
    kind: i64,
) -> usize {
    if may::coroutine::is_coroutine() {
        return owned_bytes(&c_bridge::remote_error());
    }
    let width = if kind == 3 { 1 } else { 8 };
    if !(1..=3).contains(&kind)
        || length < 0
        || length as u64 > (c_bridge::LIMIT / width) as u64
        || (length != 0 && (data == 0 || !data.is_multiple_of(width)))
    {
        return owned_bytes(&c_bridge::response(Err(
            "invalid borrowed C buffer layout or length".into(),
        )));
    }
    // SAFETY: Native lowering borrows initialized contiguous scalar storage and
    // keeps its Buffer owner alive and unmodified throughout this synchronous
    // call. The checks above bound the extent and select the scalar alignment.
    // The bridge contract forbids retaining or writing through the returned
    // buffer pointer. Empty buffers use Rust's empty slice, never a null raw slice.
    let buffer = unsafe {
        match kind {
            1 => c_bridge::BorrowedBuffer::Integers(if length == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(data as *const i64, length as usize)
            }),
            2 => c_bridge::BorrowedBuffer::Floats(if length == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(data as *const f64, length as usize)
            }),
            _ => c_bridge::BorrowedBuffer::Bytes(if length == 0 {
                &[]
            } else {
                std::slice::from_raw_parts(data as *const u8, length as usize)
            }),
        }
    };
    owned_bytes(&c_bridge::exchange_buffer(
        unsafe { string_value(path) },
        unsafe { string_value(schema) },
        operation,
        unsafe { bytes_value(payload) },
        buffer,
    ))
}

// Owns one native reference to the closure environment owner. Registration moves
// this guard into the thread-local callback handler; rejection also drops it.
// `code`, `release`, and `release_packet` must remain executable for its lifetime.
struct NativeCallback {
    code: unsafe extern "C" fn(usize, usize) -> usize,
    environment: usize,
    owner: usize,
    release: unsafe extern "C" fn(usize) -> u8,
    release_packet: unsafe extern "C" fn(usize) -> u8,
    borrowed_packet: bool,
}
impl Drop for NativeCallback {
    fn drop(&mut self) {
        // SAFETY: callback_new transfers the owned environment reference to this
        // guard. Its matching generated release is called exactly once on drop.
        unsafe {
            (self.release)(self.owner);
        }
    }
}
impl NativeCallback {
    fn call(&self, payload: &[u8]) -> Result<Vec<u8>, String> {
        let previous = with_failure(|failure| failure.borrow_mut().take());
        let mut input = owned_bytes(payload);
        // SAFETY: `code` has the generated packet callback signature. `input` is
        // either a newly owned Bytes reference or the address of its borrowed
        // storage, as declared by the adapter; the closure
        // environment is kept live by this guard's owner reference. The callback
        // registry confines execution to its registration thread.
        let argument = if self.borrowed_packet {
            (&mut input as *mut usize) as usize
        } else {
            input
        };
        let output = unsafe { (self.code)(self.environment, argument) };
        if self.borrowed_packet {
            // Borrowing adapters never consume this owner. Release its current
            // binding on success and failure, after all callback borrows end.
            unsafe {
                (self.release_packet)(input);
            }
        }
        let failure = with_failure(|failure| failure.replace(previous));
        if let Some(failure) = failure {
            return Err(failure);
        }
        if output == 0 {
            return Err("callback returned a null packet".into());
        }
        // SAFETY: A successful generated callback returns an owned Bytes packet.
        // Copy its payload before releasing that ownership; no borrow escapes.
        let result = unsafe { bytes_value(output) }.to_vec();
        // SAFETY: output is the unreleased owned result, and release_packet is
        // its matching compiler-generated destructor.
        unsafe {
            (self.release_packet)(output);
        }
        Ok(result)
    }
}
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_callback_new_v2(
    code: usize,
    environment: usize,
    owner: usize,
    release: usize,
    release_packet: usize,
    signature: usize,
    mode: i64,
    owned: u8,
    borrowed_packet: u8,
) -> usize {
    // SAFETY: Native callback lowering supplies non-null executable addresses
    // with these exact C signatures and transfers one owner reference. The owner
    // keeps `environment` alive even for retained callbacks. Mode checks below
    // enforce capture policy, not validity of these raw function addresses.
    let callback = NativeCallback {
        code: unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(usize, usize) -> usize>(code)
        },
        environment,
        owner,
        release: unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(usize) -> u8>(release)
        },
        release_packet: unsafe {
            std::mem::transmute::<usize, unsafe extern "C" fn(usize) -> u8>(release_packet)
        },
        borrowed_packet: borrowed_packet != 0,
    };
    let result = if may::coroutine::is_coroutine() {
        Err("C callbacks cannot be registered in remote tasks".into())
    } else if !(0..=2).contains(&mode) {
        Err("invalid callback mode".into())
    } else if mode != 0 && owned == 0 {
        Err("retained callbacks cannot capture borrowed references or erased callables".into())
    } else {
        c_bridge::callbacks::register(
            unsafe { string_value(signature) },
            mode == 2,
            Box::new(move |payload| callback.call(payload)),
        )
    };
    owned_bytes(&c_bridge::response(
        result.map(|token| token.to_le_bytes().to_vec()),
    ))
}
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_callback_release(token: i64) -> u8 {
    if let Err(error) = c_bridge::callbacks::release(token) {
        foster_execution_failure(error);
    }
    0
}
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_callback_poll(token: i64) -> usize {
    owned_bytes(&c_bridge::response(
        c_bridge::callbacks::poll(token).map(|()| vec![]),
    ))
}
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_callback_error(token: i64) -> usize {
    owned_bytes(&c_bridge::response(
        c_bridge::callbacks::take_error(token).map(|()| vec![]),
    ))
}
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_close(token: i64) -> usize {
    owned_bytes(&c_bridge::close(token))
}
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_release(token: i64) -> u8 {
    if let Err(error) = c_bridge::release(token) {
        foster_execution_failure(error);
    }
    0
}
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_encode_int(value: i64) -> usize {
    owned_bytes(&value.to_le_bytes())
}
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_encode_float(value: f64) -> usize {
    owned_bytes(&value.to_le_bytes())
}
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_decode_int(value: usize) -> i64 {
    c_bridge::int(unsafe { bytes_value(value) }).unwrap_or_else(|error| {
        foster_execution_failure(error);
        0
    })
}
#[unsafe(no_mangle)]
extern "C" fn foster_rt_v5_c_decode_float(value: usize) -> f64 {
    f64::from_bits(foster_rt_v5_c_decode_int(value) as u64)
}
