use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_FLAG, D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_FLAG,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;
use windows::Win32::Media::MediaFoundation::{
    CODECAPI_AVEncCommonMeanBitRate, CODECAPI_AVEncCommonRateControlMode,
    CODECAPI_AVEncMPVDefaultBPictureCount, CODECAPI_AVEncMPVGOPSize,
    CODECAPI_AVEncVideoForceKeyFrame, CODECAPI_AVLowLatencyMode, ICodecAPI, IMFActivate,
    IMFDXGIBuffer, IMFDXGIDeviceManager, IMFMediaEventGenerator, IMFMediaType,
    IMFSample, IMFTransform, MF_E_NO_EVENTS_AVAILABLE, MF_E_TRANSFORM_NEED_MORE_INPUT,
    MF_E_TRANSFORM_STREAM_CHANGE, MF_EVENT_FLAG_NO_WAIT, MF_LOW_LATENCY, MF_MT_AVG_BITRATE,
    MF_MT_FRAME_RATE,
    MF_MT_FRAME_SIZE, MF_MT_INTERLACE_MODE, MF_MT_MAJOR_TYPE, MF_MT_MPEG_SEQUENCE_HEADER,
    MF_MT_PIXEL_ASPECT_RATIO, MF_MT_SUBTYPE, MF_SA_D3D11_AWARE, MF_TRANSFORM_ASYNC,
    MF_TRANSFORM_ASYNC_UNLOCK, MF_VERSION, MFCreateDXGIDeviceManager, MFCreateDXGISurfaceBuffer,
    MFCreateMediaType, MFCreateMemoryBuffer, MFCreateSample, MFMediaType_Video, MFSTARTUP_FULL,
    MFStartup, MFT_CATEGORY_VIDEO_DECODER, MFT_CATEGORY_VIDEO_ENCODER, MFT_ENUM_FLAG,
    MFT_ENUM_FLAG_ASYNCMFT, MFT_ENUM_FLAG_HARDWARE, MFT_ENUM_FLAG_SORTANDFILTER,
    MFT_ENUM_FLAG_SYNCMFT, MFT_FRIENDLY_NAME_Attribute, MFT_MESSAGE_COMMAND_FLUSH,
    MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, MFT_MESSAGE_NOTIFY_START_OF_STREAM,
    MFT_MESSAGE_SET_D3D_MANAGER, MFT_OUTPUT_DATA_BUFFER, MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES,
    MFT_OUTPUT_STREAM_PROVIDES_SAMPLES, MFT_REGISTER_TYPE_INFO, MFTEnumEx, MFVideoFormat_H264,
    MFVideoFormat_NV12, MFVideoInterlace_Progressive, eAVEncCommonRateControlMode_CBR,
    eAVEncH264VProfile_Main, MF_MT_MPEG2_PROFILE,
};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoTaskMemFree};
use windows::Win32::System::Variant::VARIANT;
use windows::core::Interface;

use crate::d3d::{
    create_nv12_staging, create_texture2d, read_nv12_staging, write_nv12_staging,
};
use crate::error::MediaError;

static MF_INIT: OnceLock<Result<(), String>> = OnceLock::new();

pub fn ensure_mf_started() -> Result<(), MediaError> {
    let res = MF_INIT.get_or_init(|| unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        MFStartup(MF_VERSION, MFSTARTUP_FULL).map_err(|e| e.to_string())
    });
    match res {
        Ok(()) => Ok(()),
        Err(msg) => Err(MediaError::EncoderInit(format!("MFStartup failed: {msg}"))),
    }
}

