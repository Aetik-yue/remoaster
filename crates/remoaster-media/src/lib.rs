pub mod audio;
pub mod capture_dxgi;
pub mod capture_wgc;
pub mod d3d;
pub mod error;
pub mod mf_codec;
pub mod pipeline;
pub mod player_window;

pub use audio::{
    AUDIO_CHANNELS, AUDIO_FRAME_FLOATS, AUDIO_FRAME_SAMPLES_PER_CH, AUDIO_SAMPLE_RATE,
    AudioCaptureEvent, AudioCaptureTarget, AudioCapturer, AudioPlayer, OpusAudioDecoder,
    OpusAudioEncoder, resample_to_48k_stereo_f32,
};
pub use capture_dxgi::DxgiDisplayCapturer;
pub use capture_wgc::{
    ProcessInfo, WgcWindowCapturer, WindowInfo, enumerate_capturable_windows,
    enumerate_running_processes, is_window_alive, query_window_bounds,
};
pub use d3d::{
    GpuVideoProcessor, MonitorInfo, compute_letterbox_rects, create_d3d11_device_for_adapter,
    create_nv12_render_target, create_texture2d, enumerate_monitors,
};
pub use error::MediaError;
pub use mf_codec::{
    DecodedVideoFrame, EncodedVideoFrame, EncoderInfo, EncoderMode, MfH264Decoder, MfH264Encoder,
};
pub use pipeline::{HostVideoPipeline, VideoCaptureMode};
pub use player_window::{HudStats, MediaGuestPlayer, PlayerWindowEvent};

/// Probes the best available H.264 encoder backend (NVENC / AMF / QSV / Software MFT)
/// on the machine's primary physical display adapter.
pub fn probe_host_encoder(
    width: u32,
    height: u32,
    fps: u32,
    bitrate_kbps: u32,
) -> Result<EncoderInfo, MediaError> {
    let monitors = enumerate_monitors()?;
    let adapter_idx = monitors.first().map(|m| m.adapter_index);
    let (device, context, _) = create_d3d11_device_for_adapter(adapter_idx)?;
    let enc = MfH264Encoder::probe_and_create(device, context, width, height, fps, bitrate_kbps)?;
    Ok(enc.info().clone())
}
