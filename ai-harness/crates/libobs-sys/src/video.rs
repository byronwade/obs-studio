use crate::*;

pub fn encode_preview_jpeg(rgb: &[u8], width: u16, height: u16) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    encode_preview_jpeg_into(rgb, width, height, &mut out)?;
    Ok(out)
}

/// The output capacity is retained between encodes. JPEG's internal MCU storage
/// belongs solely to the encoder thread, never to the real-time OBS callback.
pub fn encode_preview_jpeg_into(
    rgb: &[u8],
    width: u16,
    height: u16,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::windows_jpeg::encode(rgb, width, height, false, out)
    }
    #[cfg(not(windows))]
    {
        out.clear();
        let mut encoder = jpeg_encoder::Encoder::new(out, 80);
        encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::F_2_2);
        encoder
            .encode(rgb, width, height, jpeg_encoder::ColorType::Rgb)
            .map_err(|e| e.to_string())
    }
}

/// Direct BGR input keeps the live Windows pipeline free of a second color swizzle.
pub fn encode_preview_bgr_jpeg_into(
    bgr: &[u8],
    width: u16,
    height: u16,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    #[cfg(windows)]
    {
        crate::windows_jpeg::encode(bgr, width, height, true, out)
    }
    #[cfg(not(windows))]
    {
        out.clear();
        let mut encoder = jpeg_encoder::Encoder::new(out, 80);
        encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::F_2_2);
        encoder
            .encode(bgr, width, height, jpeg_encoder::ColorType::Bgr)
            .map_err(|e| e.to_string())
    }
}

fn valid(f: &video_data, format: video_format, w: usize, h: usize) -> bool {
    if f.data[0].is_null() || w == 0 || h == 0 || w > 16384 || h > 16384 {
        return false;
    }
    let stride = f.linesize[0] as usize;
    match format {
        VIDEO_FORMAT_BGRA | VIDEO_FORMAT_RGBA => stride >= w * 4,
        VIDEO_FORMAT_YUY2 | VIDEO_FORMAT_UYVY => w.is_multiple_of(2) && stride >= w * 2,
        VIDEO_FORMAT_NV12 | VIDEO_FORMAT_I420 => {
            let nv = format == VIDEO_FORMAT_NV12;
            w.is_multiple_of(2)
                && h.is_multiple_of(2)
                && stride >= w
                && !f.data[1].is_null()
                && f.linesize[1] as usize >= if nv { w } else { w / 2 }
                && (nv || (!f.data[2].is_null() && f.linesize[2] as usize >= w / 2))
        }
        _ => false,
    }
}

unsafe fn pixel(f: &video_data, format: video_format, x: usize, y: usize) -> [u8; 3] {
    let row = f.data[0].add(y * f.linesize[0] as usize);
    if format == VIDEO_FORMAT_BGRA || format == VIDEO_FORMAT_RGBA {
        let p = row.add(x * 4);
        return if format == VIDEO_FORMAT_BGRA {
            [*p.add(2), *p.add(1), *p]
        } else {
            [*p, *p.add(1), *p.add(2)]
        };
    }
    let (l, u, v) = if format == VIDEO_FORMAT_NV12 || format == VIDEO_FORMAT_I420 {
        let nv = format == VIDEO_FORMAT_NV12;
        let uv = f.data[1].add(y / 2 * f.linesize[1] as usize + if nv { x / 2 * 2 } else { x / 2 });
        (
            *row.add(x),
            *uv,
            if nv {
                *uv.add(1)
            } else {
                *f.data[2].add(y / 2 * f.linesize[2] as usize + x / 2)
            },
        )
    } else {
        let p = row.add(x / 2 * 4);
        if format == VIDEO_FORMAT_YUY2 {
            (*p.add(x % 2 * 2), *p.add(1), *p.add(3))
        } else {
            (*p.add(1 + x % 2 * 2), *p, *p.add(2))
        }
    };
    // Limited-range BT.709, integer arithmetic avoids three floating point rounds.
    let l = (l as i32 - 16).max(0) * 298;
    let u = u as i32 - 128;
    let v = v as i32 - 128;
    [
        ((l + 459 * v + 128) >> 8).clamp(0, 255) as u8,
        ((l - 55 * u - 136 * v + 128) >> 8).clamp(0, 255) as u8,
        ((l + 541 * u + 128) >> 8).clamp(0, 255) as u8,
    ]
}