fn pack_u32_pair(hi: u32, lo: u32) -> u64 {
    ((hi as u64) << 32) | (lo as u64)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum EncoderMode {
    D3D11ZeroCopyHw,
    CpuStagingHw,
    SoftwareMft,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EncoderInfo {
    pub name: String,
    pub mode: EncoderMode,
}

#[derive(Debug, Clone)]
pub struct EncodedVideoFrame {
    pub data: Vec<u8>,
    pub is_keyframe: bool,
}

pub enum DecodedVideoFrame {
    D3D11Texture {
        texture: ID3D11Texture2D,
        width: u32,
        height: u32,
    },
    CpuNv12 {
        data: Vec<u8>,
        stride: usize,
        width: u32,
        height: u32,
    },
}

// SAFETY: DecodedVideoFrame D3D11 textures are created on a SetMultithreadProtected(true)
// D3D11 device and transferred exclusively across threads into the player window renderer.
unsafe impl Send for DecodedVideoFrame {}

struct MftCandidate {
    activate: IMFActivate,
    name: String,
    is_hardware: bool,
}

fn read_friendly_name(act: &IMFActivate) -> String {
    unsafe {
        let mut ptr = windows::core::PWSTR::null();
        let mut len = 0u32;
        if act
            .GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut ptr, &mut len)
            .is_ok()
            && !ptr.0.is_null()
        {
            let slice = std::slice::from_raw_parts(ptr.0, len as usize);
            let s = String::from_utf16_lossy(slice);
            CoTaskMemFree(Some(ptr.0 as _));
            return s;
        }
    }
    "Unknown MFT".to_string()
}

fn enum_h264_mfts(
    category: windows::core::GUID,
    is_encoder: bool,
) -> Result<Vec<MftCandidate>, MediaError> {
    ensure_mf_started()?;
    let h264_info = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_H264,
    };
    let nv12_info = MFT_REGISTER_TYPE_INFO {
        guidMajorType: MFMediaType_Video,
        guidSubtype: MFVideoFormat_NV12,
    };

    let mut out = Vec::new();
    let pass_flags = [
        (true, MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER),
        (
            false,
            MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_ASYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER,
        ),
    ];

    for (is_hw, flags) in pass_flags {
        unsafe {
            let mut ptr: *mut Option<IMFActivate> = std::ptr::null_mut();
            let mut count = 0u32;
            let (in_info, out_info) = if is_encoder {
                (Some(&nv12_info as *const _), Some(&h264_info as *const _))
            } else {
                (Some(&h264_info as *const _), Some(&nv12_info as *const _))
            };
            if MFTEnumEx(
                category,
                MFT_ENUM_FLAG(flags.0),
                in_info,
                out_info,
                &mut ptr,
                &mut count,
            )
            .is_ok()
                && !ptr.is_null()
            {
                let slice = std::slice::from_raw_parts(ptr, count as usize);
                for item in slice {
                    if let Some(act) = item {
                        let name = read_friendly_name(act);
                        // Avoid duplicate software MFTs if already listed
                        if !out.iter().any(|c: &MftCandidate| c.name == name && c.is_hardware == is_hw) {
                            out.push(MftCandidate {
                                activate: act.clone(),
                                name,
                                is_hardware: is_hw,
                            });
                        }
                    }
                }
                for item in slice {
                    std::ptr::drop_in_place(item as *const Option<IMFActivate> as *mut Option<IMFActivate>);
                }
                CoTaskMemFree(Some(ptr as _));
            }
        }
    }
    Ok(out)
}

struct MftDriver {
    mft: IMFTransform,
    event_gen: Option<IMFMediaEventGenerator>,
    need_input_budget: usize,
    have_output_budget: usize,
    mft_provides_output: bool,
    cancel: Option<Arc<AtomicBool>>,
}

impl MftDriver {
    fn from_mft(mft: IMFTransform) -> Result<Self, MediaError> {
        unsafe {
            let mut is_async = false;
            if let Ok(attrs) = mft.GetAttributes()
                && attrs.GetUINT32(&MF_TRANSFORM_ASYNC).unwrap_or(0) != 0 {
                    let _ = attrs.SetUINT32(&MF_TRANSFORM_ASYNC_UNLOCK, 1);
                    is_async = true;
                }
            let event_gen = if is_async {
                mft.cast::<IMFMediaEventGenerator>().ok()
            } else {
                None
            };
            Ok(Self {
                mft,
                event_gen,
                need_input_budget: if is_async { 0 } else { usize::MAX },
                have_output_budget: 0,
                mft_provides_output: false,
                cancel: None,
            })
        }
    }

    fn set_cancel_flag(&mut self, cancel: Arc<AtomicBool>) {
        self.cancel = Some(cancel);
    }

    fn is_cancelled(&self) -> bool {
        self.cancel
            .as_ref()
            .is_some_and(|c| c.load(Ordering::Acquire))
    }

