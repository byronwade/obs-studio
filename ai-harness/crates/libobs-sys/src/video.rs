/// Keep JPEG's generic writer monomorphization in this optimized, small crate.
/// Otherwise a debug Tauri build compiles its inner encoder loops unoptimized.
pub fn encode_preview_jpeg(rgb: &[u8], width: u16, height: u16) -> Result<Vec<u8>, String> {
    let mut jpeg = Vec::new();
    jpeg_encoder::Encoder::new(&mut jpeg, 75)
        .encode(rgb, width, height, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| e.to_string())?;
    Ok(jpeg)
}

/// Honor per-plane stride and limited-range BT.709 for the native NV12/I420
/// output. BGRA is also supported for hosts configured with GPU conversion off.
pub unsafe fn video_frame_to_rgb(
    frame: &crate::video_data,
    format: crate::video_format,
    w: usize,
    h: usize,
) -> Option<Vec<u8>> {
    if frame.data[0].is_null() || w == 0 || h == 0 || w > 4096 || h > 4096 {
        return None;
    }
    let mut out = vec![0; w * h * 3];
    if format == crate::VIDEO_FORMAT_BGRA {
        if (frame.linesize[0] as usize) < w * 4 {
            return None;
        }
        for y in 0..h {
            for x in 0..w {
                let p = frame.data[0].add(y * frame.linesize[0] as usize + x * 4);
                let i = (y * w + x) * 3;
                out[i] = *p.add(2);
                out[i + 1] = *p.add(1);
                out[i + 2] = *p;
            }
        }
    } else if format == crate::VIDEO_FORMAT_NV12 || format == crate::VIDEO_FORMAT_I420 {
        let nv12 = format == crate::VIDEO_FORMAT_NV12;
        if w % 2 != 0
            || h % 2 != 0
            || frame.data[1].is_null()
            || (!nv12 && frame.data[2].is_null())
            || (frame.linesize[0] as usize) < w
            || (frame.linesize[1] as usize) < if nv12 { w } else { w / 2 }
            || (!nv12 && (frame.linesize[2] as usize) < w / 2)
        {
            return None;
        }
        for y in 0..h {
            for x in 0..w {
                let l = (*frame.data[0].add(y * frame.linesize[0] as usize + x) as f32 - 16.)
                    .max(0.)
                    * 1.164384;
                let uv = y / 2 * frame.linesize[1] as usize + if nv12 { x / 2 * 2 } else { x / 2 };
                let u = *frame.data[1].add(uv) as f32 - 128.;
                let v = if nv12 {
                    *frame.data[1].add(uv + 1)
                } else {
                    *frame.data[2].add(y / 2 * frame.linesize[2] as usize + x / 2)
                } as f32
                    - 128.;
                let i = (y * w + x) * 3;
                out[i] = (l + 1.792741 * v).round().clamp(0., 255.) as u8;
                out[i + 1] = (l - 0.213249 * u - 0.532909 * v).round().clamp(0., 255.) as u8;
                out[i + 2] = (l + 2.112402 * u).round().clamp(0., 255.) as u8;
            }
        }
    } else {
        return None;
    }
    Some(out)
}
