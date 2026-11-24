//! PCM device ownership and bounded producer/callback buffering.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const CAPACITY: usize = 16_384;
const MAX_BYTES: usize = 4 * 1024 * 1024;
const STALL: Duration = Duration::from_secs(10);

#[derive(Default)]
pub(crate) struct AudioHost(Mutex<Devices>);
#[derive(Default)]
struct Devices {
    next: i64,
    outputs: HashMap<i64, Arc<Output>>,
}

impl AudioHost {
    pub(crate) fn open(&self, rate: i64, channels: i64) -> Result<i64, String> {
        validate_format(rate, channels)?;
        let output = Arc::new(Output::open(rate as u32, channels as usize)?);
        let mut devices = self.0.lock().map_err(|_| "audio registry poisoned")?;
        devices.next = devices
            .next
            .checked_add(1)
            .ok_or("audio handles exhausted")?;
        let handle = devices.next;
        devices.outputs.insert(handle, output);
        Ok(handle)
    }

    fn output(&self, handle: i64) -> Result<Arc<Output>, String> {
        self.0
            .lock()
            .map_err(|_| "audio registry poisoned")?
            .outputs
            .get(&handle)
            .cloned()
            .ok_or_else(|| "audio output is closed or invalid".into())
    }

    pub(crate) fn write(&self, handle: i64, bytes: &[u8]) -> Result<(), String> {
        self.output(handle)?.write(bytes)
    }

    pub(crate) fn drain(&self, handle: i64) -> Result<(), String> {
        self.output(handle)?.drain()
    }

    pub(crate) fn close(&self, handle: i64) -> Result<(), String> {
        let output = self
            .0
            .lock()
            .map_err(|_| "audio registry poisoned")?
            .outputs
            .remove(&handle)
            .ok_or("audio output is closed or invalid")?;
        output.stop();
        Ok(())
    }
}

pub(crate) fn validate_format(rate: i64, channels: i64) -> Result<(), String> {
    if !(8_000..=192_000).contains(&rate) {
        return Err("sample rate must be between 8000 and 192000 Hz".into());
    }
    if channels != 1 && channels != 2 {
        return Err("PCM output supports one or two interleaved channels".into());
    }
    Ok(())
}

fn validate_pcm(bytes: &[u8], channels: usize) -> Result<(), String> {
    if bytes.len() > MAX_BYTES || !bytes.len().is_multiple_of(channels * 4) {
        return Err(
            "PCM write must contain complete float32 frames and at most 4194304 bytes".into(),
        );
    }
    if bytes
        .chunks_exact(4)
        .any(|b| !f32::from_le_bytes(b.try_into().unwrap()).is_finite())
    {
        return Err("PCM samples must be finite".into());
    }
    Ok(())
}

struct Output {
    shared: Arc<Shared>,
    // Serialize producers and drains, but never hold this lock on the callback.
    producer: Mutex<()>,
    stop: mpsc::Sender<()>,
    worker: Mutex<Option<JoinHandle<()>>>,
    channels: usize,
}
struct Shared {
    state: Mutex<State>,
    changed: Condvar,
}
struct State {
    frames: VecDeque<[f32; 2]>,
    phase: f64,
    draining: bool,
    closed: bool,
    error: Option<String>,
    audible_until: Instant,
}
impl State {
    fn new() -> Self {
        Self {
            frames: VecDeque::with_capacity(CAPACITY),
            phase: 0.0,
            draining: false,
            closed: false,
            error: None,
            audible_until: Instant::now(),
        }
    }

    fn check(&self) -> Result<(), String> {
        if self.closed {
            return Err("audio output is closed".into());
        }
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        Ok(())
    }

    // Linear interpolation is intentionally a modest playback resampler, not a
    // mastering filter. Retain the last frame across writes for interpolation.
    fn next_frame(&mut self, step: f64) -> Option<[f32; 2]> {
        while self.phase >= 1.0
            && (self.frames.len() > 1 || (self.draining && !self.frames.is_empty()))
        {
            self.frames.pop_front();
            self.phase -= 1.0;
        }
        if self.frames.is_empty() {
            self.phase = 0.0;
            return None;
        }
        if self.frames.len() == 1 && !self.draining {
            return None;
        }
        let first = self.frames[0];
        let second = self.frames.get(1).copied().unwrap_or(first);
        let fraction = self.phase as f32;
        self.phase += step;
        Some([
            first[0] + (second[0] - first[0]) * fraction,
            first[1] + (second[1] - first[1]) * fraction,
        ])
    }
}