    /// Waits for the next async MFT event with a bounded deadline and cancellation check,
    /// preventing indefinite hangs during teardown or stalled hardware MFTs.
    unsafe fn wait_next_event_type(
        &self,
        ev_gen: &IMFMediaEventGenerator,
        max_wait: Duration,
    ) -> Result<Option<u32>, MediaError> {
        let deadline = Instant::now() + max_wait;
        loop {
            if self.is_cancelled() {
                return Ok(None);
            }
            match unsafe { ev_gen.GetEvent(MF_EVENT_FLAG_NO_WAIT) } {
                Ok(ev) => {
                    let ty = unsafe { ev.GetType()? };
                    return Ok(Some(ty));
                }
                Err(e) if e.code() == MF_E_NO_EVENTS_AVAILABLE => {
                    if Instant::now() >= deadline {
                        return Ok(None);
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => return Err(MediaError::Win(e)),
            }
        }
    }

    fn record_event_type(&mut self, ty: u32) {
        if ty == windows::Win32::Media::MediaFoundation::METransformNeedInput.0 as u32 {
            self.need_input_budget += 1;
        } else if ty == windows::Win32::Media::MediaFoundation::METransformHaveOutput.0 as u32 {
            self.have_output_budget += 1;
        }
    }

    fn drain_ready_events(&mut self) {
        let Some(ev_gen) = self.event_gen.clone() else {
            return;
        };
        unsafe {
            while let Ok(ev) = ev_gen.GetEvent(MF_EVENT_FLAG_NO_WAIT) {
                if let Ok(ty) = ev.GetType() {
                    self.record_event_type(ty);
                }
            }
        }
    }

    fn begin_streaming(&mut self) -> Result<(), MediaError> {
        unsafe {
            if self.event_gen.is_some() {
                self.need_input_budget = 0;
                self.have_output_budget = 0;
            }
            let _ = self.mft.ProcessMessage(MFT_MESSAGE_COMMAND_FLUSH, 0);
            self.mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)?;
            self.mft
                .ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)?;

            let info = self.mft.GetOutputStreamInfo(0)?;
            self.mft_provides_output = (info.dwFlags
                & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                    as u32)
                != 0;
        }
        Ok(())
    }

    fn feed_input(&mut self, sample: &IMFSample) -> Result<(), MediaError> {
        unsafe {
            if let Some(ev_gen) = self.event_gen.clone() {
                // Drain non-blocking events without dropping METransformHaveOutput
                self.drain_ready_events();
                let mut spins = 0;
                while self.need_input_budget == 0 && spins < 32 {
                    let Some(ty) =
                        self.wait_next_event_type(&ev_gen, Duration::from_millis(400))?
                    else {
                        return Ok(());
                    };
                    self.record_event_type(ty);
                    spins += 1;
                }
                if self.need_input_budget == 0 {
                    return Ok(());
                }
                self.need_input_budget -= 1;
            }
            self.mft.ProcessInput(0, sample, 0)?;
            Ok(())
        }
    }