// Four independent NV12 samples per vector. Exact two-pixel preview stride
// avoids resampling, per-pixel branches and integer divides on the video thread.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "ssse3,sse4.1")]
unsafe fn nv12_half<const BGR: bool>(f: &video_data, dw: usize, dh: usize, out: &mut [u8]) {
    use std::arch::x86_64::*;
    let even = _mm_setr_epi8(0, 2, 4, 6, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1);
    let odd = _mm_setr_epi8(1, 3, 5, 7, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1, -1);
    let rgb_order = if BGR {
        _mm_setr_epi8(8, 4, 0, 9, 5, 1, 10, 6, 2, 11, 7, 3, -1, -1, -1, -1)
    } else {
        _mm_setr_epi8(0, 4, 8, 1, 5, 9, 2, 6, 10, 3, 7, 11, -1, -1, -1, -1)
    };
    let zero = _mm_setzero_si128();
    let chroma = _mm_set1_epi32(128);
    for y in 0..dh {
        let row = f.data[0].add(y * 2 * f.linesize[0] as usize);
        let uv = f.data[1].add(y * f.linesize[1] as usize);
        let mut x = 0;
        while x + 4 <= dw {
            let ys = _mm_loadl_epi64(row.add(x * 2).cast());
            let uvs = _mm_loadl_epi64(uv.add(x * 2).cast());
            let l = _mm_mullo_epi32(
                _mm_max_epi32(
                    _mm_sub_epi32(
                        _mm_cvtepu8_epi32(_mm_shuffle_epi8(ys, even)),
                        _mm_set1_epi32(16),
                    ),
                    zero,
                ),
                _mm_set1_epi32(298),
            );
            let u = _mm_sub_epi32(_mm_cvtepu8_epi32(_mm_shuffle_epi8(uvs, even)), chroma);
            let v = _mm_sub_epi32(_mm_cvtepu8_epi32(_mm_shuffle_epi8(uvs, odd)), chroma);
            let base = _mm_add_epi32(l, chroma);
            let r =
                _mm_srai_epi32::<8>(_mm_add_epi32(base, _mm_mullo_epi32(v, _mm_set1_epi32(459))));
            let g = _mm_srai_epi32::<8>(_mm_sub_epi32(
                _mm_sub_epi32(base, _mm_mullo_epi32(u, _mm_set1_epi32(55))),
                _mm_mullo_epi32(v, _mm_set1_epi32(136)),
            ));
            let b =
                _mm_srai_epi32::<8>(_mm_add_epi32(base, _mm_mullo_epi32(u, _mm_set1_epi32(541))));
            let bytes = _mm_shuffle_epi8(
                _mm_packus_epi16(_mm_packus_epi32(r, g), _mm_packus_epi32(b, b)),
                rgb_order,
            );
            let dest = out.as_mut_ptr().add((y * dw + x) * 3);
            _mm_storel_epi64(dest.cast(), bytes);
            std::ptr::write_unaligned(dest.add(8).cast::<i32>(), _mm_extract_epi32::<2>(bytes));
            x += 4;
        }
        while x < dw {
            let i = (y * dw + x) * 3;
            let mut value = pixel(f, VIDEO_FORMAT_NV12, x * 2, y * 2);
            if BGR {
                value.swap(0, 2);
            }
            out[i..i + 3].copy_from_slice(&value);
            x += 1;
        }
    }
}

