use std::collections::VecDeque;
use std::num::NonZeroU32;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crossbeam_channel::{Receiver, Sender, unbounded};
use opus1::{Application, Bitrate, Channels, OpusDecoder, OpusEncoder, SampleRate};
use parking_lot::Mutex;
use windows::Win32::Foundation::{CloseHandle, HANDLE, WAIT_OBJECT_0};
use windows::Win32::Media::Audio::{
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, AUDIOCLIENT_ACTIVATION_PARAMS,
    AUDIOCLIENT_ACTIVATION_PARAMS_0, AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
    AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS, ActivateAudioInterfaceAsync,
    IActivateAudioInterfaceAsyncOperation, IActivateAudioInterfaceCompletionHandler,
    IActivateAudioInterfaceCompletionHandler_Impl, IAudioCaptureClient, IAudioClient,
    IAudioRenderClient, IMMDeviceEnumerator, MMDeviceEnumerator,
    PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE, VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
    WAVEFORMATEX, WAVEFORMATEXTENSIBLE, eConsole, eRender,
};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0};
use windows::Win32::System::Com::{
    BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::System::Threading::{
    CreateEventW, GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, SetEvent,
    SetThreadPriority, THREAD_PRIORITY_HIGHEST, WaitForSingleObject,
};
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{Interface, implement};

use crate::error::MediaError;

pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
pub const AUDIO_CHANNELS: usize = 2;
pub const AUDIO_FRAME_SAMPLES_PER_CH: usize = 480; // 10 ms at 48 kHz
pub const AUDIO_FRAME_FLOATS: usize = AUDIO_FRAME_SAMPLES_PER_CH * AUDIO_CHANNELS;
const STILL_ACTIVE_CODE: u32 = 259;

pub struct OpusAudioEncoder {
    inner: OpusEncoder,
}

impl OpusAudioEncoder {
    pub fn new(bitrate_bps: i32) -> Result<Self, MediaError> {
        let mut inner = OpusEncoder::new(
            SampleRate::Hz48000,
            Channels::Stereo,
            Application::RestrictedLowDelay,
        )
        .map_err(|e| MediaError::Opus(format!("{e:?}")))?;
        inner.set_bitrate(Bitrate::BitsPerSecond(
            NonZeroU32::new(bitrate_bps.max(500) as u32).unwrap(),
        ));
        Ok(Self { inner })
    }

    pub fn encode_10ms(&mut self, stereo_f32: &[f32]) -> Result<Vec<u8>, MediaError> {
        if stereo_f32.len() != AUDIO_FRAME_FLOATS {
            return Err(MediaError::Opus(format!(
                "expected {AUDIO_FRAME_FLOATS} floats, got {}",
                stereo_f32.len()
            )));
        }
        let mut out = [0u8; 512];
        let len = self
            .inner
            .encode(stereo_f32, AUDIO_FRAME_SAMPLES_PER_CH, &mut out)
            .map_err(|e| MediaError::Opus(format!("{e:?}")))?;
        Ok(out[..len].to_vec())
    }
}

pub struct OpusAudioDecoder {
    inner: OpusDecoder,
}

impl OpusAudioDecoder {
    pub fn new() -> Result<Self, MediaError> {
        let inner = OpusDecoder::new(SampleRate::Hz48000, Channels::Stereo)
            .map_err(|e| MediaError::Opus(format!("{e:?}")))?;
        Ok(Self { inner })
    }

    pub fn decode_10ms(&mut self, packet: &[u8]) -> Result<Vec<f32>, MediaError> {
        let mut out = vec![0.0f32; AUDIO_FRAME_FLOATS];
        let decoded = self
            .inner
            .decode(packet, AUDIO_FRAME_SAMPLES_PER_CH, &mut out)
            .map_err(|e| MediaError::Opus(format!("{e:?}")))?;
        out.truncate(decoded * AUDIO_CHANNELS);
        Ok(out)
    }

    pub fn decode_plc_10ms(&mut self) -> Result<Vec<f32>, MediaError> {
        let mut out = vec![0.0f32; AUDIO_FRAME_FLOATS];
        let decoded = self
            .inner
            .decode(&[], AUDIO_FRAME_SAMPLES_PER_CH, &mut out)
            .map_err(|e| MediaError::Opus(format!("{e:?}")))?;
        out.truncate(decoded * AUDIO_CHANNELS);
        Ok(out)
    }
}

/// Converts arbitrary PCM device frames (f32 or i16, 1..N channels, any sample rate) into 48kHz stereo f32.
pub fn resample_to_48k_stereo_f32(
    src: &[f32],
    src_channels: usize,
    src_rate: u32,
) -> Vec<f32> {
    if src.is_empty() || src_channels == 0 || src_rate == 0 {
        return Vec::new();
    }
    let src_frames = src.len() / src_channels;
    if src_frames == 0 {
        return Vec::new();
    }

    let mut stereo_src = Vec::with_capacity(src_frames * 2);
    for f in 0..src_frames {
        let base = f * src_channels;
        let l = src[base];
        let r = if src_channels >= 2 { src[base + 1] } else { l };
        stereo_src.push(l);
        stereo_src.push(r);
    }

    if src_rate == AUDIO_SAMPLE_RATE {
        return stereo_src;
    }

    let dst_frames = ((src_frames as u64 * AUDIO_SAMPLE_RATE as u64) / src_rate as u64).max(1) as usize;
    let ratio = src_frames as f64 / dst_frames as f64;
    let mut out = Vec::with_capacity(dst_frames * 2);
    for i in 0..dst_frames {
        let pos = i as f64 * ratio;
        let idx = (pos.floor() as usize).min(src_frames - 1);
        let next = (idx + 1).min(src_frames - 1);
        let frac = (pos - idx as f64) as f32;
        let l = stereo_src[idx * 2] * (1.0 - frac) + stereo_src[next * 2] * frac;
        let r = stereo_src[idx * 2 + 1] * (1.0 - frac) + stereo_src[next * 2 + 1] * frac;
        out.push(l);
        out.push(r);
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AudioCaptureTarget {
    SystemLoopback,
    ProcessTree(u32),
}

#[derive(Debug, Clone)]
pub enum AudioCaptureEvent {
    OpusPacket(Vec<u8>),
    ProcessExited(u32),
    Error(String),
}

pub struct AudioCapturer {
    stop: Arc<AtomicBool>,
    exited: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
    rx: Receiver<AudioCaptureEvent>,
}

impl AudioCapturer {
    pub fn start(target: AudioCaptureTarget) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let exited_bg = Arc::clone(&exited);
        let (tx, rx) = unbounded();
        let handle = std::thread::spawn(move || {
            struct ExitGuard(Arc<AtomicBool>);
            impl Drop for ExitGuard {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let _guard = ExitGuard(exited_bg);
            if let Err(e) = run_capture_loop(target, stop_bg, &tx) {
                let _ = tx.send(AudioCaptureEvent::Error(e.to_string()));
            }
        });
        Self {
            stop,
            exited,
            handle: Some(handle),
            rx,
        }
    }

    pub fn receiver(&self) -> &Receiver<AudioCaptureEvent> {
        &self.rx
    }

    /// Signals the audio capture thread to stop without blocking.
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub fn stop(&mut self) {
        self.request_stop();
        if let Some(h) = self.handle.take() {
            let deadline = Instant::now() + Duration::from_millis(1500);
            while !self.exited.load(Ordering::Acquire) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if self.exited.load(Ordering::Acquire) {
                let _ = h.join();
            }
            // If an external WASAPI driver stalls inside client.Stop(), detach instead of freezing the UI.
        }
    }
}

impl Drop for AudioCapturer {
    fn drop(&mut self) {
        self.stop();
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ActivationCompletion {
    event_raw: isize,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationCompletion_Impl {
    fn ActivateCompleted(
        &self,
        _activateoperation: windows::core::Ref<'_, IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        unsafe {
            let _ = SetEvent(HANDLE(self.event_raw as _));
        }
        Ok(())
    }
}

fn build_48k_stereo_f32_format() -> WAVEFORMATEX {
    // WAVE_FORMAT_IEEE_FLOAT = 3
    WAVEFORMATEX {
        wFormatTag: 3,
        nChannels: 2,
        nSamplesPerSec: AUDIO_SAMPLE_RATE,
        nAvgBytesPerSec: AUDIO_SAMPLE_RATE * 2 * 4,
        nBlockAlign: 8,
        wBitsPerSample: 32,
        cbSize: 0,
    }
}

unsafe fn activate_process_loopback_client(pid: u32) -> Result<(IAudioClient, WAVEFORMATEX), MediaError> {
    unsafe {
        let mut params = AUDIOCLIENT_ACTIVATION_PARAMS {
            ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
            Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
                ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                    TargetProcessId: pid,
                    ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
                },
            },
        };

        let prop = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: std::mem::ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_BLOB,
                    wReserved1: 0,
                    wReserved2: 0,
                    wReserved3: 0,
                    Anonymous: PROPVARIANT_0_0_0 {
                        blob: BLOB {
                            cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
                            pBlobData: (&mut params as *mut AUDIOCLIENT_ACTIVATION_PARAMS) as *mut u8,
                        },
                    },
                }),
            },
        };

        let event = CreateEventW(None, true, false, None)?;
        let handler: IActivateAudioInterfaceCompletionHandler = ActivationCompletion {
            event_raw: event.0 as isize,
        }
        .into();
        let op = ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&prop),
            &handler,
        )?;

        let wait_res = WaitForSingleObject(event, 3000);
        let _ = CloseHandle(event);
        if wait_res != WAIT_OBJECT_0 {
            return Err(MediaError::Audio(
                "timed out waiting for process loopback activation".into(),
            ));
        }

        let mut hr = windows::core::HRESULT(0);
        let mut iface = None;
        op.GetActivateResult(&mut hr, &mut iface)?;
        hr.ok()?;
        let unk = iface.ok_or_else(|| MediaError::Audio("null audio client".into()))?;
        let client: IAudioClient = unk.cast()?;

        let wfx = build_48k_stereo_f32_format();
        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            200_000, // 20 ms buffer
            0,
            &wfx,
            None,
        )?;
        Ok((client, wfx))
    }
}