    fn pull_output(&mut self, alloc_size: u32) -> Result<Vec<IMFSample>, MediaError> {
        let mut results = Vec::new();
        unsafe {
            if let Some(ev_gen) = self.event_gen.clone() {
                self.drain_ready_events();
                while self.have_output_budget > 0 {
                    self.have_output_budget -= 1;
                    if let Some(s) = self.call_process_output(alloc_size)? {
                        results.push(s);
                    }
                }
                if !results.is_empty() {
                    return Ok(results);
                }

                // Async MFT: wait for output or priming NeedInput with bounded timeout + cancel check
                for _ in 0..8 {
                    let Some(ty) =
                        self.wait_next_event_type(&ev_gen, Duration::from_millis(300))?
                    else {
                        break;
                    };
                    self.record_event_type(ty);
                    self.drain_ready_events();

                    if self.have_output_budget > 0 {
                        while self.have_output_budget > 0 {
                            self.have_output_budget -= 1;
                            if let Some(s) = self.call_process_output(alloc_size)? {
                                results.push(s);
                            }
                        }
                        if !results.is_empty() {
                            break;
                        }
                    } else if ty
                        == windows::Win32::Media::MediaFoundation::METransformNeedInput.0 as u32
                    {
                        // Priming frame: MFT asked for another input before producing output
                        break;
                    }
                }
            } else {
                loop {
                    match self.call_process_output(alloc_size) {
                        Ok(Some(s)) => results.push(s),
                        Ok(None) => break,
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        Ok(results)
    }

    fn call_process_output(&self, alloc_size: u32) -> Result<Option<IMFSample>, MediaError> {
        unsafe {
            let sample_opt = if self.mft_provides_output {
                None
            } else {
                let s = MFCreateSample()?;
                let buf = MFCreateMemoryBuffer(alloc_size.max(64 * 1024))?;
                s.AddBuffer(&buf)?;
                Some(s)
            };

            let mut out_buf = [MFT_OUTPUT_DATA_BUFFER {
                dwStreamID: 0,
                pSample: std::mem::ManuallyDrop::new(sample_opt),
                dwStatus: 0,
                pEvents: std::mem::ManuallyDrop::new(None),
            }];

            let mut status = 0u32;
            let hr = self.mft.ProcessOutput(0, &mut out_buf, &mut status);
            let taken_sample = std::mem::ManuallyDrop::into_inner(std::ptr::read(&out_buf[0].pSample));
            let _taken_events = std::mem::ManuallyDrop::into_inner(std::ptr::read(&out_buf[0].pEvents));

            match hr {
                Ok(()) => Ok(taken_sample),
                Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => Ok(None),
                Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    Err(MediaError::Win(e))
                }
                Err(e) => Err(MediaError::Win(e)),
            }
        }
    }
}

pub struct MfH264Encoder {
    info: EncoderInfo,
    driver: MftDriver,
    codec_api: Option<ICodecAPI>,
    d3d_manager: Option<IMFDXGIDeviceManager>,
    _reset_token: u32,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    staging_nv12: Option<ID3D11Texture2D>,
    width: u32,
    height: u32,
    fps: u32,
    frame_idx: u64,
    force_idr_next: bool,
    sps_pps_cache: Vec<u8>,
}

impl MfH264Encoder {
    pub fn probe_and_create(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
    ) -> Result<Self, MediaError> {
        let candidates = enum_h264_mfts(MFT_CATEGORY_VIDEO_ENCODER, true)?;
        let mut last_err = "no H.264 encoder MFTs found".to_string();

        // Try hardware candidates in D3D11 zero-copy first, then CPU staging, then software MFT
        for cand in candidates.iter().filter(|c| c.is_hardware) {
            match Self::try_init_candidate(
                cand,
                EncoderMode::D3D11ZeroCopyHw,
                device.clone(),
                context.clone(),
                width,
                height,
                fps,
                bitrate_kbps,
            ) {
                Ok(enc) => return Ok(enc),
                Err(e) => {
                    tracing::debug!("Encoder candidate {} (D3D11) failed: {e}", cand.name);
                }
            }

            match Self::try_init_candidate(
                cand,
                EncoderMode::CpuStagingHw,
                device.clone(),
                context.clone(),
                width,
                height,
                fps,
                bitrate_kbps,
            ) {
                Ok(enc) => return Ok(enc),
                Err(e) => last_err = format!("{} (CPU): {e}", cand.name),
            }
        }

        for cand in candidates.iter().filter(|c| !c.is_hardware) {
            match Self::try_init_candidate(
                cand,
                EncoderMode::SoftwareMft,
                device.clone(),
                context.clone(),
                width,
                height,
                fps,
                bitrate_kbps,
            ) {
                Ok(enc) => return Ok(enc),
                Err(e) => last_err = format!("{} (SW): {e}", cand.name),
            }
        }

        Err(MediaError::EncoderInit(last_err))
    }

    fn try_init_candidate(
        cand: &MftCandidate,
        mode: EncoderMode,
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        width: u32,
        height: u32,
        fps: u32,
        bitrate_kbps: u32,
    ) -> Result<Self, MediaError> {
        unsafe {
            let mft: IMFTransform = cand.activate.ActivateObject()?;
            let mut driver = MftDriver::from_mft(mft.clone())?;

            let mut reset_token = 0u32;
            let d3d_manager = if mode == EncoderMode::D3D11ZeroCopyHw {
                let mut mgr: Option<IMFDXGIDeviceManager> = None;
                MFCreateDXGIDeviceManager(&mut reset_token, &mut mgr)?;
                let mgr = mgr.ok_or_else(|| MediaError::EncoderInit("null dxgi manager".into()))?;
                mgr.ResetDevice(&device, reset_token)?;
                mft.ProcessMessage(
                    MFT_MESSAGE_SET_D3D_MANAGER,
                    mgr.as_raw() as usize,
                )?;
                Some(mgr)
            } else {
                None
            };

            let out_type: IMFMediaType = MFCreateMediaType()?;
            out_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            out_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            out_type.SetUINT32(&MF_MT_AVG_BITRATE, bitrate_kbps.saturating_mul(1000))?;
            out_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))?;
            out_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1))?;
            out_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u32_pair(1, 1))?;
            out_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            let _ = out_type.SetUINT32(&MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main.0 as u32);
            mft.SetOutputType(0, &out_type, 0)?;

