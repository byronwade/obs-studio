//! Read-only full-mix RMS tap. Callback storage is fixed and owned by OBS's owner.
use libobs_sys as ffi;
use std::{
    ffi::c_void,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Instant,
};

struct Meter {
    db: AtomicU64,
    sampled_at: AtomicU64,
    origin: Instant,
}
impl Meter {
    fn new() -> Self {
        Self {
            db: AtomicU64::new(f64::NAN.to_bits()),
            sampled_at: AtomicU64::new(0),
            origin: Instant::now(),
        }
    }
    fn now(&self) -> u64 {
        self.origin.elapsed().as_millis() as u64 + 1
    }
    fn value(&self) -> Option<f64> {
        let at = self.sampled_at.load(Ordering::Acquire);
        let db = f64::from_bits(self.db.load(Ordering::Relaxed));
        (at > 0 && self.now().saturating_sub(at) <= 1500 && db.is_finite()).then_some(db)
    }
}
unsafe extern "C" fn audio_mix(param: *mut c_void, _mix: usize, data: *mut ffi::audio_data) {
    if param.is_null() || data.is_null() {
        return;
    }
    let meter = &*param.cast::<Meter>();
    let data = &*data;
    let count = data.frames as usize;
    if count == 0 || count > 48000 || data.data[0].is_null() || data.data[1].is_null() {
        return;
    }
    let mut sum = 0f64;
    for channel in 0..2 {
        for sample in std::slice::from_raw_parts(data.data[channel].cast::<f32>(), count) {
            if !sample.is_finite() {
                meter.db.store(f64::NAN.to_bits(), Ordering::Relaxed);
                return;
            }
            sum += f64::from(*sample).powi(2);
        }
    }
    let rms = (sum / (2 * count) as f64).sqrt();
    let db = 20. * rms.max(1e-6).log10();
    meter.db.store(db.to_bits(), Ordering::Relaxed);
    meter.sampled_at.store(meter.now(), Ordering::Release);
}
pub(crate) struct ProgramAudio {
    lib: Arc<ffi::ObsLibrary>,
    audio: *mut ffi::audio_t,
    meter: Box<Meter>,
}
impl ProgramAudio {
    pub(crate) fn start(lib: Arc<ffi::ObsLibrary>) -> Result<Self, String> {
        let connect = lib
            .optional
            .audio_output_connect
            .ok_or("Master audio tap unavailable")?;
        lib.optional
            .audio_output_disconnect
            .ok_or("Master audio disconnect unavailable")?;
        let audio = unsafe { (lib.obs_get_audio)() };
        if audio.is_null() {
            return Err("Master audio unavailable".into());
        }
        let mut meter = Box::new(Meter::new());
        let conversion = ffi::audio_convert_info {
            samples_per_sec: 48000,
            format: ffi::AUDIO_FORMAT_FLOAT_PLANAR,
            speakers: ffi::SPEAKERS_STEREO,
            allow_clipping: false,
        };
        // Track 3 is Studio's full mix. Conversion fixes plane count and format.
        if !unsafe {
            connect(
                audio,
                2,
                &conversion,
                Some(audio_mix),
                (&mut *meter as *mut Meter).cast(),
            )
        } {
            return Err("Master audio tap rejected".into());
        }
        Ok(Self { lib, audio, meter })
    }
    pub(crate) fn db(&self) -> Option<f64> {
        self.meter.value()
    }
}
impl Drop for ProgramAudio {
    fn drop(&mut self) {
        if let Some(disconnect) = self.lib.optional.audio_output_disconnect {
            unsafe {
                disconnect(
                    self.audio,
                    2,
                    Some(audio_mix),
                    (&mut *self.meter as *mut Meter).cast(),
                );
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reads_the_summed_mix_and_rejects_invalid_or_stale_samples() {
        let mut meter = Meter::new();
        assert_eq!(meter.value(), None);
        let mut left = [0.25f32; 64];
        let mut right = [0.25f32; 64];
        let mut data: ffi::audio_data = unsafe { std::mem::zeroed() };
        data.frames = 64;
        data.data[0] = left.as_mut_ptr().cast();
        data.data[1] = right.as_mut_ptr().cast();
        unsafe {
            audio_mix((&mut meter as *mut Meter).cast(), 2, &mut data);
        }
        assert!((meter.value().unwrap() + 12.0412).abs() < 0.001);
        left.fill(0.);
        right.fill(0.);
        unsafe {
            audio_mix((&mut meter as *mut Meter).cast(), 2, &mut data);
        }
        assert_eq!(meter.value(), Some(-120.));
        left[0] = f32::NAN;
        unsafe {
            audio_mix((&mut meter as *mut Meter).cast(), 2, &mut data);
        }
        assert_eq!(meter.value(), None);
        meter.db.store((-12f64).to_bits(), Ordering::Relaxed);
        meter.sampled_at.store(1, Ordering::Relaxed);
        meter.origin = Instant::now() - std::time::Duration::from_secs(2);
        assert_eq!(meter.value(), None);
    }
}