unsafe fn activate_system_loopback_client() -> Result<(IAudioClient, WAVEFORMATEX, bool), MediaError> {
    unsafe {
        let enumerator: IMMDeviceEnumerator =
            windows::Win32::System::Com::CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let fmt_ptr = client.GetMixFormat()?;
        let wfx = *fmt_ptr;
        let is_float = is_waveformat_float(fmt_ptr);

        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            AUDCLNT_STREAMFLAGS_LOOPBACK,
            200_000,
            0,
            fmt_ptr,
            None,
        )?;
        CoTaskMemFree(Some(fmt_ptr as _));
        Ok((client, wfx, is_float))
    }
}

unsafe fn is_waveformat_float(fmt: *const WAVEFORMATEX) -> bool {
    unsafe {
        let tag = (*fmt).wFormatTag;
        if tag == 3 {
            return true;
        }
        if tag == 0xFFFE {
            let ext = &*(fmt as *const WAVEFORMATEXTENSIBLE);
            // KSDATAFORMAT_SUBTYPE_IEEE_FLOAT = {00000003-0000-0010-8000-00aa00389b71}
            let sub = ext.SubFormat;
            return sub.data1 == 3;
        }
        false
    }
}

fn is_pid_alive(pid: u32) -> bool {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return false;
        };
        let mut code = 0u32;
        let ok = GetExitCodeProcess(handle, &mut code).is_ok();
        let _ = CloseHandle(handle);
        ok && code == STILL_ACTIVE_CODE
    }
}

