//! Windows' JPEG codec, confined to the preview encoder thread.
use std::cell::RefCell;
use windows::{
    core::{w, GUID, PWSTR},
    Win32::{
        Foundation::{HGLOBAL, RPC_E_CHANGED_MODE},
        Graphics::Imaging::*,
        System::{
            Com::{StructuredStorage::*, *},
            Variant::{VARIANT, VT_R4, VT_UI1},
        },
    },
};

struct Apartment;
impl Apartment {
    fn new() -> windows::core::Result<Self> {
        // Every successful initialization, including S_FALSE, owns one reference.
        unsafe {
            let result = CoInitializeEx(None, COINIT_MULTITHREADED);
            if result == RPC_E_CHANGED_MODE {
                CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
            } else {
                result.ok()?;
            }
        }
        Ok(Self)
    }
}
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { CoUninitialize() }
    }
}

struct Encoder {
    factory: IWICImagingFactory,
    scratch: Vec<u8>,
    // Drop COM interfaces before releasing the apartment reference.
    _apartment: Apartment,
}
impl Encoder {
    fn new() -> windows::core::Result<Self> {
        let apartment = Apartment::new()?;
        let factory =
            unsafe { CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)? };
        Ok(Self {
            factory,
            scratch: Vec::new(),
            _apartment: apartment,
        })
    }

    fn encode(
        &mut self,
        pixels: &[u8],
        width: u16,
        height: u16,
        bgr: bool,
        out: &mut Vec<u8>,
    ) -> windows::core::Result<()> {
        let pixels = if bgr {
            pixels
        } else {
            self.scratch.resize(pixels.len(), 0);
            for (src, dest) in pixels.chunks_exact(3).zip(self.scratch.chunks_exact_mut(3)) {
                dest.copy_from_slice(&[src[2], src[1], src[0]]);
            }
            &self.scratch
        };
        // WIC owns the stream/frame objects; input/output slices stay alive through
        // the synchronous calls. The live path supplies BGR without a second copy.
        unsafe {
            let stream = CreateStreamOnHGlobal(HGLOBAL::default(), true)?;
            let encoder = self
                .factory
                .CreateEncoder(&GUID_ContainerFormatJpeg, std::ptr::null())?;
            encoder.Initialize(&stream, WICBitmapEncoderNoCache)?;
            let (mut frame, mut options) = (None, None);
            encoder.CreateNewFrame(&mut frame, &mut options)?;
            let frame = frame.ok_or_else(|| {
                windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL)
            })?;
            let options = options.ok_or_else(|| {
                windows::core::Error::from_hresult(windows::Win32::Foundation::E_FAIL)
            })?;
            let property = PROPBAG2 {
                pstrName: PWSTR(w!("ImageQuality").as_ptr().cast_mut()),
                ..Default::default()
            };
            let mut quality = VARIANT::default();
            let value = &mut *quality.Anonymous.Anonymous;
            value.vt = VT_R4;
            value.Anonymous.fltVal = 0.8;
            options.Write(1, &property, &quality)?;
            let sampling = PROPBAG2 {
                pstrName: PWSTR(w!("JpegYCrCbSubsampling").as_ptr().cast_mut()),
                ..Default::default()
            };
            let mut subsampling = VARIANT::default();
            let value = &mut *subsampling.Anonymous.Anonymous;
            value.vt = VT_UI1;
            value.Anonymous.bVal = WICJpegYCrCbSubsampling420.0 as u8;
            options.Write(1, &sampling, &subsampling)?;
            frame.Initialize(&options)?;
            frame.SetSize(width as u32, height as u32)?;
            let mut format: GUID = GUID_WICPixelFormat24bppBGR;
            frame.SetPixelFormat(&mut format)?;
            if format != GUID_WICPixelFormat24bppBGR {
                return Err(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::E_FAIL,
                ));
            }
            frame.WritePixels(height as u32, width as u32 * 3, pixels)?;
            frame.Commit()?;
            encoder.Commit()?;
            let mut stat = STATSTG::default();
            stream.Stat(&mut stat, STATFLAG_NONAME)?;
            if stat.cbSize > 4 * 1024 * 1024 {
                return Err(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::E_OUTOFMEMORY,
                ));
            }
            out.resize(stat.cbSize as usize, 0);
            stream.Seek(0, STREAM_SEEK_SET, None)?;
            let mut read = 0;
            stream
                .Read(out.as_mut_ptr().cast(), out.len() as u32, Some(&mut read))
                .ok()?;
            if read as usize != out.len() {
                return Err(windows::core::Error::from_hresult(
                    windows::Win32::Foundation::E_FAIL,
                ));
            }
        }
        Ok(())
    }
}
thread_local! { static ENCODER: RefCell<Option<Encoder>> = const { RefCell::new(None) }; }

pub(crate) fn encode(
    pixels: &[u8],
    width: u16,
    height: u16,
    bgr: bool,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    if width == 0 || height == 0 || pixels.len() != width as usize * height as usize * 3 {
        return Err("JPEG input dimensions do not match the pixel buffer".into());
    }
    ENCODER.with(|slot| {
        let mut encoder = slot.borrow_mut();
        if encoder.is_none() {
            *encoder = Some(Encoder::new().map_err(|e| e.to_string())?);
        }
        encoder
            .as_mut()
            .unwrap()
            .encode(pixels, width, height, bgr, out)
            .map_err(|e| e.to_string())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn jpeg_decodes_rgb_and_bgr_without_channel_reversal() {
        for (bgr, color) in [(false, [230, 20, 10]), (true, [10, 20, 230])] {
            let input = color.repeat(16 * 16);
            let mut jpeg = Vec::with_capacity(65536);
            let ptr = jpeg.as_ptr();
            encode(&input, 16, 16, bgr, &mut jpeg).unwrap();
            assert_eq!(ptr, jpeg.as_ptr());
            ENCODER.with(|slot| unsafe {
                let encoder = slot.borrow();
                let factory = &encoder.as_ref().unwrap().factory;
                let stream = factory.CreateStream().unwrap();
                stream.InitializeFromMemory(&jpeg).unwrap();
                let decoder = factory
                    .CreateDecoderFromStream(
                        &stream,
                        std::ptr::null(),
                        WICDecodeMetadataCacheOnLoad,
                    )
                    .unwrap();
                let frame = decoder.GetFrame(0).unwrap();
                let converter = factory.CreateFormatConverter().unwrap();
                converter
                    .Initialize(
                        &frame,
                        &GUID_WICPixelFormat24bppRGB,
                        WICBitmapDitherTypeNone,
                        None,
                        0.0,
                        WICBitmapPaletteTypeCustom,
                    )
                    .unwrap();
                let mut decoded = vec![0; 16 * 16 * 3];
                converter
                    .CopyPixels(std::ptr::null(), 48, &mut decoded)
                    .unwrap();
                for pixel in decoded.chunks_exact(3) {
                    assert!(
                        pixel[0] > 200 && pixel[1] < 40 && pixel[2] < 40,
                        "{pixel:?}"
                    );
                }
            });
        }
        assert!(encode(&[], 0, 0, true, &mut Vec::new()).is_err());
        assert!(encode(&[1, 2], 1, 1, true, &mut Vec::new()).is_err());
    }
}