impl Output {
    fn open(rate: u32, channels: usize) -> Result<Self, String> {
        let shared = Arc::new(Shared {
            state: Mutex::new(State::new()),
            changed: Condvar::new(),
        });
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (stop, stop_rx) = mpsc::channel();
        let callback_state = shared.clone();
        // Keep the platform stream entirely on its creator thread (including Drop).
        let worker = std::thread::Builder::new()
            .name("foster-audio".into())
            .spawn(move || {
                let stream = open_stream(rate, callback_state);
                match stream {
                    Ok(stream) => {
                        let _ = ready_tx.send(Ok(()));
                        let _ = stop_rx.recv();
                        drop(stream);
                    }
                    Err(error) => {
                        let _ = ready_tx.send(Err(error));
                    }
                }
            })
            .map_err(|e| format!("cannot start audio thread: {e}"))?;
        match ready_rx.recv_timeout(STALL) {
            Ok(Ok(())) => Ok(Self {
                shared,
                producer: Mutex::new(()),
                stop,
                worker: Mutex::new(Some(worker)),
                channels,
            }),
            outcome => {
                let _ = stop.send(());
                // A stalled OS open must not stall the caller a second time.
                drop(worker);
                Err(match outcome {
                    Ok(Err(e)) => e,
                    _ => "audio device initialization timed out".into(),
                })
            }
        }
    }

    fn write(&self, bytes: &[u8]) -> Result<(), String> {
        validate_pcm(bytes, self.channels)?;
        let _producer = self
            .producer
            .lock()
            .map_err(|_| "audio producer poisoned")?;
        let mut state = self
            .shared
            .state
            .lock()
            .map_err(|_| "audio buffer poisoned")?;
        state.check()?;
        state.draining = false;
        let mut offset = 0;
        let mut progress = Instant::now();
        while offset < bytes.len() {
            state.check()?;
            if state.frames.len() == CAPACITY {
                if progress.elapsed() >= STALL {
                    return Err("audio device stopped consuming PCM".into());
                }
                state = self
                    .shared
                    .changed
                    .wait_timeout(state, Duration::from_millis(20))
                    .map_err(|_| "audio buffer poisoned")?
                    .0;
                continue;
            }
            let count =
                (CAPACITY - state.frames.len()).min((bytes.len() - offset) / (self.channels * 4));
            for _ in 0..count {
                let left = f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
                    .clamp(-1.0, 1.0);
                offset += 4;
                let right = if self.channels == 2 {
                    let value = f32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
                        .clamp(-1.0, 1.0);
                    offset += 4;
                    value
                } else {
                    left
                };
                state.frames.push_back([left, right]);
            }
            progress = Instant::now();
        }
        Ok(())
    }

    fn drain(&self) -> Result<(), String> {
        let _producer = self
            .producer
            .lock()
            .map_err(|_| "audio producer poisoned")?;
        let deadline = Instant::now() + STALL;
        let mut state = self
            .shared
            .state
            .lock()
            .map_err(|_| "audio buffer poisoned")?;
        state.draining = true;
        loop {
            state.check()?;
            if state.frames.is_empty() && Instant::now() >= state.audible_until {
                return Ok(());
            }
            if Instant::now() >= deadline {
                return Err("audio device drain timed out".into());
            }
            state = self
                .shared
                .changed
                .wait_timeout(state, Duration::from_millis(10))
                .map_err(|_| "audio buffer poisoned")?
                .0;
        }
    }

    fn stop(&self) {
        if let Ok(mut state) = self.shared.state.lock() {
            state.closed = true;
        }
        self.shared.changed.notify_all();
        let _ = self.stop.send(());
        if let Ok(mut worker) = self.worker.lock() {
            if let Some(worker) = worker.take() {
                let _ = worker.join();
            }
        }
    }
}
impl Drop for Output {
    fn drop(&mut self) {
        self.stop();
    }
}

fn open_stream(rate: u32, shared: Arc<Shared>) -> Result<cpal::Stream, String> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no default audio output device")?;
    let supported = device
        .default_output_config()
        .map_err(|e| format!("cannot query audio device: {e}"))?;
    let config = supported.config();
    if config.channels == 0 || config.sample_rate.0 == 0 {
        return Err("invalid default audio configuration".into());
    }
    let step = f64::from(rate) / f64::from(config.sample_rate.0);
    macro_rules! build {
        ($sample:ty) => {
            build_stream::<$sample>(&device, &config, shared, step)
        };
    }
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => build!(f32),
        cpal::SampleFormat::F64 => build!(f64),
        cpal::SampleFormat::I8 => build!(i8),
        cpal::SampleFormat::I16 => build!(i16),
        cpal::SampleFormat::I32 => build!(i32),
        cpal::SampleFormat::I64 => build!(i64),
        cpal::SampleFormat::U8 => build!(u8),
        cpal::SampleFormat::U16 => build!(u16),
        cpal::SampleFormat::U32 => build!(u32),
        cpal::SampleFormat::U64 => build!(u64),
        _ => return Err("unsupported audio device sample format".into()),
    }
    .map_err(|e| format!("cannot build audio stream: {e}"))?;
    stream
        .play()
        .map_err(|e| format!("cannot start audio output: {e}"))?;
    Ok(stream)
}