// Eight pixels per vector on AVX2 hosts; the SSE/scalar paths retain support
// for older CPUs. Store exactly 24 bytes, including on the last output row.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2,ssse3,sse4.1")]
unsafe fn nv12_half_avx2<const BGR: bool>(f: &video_data, dw: usize, dh: usize, out: &mut [u8]) {
    use std::arch::x86_64::*;
    let even = _mm_setr_epi8(0, 2, 4, 6, 8, 10, 12, 14, -1, -1, -1, -1, -1, -1, -1, -1);
    let odd = _mm_setr_epi8(1, 3, 5, 7, 9, 11, 13, 15, -1, -1, -1, -1, -1, -1, -1, -1);
    let order = _mm256_broadcastsi128_si256(if BGR {
        _mm_setr_epi8(8, 4, 0, 9, 5, 1, 10, 6, 2, 11, 7, 3, -1, -1, -1, -1)
    } else {
        _mm_setr_epi8(0, 4, 8, 1, 5, 9, 2, 6, 10, 3, 7, 11, -1, -1, -1, -1)
    });
    let zero = _mm256_setzero_si256();
    let chroma = _mm256_set1_epi32(128);
    for y in 0..dh {
        let row = f.data[0].add(y * 2 * f.linesize[0] as usize);
        let uv = f.data[1].add(y * f.linesize[1] as usize);
        let mut x = 0;
        while x + 8 <= dw {
            let ys = _mm_loadu_si128(row.add(x * 2).cast());
            let uvs = _mm_loadu_si128(uv.add(x * 2).cast());
            let l = _mm256_mullo_epi32(
                _mm256_max_epi32(
                    _mm256_sub_epi32(
                        _mm256_cvtepu8_epi32(_mm_shuffle_epi8(ys, even)),
                        _mm256_set1_epi32(16),
                    ),
                    zero,
                ),
                _mm256_set1_epi32(298),
            );
            let u = _mm256_sub_epi32(_mm256_cvtepu8_epi32(_mm_shuffle_epi8(uvs, even)), chroma);
            let v = _mm256_sub_epi32(_mm256_cvtepu8_epi32(_mm_shuffle_epi8(uvs, odd)), chroma);
            let base = _mm256_add_epi32(l, chroma);
            let r = _mm256_srai_epi32::<8>(_mm256_add_epi32(
                base,
                _mm256_mullo_epi32(v, _mm256_set1_epi32(459)),
            ));
            let g = _mm256_srai_epi32::<8>(_mm256_sub_epi32(
                _mm256_sub_epi32(base, _mm256_mullo_epi32(u, _mm256_set1_epi32(55))),
                _mm256_mullo_epi32(v, _mm256_set1_epi32(136)),
            ));
            let b = _mm256_srai_epi32::<8>(_mm256_add_epi32(
                base,
                _mm256_mullo_epi32(u, _mm256_set1_epi32(541)),
            ));
            let bytes = _mm256_shuffle_epi8(
                _mm256_packus_epi16(_mm256_packus_epi32(r, g), _mm256_packus_epi32(b, b)),
                order,
            );
            let lo = _mm256_castsi256_si128(bytes);
            let hi = _mm256_extracti128_si256::<1>(bytes);
            let dest = out.as_mut_ptr().add((y * dw + x) * 3);
            _mm_storel_epi64(dest.cast(), lo);
            std::ptr::write_unaligned(dest.add(8).cast::<i32>(), _mm_extract_epi32::<2>(lo));
            _mm_storel_epi64(dest.add(12).cast(), hi);
            std::ptr::write_unaligned(dest.add(20).cast::<i32>(), _mm_extract_epi32::<2>(hi));
            x += 8;
        }
        while x < dw {
            let i = (y * dw + x) * 3;
            let mut value = pixel(f, VIDEO_FORMAT_NV12, x * 2, y * 2);
            if BGR {
                value.swap(0, 2);
            }
            out[i..i + 3].copy_from_slice(&value);
            x += 1;
        }
    }
}