fn run_capture_loop(
    target: AudioCaptureTarget,
    stop: Arc<AtomicBool>,
    tx: &Sender<AudioCaptureEvent>,
) -> Result<(), MediaError> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let _ = SetThreadPriority(
            windows::Win32::System::Threading::GetCurrentThread(),
            THREAD_PRIORITY_HIGHEST,
        );

        let (client, wfx, is_float) = match target {
            AudioCaptureTarget::ProcessTree(pid) => {
                let (c, f) = activate_process_loopback_client(pid)?;
                (c, f, true)
            }
            AudioCaptureTarget::SystemLoopback => activate_system_loopback_client()?,
        };

        let capture: IAudioCaptureClient = client.GetService()?;
        client.Start()?;

        let mut opus = OpusAudioEncoder::new(96_000)?;
        let mut fifo: VecDeque<f32> = VecDeque::with_capacity(AUDIO_FRAME_FLOATS * 4);
        let mut last_pid_check = Instant::now();
        let channels = wfx.nChannels as usize;
        let sample_rate = wfx.nSamplesPerSec;

        while !stop.load(Ordering::Relaxed) {
            if let AudioCaptureTarget::ProcessTree(pid) = target
                && last_pid_check.elapsed() >= Duration::from_millis(250) {
                    last_pid_check = Instant::now();
                    if !is_pid_alive(pid) {
                        let _ = client.Stop();
                        let _ = tx.send(AudioCaptureEvent::ProcessExited(pid));
                        return Ok(());
                    }
                }

            let mut packet_len = capture.GetNextPacketSize().unwrap_or(0);
            if packet_len == 0 {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }

            while packet_len > 0 && !stop.load(Ordering::Relaxed) {
                let mut data_ptr = std::ptr::null_mut();
                let mut num_frames = 0u32;
                let mut flags = 0u32;
                if capture
                    .GetBuffer(&mut data_ptr, &mut num_frames, &mut flags, None, None)
                    .is_err()
                {
                    break;
                }

                let total_samples = num_frames as usize * channels;
                let is_silent = (flags & 0x2) != 0; // AUDCLNT_BUFFERFLAGS_SILENT
                let raw_f32: Vec<f32> = if is_silent || data_ptr.is_null() {
                    vec![0.0f32; total_samples]
                } else if is_float && wfx.wBitsPerSample == 32 {
                    std::slice::from_raw_parts(data_ptr as *const f32, total_samples).to_vec()
                } else if wfx.wBitsPerSample == 16 {
                    std::slice::from_raw_parts(data_ptr as *const i16, total_samples)
                        .iter()
                        .map(|&s| s as f32 / 32768.0)
                        .collect()
                } else {
                    vec![0.0f32; total_samples]
                };

                let _ = capture.ReleaseBuffer(num_frames);

                let resampled = resample_to_48k_stereo_f32(&raw_f32, channels, sample_rate);
                fifo.extend(resampled);

                while fifo.len() >= AUDIO_FRAME_FLOATS {
                    let frame: Vec<f32> = fifo.drain(..AUDIO_FRAME_FLOATS).collect();
                    if let Ok(encoded) = opus.encode_10ms(&frame) {
                        let _ = tx.send(AudioCaptureEvent::OpusPacket(encoded));
                    }
                }

                packet_len = capture.GetNextPacketSize().unwrap_or(0);
            }
        }

        let _ = client.Stop();
        Ok(())
    }
}