            let in_type: IMFMediaType = MFCreateMediaType()?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_NV12)?;
            in_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))?;
            in_type.SetUINT64(&MF_MT_FRAME_RATE, pack_u32_pair(fps, 1))?;
            in_type.SetUINT64(&MF_MT_PIXEL_ASPECT_RATIO, pack_u32_pair(1, 1))?;
            in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mft.SetInputType(0, &in_type, 0)?;

            let codec_api = mft.cast::<ICodecAPI>().ok();
            if let Some(ref api) = codec_api {
                let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
                let _ = api.SetValue(&CODECAPI_AVEncMPVDefaultBPictureCount, &VARIANT::from(0u32));
                let gop_frames = fps.saturating_mul(5).clamp(60, 600);
                let _ = api.SetValue(&CODECAPI_AVEncMPVGOPSize, &VARIANT::from(gop_frames));
                let _ = api.SetValue(
                    &CODECAPI_AVEncCommonRateControlMode,
                    &VARIANT::from(eAVEncCommonRateControlMode_CBR.0 as u32),
                );
                let _ = api.SetValue(
                    &CODECAPI_AVEncCommonMeanBitRate,
                    &VARIANT::from(bitrate_kbps.saturating_mul(1000)),
                );
            }

            let mut sps_pps_cache = Vec::new();
            if let Ok(actual_out) = mft.GetOutputCurrentType(0)
                && let Ok(len) = actual_out.GetBlobSize(&MF_MT_MPEG_SEQUENCE_HEADER)
                    && len > 0 && len < 1024 {
                        let mut blob = vec![0u8; len as usize];
                        if actual_out
                            .GetBlob(&MF_MT_MPEG_SEQUENCE_HEADER, &mut blob, None)
                            .is_ok()
                        {
                            sps_pps_cache = blob;
                        }
                    }

            driver.begin_streaming()?;

            let staging_nv12 = if mode != EncoderMode::D3D11ZeroCopyHw {
                Some(create_nv12_staging(&device, width, height, false)?)
            } else {
                None
            };

            let mut enc = Self {
                info: EncoderInfo {
                    name: cand.name.clone(),
                    mode,
                },
                driver,
                codec_api,
                d3d_manager,
                _reset_token: reset_token,
                device,
                context,
                staging_nv12,
                width,
                height,
                fps,
                frame_idx: 0,
                force_idr_next: true,
                sps_pps_cache,
            };

            // 1-frame dummy probe using an NV12 GPU texture to prove the pipeline actually works,
            // then flush/restart stream so frame #0 of the real session starts with a fresh IDR.
            let probe_tex = create_texture2d(
                &enc.device,
                width,
                height,
                DXGI_FORMAT_NV12,
                D3D11_BIND_FLAG(0),
                D3D11_USAGE_DEFAULT,
                D3D11_CPU_ACCESS_FLAG(0),
            )?;
            let _ = enc.encode_nv12_texture(&probe_tex, true)?;
            enc.driver.begin_streaming()?;
            enc.frame_idx = 0;
            enc.force_idr_next = true;

            Ok(enc)
        }
    }

    pub fn info(&self) -> &EncoderInfo {
        &self.info
    }

    pub fn force_keyframe(&mut self) {
        self.force_idr_next = true;
    }

    pub fn set_bitrate_kbps(&self, kbps: u32) {
        if let Some(ref api) = self.codec_api {
            unsafe {
                let _ = api.SetValue(
                    &CODECAPI_AVEncCommonMeanBitRate,
                    &VARIANT::from(kbps.saturating_mul(1000)),
                );
            }
        }
    }

    pub fn encode_nv12_texture(
        &mut self,
        nv12_tex: &ID3D11Texture2D,
        force_idr: bool,
    ) -> Result<Option<EncodedVideoFrame>, MediaError> {
        unsafe {
            if force_idr || self.force_idr_next {
                if let Some(ref api) = self.codec_api {
                    let _ = api.SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &VARIANT::from(1u32));
                }
                self.force_idr_next = false;
            }

            let sample: IMFSample = MFCreateSample()?;
            let dur_100ns = 10_000_000i64 / (self.fps.max(1) as i64);
            let pts_100ns = (self.frame_idx as i64) * dur_100ns;
            self.frame_idx += 1;
            sample.SetSampleTime(pts_100ns)?;
            sample.SetSampleDuration(dur_100ns)?;

            if self.d3d_manager.is_some() {
                let buf = MFCreateDXGISurfaceBuffer(
                    &ID3D11Texture2D::IID,
                    nv12_tex,
                    0,
                    false,
                )?;
                // Lock length if needed by MFT
                let mut max_len = 0u32;
                if let Ok(len) = buf.GetMaxLength() {
                    max_len = len;
                }
                if max_len > 0 {
                    let _ = buf.SetCurrentLength(max_len);
                }
                sample.AddBuffer(&buf)?;
            } else if let Some(ref staging) = self.staging_nv12 {
                self.context.CopyResource(staging, nv12_tex);
                let mut nv12_bytes = Vec::new();
                read_nv12_staging(&self.context, staging, self.width, self.height, &mut nv12_bytes)?;
                let buf = MFCreateMemoryBuffer(nv12_bytes.len() as u32)?;
                let mut dst_ptr = std::ptr::null_mut();
                buf.Lock(&mut dst_ptr, None, None)?;
                std::ptr::copy_nonoverlapping(nv12_bytes.as_ptr(), dst_ptr, nv12_bytes.len());
                buf.Unlock()?;
                buf.SetCurrentLength(nv12_bytes.len() as u32)?;
                sample.AddBuffer(&buf)?;
            }

            self.driver.feed_input(&sample)?;
            let out_samples = self.driver.pull_output(self.width * self.height * 2)?;

            let mut combined = Vec::new();
            for s in out_samples {
                if let Ok(buf) = s.ConvertToContiguousBuffer() {
                    let mut ptr = std::ptr::null_mut();
                    let mut cur_len = 0u32;
                    buf.Lock(&mut ptr, None, Some(&mut cur_len))?;
                    let slice = std::slice::from_raw_parts(ptr, cur_len as usize);
                    combined.extend_from_slice(slice);
                    buf.Unlock()?;
                }
            }

            if combined.is_empty() {
                return Ok(None);
            }

            let (is_keyframe, normalized) =
                normalize_annex_b_frame(&combined, &mut self.sps_pps_cache);

            Ok(Some(EncodedVideoFrame {
                data: normalized,
                is_keyframe,
            }))
        }
    }
}