fn build_stream<T: cpal::SizedSample + cpal::FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    shared: Arc<Shared>,
    step: f64,
) -> Result<cpal::Stream, cpal::BuildStreamError> {
    let errors = shared.clone();
    let channels = usize::from(config.channels);
    let rate = config.sample_rate.0;
    device.build_output_stream(
        config,
        move |data: &mut [T], info| {
            data.fill(T::EQUILIBRIUM);
            // Never block or allocate on the real-time callback. Producer contention
            // becomes silence; queued data remains available on the next callback.
            let Ok(mut state) = shared.state.try_lock() else {
                return;
            };
            if state.closed || state.error.is_some() {
                return;
            }
            let mut last = None;
            for (index, frame) in data.chunks_exact_mut(channels).enumerate() {
                if let Some(pcm) = state.next_frame(step) {
                    if channels == 1 {
                        frame[0] = T::from_sample((pcm[0] + pcm[1]) * 0.5);
                    } else {
                        frame[0] = T::from_sample(pcm[0]);
                        frame[1] = T::from_sample(pcm[1]);
                        // Remaining surround channels stay silent.
                    }
                    last = Some(index + 1);
                }
            }
            if let Some(frames) = last {
                let timing = info.timestamp();
                let latency = timing
                    .playback
                    .duration_since(&timing.callback)
                    .unwrap_or_default();
                state.audible_until = Instant::now()
                    + latency.min(STALL)
                    + Duration::from_secs_f64(frames as f64 / f64::from(rate));
            }
            shared.changed.notify_all();
        },
        move |error| {
            if let Ok(mut state) = errors.state.lock() {
                state.error = Some(format!("audio stream failed: {error}"));
            }
            errors.changed.notify_all();
        },
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn input_validation_needs_no_device() {
        assert!(validate_format(44100, 2).is_ok());
        assert!(validate_format(0, 2).is_err());
        assert!(validate_format(44100, 3).is_err());
        assert!(validate_pcm(&[0; 7], 2).is_err());
        assert!(validate_pcm(&f32::NAN.to_le_bytes(), 1).is_err());
        assert!(validate_pcm(&f32::INFINITY.to_le_bytes(), 1).is_err());
        assert!(validate_pcm(&[], 2).is_ok());
    }
    #[test]
    fn interpolation_retains_boundary_and_drain_emits_tail() {
        let mut state = State::new();
        state.frames.push_back([0.0, 0.0]);
        assert_eq!(state.next_frame(0.5), None);
        state.frames.push_back([1.0, -1.0]);
        assert_eq!(state.next_frame(0.5), Some([0.0, 0.0]));
        assert_eq!(state.next_frame(0.5), Some([0.5, -0.5]));
        assert_eq!(state.next_frame(0.5), None);
        state.draining = true;
        assert_eq!(state.next_frame(0.5), Some([1.0, -1.0]));
        assert_eq!(state.next_frame(0.5), Some([1.0, -1.0]));
        assert_eq!(state.next_frame(0.5), None);
    }
    #[test]
    fn downsampling_consumes_source_frames() {
        let mut state = State::new();
        state.draining = true;
        for i in 0..5 {
            state.frames.push_back([i as f32; 2]);
        }
        assert_eq!(state.next_frame(2.0), Some([0.0; 2]));
        assert_eq!(state.next_frame(2.0), Some([2.0; 2]));
        assert_eq!(state.next_frame(2.0), Some([4.0; 2]));
        assert_eq!(state.next_frame(2.0), None);
    }

    #[test]
    fn downsampling_preserves_phase_across_write_boundaries() {
        let mut state = State::new();
        state.frames.extend([[0.0; 2], [1.0; 2]]);
        assert_eq!(state.next_frame(3.0), Some([0.0; 2]));
        assert_eq!(state.next_frame(3.0), None);
        state.frames.extend([[2.0; 2], [3.0; 2], [4.0; 2]]);
        assert_eq!(state.next_frame(3.0), Some([3.0; 2]));
    }

    fn buffered_output() -> Output {
        let (stop, _) = mpsc::channel();
        Output {
            shared: Arc::new(Shared {
                state: Mutex::new(State::new()),
                changed: Condvar::new(),
            }),
            producer: Mutex::new(()),
            stop,
            worker: Mutex::new(None),
            channels: 1,
        }
    }

    #[test]
    fn writes_validate_before_enqueuing_and_clamp_finite_values() {
        let output = buffered_output();
        assert!(output.write(&f32::NAN.to_le_bytes()).is_err());
        assert!(output.shared.state.lock().unwrap().frames.is_empty());
        output.write(&2.0_f32.to_le_bytes()).unwrap();
        assert_eq!(output.shared.state.lock().unwrap().frames[0], [1.0; 2]);
    }

    #[test]
    fn close_wakes_a_producer_blocked_on_the_bounded_queue() {
        let output = Arc::new(buffered_output());
        output.write(&vec![0; CAPACITY * 4]).unwrap();
        let writer = output.clone();
        let pending = std::thread::spawn(move || writer.write(&[0; 4]));
        output.stop();
        assert!(pending.join().unwrap().is_err());
        assert_eq!(output.shared.state.lock().unwrap().frames.len(), CAPACITY);
        assert!(output.drain().is_err());
    }
}