/// Low-latency WASAPI audio player maintaining a tight 15ms target / 40ms max buffer.
pub struct AudioPlayer {
    ring: Arc<Mutex<VecDeque<f32>>>,
    decoder: Arc<Mutex<OpusAudioDecoder>>,
    stop: Arc<AtomicBool>,
    exited: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl AudioPlayer {
    pub fn start() -> Result<Self, MediaError> {
        let decoder = Arc::new(Mutex::new(OpusAudioDecoder::new()?));
        let ring = Arc::new(Mutex::new(VecDeque::with_capacity(AUDIO_FRAME_FLOATS * 8)));
        let stop = Arc::new(AtomicBool::new(false));
        let exited = Arc::new(AtomicBool::new(false));

        let ring_bg = Arc::clone(&ring);
        let stop_bg = Arc::clone(&stop);
        let exited_bg = Arc::clone(&exited);
        let handle = std::thread::spawn(move || {
            struct ExitGuard(Arc<AtomicBool>);
            impl Drop for ExitGuard {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Release);
                }
            }
            let _guard = ExitGuard(exited_bg);
            let _ = run_render_loop(ring_bg, stop_bg);
        });

        Ok(Self {
            ring,
            decoder,
            stop,
            exited,
            handle: Some(handle),
        })
    }

    pub fn push_opus_packet(&self, bytes: &[u8]) {
        let decoded = {
            let mut dec = self.decoder.lock();
            dec.decode_10ms(bytes)
        };
        if let Ok(samples) = decoded {
            let mut ring = self.ring.lock();
            ring.extend(samples);
            // Clamp buffer <= 40ms (4 frames = 3840 floats) by trimming down to 15ms (1440 floats)
            let max_floats = AUDIO_FRAME_FLOATS * 4;
            let target_floats = (AUDIO_FRAME_FLOATS * 3) / 2;
            if ring.len() > max_floats {
                let drop_count = ring.len() - target_floats;
                ring.drain(..drop_count);
            }
        }
    }

    /// Synthesizes 10 ms of Opus packet-loss concealment audio when >1 frame was dropped.
    pub fn push_plc_10ms(&self) {
        let decoded = {
            let mut dec = self.decoder.lock();
            dec.decode_plc_10ms()
        };
        if let Ok(samples) = decoded {
            let mut ring = self.ring.lock();
            ring.extend(samples);
            let max_floats = AUDIO_FRAME_FLOATS * 4;
            let target_floats = (AUDIO_FRAME_FLOATS * 3) / 2;
            if ring.len() > max_floats {
                let drop_count = ring.len() - target_floats;
                ring.drain(..drop_count);
            }
        }
    }

    /// Signals the audio render thread to stop without blocking.
    pub fn request_stop(&self) {
        self.stop.store(true, Ordering::Release);
    }

    pub fn stop(&mut self) {
        self.request_stop();
        if let Some(h) = self.handle.take() {
            let deadline = Instant::now() + Duration::from_millis(1500);
            while !self.exited.load(Ordering::Acquire) && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(5));
            }
            if self.exited.load(Ordering::Acquire) {
                let _ = h.join();
            }
            // If an external WASAPI driver stalls inside client.Stop(), detach instead of freezing the UI.
        }
    }
}