pub struct MfH264Decoder {
    driver: MftDriver,
    backend_name: String,
    uses_d3d11: bool,
    _d3d_manager: Option<IMFDXGIDeviceManager>,
    _reset_token: u32,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    width: u32,
    height: u32,
    stride: usize,
    frame_idx: u64,
    output_ring: Vec<(ID3D11Texture2D, u32, u32)>,
    output_ring_idx: usize,
}

// SAFETY: Decoder is initialized against a SetMultithreadProtected(true) D3D11 device
// and driven sequentially by a single decode worker thread after construction.
unsafe impl Send for MfH264Decoder {}

impl MfH264Decoder {
    pub fn probe_and_create(
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        width: u32,
        height: u32,
    ) -> Result<Self, MediaError> {
        let candidates = enum_h264_mfts(MFT_CATEGORY_VIDEO_DECODER, false)?;
        let mut last_err = "no H.264 decoder MFTs found".to_string();

        // Try hardware/D3D11-aware decoder first, then CPU/SW decoder
        for cand in &candidates {
            if let Ok(dec) =
                Self::try_init_candidate(cand, true, device.clone(), context.clone(), width, height)
            {
                return Ok(dec);
            }
            match Self::try_init_candidate(cand, false, device.clone(), context.clone(), width, height) {
                Ok(dec) => return Ok(dec),
                Err(e) => last_err = format!("{}: {e}", cand.name),
            }
        }
        Err(MediaError::DecoderInit(last_err))
    }

