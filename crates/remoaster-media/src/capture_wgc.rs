use std::collections::HashSet;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use windows::Graphics::Capture::{
    Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession,
};
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_FLAG,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::System::WinRT::Direct3D11::{
    CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess,
};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GWL_EXSTYLE, GetWindowLongW, GetWindowRect, GetWindowTextLengthW,
    GetWindowTextW, GetWindowThreadProcessId, IsWindow, IsWindowVisible, WS_EX_TOOLWINDOW,
};
use windows::core::{BOOL, HSTRING, Interface, PWSTR};

use crate::d3d::create_texture2d;
use crate::error::MediaError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub pid: u32,
    pub title: String,
    pub exe_name: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessInfo {
    pub pid: u32,
    pub name: String,
}

pub fn is_window_alive(hwnd_raw: isize) -> bool {
    if hwnd_raw == 0 {
        return false;
    }
    unsafe { IsWindow(Some(HWND(hwnd_raw as _))).as_bool() }
}

pub fn query_window_bounds(hwnd_raw: isize) -> Option<(i32, i32, i32, i32)> {
    unsafe {
        let mut rect = RECT::default();
        if GetWindowRect(HWND(hwnd_raw as _), &mut rect).is_ok() {
            Some((
                rect.left,
                rect.top,
                (rect.right - rect.left).max(1),
                (rect.bottom - rect.top).max(1),
            ))
        } else {
            None
        }
    }
}

pub fn query_process_exe_name(pid: u32) -> String {
    unsafe {
        let Ok(handle) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else {
            return String::new();
        };
        let mut buf = [0u16; 512];
        let mut len = buf.len() as u32;
        let ok = QueryFullProcessImageNameW(
            handle,
            PROCESS_NAME_WIN32,
            PWSTR(buf.as_mut_ptr()),
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(handle);
        if !ok || len == 0 {
            return String::new();
        }
        let full = String::from_utf16_lossy(&buf[..len as usize]);
        std::path::Path::new(&full)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&full)
            .to_string()
    }
}

pub fn enumerate_capturable_windows() -> Vec<WindowInfo> {
    unsafe extern "system" fn enum_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
        unsafe {
            if !IsWindowVisible(hwnd).as_bool() {
                return true.into();
            }
            let ex_style = GetWindowLongW(hwnd, GWL_EXSTYLE) as u32;
            if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
                return true.into();
            }
            let title_len = GetWindowTextLengthW(hwnd);
            if title_len <= 0 {
                return true.into();
            }
            let mut title_buf = vec![0u16; (title_len + 1) as usize];
            let copied = GetWindowTextW(hwnd, &mut title_buf);
            if copied <= 0 {
                return true.into();
            }
            let title = String::from_utf16_lossy(&title_buf[..copied as usize]);
            if title.trim().is_empty() {
                return true.into();
            }
            let mut rect = RECT::default();
            if GetWindowRect(hwnd, &mut rect).is_err() {
                return true.into();
            }
            let width = (rect.right - rect.left).max(0) as u32;
            let height = (rect.bottom - rect.top).max(0) as u32;
            if width < 64 || height < 64 {
                return true.into();
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
            let exe_name = query_process_exe_name(pid);

            let vec_ptr = lparam.0 as *mut Vec<WindowInfo>;
            (*vec_ptr).push(WindowInfo {
                hwnd: hwnd.0 as isize,
                pid,
                title,
                exe_name,
                width,
                height,
            });
            true.into()
        }
    }

    let mut list: Vec<WindowInfo> = Vec::new();
    unsafe {
        let _ = EnumWindows(Some(enum_proc), LPARAM(&mut list as *mut Vec<WindowInfo> as isize));
    }
    list
}

pub fn enumerate_running_processes() -> Vec<ProcessInfo> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return out;
        };
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        if Process32FirstW(snap, &mut entry).is_ok() {
            loop {
                let end = entry
                    .szExeFile
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..end]);
                if entry.th32ProcessID > 4 && !name.is_empty() && seen.insert(entry.th32ProcessID) {
                    out.push(ProcessInfo {
                        pid: entry.th32ProcessID,
                        name,
                    });
                }
                if Process32NextW(snap, &mut entry).is_err() {
                    break;
                }
            }
        }
        let _ = CloseHandle(snap);
    }
    out.sort_by_key(|a| a.name.to_ascii_lowercase());
    out
}

