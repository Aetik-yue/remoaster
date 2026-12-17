use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::{HMODULE, LUID, RECT};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0,
    D3D_FEATURE_LEVEL_11_1,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_FLAG, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE,
    D3D11_CPU_ACCESS_FLAG, D3D11_CPU_ACCESS_READ, D3D11_CPU_ACCESS_WRITE,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_CREATE_DEVICE_VIDEO_SUPPORT, D3D11_MAP_READ,
    D3D11_MAP_WRITE, D3D11_MAPPED_SUBRESOURCE, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC,
    D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
    D3D11_VIDEO_PROCESSOR_CONTENT_DESC, D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC,
    D3D11_VIDEO_PROCESSOR_STREAM, D3D11_VIDEO_USAGE_PLAYBACK_NORMAL, D3D11_VPOV_DIMENSION_TEXTURE2D,
    D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC, D3D11_VPIV_DIMENSION_TEXTURE2D, D3D11CreateDevice,
    ID3D11Device, ID3D11DeviceContext, ID3D11Multithread, ID3D11Texture2D, ID3D11VideoContext,
    ID3D11VideoDevice, ID3D11VideoProcessor, ID3D11VideoProcessorEnumerator,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_NV12, DXGI_RATIONAL, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput,
};
use windows::core::Interface;

use remoaster_proto::NormalizedRect;

use crate::error::MediaError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub left: i32,
    pub top: i32,
    pub width: u32,
    pub height: u32,
    pub adapter_index: u32,
    pub output_index: u32,
    pub adapter_desc: String,
    pub adapter_luid: i64,
    pub is_primary: bool,
    pub is_virtual_display: bool,
}

pub fn luid_to_i64(luid: LUID) -> i64 {
    ((luid.HighPart as i64) << 32) | (luid.LowPart as i64)
}

pub fn enumerate_monitors() -> Result<Vec<MonitorInfo>, MediaError> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut monitors = Vec::new();
        let mut adapter_idx = 0u32;

        while let Ok(adapter) = factory.EnumAdapters1(adapter_idx) {
            let desc = adapter.GetDesc1()?;
            let is_sw = (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
            if !is_sw {
                let adapter_desc = String::from_utf16_lossy(
                    &desc.Description[..desc
                        .Description
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(desc.Description.len())],
                );
                let lower = adapter_desc.to_ascii_lowercase();
                let is_virtual = lower.contains("todesk")
                    || lower.contains("gameviewer")
                    || lower.contains("virtual")
                    || lower.contains("basic render");

                let mut output_idx = 0u32;
                while let Ok(output) = adapter.EnumOutputs(output_idx) {
                    if let Ok(odesc) = output.GetDesc()
                        && odesc.AttachedToDesktop.as_bool() {
                            let r = odesc.DesktopCoordinates;
                            let width = (r.right - r.left).max(1) as u32;
                            let height = (r.bottom - r.top).max(1) as u32;
                            let name = String::from_utf16_lossy(
                                &odesc.DeviceName[..odesc
                                    .DeviceName
                                    .iter()
                                    .position(|&c| c == 0)
                                    .unwrap_or(odesc.DeviceName.len())],
                            );
                            let is_primary = r.left == 0 && r.top == 0;
                            monitors.push(MonitorInfo {
                                index: monitors.len(),
                                name,
                                left: r.left,
                                top: r.top,
                                width,
                                height,
                                adapter_index: adapter_idx,
                                output_index: output_idx,
                                adapter_desc: adapter_desc.clone(),
                                adapter_luid: luid_to_i64(desc.AdapterLuid),
                                is_primary,
                                is_virtual_display: is_virtual,
                            });
                        }
                    output_idx += 1;
                }
            }
            adapter_idx += 1;
        }

        // Put physical primary monitor first
        monitors.sort_by_key(|m| (m.is_virtual_display, !m.is_primary, m.index));
        for (idx, m) in monitors.iter_mut().enumerate() {
            m.index = idx;
        }
        Ok(monitors)
    }
}

