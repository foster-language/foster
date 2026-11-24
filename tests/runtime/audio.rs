use foster_host::{AudioRequest, AudioResponse, HostContext, HostProvider};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<&'static str>>,
}
impl HostProvider for Recorder {
    fn audio(&self, request: AudioRequest<'_>) -> Result<AudioResponse, String> {
        let mut events = self.events.lock().unwrap();
        match request {
            AudioRequest::Open(44100, 2) => {
                events.push("open");
                Ok(AudioResponse::Handle(42))
            }
            AudioRequest::Write(42, bytes) => {
                events.push("write");
                let samples: Vec<_> = bytes
                    .chunks_exact(4)
                    .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
                    .collect();
                assert_eq!(samples, [0.25, -0.5, 1.0, -1.0]);
                Ok(AudioResponse::Unit)
            }
            AudioRequest::Drain(42) => {
                events.push("drain");
                Ok(AudioResponse::Unit)
            }
            AudioRequest::Close(42) => {
                events.push("close");
                Ok(AudioResponse::Unit)
            }
            _ => Err("unexpected audio request".into()),
        }
    }
}

#[test]
fn vm_audio_validates_converts_and_releases_owned_outputs() {
    let compilation = foster::compile(
        r#"
import core.float
import core.result.Result
import std.audio
import std.audio.AudioError

func dropped() -> Result<(), AudioError> {
    let output = try audio::open(44100, 2)
    Result.Ok(())
}
func exercise() -> Result<Int, AudioError> {
    let output = try audio::open(44100, 2)
    assert(output.sample_rate() == 44100 && output.channels() == 2)
    branch output.write([0.0]) {
        Result.Error(error) -> { assert(error.operation == "write") }
        _ -> panic("incomplete frame accepted")
    }
    branch output.write([(-1.0).sqrt(), 0.0]) {
        Result.Error(_) -> ()
        _ -> panic("NaN accepted")
    }
    try output.write([0.25, -0.5, 2.0, -2.0])
    try output.drain()
    try output.close()
    try output.close()
    branch output.write([]) {
        Result.Error(_) -> ()
        _ -> panic("closed output accepted a write")
    }
    try dropped()
    Result.Ok(42)
}
func main() -> Int { exercise().unwrap_or(-1) }
"#,
    )
    .unwrap();
    for optimize in [false, true] {
        let recorder = Arc::new(Recorder::default());
        let program =
            foster::vm::compile_with_options(&compilation, foster::vm::CompileOptions { optimize })
                .unwrap();
        let verified = program.into_verified().unwrap();
        let machine = foster::vm::Machine::with_host_context(
            &verified,
            HostContext::with_provider(".", recorder.clone()),
        );
        assert_eq!(machine.run_main().unwrap(), foster::vm::Value::Integer(42));
        assert_eq!(
            *recorder.events.lock().unwrap(),
            ["open", "write", "drain", "close", "open", "close"]
        );
    }
}

struct Denied;
impl HostProvider for Denied {}

#[test]
fn audio_capability_is_denied_by_default() {
    let context = HostContext::with_provider(".", Arc::new(Denied));
    assert!(
        context
            .audio_open(44100, 1)
            .unwrap_err()
            .contains("unavailable")
    );
    assert!(
        context
            .audio_open(0, 1)
            .unwrap_err()
            .contains("sample rate")
    );
    assert!(context.audio_write(1, &[]).is_err());
    assert!(context.audio_drain(1).is_err());
    assert!(context.audio_close(1).is_err());
}

#[test]
fn invalid_configuration_returns_a_typed_error_in_vm() {
    let compilation = foster::compile(INVALID_CONFIGURATION).unwrap();
    assert_eq!(
        foster::vm::run(&compilation).unwrap(),
        foster::vm::Value::Integer(42)
    );
}

const INVALID_CONFIGURATION: &str = r#"
import core.result.Result
import std.audio
func main() -> Int {
    branch audio::open(0, 2) {
        Result.Error(error) -> {
            assert(error.operation == "open")
            assert(error.message != "")
            42
        }
        Result.Ok(_) -> panic("invalid rate accepted")
    }
}
"#;

#[test]
fn native_audio_host_abi_returns_typed_errors() {
    // The invalid open needs no physical device. The success arm still compiles
    // every PCM host operation, including byte marshalling and owned cleanup.
    let compilation = foster::compile(
        r#"
import core.bytes.Bytes
import core.result.Result
import std.audio
func main() -> Int {
    branch audio::open(0, 2) {
        Result.Error(error) -> {
            assert(error.operation == "open")
            assert(error.message != "")
            42
        }
        Result.Ok(output) -> {
            output.write([0.0, 0.0])
            output.write_f32_le(Bytes.empty())
            output.drain()
            output.close()
            0
        }
    }
}
"#,
    )
    .unwrap();
    let executable = std::env::temp_dir().join(format!(
        "foster-pcm-audio-{}{}",
        std::process::id(),
        std::env::consts::EXE_SUFFIX
    ));
    foster::native::build_executable(
        &compilation,
        &executable,
        foster::native::CompileOptions { optimize: false },
    )
    .unwrap();
    let output = std::process::Command::new(&executable).output().unwrap();
    let _ = std::fs::remove_file(&executable);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "42");
}