/// No allocation, native plane strides, exact integer downsampling (1080p ->
/// 960x540 samples x*2/y*2). Caller must provide valid OBS plane lifetimes.
/// # Safety
/// Frame pointers must cover their declared dimensions/strides until return.
pub unsafe fn video_frame_to_rgb_into(
    f: &video_data,
    format: video_format,
    w: usize,
    h: usize,
    dw: usize,
    dh: usize,
    out: &mut [u8],
) -> bool {
    if !valid(f, format, w, h)
        || dw == 0
        || dh == 0
        || dw > w
        || dh > h
        || dw.checked_mul(dh).and_then(|n| n.checked_mul(3)) != Some(out.len())
    {
        return false;
    }
    #[cfg(target_arch = "x86_64")]
    if format == VIDEO_FORMAT_NV12
        && w == dw * 2
        && h == dh * 2
        && std::is_x86_feature_detected!("sse4.1")
        && std::is_x86_feature_detected!("ssse3")
    {
        if std::is_x86_feature_detected!("avx2") {
            nv12_half_avx2::<false>(f, dw, dh, out);
        } else {
            nv12_half::<false>(f, dw, dh, out);
        }
        return true;
    }
    if w.is_multiple_of(dw) && h.is_multiple_of(dh) {
        let sx = w / dw;
        let sy = h / dh;
        for y in 0..dh {
            for x in 0..dw {
                let i = (y * dw + x) * 3;
                out[i..i + 3].copy_from_slice(&pixel(f, format, x * sx, y * sy));
            }
        }
    } else {
        for y in 0..dh {
            for x in 0..dw {
                let i = (y * dw + x) * 3;
                out[i..i + 3].copy_from_slice(&pixel(f, format, x * w / dw, y * h / dh));
            }
        }
    }
    true
}

/// # Safety
/// Frame planes must cover their declared dimensions and strides until return.
pub unsafe fn video_frame_to_bgr_into(
    f: &video_data,
    format: video_format,
    w: usize,
    h: usize,
    dw: usize,
    dh: usize,
    out: &mut [u8],
) -> bool {
    if !valid(f, format, w, h)
        || dw == 0
        || dh == 0
        || dw > w
        || dh > h
        || dw.checked_mul(dh).and_then(|n| n.checked_mul(3)) != Some(out.len())
    {
        return false;
    }
    #[cfg(target_arch = "x86_64")]
    if format == VIDEO_FORMAT_NV12
        && w == dw * 2
        && h == dh * 2
        && std::is_x86_feature_detected!("sse4.1")
        && std::is_x86_feature_detected!("ssse3")
    {
        if std::is_x86_feature_detected!("avx2") {
            nv12_half_avx2::<true>(f, dw, dh, out);
        } else {
            nv12_half::<true>(f, dw, dh, out);
        }
        return true;
    }
    if !video_frame_to_rgb_into(f, format, w, h, dw, dh, out) {
        return false;
    }
    for pixel in out.chunks_exact_mut(3) {
        pixel.swap(0, 2);
    }
    true
}

/// Only 64 samples even when nobody is watching; black is valid video, and
/// this signal is used for diagnostics, never for DroidCam reconnect decisions.
/// # Safety
/// Same plane lifetime requirements as video_frame_to_rgb_into.
pub unsafe fn video_frame_non_black(
    f: &video_data,
    format: video_format,
    w: usize,
    h: usize,
) -> bool {
    if !valid(f, format, w, h) {
        return false;
    }
    (0..64)
        .filter(|i| {
            let x = (i % 8 * w / 8 + w / 16).min(w - 1);
            let y = (i / 8 * h / 8 + h / 16).min(h - 1);
            if format == VIDEO_FORMAT_NV12 || format == VIDEO_FORMAT_I420 {
                // Limited-range Y=16 is black. A dark desktop (RGB 8-20)
                // still carries real image detail and must not be called black.
                *f.data[0].add(y * f.linesize[0] as usize + x) > 20
            } else {
                pixel(f, format, x, y).iter().any(|v| *v > 8)
            }
        })
        .count()
        >= 1
}