pub fn create_d3d11_device_for_adapter(
    adapter_index: Option<u32>,
) -> Result<(ID3D11Device, ID3D11DeviceContext, Option<(IDXGIAdapter1, i64)>), MediaError> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let adapter = if let Some(idx) = adapter_index {
            Some(factory.EnumAdapters1(idx)?)
        } else {
            // Find first non-software, non-virtual adapter if possible, else index 0
            let mut chosen: Option<IDXGIAdapter1> = None;
            let mut i = 0u32;
            while let Ok(a) = factory.EnumAdapters1(i) {
                if let Ok(d) = a.GetDesc1() {
                    let is_sw = (d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0;
                    if !is_sw {
                        let name = String::from_utf16_lossy(&d.Description).to_ascii_lowercase();
                        let is_virt = name.contains("todesk")
                            || name.contains("gameviewer")
                            || name.contains("virtual");
                        if !is_virt {
                            chosen = Some(a);
                            break;
                        }
                        if chosen.is_none() {
                            chosen = Some(a);
                        }
                    }
                }
                i += 1;
            }
            chosen
        };

        let luid = if let Some(ref a) = adapter {
            Some((a.clone(), luid_to_i64(a.GetDesc1()?.AdapterLuid)))
        } else {
            None
        };

        let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
        let driver_type = if adapter.is_some() {
            D3D_DRIVER_TYPE_UNKNOWN
        } else {
            D3D_DRIVER_TYPE_HARDWARE
        };

        let mut device = None;
        let mut context = None;
        let adapter_base = adapter.as_ref().and_then(|a| a.cast().ok());

        let hr = D3D11CreateDevice(
            adapter_base.as_ref(),
            driver_type,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT,
            Some(&levels),
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        );

        if hr.is_err() {
            D3D11CreateDevice(
                adapter_base.as_ref(),
                driver_type,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }

        let device = device.ok_or_else(|| MediaError::CaptureNotFound("D3D11 device is null".into()))?;
        let context =
            context.ok_or_else(|| MediaError::CaptureNotFound("D3D11 context is null".into()))?;

        if let Ok(mt) = device.cast::<ID3D11Multithread>() {
            let _ = mt.SetMultithreadProtected(true);
        }

        Ok((device, context, luid))
    }
}

pub fn get_dxgi_output(
    adapter_index: u32,
    output_index: u32,
) -> Result<IDXGIOutput, MediaError> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let adapter = factory.EnumAdapters1(adapter_index)?;
        Ok(adapter.EnumOutputs(output_index)?)
    }
}

pub fn create_texture2d(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
    bind_flags: D3D11_BIND_FLAG,
    usage: windows::Win32::Graphics::Direct3D11::D3D11_USAGE,
    cpu_access: D3D11_CPU_ACCESS_FLAG,
) -> Result<ID3D11Texture2D, MediaError> {
    unsafe {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: usage,
            BindFlags: bind_flags.0 as u32,
            CPUAccessFlags: cpu_access.0 as u32,
            MiscFlags: 0,
        };
        let mut tex = None;
        device.CreateTexture2D(&desc, None, Some(&mut tex))?;
        Ok(tex.unwrap())
    }
}

/// Computes aspect-preserving letterbox destination pixel rect and corresponding normalized ContentViewport.
pub fn compute_letterbox_rects(
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
) -> (RECT, NormalizedRect) {
    if src_w == 0 || src_h == 0 || dst_w == 0 || dst_h == 0 {
        return (
            RECT {
                left: 0,
                top: 0,
                right: dst_w as i32,
                bottom: dst_h as i32,
            },
            NormalizedRect::default(),
        );
    }

    let src_ar = src_w as f64 / src_h as f64;
    let dst_ar = dst_w as f64 / dst_h as f64;

    let (fit_w, fit_h) = if src_ar > dst_ar {
        let w = dst_w as f64;
        let h = (w / src_ar).round().clamp(2.0, dst_h as f64);
        (w, h)
    } else {
        let h = dst_h as f64;
        let w = (h * src_ar).round().clamp(2.0, dst_w as f64);
        (w, h)
    };

    let left = ((dst_w as f64 - fit_w) * 0.5).floor() as i32;
    let top = ((dst_h as f64 - fit_h) * 0.5).floor() as i32;
    // Align dimensions to even numbers for NV12 chroma subsampling
    let right = (left + ((fit_w as i32) & !1).max(2)).min(dst_w as i32);
    let bottom = (top + ((fit_h as i32) & !1).max(2)).min(dst_h as i32);

    let rect = RECT {
        left,
        top,
        right,
        bottom,
    };
    let norm = NormalizedRect {
        x: left as f32 / dst_w as f32,
        y: top as f32 / dst_h as f32,
        width: (right - left) as f32 / dst_w as f32,
        height: (bottom - top) as f32 / dst_h as f32,
    };
    (rect, norm)
}