impl Drop for AudioPlayer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run_render_loop(ring: Arc<Mutex<VecDeque<f32>>>, stop: Arc<AtomicBool>) -> Result<(), MediaError> {
    unsafe {
        let com_inited = CoInitializeEx(None, COINIT_MULTITHREADED).is_ok();
        struct ComUninitGuard(bool);
        impl Drop for ComUninitGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe {
                        CoUninitialize();
                    }
                }
            }
        }
        let _com_guard = ComUninitGuard(com_inited);
        let _ = SetThreadPriority(
            windows::Win32::System::Threading::GetCurrentThread(),
            THREAD_PRIORITY_HIGHEST,
        );

        let enumerator: IMMDeviceEnumerator =
            windows::Win32::System::Com::CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)?;
        let device = enumerator.GetDefaultAudioEndpoint(eRender, eConsole)?;
        let client: IAudioClient = device.Activate(CLSCTX_ALL, None)?;
        let fmt_ptr = client.GetMixFormat()?;
        let wfx = *fmt_ptr;
        let is_float = is_waveformat_float(fmt_ptr);

        client.Initialize(
            AUDCLNT_SHAREMODE_SHARED,
            0,
            250_000, // 25 ms
            0,
            fmt_ptr,
            None,
        )?;
        CoTaskMemFree(Some(fmt_ptr as _));

        let buf_frames = client.GetBufferSize()?;
        let render: IAudioRenderClient = client.GetService()?;
        client.Start()?;

        let dev_channels = wfx.nChannels as usize;
        let dev_rate = wfx.nSamplesPerSec;

        while !stop.load(Ordering::Relaxed) {
            let padding = client.GetCurrentPadding().unwrap_or(0);
            let avail = buf_frames.saturating_sub(padding);
            if avail < (dev_rate / 200).max(1) {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }

            // Pull proportionate 48kHz samples from ring
            let pull_48k_frames = ((avail as u64 * AUDIO_SAMPLE_RATE as u64) / dev_rate as u64) as usize;
            let pull_48k_floats = pull_48k_frames * AUDIO_CHANNELS;

            let available_48k = {
                let mut r = ring.lock();
                if r.len() >= pull_48k_floats {
                    r.drain(..pull_48k_floats).collect::<Vec<f32>>()
                } else {
                    let mut v: Vec<f32> = r.drain(..).collect();
                    v.resize(pull_48k_floats, 0.0);
                    v
                }
            };

            let Ok(out_ptr) = render.GetBuffer(avail) else {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            };

            let ratio = pull_48k_frames.max(1) as f64 / avail.max(1) as f64;
            if is_float && wfx.wBitsPerSample == 32 {
                let out = std::slice::from_raw_parts_mut(out_ptr as *mut f32, avail as usize * dev_channels);
                for f in 0..avail as usize {
                    let src_f = ((f as f64 * ratio) as usize).min(pull_48k_frames.saturating_sub(1));
                    let l = available_48k.get(src_f * 2).copied().unwrap_or(0.0);
                    let r = available_48k.get(src_f * 2 + 1).copied().unwrap_or(0.0);
                    let base = f * dev_channels;
                    if dev_channels >= 1 {
                        out[base] = l;
                    }
                    if dev_channels >= 2 {
                        out[base + 1] = r;
                    }
                    for c in 2..dev_channels {
                        out[base + c] = 0.0;
                    }
                }
            } else if wfx.wBitsPerSample == 16 {
                let out = std::slice::from_raw_parts_mut(out_ptr as *mut i16, avail as usize * dev_channels);
                for f in 0..avail as usize {
                    let src_f = ((f as f64 * ratio) as usize).min(pull_48k_frames.saturating_sub(1));
                    let l = (available_48k.get(src_f * 2).copied().unwrap_or(0.0).clamp(-1.0, 1.0) * 32767.0) as i16;
                    let r = (available_48k.get(src_f * 2 + 1).copied().unwrap_or(0.0).clamp(-1.0, 1.0) * 32767.0) as i16;
                    let base = f * dev_channels;
                    if dev_channels >= 1 {
                        out[base] = l;
                    }
                    if dev_channels >= 2 {
                        out[base + 1] = r;
                    }
                    for c in 2..dev_channels {
                        out[base + c] = 0;
                    }
                }
            }

            let _ = render.ReleaseBuffer(avail, 0);
        }

        let _ = client.Stop();
        Ok(())
    }
}