    fn try_init_candidate(
        cand: &MftCandidate,
        try_d3d11: bool,
        device: ID3D11Device,
        context: ID3D11DeviceContext,
        width: u32,
        height: u32,
    ) -> Result<Self, MediaError> {
        unsafe {
            let mft: IMFTransform = cand.activate.ActivateObject()?;
            let mut driver = MftDriver::from_mft(mft.clone())?;

            let mut reset_token = 0u32;
            let mut uses_d3d11 = false;
            let d3d_manager = if try_d3d11 {
                let is_aware = mft
                    .GetAttributes()
                    .ok()
                    .and_then(|a| a.GetUINT32(&MF_SA_D3D11_AWARE).ok())
                    .unwrap_or(0)
                    != 0;
                if is_aware {
                    let mut mgr: Option<IMFDXGIDeviceManager> = None;
                    MFCreateDXGIDeviceManager(&mut reset_token, &mut mgr)?;
                    let mgr = mgr.ok_or_else(|| MediaError::DecoderInit("null dxgi mgr".into()))?;
                    mgr.ResetDevice(&device, reset_token)?;
                    mft.ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, mgr.as_raw() as usize)?;
                    uses_d3d11 = true;
                    Some(mgr)
                } else {
                    return Err(MediaError::DecoderInit("decoder not D3D11 aware".into()));
                }
            } else {
                None
            };

            if let Ok(attrs) = mft.GetAttributes() {
                let _ = attrs.SetUINT32(&MF_LOW_LATENCY, 1);
            }
            if let Ok(api) = mft.cast::<ICodecAPI>() {
                let _ = api.SetValue(&CODECAPI_AVLowLatencyMode, &VARIANT::from(true));
            }

            let in_type: IMFMediaType = MFCreateMediaType()?;
            in_type.SetGUID(&MF_MT_MAJOR_TYPE, &MFMediaType_Video)?;
            in_type.SetGUID(&MF_MT_SUBTYPE, &MFVideoFormat_H264)?;
            in_type.SetUINT64(&MF_MT_FRAME_SIZE, pack_u32_pair(width, height))?;
            in_type.SetUINT32(&MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive.0 as u32)?;
            mft.SetInputType(0, &in_type, 0)?;

            select_nv12_output_type(&mft)?;
            driver.begin_streaming()?;

            Ok(Self {
                driver,
                backend_name: cand.name.clone(),
                uses_d3d11,
                _d3d_manager: d3d_manager,
                _reset_token: reset_token,
                device,
                context,
                width,
                height,
                stride: width as usize,
                frame_idx: 0,
                output_ring: Vec::new(),
                output_ring_idx: 0,
            })
        }
    }

    pub fn backend_name(&self) -> &str {
        &self.backend_name
    }

    pub fn set_cancel_flag(&mut self, cancel: Arc<AtomicBool>) {
        self.driver.set_cancel_flag(cancel);
    }

    pub fn decode_frame(&mut self, annex_b: &[u8]) -> Result<Option<DecodedVideoFrame>, MediaError> {
        unsafe {
            let sample: IMFSample = MFCreateSample()?;
            let buf = MFCreateMemoryBuffer(annex_b.len() as u32)?;
            let mut ptr = std::ptr::null_mut();
            buf.Lock(&mut ptr, None, None)?;
            std::ptr::copy_nonoverlapping(annex_b.as_ptr(), ptr, annex_b.len());
            buf.Unlock()?;
            buf.SetCurrentLength(annex_b.len() as u32)?;
            sample.AddBuffer(&buf)?;
            sample.SetSampleTime((self.frame_idx as i64) * 166_666)?;
            self.frame_idx += 1;

            self.driver.feed_input(&sample)?;

            let out_samples = match self.driver.pull_output(self.width * self.height * 2) {
                Ok(s) => s,
                Err(MediaError::Win(e)) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => {
                    select_nv12_output_type(&self.driver.mft)?;
                    let info = self.driver.mft.GetOutputStreamInfo(0)?;
                    self.driver.mft_provides_output = (info.dwFlags
                        & (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0
                            | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0)
                            as u32)
                        != 0;
                    if let Ok(cur) = self.driver.mft.GetOutputCurrentType(0)
                        && let Ok(sz) = cur.GetUINT64(&MF_MT_FRAME_SIZE) {
                            let w = (sz >> 32) as u32;
                            let h = (sz & 0xFFFF_FFFF) as u32;
                            if w > 0 && h > 0 {
                                self.width = w;
                                self.height = h;
                                self.stride = w as usize;
                            }
                        }
                    self.driver.pull_output(self.width * self.height * 2)?
                }
                Err(e) => return Err(e),
            };

            let Some(last_sample) = out_samples.into_iter().last() else {
                return Ok(None);
            };

            let buf = last_sample.GetBufferByIndex(0)?;
            if self.uses_d3d11
                && let Ok(dxgi_buf) = buf.cast::<IMFDXGIBuffer>() {
                    let mut raw_tex: *mut std::ffi::c_void = std::ptr::null_mut();
                    if dxgi_buf
                        .GetResource(&ID3D11Texture2D::IID, &mut raw_tex)
                        .is_ok()
                        && !raw_tex.is_null()
                    {
                        let src_tex = ID3D11Texture2D::from_raw(raw_tex);
                        let mut desc = D3D11_TEXTURE2D_DESC::default();
                        src_tex.GetDesc(&mut desc);
                        let subresource = dxgi_buf.GetSubresourceIndex().unwrap_or(0);
                        if self.output_ring.len() < 3
                            || self.output_ring[0].1 != desc.Width
                            || self.output_ring[0].2 != desc.Height
                        {
                            self.output_ring.clear();
                            for _ in 0..3 {
                                let tex = create_texture2d(
                                    &self.device,
                                    desc.Width,
                                    desc.Height,
                                    DXGI_FORMAT_NV12,
                                    D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
                                    D3D11_USAGE_DEFAULT,
                                    D3D11_CPU_ACCESS_FLAG(0),
                                )?;
                                self.output_ring.push((tex, desc.Width, desc.Height));
                            }
                            self.output_ring_idx = 0;
                        }
                        let copy_tex = self.output_ring[self.output_ring_idx].0.clone();
                        self.output_ring_idx = (self.output_ring_idx + 1) % self.output_ring.len();
                        self.context.CopySubresourceRegion(
                            &copy_tex,
                            0,
                            0,
                            0,
                            0,
                            &src_tex,
                            subresource,
                            None,
                        );
                        return Ok(Some(DecodedVideoFrame::D3D11Texture {
                            texture: copy_tex,
                            width: self.width.min(desc.Width),
                            height: self.height.min(desc.Height),
                        }));
                    }
                }

            let contig = last_sample.ConvertToContiguousBuffer()?;
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            contig.Lock(&mut ptr, None, Some(&mut len))?;
            let bytes = std::slice::from_raw_parts(ptr, len as usize).to_vec();
            contig.Unlock()?;

            Ok(Some(DecodedVideoFrame::CpuNv12 {
                data: bytes,
                stride: self.stride,
                width: self.width,
                height: self.height,
            }))
        }
    }

    pub fn upload_cpu_nv12_to_texture(
        &self,
        data: &[u8],
        stride: usize,
        width: u32,
        height: u32,
    ) -> Result<ID3D11Texture2D, MediaError> {
        let staging = create_nv12_staging(&self.device, width, height, true)?;
        write_nv12_staging(&self.context, &staging, width, height, stride, data)?;
        let gpu_tex = create_texture2d(
            &self.device,
            width,
            height,
            DXGI_FORMAT_NV12,
            D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
            D3D11_USAGE_DEFAULT,
            D3D11_CPU_ACCESS_FLAG(0),
        )?;
        unsafe {
            self.context.CopyResource(&gpu_tex, &staging);
        }
        Ok(gpu_tex)
    }
}