/// GPU video processor performing zero-copy BGRA <-> NV12 scaling and color conversion.
pub struct GpuVideoProcessor {
    video_device: ID3D11VideoDevice,
    video_context: ID3D11VideoContext,
    enumerator: ID3D11VideoProcessorEnumerator,
    processor: ID3D11VideoProcessor,
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
}

impl GpuVideoProcessor {
    pub fn new(
        device: &ID3D11Device,
        context: &ID3D11DeviceContext,
        src_w: u32,
        src_h: u32,
        dst_w: u32,
        dst_h: u32,
    ) -> Result<Self, MediaError> {
        unsafe {
            let video_device: ID3D11VideoDevice = device.cast()?;
            let video_context: ID3D11VideoContext = context.cast()?;

            let content_desc = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputFrameRate: DXGI_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                InputWidth: src_w.max(2),
                InputHeight: src_h.max(2),
                OutputFrameRate: DXGI_RATIONAL {
                    Numerator: 60,
                    Denominator: 1,
                },
                OutputWidth: dst_w.max(2),
                OutputHeight: dst_h.max(2),
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
            };

            let enumerator = video_device.CreateVideoProcessorEnumerator(&content_desc)?;
            let processor = video_device.CreateVideoProcessor(&enumerator, 0)?;

            Ok(Self {
                video_device,
                video_context,
                enumerator,
                processor,
                src_w,
                src_h,
                dst_w,
                dst_h,
            })
        }
    }

    pub fn dims(&self) -> (u32, u32, u32, u32) {
        (self.src_w, self.src_h, self.dst_w, self.dst_h)
    }

    pub fn convert(
        &self,
        input_tex: &ID3D11Texture2D,
        output_tex: &ID3D11Texture2D,
        dst_rect: RECT,
    ) -> Result<(), MediaError> {
        unsafe {
            let in_view_desc = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                FourCC: 0,
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 {
                    Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_VPIV {
                        MipSlice: 0,
                        ArraySlice: 0,
                    },
                },
            };
            let mut in_view = None;
            self.video_device
                .CreateVideoProcessorInputView(
                    input_tex,
                    &self.enumerator,
                    &in_view_desc,
                    Some(&mut in_view),
                )
                .map_err(|e| MediaError::CaptureNotFound(format!("InputView failed: {e}")))?;
            let in_view = in_view.unwrap();

            let out_view_desc = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC {
                ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D,
                Anonymous: windows::Win32::Graphics::Direct3D11::D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC_0 {
                    Texture2D: windows::Win32::Graphics::Direct3D11::D3D11_TEX2D_VPOV {
                        MipSlice: 0,
                    },
                },
            };
            let mut out_view = None;
            self.video_device
                .CreateVideoProcessorOutputView(
                    output_tex,
                    &self.enumerator,
                    &out_view_desc,
                    Some(&mut out_view),
                )
                .map_err(|e| MediaError::CaptureNotFound(format!("OutputView failed: {e}")))?;
            let out_view = out_view.unwrap();

            let src_rect = RECT {
                left: 0,
                top: 0,
                right: self.src_w as i32,
                bottom: self.src_h as i32,
            };
            self.video_context.VideoProcessorSetStreamSourceRect(
                &self.processor,
                0,
                true,
                Some(&src_rect),
            );
            self.video_context.VideoProcessorSetStreamDestRect(
                &self.processor,
                0,
                true,
                Some(&dst_rect),
            );
            self.video_context.VideoProcessorSetOutputTargetRect(
                &self.processor,
                true,
                Some(&RECT {
                    left: 0,
                    top: 0,
                    right: self.dst_w as i32,
                    bottom: self.dst_h as i32,
                }),
            );

            let streams = [D3D11_VIDEO_PROCESSOR_STREAM {
                Enable: true.into(),
                OutputIndex: 0,
                InputFrameOrField: 0,
                PastFrames: 0,
                FutureFrames: 0,
                ppPastSurfaces: std::ptr::null_mut(),
                pInputSurface: std::mem::ManuallyDrop::new(Some(in_view)),
                ppFutureSurfaces: std::ptr::null_mut(),
                ppPastSurfacesRight: std::ptr::null_mut(),
                pInputSurfaceRight: std::mem::ManuallyDrop::new(None),
                ppFutureSurfacesRight: std::ptr::null_mut(),
            }];
            let res = self
                .video_context
                .VideoProcessorBlt(&self.processor, &out_view, 0, &streams);
            let [s] = streams;
            let _ = std::mem::ManuallyDrop::into_inner(s.pInputSurface);
            res?;
            Ok(())
        }
    }
}

