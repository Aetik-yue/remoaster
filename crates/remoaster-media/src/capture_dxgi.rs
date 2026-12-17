use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_FLAG,
    D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Dxgi::{
    DXGI_ERROR_ACCESS_LOST, DXGI_ERROR_INVALID_CALL, DXGI_ERROR_WAIT_TIMEOUT,
    DXGI_OUTDUPL_FRAME_INFO, IDXGIOutput1, IDXGIOutputDuplication,
};
use windows::core::Interface;

use crate::d3d::{create_texture2d, get_dxgi_output};
use crate::error::MediaError;

pub struct DxgiDisplayCapturer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    adapter_index: u32,
    output_index: u32,
    dupl: Option<IDXGIOutputDuplication>,
    width: u32,
    height: u32,
    cached_tex: Option<ID3D11Texture2D>,
}

impl DxgiDisplayCapturer {
    pub fn new(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        adapter_index: u32,
        output_index: u32,
    ) -> Result<Self, MediaError> {
        let mut me = Self {
            device,
            context,
            adapter_index,
            output_index,
            dupl: None,
            width: 0,
            height: 0,
            cached_tex: None,
        };
        me.recreate_duplication()?;
        Ok(me)
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn recreate_duplication(&mut self) -> Result<(), MediaError> {
        self.dupl = None;
        self.cached_tex = None;
        unsafe {
            let output = get_dxgi_output(self.adapter_index, self.output_index)?;
            let desc = output.GetDesc()?;
            let r = desc.DesktopCoordinates;
            self.width = (r.right - r.left).max(1) as u32;
            self.height = (r.bottom - r.top).max(1) as u32;

            let output1: IDXGIOutput1 = output.cast()?;
            let dupl = output1.DuplicateOutput(&self.device)?;
            self.dupl = Some(dupl);
            self.cached_tex = Some(create_texture2d(
                &self.device,
                self.width,
                self.height,
                DXGI_FORMAT_B8G8R8A8_UNORM,
                D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
                D3D11_USAGE_DEFAULT,
                D3D11_CPU_ACCESS_FLAG(0),
            )?);
        }
        Ok(())
    }

    /// Acquires the next desktop frame on GPU.
    /// Returns `Ok(None)` when the screen has not changed (timeout) or is temporarily recovering from UAC/mode switch.
    pub fn acquire_frame(
        &mut self,
        timeout_ms: u32,
    ) -> Result<Option<ID3D11Texture2D>, MediaError> {
        if self.dupl.is_none()
            && self.recreate_duplication().is_err() {
                return Ok(None);
            }
        let dupl = self.dupl.as_ref().unwrap().clone();

        unsafe {
            let mut frame_info = DXGI_OUTDUPL_FRAME_INFO::default();
            let mut resource = None;
            let res = dupl.AcquireNextFrame(timeout_ms, &mut frame_info, &mut resource);
            match res {
                Ok(()) => {
                    let has_image = frame_info.LastPresentTime != 0
                        || frame_info.AccumulatedFrames > 0
                        || frame_info.TotalMetadataBufferSize > 0;
                    if let Some(res_obj) = resource
                        && has_image
                            && let Ok(src_tex) = res_obj.cast::<ID3D11Texture2D>()
                                && let Some(ref dst) = self.cached_tex {
                                    self.context.CopyResource(dst, &src_tex);
                                    let _ = dupl.ReleaseFrame();
                                    return Ok(Some(dst.clone()));
                                }
                    let _ = dupl.ReleaseFrame();
                    Ok(None)
                }
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => Ok(None),
                Err(e)
                    if e.code() == DXGI_ERROR_ACCESS_LOST || e.code() == DXGI_ERROR_INVALID_CALL =>
                {
                    let _ = self.recreate_duplication();
                    Ok(None)
                }
                Err(e) => Err(MediaError::Win(e)),
            }
        }
    }
}
