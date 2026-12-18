use remoaster_proto::NormalizedRect;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_FLAG,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

use crate::capture_dxgi::DxgiDisplayCapturer;
use crate::capture_wgc::{WgcWindowCapturer, is_window_alive, query_window_bounds};
use crate::d3d::{
    GpuVideoProcessor, compute_letterbox_rects, create_d3d11_device_for_adapter,
    create_nv12_render_target, create_texture2d, enumerate_monitors,
};
use crate::error::MediaError;
use crate::mf_codec::{EncodedVideoFrame, EncoderInfo, MfH264Encoder};

#[derive(Debug, Clone, Copy)]
pub enum VideoCaptureMode {
    Monitor { monitor_index: usize },
    Window { hwnd: isize },
    Synthetic,
}

enum CaptureBackend {
    Dxgi(DxgiDisplayCapturer),
    Wgc(WgcWindowCapturer, isize),
    Synthetic {
        tex: ID3D11Texture2D,
        buf: Vec<u8>,
        phase: u8,
    },
}

pub struct HostVideoPipeline {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    encoder: MfH264Encoder,
    nv12_tex: ID3D11Texture2D,
    processor: Option<GpuVideoProcessor>,
    capture: CaptureBackend,
    last_tex: Option<ID3D11Texture2D>,
    dst_w: u32,
    dst_h: u32,
    pub content_rect: NormalizedRect,
    pub capture_bounds: (i32, i32, i32, i32),
}

impl HostVideoPipeline {
    pub fn new(
        mode: VideoCaptureMode,
        dst_w: u32,
        dst_h: u32,
        fps: u32,
        bitrate_kbps: u32,
    ) -> Result<Self, MediaError> {
        let monitors = enumerate_monitors().unwrap_or_default();
        let selected_mon = match mode {
            VideoCaptureMode::Monitor { monitor_index } => {
                monitors.get(monitor_index).or_else(|| monitors.first())
            }
            _ => monitors.first(),
        };
        let adapter_idx = selected_mon.map(|m| m.adapter_index);
        let (device, context, _) = create_d3d11_device_for_adapter(adapter_idx)?;
        let encoder = MfH264Encoder::probe_and_create(
            device.clone(),
            context.clone(),
            dst_w,
            dst_h,
            fps,
            bitrate_kbps,
        )?;
        let nv12_tex = create_nv12_render_target(&device, dst_w, dst_h)?;

        let mut capture_bounds = (0, 0, dst_w as i32, dst_h as i32);
        let capture = match mode {
            VideoCaptureMode::Monitor { .. } => {
                let mon = selected_mon.ok_or_else(|| {
                    MediaError::CaptureNotFound("no DXGI desktop output found".into())
                })?;
                capture_bounds = (
                    mon.left,
                    mon.top,
                    mon.width as i32,
                    mon.height as i32,
                );
                CaptureBackend::Dxgi(DxgiDisplayCapturer::new(
                    device.clone(),
                    context.clone(),
                    mon.adapter_index,
                    mon.output_index,
                )?)
            }
            VideoCaptureMode::Window { hwnd } => {
                if !is_window_alive(hwnd) {
                    return Err(MediaError::CaptureNotFound(
                        "目标游戏窗口不存在或已关闭，请重新选择游戏窗口".into(),
                    ));
                }
                if let Some(b) = query_window_bounds(hwnd) {
                    capture_bounds = b;
                }
                CaptureBackend::Wgc(
                    WgcWindowCapturer::new(device.clone(), context.clone(), hwnd)?,
                    hwnd,
                )
            }
            VideoCaptureMode::Synthetic => {
                let tex = create_texture2d(
                    &device,
                    dst_w,
                    dst_h,
                    DXGI_FORMAT_B8G8R8A8_UNORM,
                    D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
                    D3D11_USAGE_DEFAULT,
                    D3D11_CPU_ACCESS_FLAG(0),
                )?;
                CaptureBackend::Synthetic {
                    tex,
                    buf: vec![80u8; (dst_w * dst_h * 4) as usize],
                    phase: 0,
                }
            }
        };

        Ok(Self {
            device,
            context,
            encoder,
            nv12_tex,
            processor: None,
            capture,
            last_tex: None,
            dst_w,
            dst_h,
            content_rect: NormalizedRect::default(),
            capture_bounds,
        })
    }

    pub fn encoder_info(&self) -> &EncoderInfo {
        self.encoder.info()
    }

    pub fn set_bitrate_kbps(&self, kbps: u32) {
        self.encoder.set_bitrate_kbps(kbps);
    }

    /// Attempts to acquire and encode the next frame.
    /// Returns `Ok(None)` if the screen is unchanged and `encode_cached_if_unchanged` is false.
    pub fn step_encode(
        &mut self,
        force_idr: bool,
        encode_cached_if_unchanged: bool,
    ) -> Result<Option<EncodedVideoFrame>, MediaError> {
        let fresh = match &mut self.capture {
            CaptureBackend::Dxgi(dx) => dx.acquire_frame(8)?,
            CaptureBackend::Wgc(wgc, hwnd) => {
                if !is_window_alive(*hwnd) {
                    return Err(MediaError::CaptureNotFound(
                        "目标游戏窗口已关闭，采集已停止，请重新选择采集目标".into(),
                    ));
                }
                if let Some(b) = query_window_bounds(*hwnd) {
                    self.capture_bounds = b;
                }
                wgc.acquire_frame()?
            }
            CaptureBackend::Synthetic { tex, buf, phase } => {
                *phase = phase.wrapping_add(3);
                let p = *phase;
                for px in buf.as_chunks_mut::<4>().0 {
                    px[0] = p;
                    px[1] = 150;
                    px[2] = 210;
                    px[3] = 255;
                }
                unsafe {
                    self.context
                        .UpdateSubresource(&*tex, 0, None, buf.as_ptr() as _, self.dst_w * 4, 0);
                }
                Some(tex.clone())
            }
        };

        if let Some(tex) = fresh {
            self.last_tex = Some(tex);
        } else if !force_idr && !encode_cached_if_unchanged {
            return Ok(None);
        }

        let Some(ref src_tex) = self.last_tex else {
            return Ok(None);
        };

        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            src_tex.GetDesc(&mut desc);
        }
        let sw = desc.Width.max(2);
        let sh = desc.Height.max(2);

        if self
            .processor
            .as_ref()
            .is_none_or(|p| p.dims() != (sw, sh, self.dst_w, self.dst_h))
        {
            self.processor = Some(GpuVideoProcessor::new(
                &self.device,
                &self.context,
                sw,
                sh,
                self.dst_w,
                self.dst_h,
            )?);
        }

        let (dst_rect, norm_rect) = compute_letterbox_rects(sw, sh, self.dst_w, self.dst_h);
        self.content_rect = norm_rect;

        self.processor
            .as_ref()
            .unwrap()
            .convert(src_tex, &self.nv12_tex, dst_rect)?;

        self.encoder.encode_nv12_texture(&self.nv12_tex, force_idr)
    }
}