pub struct WgcWindowCapturer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    winrt_dev: IDirect3DDevice,
    frame_pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    latest_tex: Arc<Mutex<Option<(ID3D11Texture2D, u32, u32)>>>,
    copied_tex: Option<ID3D11Texture2D>,
    last_dims: (u32, u32),
}

impl WgcWindowCapturer {
    pub fn new(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        hwnd_raw: isize,
    ) -> Result<Self, MediaError> {
        unsafe {
            let dxgi_dev: IDXGIDevice = device.cast()?;
            let inspectable = CreateDirect3D11DeviceFromDXGIDevice(&dxgi_dev)?;
            let winrt_dev: IDirect3DDevice = inspectable.cast()?;

            let interop = windows::core::factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
            let item: GraphicsCaptureItem = interop.CreateForWindow(HWND(hwnd_raw as _))?;
            let size = item.Size()?;
            let init_w = size.Width.max(2);
            let init_h = size.Height.max(2);

            let frame_pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &winrt_dev,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                3,
                size,
            )?;

            let latest_tex: Arc<Mutex<Option<(ID3D11Texture2D, u32, u32)>>> =
                Arc::new(Mutex::new(None));
            let latest_cb = Arc::clone(&latest_tex);

            let handler = windows::Foundation::TypedEventHandler::<
                Direct3D11CaptureFramePool,
                windows::core::IInspectable,
            >::new(move |pool_opt, _| {
                if let Some(pool) = pool_opt.as_ref()
                    && let Ok(frame) = pool.TryGetNextFrame()
                        && let Ok(surface) = frame.Surface()
                            && let Ok(access) = surface.cast::<IDirect3DDxgiInterfaceAccess>()
                                && let Ok(tex) = access.GetInterface::<ID3D11Texture2D>() {
                                    let mut desc = D3D11_TEXTURE2D_DESC::default();
                                    tex.GetDesc(&mut desc);
                                    let sz = frame.ContentSize().unwrap_or(size);
                                    let w = if sz.Width > 0 { sz.Width as u32 } else { desc.Width };
                                    let h = if sz.Height > 0 { sz.Height as u32 } else { desc.Height };
                                    *latest_cb.lock() = Some((tex, w, h));
                                }
                Ok(())
            });
            frame_pool.FrameArrived(&handler)?;

            let session = frame_pool.CreateCaptureSession(&item)?;
            let _ = session.SetIsBorderRequired(false);
            let _ = session.SetIsCursorCaptureEnabled(true);
            session.StartCapture()?;

            let _ = HSTRING::new();
            Ok(Self {
                device,
                context,
                winrt_dev,
                frame_pool,
                session,
                latest_tex,
                copied_tex: None,
                last_dims: (init_w as u32, init_h as u32),
            })
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        self.last_dims
    }

    pub fn acquire_frame(&mut self) -> Result<Option<ID3D11Texture2D>, MediaError> {
        let taken = self.latest_tex.lock().take();
        let Some((src_tex, w, h)) = taken else {
            return Ok(None);
        };
        if self.copied_tex.is_none() || self.last_dims != (w, h) {
            self.last_dims = (w, h);
            let _ = self.frame_pool.Recreate(
                &self.winrt_dev,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                3,
                windows::Graphics::SizeInt32 {
                    Width: w as i32,
                    Height: h as i32,
                },
            );
            self.copied_tex = Some(create_texture2d(
                &self.device,
                w,
                h,
                windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
                D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
                D3D11_USAGE_DEFAULT,
                D3D11_CPU_ACCESS_FLAG(0),
            )?);
        }
        if let Some(ref dst) = self.copied_tex {
            unsafe {
                self.context.CopyResource(dst, &src_tex);
            }
            return Ok(Some(dst.clone()));
        }
        Ok(None)
    }
}

impl Drop for WgcWindowCapturer {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.frame_pool.Close();
    }
}