/// Sample 64 RGB pixels for normalized luma and a deterministic change signature.
/// # Safety
/// Same plane lifetime requirements as video_frame_to_rgb_into.
pub unsafe fn video_frame_watchdog(
    f: &video_data,
    format: video_format,
    w: usize,
    h: usize,
) -> Option<(f64, u64)> {
    if !valid(f, format, w, h) {
        return None;
    }
    let mut luma = 0.;
    let mut signature = 14695981039346656037u64;
    for i in 0..64 {
        let x = (i % 8 * w / 8 + w / 16).min(w - 1);
        let y = (i / 8 * h / 8 + h / 16).min(h - 1);
        let rgb = pixel(f, format, x, y);
        luma += (0.2126 * rgb[0] as f64 + 0.7152 * rgb[1] as f64 + 0.0722 * rgb[2] as f64) / 255.;
        for byte in rgb {
            signature = (signature ^ byte as u64).wrapping_mul(1099511628211);
        }
    }
    Some((luma / 64., signature))
}
/// # Safety
/// Same plane lifetime requirements as video_frame_to_rgb_into.
pub unsafe fn video_frame_to_rgb(
    f: &video_data,
    format: video_format,
    w: usize,
    h: usize,
) -> Option<Vec<u8>> {
    if !valid(f, format, w, h) {
        return None;
    }
    let mut out = vec![0; w * h * 3];
    video_frame_to_rgb_into(f, format, w, h, w, h, &mut out).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn watchdog_samples_luma_and_picture_changes_without_allocating() {
        let mut rgb = vec![0u8; 8 * 8 * 4];
        let mut frame: video_data = unsafe { std::mem::zeroed() };
        frame.data[0] = rgb.as_mut_ptr();
        frame.linesize[0] = 8 * 4;
        let dark = unsafe { video_frame_watchdog(&frame, VIDEO_FORMAT_BGRA, 8, 8) }.unwrap();
        assert_eq!(dark.0, 0.);
        rgb.fill(255);
        let bright = unsafe { video_frame_watchdog(&frame, VIDEO_FORMAT_BGRA, 8, 8) }.unwrap();
        assert!((bright.0 - 1.).abs() < 1e-6);
        assert_ne!(dark.1, bright.1);
        assert_eq!(
            bright,
            unsafe { video_frame_watchdog(&frame, VIDEO_FORMAT_BGRA, 8, 8) }.unwrap()
        );
        assert!(unsafe { video_frame_watchdog(&frame, VIDEO_FORMAT_BGRA, 0, 0) }.is_none());
    }
    #[test]
    fn all_formats_strides_downsample_and_reuse_output() {
        let mut f: video_data = unsafe { std::mem::zeroed() };
        let mut data = vec![0u8; 8 * 4];
        f.data[0] = data.as_mut_ptr();
        f.linesize[0] = 16;
        let mut out = vec![0; 6];
        let p = out.as_ptr();
        for format in [VIDEO_FORMAT_BGRA, VIDEO_FORMAT_RGBA] {
            data.fill(120);
            for _ in 0..100 {
                assert!(unsafe { video_frame_to_rgb_into(&f, format, 4, 2, 2, 1, &mut out) });
            }
            assert_eq!(out, vec![120; 6]);
            assert_eq!(out.as_ptr(), p);
        }
        for format in [VIDEO_FORMAT_YUY2, VIDEO_FORMAT_UYVY] {
            data.fill(128);
            f.linesize[0] = 12;
            assert!(unsafe { video_frame_to_rgb_into(&f, format, 4, 2, 2, 1, &mut out) });
            assert!(out.iter().all(|v| *v >= 129));
        }
        f.linesize[0] = 16;
        f.data[0] = std::ptr::null_mut();
        assert!(!unsafe { video_frame_to_rgb_into(&f, VIDEO_FORMAT_RGBA, 4, 2, 2, 1, &mut out) });
    }
    #[test]
    fn planar_420_padded_strides_and_exact_two_x_sampling_agree() {
        let mut f: video_data = unsafe { std::mem::zeroed() };
        let mut y = vec![
            16, 16, 235, 235, 9, 9, 16, 16, 235, 235, 9, 9, 235, 235, 16, 16, 9, 9, 235, 235, 16,
            16, 9, 9,
        ];
        let mut uv = vec![128, 128, 128, 128, 9, 9, 128, 128, 128, 128, 9, 9];
        let mut u = vec![128, 128, 9, 128, 128, 9];
        let mut v = u.clone();
        f.data[0] = y.as_mut_ptr();
        f.linesize[0] = 6;
        f.data[1] = uv.as_mut_ptr();
        f.linesize[1] = 6;
        let mut nv = vec![0; 12];
        assert!(unsafe { video_frame_to_rgb_into(&f, VIDEO_FORMAT_NV12, 4, 4, 2, 2, &mut nv) });
        assert_eq!(&nv[..3], &[0, 0, 0]);
        assert!(nv[3..9].iter().all(|v| *v >= 254));
        assert_eq!(&nv[9..], &[0, 0, 0]);
        f.data[1] = u.as_mut_ptr();
        f.data[2] = v.as_mut_ptr();
        f.linesize[1] = 3;
        f.linesize[2] = 3;
        let mut planar = vec![0; 12];
        assert!(unsafe { video_frame_to_rgb_into(&f, VIDEO_FORMAT_I420, 4, 4, 2, 2, &mut planar) });
        assert_eq!(planar, nv);
        f.data[2] = std::ptr::null_mut();
        assert!(!unsafe {
            video_frame_to_rgb_into(&f, VIDEO_FORMAT_I420, 4, 4, 2, 2, &mut planar)
        });
    }

    #[test]
    fn vector_nv12_matches_scalar_for_chroma_extremes_and_tail_pixels() {
        for dw in [1, 4, 5, 8, 13, 16, 31, 64, 960] {
            let w = dw * 2;
            let mut y: Vec<u8> = (0..w * 4).map(|i| (i * 73 % 256) as u8).collect();
            let mut uv: Vec<u8> = (0..w * 2).map(|i| (i * 37 % 256) as u8).collect();
            let mut f: video_data = unsafe { std::mem::zeroed() };
            f.data[0] = y.as_mut_ptr();
            f.data[1] = uv.as_mut_ptr();
            f.linesize[0] = w as u32;
            f.linesize[1] = w as u32;
            let mut actual = vec![0; dw * 2 * 3];
            assert!(unsafe {
                video_frame_to_rgb_into(&f, VIDEO_FORMAT_NV12, w, 4, dw, 2, &mut actual)
            });
            let mut bgr = vec![0; actual.len()];
            assert!(unsafe {
                video_frame_to_bgr_into(&f, VIDEO_FORMAT_NV12, w, 4, dw, 2, &mut bgr)
            });
            for (rgb, bgr) in actual.chunks_exact(3).zip(bgr.chunks_exact(3)) {
                assert_eq!(bgr, &[rgb[2], rgb[1], rgb[0]]);
            }
            for dy in 0..2 {
                for dx in 0..dw {
                    assert_eq!(
                        &actual[(dy * dw + dx) * 3..(dy * dw + dx + 1) * 3],
                        &unsafe { pixel(&f, VIDEO_FORMAT_NV12, dx * 2, dy * 2) }
                    );
                }
            }
        }
    }
    #[test]
    fn dark_live_frames_are_distinct_from_true_black() {
        let mut y = vec![16; 64];
        let mut uv = vec![128; 32];
        let mut f: video_data = unsafe { std::mem::zeroed() };
        f.data[0] = y.as_mut_ptr();
        f.data[1] = uv.as_mut_ptr();
        f.linesize[0] = 8;
        f.linesize[1] = 8;
        assert!(!unsafe { video_frame_non_black(&f, VIDEO_FORMAT_NV12, 8, 8) });
        y.fill(25);
        assert!(unsafe { video_frame_non_black(&f, VIDEO_FORMAT_NV12, 8, 8) });
    }

    #[test]
    fn jpeg_scratch_keeps_capacity_and_encodes_complete_frames() {
        let rgb = vec![160; 32 * 18 * 3];
        let mut out = Vec::with_capacity(65536);
        let p = out.as_ptr();
        for _ in 0..10 {
            encode_preview_jpeg_into(&rgb, 32, 18, &mut out).unwrap();
            assert!(out.starts_with(&[255, 216]) && out.ends_with(&[255, 217]));
            assert_eq!(out.as_ptr(), p);
        }
    }
}