unsafe fn select_nv12_output_type(mft: &IMFTransform) -> Result<(), MediaError> {
    unsafe {
        let mut idx = 0u32;
        while let Ok(mt) = mft.GetOutputAvailableType(0, idx) {
            if let Ok(sub) = mt.GetGUID(&MF_MT_SUBTYPE)
                && sub == MFVideoFormat_NV12 {
                    mft.SetOutputType(0, &mt, 0)?;
                    return Ok(());
                }
            idx += 1;
        }
        Err(MediaError::DecoderInit("decoder does not expose NV12 output".into()))
    }
}

/// Scans Annex-B NAL units, caches SPS/PPS (7/8), detects IDR (5), and prepends SPS/PPS onto IDR frames if missing.
fn normalize_annex_b_frame(bytes: &[u8], sps_pps_cache: &mut Vec<u8>) -> (bool, Vec<u8>) {
    let mut nal_spans: Vec<(usize, usize, u8)> = Vec::new();
    let mut i = 0usize;
    let mut cur_start: Option<usize> = None;

    while i + 3 <= bytes.len() {
        let start_len = if i + 4 <= bytes.len() && bytes[i..i + 4] == [0, 0, 0, 1] {
            4
        } else if bytes[i..i + 3] == [0, 0, 1] {
            3
        } else {
            0
        };
        if start_len > 0 {
            if let Some(prev) = cur_start {
                let nal_type = bytes[prev] & 0x1F;
                nal_spans.push((prev, i, nal_type));
            }
            cur_start = Some(i + start_len);
            i += start_len;
        } else {
            i += 1;
        }
    }
    if let Some(prev) = cur_start
        && prev < bytes.len() {
            let nal_type = bytes[prev] & 0x1F;
            nal_spans.push((prev, bytes.len(), nal_type));
        }

    let mut has_sps = false;
    let mut has_idr = false;
    let mut fresh_sps_pps = Vec::new();

    for &(s, e, nal_type) in &nal_spans {
        match nal_type {
            7 | 8 => {
                has_sps = true;
                fresh_sps_pps.extend_from_slice(&[0, 0, 0, 1]);
                fresh_sps_pps.extend_from_slice(&bytes[s..e]);
            }
            5 => has_idr = true,
            _ => {}
        }
    }

    if has_sps && !fresh_sps_pps.is_empty() {
        *sps_pps_cache = fresh_sps_pps;
    }

    if has_idr && !has_sps && !sps_pps_cache.is_empty() {
        let mut out = Vec::with_capacity(sps_pps_cache.len() + bytes.len());
        out.extend_from_slice(sps_pps_cache);
        out.extend_from_slice(bytes);
        return (true, out);
    }

    (has_idr, bytes.to_vec())
}
