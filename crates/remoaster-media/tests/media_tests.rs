use remoaster_media::{
    AUDIO_FRAME_FLOATS, DecodedVideoFrame, GpuVideoProcessor, MfH264Decoder, MfH264Encoder,
    compute_letterbox_rects, create_d3d11_device_for_adapter, create_nv12_render_target,
    create_texture2d, enumerate_capturable_windows, enumerate_monitors,
    enumerate_running_processes, OpusAudioDecoder, OpusAudioEncoder, resample_to_48k_stereo_f32,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_FLAG,
    D3D11_USAGE_DEFAULT,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;

#[test]
fn letterbox_aspect_preservation() {
    // 16:9 -> 720p fills entire viewport
    let (r1, n1) = compute_letterbox_rects(1920, 1080, 1280, 720);
    assert_eq!((r1.left, r1.top, r1.right, r1.bottom), (0, 0, 1280, 720));
    assert!((n1.width - 1.0).abs() < 0.01);

    // 16:10 -> 720p adds horizontal pillarboxes without vertical crop
    let (r2, n2) = compute_letterbox_rects(1920, 1200, 1280, 720);
    assert!(r2.left > 0 && r2.top == 0 && r2.bottom == 720);
    assert!(n2.x > 0.0 && n2.width < 1.0);
}

#[test]
fn opus_10ms_roundtrip_and_resampler() {
    let mono_44k: Vec<f32> = (0..441).map(|i| (i as f32 * 0.05).sin() * 0.4).collect();
    let stereo_48k = resample_to_48k_stereo_f32(&mono_44k, 1, 44_100);
    assert_eq!(stereo_48k.len(), AUDIO_FRAME_FLOATS);

    let mut enc = OpusAudioEncoder::new(96_000).unwrap();
    let mut dec = OpusAudioDecoder::new().unwrap();
    let pkt = enc.encode_10ms(&stereo_48k).unwrap();
    assert!(!pkt.is_empty());
    let decoded = dec.decode_10ms(&pkt).unwrap();
    assert_eq!(decoded.len(), AUDIO_FRAME_FLOATS);
}

#[test]
fn enumerate_system_monitors_windows_processes() {
    let monitors = enumerate_monitors().unwrap();
    assert!(!monitors.is_empty(), "expected at least one DXGI monitor");
    let procs = enumerate_running_processes();
    assert!(!procs.is_empty(), "expected active processes");
    let _windows = enumerate_capturable_windows();
}

#[test]
fn real_gpu_h264_encode_decode_loopback_720p() {
    let monitors = enumerate_monitors().unwrap();
    let adapter_idx = monitors.first().map(|m| m.adapter_index);
    let (device, context, _) = create_d3d11_device_for_adapter(adapter_idx).unwrap();

    let src_w = 1280u32;
    let src_h = 720u32;
    let dst_w = 1280u32;
    let dst_h = 720u32;

    let mut encoder =
        MfH264Encoder::probe_and_create(device.clone(), context.clone(), dst_w, dst_h, 60, 6000)
            .expect("encoder probe should succeed on Windows");
    println!("Selected encoder: {:?}", encoder.info());

    let mut decoder = MfH264Decoder::probe_and_create(device.clone(), context.clone(), dst_w, dst_h)
        .expect("decoder probe should succeed on Windows");
    println!("Selected decoder: {}", decoder.backend_name());

    let processor =
        GpuVideoProcessor::new(&device, &context, src_w, src_h, dst_w, dst_h).unwrap();
    let nv12_tex = create_nv12_render_target(&device, dst_w, dst_h).unwrap();
    let bgra_tex = create_texture2d(
        &device,
        src_w,
        src_h,
        DXGI_FORMAT_B8G8R8A8_UNORM,
        D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
        D3D11_USAGE_DEFAULT,
        D3D11_CPU_ACCESS_FLAG(0),
    )
    .unwrap();

    let render_target_bgra = create_texture2d(
        &device,
        dst_w,
        dst_h,
        DXGI_FORMAT_B8G8R8A8_UNORM,
        D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
        D3D11_USAGE_DEFAULT,
        D3D11_CPU_ACCESS_FLAG(0),
    )
    .unwrap();
    let decode_to_bgra =
        GpuVideoProcessor::new(&device, &context, dst_w, dst_h, dst_w, dst_h).unwrap();

    let (dst_rect, _) = compute_letterbox_rects(src_w, src_h, dst_w, dst_h);
    let mut encoded_packets = 0usize;
    let mut saw_keyframe = false;
    let mut decoded_frames = 0usize;
    let mut blitted_frames = 0usize;
    let mut cpu_bgra = vec![0u8; (src_w * src_h * 4) as usize];

    for frame_num in 0..8u8 {
        for y in 0..src_h as usize {
            for x in 0..src_w as usize {
                let off = (y * src_w as usize + x) * 4;
                cpu_bgra[off] = ((x + frame_num as usize * 16) % 256) as u8;
                cpu_bgra[off + 1] = (y % 256) as u8;
                cpu_bgra[off + 2] = 180;
                cpu_bgra[off + 3] = 255;
            }
        }
        unsafe {
            context.UpdateSubresource(
                &bgra_tex,
                0,
                None,
                cpu_bgra.as_ptr() as _,
                src_w * 4,
                0,
            );
        }

        processor.convert(&bgra_tex, &nv12_tex, dst_rect).unwrap();
        if let Some(enc_frame) = encoder.encode_nv12_texture(&nv12_tex, frame_num == 0).unwrap() {
            encoded_packets += 1;
            if enc_frame.is_keyframe {
                saw_keyframe = true;
            }
            if let Some(decoded) = decoder.decode_frame(&enc_frame.data).unwrap() {
                decoded_frames += 1;
                let nv12_decoded = match decoded {
                    DecodedVideoFrame::D3D11Texture { texture, .. } => texture,
                    DecodedVideoFrame::CpuNv12 {
                        data,
                        stride,
                        width,
                        height,
                    } => decoder
                        .upload_cpu_nv12_to_texture(&data, stride, width, height)
                        .unwrap(),
                };
                decode_to_bgra
                    .convert(&nv12_decoded, &render_target_bgra, dst_rect)
                    .unwrap();
                blitted_frames += 1;
            }
        }
    }

    assert!(encoded_packets >= 4, "encoded_packets={encoded_packets}");
    assert!(saw_keyframe, "expected at least one IDR keyframe");
    assert!(decoded_frames >= 1, "decoded_frames={decoded_frames}");
    assert_eq!(blitted_frames, decoded_frames);
}