pub fn create_nv12_render_target(
    device: &ID3D11Device,
    width: u32,
    height: u32,
) -> Result<ID3D11Texture2D, MediaError> {
    create_texture2d(
        device,
        width,
        height,
        DXGI_FORMAT_NV12,
        D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
        D3D11_USAGE_DEFAULT,
        D3D11_CPU_ACCESS_FLAG(0),
    )
}

pub fn create_nv12_staging(
    device: &ID3D11Device,
    width: u32,
    height: u32,
    cpu_write: bool,
) -> Result<ID3D11Texture2D, MediaError> {
    let flag = if cpu_write {
        D3D11_CPU_ACCESS_WRITE
    } else {
        D3D11_CPU_ACCESS_READ
    };
    create_texture2d(
        device,
        width,
        height,
        DXGI_FORMAT_NV12,
        D3D11_BIND_FLAG(0),
        D3D11_USAGE_STAGING,
        flag,
    )
}

pub fn read_nv12_staging(
    context: &ID3D11DeviceContext,
    staging: &ID3D11Texture2D,
    width: u32,
    height: u32,
    dst: &mut Vec<u8>,
) -> Result<(), MediaError> {
    unsafe {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))?;
        let pitch = mapped.RowPitch as usize;
        let w = width as usize;
        let h = height as usize;
        let uv_h = h / 2;
        dst.clear();
        dst.reserve(w * h + w * uv_h);

        let src_ptr = mapped.pData as *const u8;
        for row in 0..(h + uv_h) {
            let line = std::slice::from_raw_parts(src_ptr.add(row * pitch), w);
            dst.extend_from_slice(line);
        }
        context.Unmap(staging, 0);
        Ok(())
    }
}

pub fn write_nv12_staging(
    context: &ID3D11DeviceContext,
    staging: &ID3D11Texture2D,
    width: u32,
    height: u32,
    src_stride: usize,
    src: &[u8],
) -> Result<(), MediaError> {
    unsafe {
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
        context.Map(staging, 0, D3D11_MAP_WRITE, 0, Some(&mut mapped))?;
        let dst_pitch = mapped.RowPitch as usize;
        let w = width as usize;
        let total_rows = height as usize + (height as usize / 2);
        let dst_ptr = mapped.pData as *mut u8;
        for row in 0..total_rows {
            let src_off = row * src_stride;
            if src_off + w <= src.len() {
                std::ptr::copy_nonoverlapping(
                    src.as_ptr().add(src_off),
                    dst_ptr.add(row * dst_pitch),
                    w,
                );
            }
        }
        context.Unmap(staging, 0);
        Ok(())
    }
}

pub fn bgra_staging_copy_format() -> DXGI_FORMAT {
    DXGI_FORMAT_B8G8R8A8_UNORM
}
