use crate::*;
use libobs_sys as ffi;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ffi::{c_void, CStr, CString},
    path::Path,
    ptr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

macro_rules! optional {
    ($lib:expr, $symbol:ident) => {
        $lib.optional.$symbol.ok_or_else(|| {
            Error::Native(concat!(stringify!($symbol), " is unavailable in this runtime").into())
        })?
    };
}
#[path = "native_features.rs"]
mod native_features;
use native_features::NativeFeatures;
#[path = "native_cameras.rs"]
mod native_cameras;

fn module_for_source(id: &str) -> Option<&'static str> {
    match id {
        "text_gdiplus" | "text_gdiplus_v2" | "text_gdiplus_v3" => Some("obs-text"),
        "text_ft2_source" | "text_ft2_source_v2" => Some("text-freetype2"),
        "ffmpeg_source" => Some("obs-ffmpeg"),
        "droidcam_obs" => Some("droidcam-obs"),
        _ => None,
    }
}
fn c(text: &str) -> Result<CString> {
    CString::new(text).map_err(|_| Error::Invalid("interior NUL in OBS argument".into()))
}
fn path_c(path: &Path) -> Result<CString> {
    // Rust canonicalize uses the extended-length prefix. OBS's UTF-8 file
    // helpers do not accept the slash-normalized //?/C:/ form.
    let text = path.to_string_lossy();
    c(&text
        .strip_prefix(r"\\?\")
        .unwrap_or(&text)
        .replace('\\', "/"))
}
fn vec2(value: [f32; 2]) -> ffi::vec2 {
    let mut v: ffi::vec2 = unsafe { std::mem::zeroed() };
    // vec2 is a C union containing exactly two floats (verified by ABI tests).
    unsafe {
        ptr::copy_nonoverlapping(value.as_ptr(), (&mut v as *mut ffi::vec2).cast::<f32>(), 2)
    };
    v
}
struct Data<'a> {
    lib: &'a ffi::ObsLibrary,
    raw: *mut ffi::obs_data_t,
}
impl<'a> Data<'a> {
    fn new(lib: &'a ffi::ObsLibrary, value: &serde_json::Value) -> Result<Self> {
        let json = c(&serde_json::to_string(value)?)?;
        let raw = unsafe { (lib.obs_data_create_from_json)(json.as_ptr()) };
        if raw.is_null() {
            return Err(Error::Native("obs_data_create_from_json failed".into()));
        }
        Ok(Self { lib, raw })
    }
}
impl Drop for Data<'_> {
    fn drop(&mut self) {
        unsafe { (self.lib.obs_data_release)(self.raw) }
    }
}
/// Owns exactly one native reference/property allocation, including early errors.
struct Owned<T> {
    raw: *mut T,
    release: unsafe extern "C" fn(*mut T),
}
impl<T> Owned<T> {
    fn new(raw: *mut T, release: unsafe extern "C" fn(*mut T)) -> Self {
        Self { raw, release }
    }
}
impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        if !self.raw.is_null() {
            unsafe { (self.release)(self.raw) }
        }
    }
}

struct Output {
    lib: Arc<ffi::ObsLibrary>,
    raw: *mut ffi::obs_output_t,
    encoders: Vec<*mut ffi::obs_encoder_t>,
    service: *mut ffi::obs_service_t,
}
impl Drop for Output {
    fn drop(&mut self) {
        unsafe {
            if !self.raw.is_null() {
                (self.lib.obs_output_release)(self.raw);
                // Output destruction joins its capture thread, including the
                // muxer's final file flush. Do not dispatch a half-written file.
                (self.lib.obs_wait_for_destroy_queue)();
            }
            for encoder in self.encoders.drain(..) {
                (self.lib.obs_encoder_release)(encoder);
            }
            if !self.service.is_null() {
                if let Some(release) = self.lib.optional.obs_service_release {
                    release(self.service);
                }
            }
            (self.lib.obs_wait_for_destroy_queue)();
        }
    }
}

type MeterReading = Mutex<Option<(Instant, f32)>>;
// OBS provides eight valid channel entries. Silence may be negative infinity;
// sanitize it before exposing a JSON number. This callback never calls libobs.
unsafe extern "C" fn meter_updated(
    param: *mut c_void,
    _magnitude: *const f32,
    peak: *const f32,
    _input: *const f32,
) {
    if param.is_null() || peak.is_null() {
        return;
    }
    let reading = unsafe { &*param.cast::<MeterReading>() };
    let value = unsafe { std::slice::from_raw_parts(peak, 8) }
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .fold(-96.0f32, f32::max)
        .clamp(-96.0, 26.0);
    if let Ok(mut r) = reading.lock() {
        *r = Some((Instant::now(), value));
    }
}
struct SourceMeter {
    lib: Arc<ffi::ObsLibrary>,
    raw: *mut ffi::obs_volmeter_t,
    reading: Box<MeterReading>,
}
impl SourceMeter {
    fn new(lib: Arc<ffi::ObsLibrary>, source: *mut ffi::obs_source_t) -> Option<Self> {
        if unsafe { (lib.obs_source_get_output_flags)(source) } & ffi::OBS_SOURCE_AUDIO == 0 {
            return None;
        }
        let raw = unsafe { (lib.obs_volmeter_create)(ffi::OBS_FADER_LOG) };
        if raw.is_null() {
            return None;
        }
        let mut meter = Self {
            lib,
            raw,
            reading: Box::new(Mutex::new(None)),
        };
        let param = (&mut *meter.reading as *mut MeterReading).cast();
        unsafe {
            (meter.lib.obs_volmeter_add_callback)(raw, Some(meter_updated), param);
        }
        if !unsafe { (meter.lib.obs_volmeter_attach_source)(raw, source) } {
            return None;
        }
        Some(meter)
    }
    fn peak(&self) -> Option<f32> {
        self.reading
            .lock()
            .ok()?
            .as_ref()
            .filter(|(time, _)| time.elapsed() < Duration::from_millis(750))
            .map(|(_, v)| *v)
    }
}
impl Drop for SourceMeter {
    fn drop(&mut self) {
        let param = (&mut *self.reading as *mut MeterReading).cast();
        // Removal synchronizes against active callbacks before freeing reading.
        unsafe {
            (self.lib.obs_volmeter_remove_callback)(self.raw, Some(meter_updated), param);
            (self.lib.obs_volmeter_detach_source)(self.raw);
            (self.lib.obs_volmeter_destroy)(self.raw);
        }
    }
}

/// Thread-affine libobs host in this process. Never attaches to obs64.exe.
/// Constructing it initializes a separate GPU/audio context and loads studio modules.
pub struct LibObsBackend {
    lib: Arc<ffi::ObsLibrary>,
    pub paths: ffi::ObsRuntimePaths,
    pub module_failures: Vec<String>,
    scenes: BTreeMap<String, *mut ffi::obs_scene_t>,
    sources: BTreeMap<String, *mut ffi::obs_source_t>,
    items: BTreeMap<String, *mut ffi::obs_sceneitem_t>,
    meters: BTreeMap<String, SourceMeter>,
    output: Option<Output>,
    features: NativeFeatures,
    video: ([u32; 2], u32),
    capability_cache: RefCell<Option<Value>>,
    deferred_modules: RefCell<BTreeSet<String>>,
    _session: ffi::ObsSession,
}
impl LibObsBackend {
    pub(super) fn prepare_mux_helper(&self) -> Result<()> {
        // OBS resolves this helper beside the host executable. Reuse the
        // installed runtime's exact helper, and give its child DLL loader the
        // same runtime directory; no OBS installation files are changed.
        let directory = self
            .paths
            .dll
            .parent()
            .ok_or_else(|| Error::Native("OBS binary directory unavailable".into()))?;
        let source = directory.join("obs-ffmpeg-mux.exe");
        let executable = std::env::current_exe()?;
        let destination = executable
            .parent()
            .ok_or_else(|| Error::Native("Studio binary directory unavailable".into()))?
            .join("obs-ffmpeg-mux.exe");
        if source != destination {
            let bytes = std::fs::read(&source)?;
            if std::fs::read(&destination).ok().as_deref() != Some(bytes.as_slice()) {
                std::fs::write(&destination, bytes)?;
            }
        }
        let mut paths = vec![directory.to_path_buf()];
        if let Some(existing) = std::env::var_os("PATH") {
            paths.extend(std::env::split_paths(&existing).filter(|p| p != directory));
        }
        let path = std::env::join_paths(paths).map_err(|e| Error::Native(e.to_string()))?;
        std::env::set_var("PATH", path);
        Ok(())
    }
    pub fn new(paths: ffi::ObsRuntimePaths) -> Result<Self> {
        let lib = Arc::new(ffi::ObsLibrary::load(&paths.dll)?);
        let session = ffi::ObsSession::start(lib.clone())?;
        let mut backend = Self {
            lib,
            paths,
            module_failures: vec![],
            scenes: BTreeMap::new(),
            sources: BTreeMap::new(),
            items: BTreeMap::new(),
            meters: BTreeMap::new(),
            output: None,
            features: NativeFeatures::default(),
            video: ([1920, 1080], 30),
            capability_cache: RefCell::new(None),
            deferred_modules: RefCell::new(BTreeSet::new()),
            _session: session,
        };
        let mut data_path = backend.paths.data.join("libobs");
        data_path.push("");
        let data = path_c(&data_path)?;
        unsafe {
            (backend.lib.obs_add_data_path)(data.as_ptr());
        }
        backend.reset_video([1920, 1080], 30)?;
        let audio = ffi::obs_audio_info {
            samples_per_sec: 48000,
            speakers: ffi::SPEAKERS_STEREO,
        };
        if !unsafe { (backend.lib.obs_reset_audio)(&audio) } {
            return Err(Error::Native("audio initialization failed".into()));
        }
        backend.configure_modules()?;
        Ok(backend)
    }
    pub fn library(&self) -> Arc<ffi::ObsLibrary> {
        self.lib.clone()
    }
    pub fn load_default() -> Result<Self> {
        Self::new(ffi::ObsRuntimePaths::discover()?)
    }
    fn configure_modules(&mut self) -> Result<()> {
        // Register ALL locations before discovery and initialization. Core 33.x
        // modules live in per-module directories; third-party modules use bin/64bit.
        for plugin in &self.paths.plugins {
            let bin = path_c(plugin.dll_path.parent().unwrap())?;
            let data = path_c(&plugin.data_path)?;
            unsafe {
                if plugin.origin == "core" {
                    let legacy_data =
                        path_c(&self.paths.data.join("obs-plugins").join(&plugin.name))?;
                    (self.lib.obs_add_module_path)(bin.as_ptr(), legacy_data.as_ptr());
                }
                (self.lib.obs_add_module_path)(bin.as_ptr(), data.as_ptr());
            }
        }
        unsafe {
            (self.lib.obs_load_all_modules)();
        }
        // In OBS 33 these legacy entry points are compatibility no-ops. A
        // standalone host must open/init its discovered packages explicitly.
        for plugin in self.paths.plugins.clone() {
            // These packages require OBS's Qt frontend callbacks (or CEF host).
            // Loading them in a Tauri host can abort the entire process. Their
            // paths remain registered; capability inventory reports the reason.
            if matches!(
                plugin.name.as_str(),
                "frontend-tools"
                    | "obs-websocket"
                    | "obs-multi-rtmp"
                    | "obs-browser"
                    | "decklink-output-ui"
                    | "aja-output-ui"
            ) {
                self.module_failures
                    .push(format!("{}: requires the OBS Qt/CEF frontend", plugin.name));
                continue;
            }
            // These modules eagerly create large codec/font worker pools on this
            // host. Capture needs none of them; load on explicit feature demand.
            if matches!(
                plugin.name.as_str(),
                "droidcam-obs"
                    | "obs-qsv11"
                    | "obs-text"
                    | "text-freetype2"
                    | "enc-amf"
                    | "obs-nvenc"
                    | "obs-webrtc"
                    | "obs-ffmpeg"
            ) {
                self.deferred_modules
                    .borrow_mut()
                    .insert(plugin.name.clone());
                continue;
            }
            // The installed service catalogue module starts an internet updater.
            // Defer it until an explicit streaming configuration requests it.
            if plugin.name == "rtmp-services" {
                continue;
            }
            // Core directories can also contain CEF dependency DLLs.
            if plugin.origin == "core"
                && plugin
                    .dll_path
                    .parent()
                    .and_then(|p| p.file_name())
                    .is_some_and(|n| n != plugin.name.as_str())
            {
                continue;
            }
            let mut module = ptr::null_mut();
            let bin = path_c(&plugin.dll_path)?;
            let data = path_c(&plugin.data_path)?;
            unsafe {
                let code = (self.lib.obs_open_module)(&mut module, bin.as_ptr(), data.as_ptr());
                if code != 0 || module.is_null() || !(self.lib.obs_init_module)(module) {
                    self.module_failures
                        .push(format!("{}: load/init code {code}", plugin.name));
                }
            }
        }
        unsafe {
            (self.lib.obs_post_load_modules)();
        }
        Ok(())
    }
    pub(super) fn ensure_module(&self, name: &str) -> Result<()> {
        if !self.deferred_modules.borrow().contains(name) {
            return Ok(());
        }
        let plugin = self
            .paths
            .plugins
            .iter()
            .find(|p| p.name == name)
            .ok_or_else(|| Error::Native(format!("Module {name} is not installed")))?;
        let bin = path_c(&plugin.dll_path)?;
        let data = path_c(&plugin.data_path)?;
        let mut module = ptr::null_mut();
        unsafe {
            let code = (self.lib.obs_open_module)(&mut module, bin.as_ptr(), data.as_ptr());
            if code != 0 || module.is_null() || !(self.lib.obs_init_module)(module) {
                return Err(Error::Native(format!(
                    "Module {name} initialization failed ({code})"
                )));
            }
            (self.lib.obs_post_load_modules)();
        }
        self.deferred_modules.borrow_mut().remove(name);
        self.capability_cache.borrow_mut().take();
        Ok(())
    }
    fn reset_video(&mut self, resolution: [u32; 2], fps: u32) -> Result<()> {
        let graphics = path_c(&self.paths.dll.parent().unwrap().join("libobs-d3d11.dll"))?;
        let mut info = ffi::obs_video_info {
            graphics_module: graphics.as_ptr(),
            fps_num: fps,
            fps_den: 1,
            base_width: resolution[0],
            base_height: resolution[1],
            output_width: resolution[0],
            output_height: resolution[1],
            output_format: ffi::VIDEO_FORMAT_NV12,
            adapter: 0,
            gpu_conversion: true,
            colorspace: ffi::VIDEO_CS_709,
            range: ffi::VIDEO_RANGE_PARTIAL,
            scale_type: ffi::OBS_SCALE_BICUBIC,
        };
        let code = unsafe { (self.lib.obs_reset_video)(&mut info) };
        if code != 0 {
            return Err(Error::Native(format!(
                "video initialization failed: {code}"
            )));
        }
        // OBS's Qt frontend normally sets these after reset. A standalone host
        // otherwise leaves zero luminance levels, turning HDR display capture black.
        unsafe {
            (optional!(self.lib, obs_set_video_levels))(300., 1000.);
        }
        self.video = (resolution, fps);
        Ok(())
    }
    fn source(&self, id: &str) -> Result<*mut ffi::obs_source_t> {
        self.sources
            .get(id)
            .copied()
            .ok_or_else(|| Error::NotFound(id.into()))
    }
    fn output_error(&self, output: *mut ffi::obs_output_t) -> String {
        let p = unsafe { (self.lib.obs_output_get_last_error)(output) };
        if p.is_null() {
            "output failed".into()
        } else {
            unsafe { CStr::from_ptr(p).to_string_lossy().into_owned() }
        }
    }
}
impl StudioBackend for LibObsBackend {
    fn feature(&mut self, op: &str, args: &Value) -> Result<Value> {
        if op.starts_with("phase4_") {
            return self.camera_feature(op, args);
        }
        if op == "configure_stream"
            && !self.native_capabilities()["service_types"]
                .as_array()
                .is_some_and(|s| s.iter().any(|id| id == "rtmp_custom"))
        {
            // Service catalogue updates are permitted only after the user
            // explicitly requests networking through the stream controls.
            if let Some(plugin) = self
                .paths
                .plugins
                .iter()
                .find(|p| p.name == "rtmp-services")
            {
                let mut module = ptr::null_mut();
                let bin = path_c(&plugin.dll_path)?;
                let data = path_c(&plugin.data_path)?;
                unsafe {
                    let code = (self.lib.obs_open_module)(&mut module, bin.as_ptr(), data.as_ptr());
                    if code != 0 || module.is_null() || !(self.lib.obs_init_module)(module) {
                        return Err(Error::Native(
                            "RTMP service module could not initialize".into(),
                        ));
                    }
                }
            }
        }
        if op == "configure_stream" {
            self.capability_cache.borrow_mut().take();
        }
        self.feature_operation(op, args)
    }
    fn capabilities(&self) -> Value {
        self.native_capabilities()
    }
    fn pending_hotkeys(&mut self) -> Vec<String> {
        self.features
            .hotkey_queue
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default()
    }

    fn source_peak_db(&self, source_id: &str) -> Option<f32> {
        self.meters.get(source_id)?.peak()
    }
    fn select_scene(&mut self, scene_id: &str) -> Result<()> {
        let scene = *self
            .scenes
            .get(scene_id)
            .ok_or_else(|| Error::NotFound(scene_id.into()))?;
        unsafe {
            let source = (self.lib.obs_scene_get_source)(scene);
            if !self.features.transition.is_null() {
                (optional!(self.lib, obs_transition_set))(self.features.transition, source);
                (self.lib.obs_set_output_source)(0, self.features.transition);
            } else {
                (self.lib.obs_set_output_source)(0, source);
            }
        }
        self.features.program = Some(scene_id.into());
        Ok(())
    }
    fn update_filter(&mut self, source_id: &str, filter: &FilterSpec, enabled: bool) -> Result<()> {
        let source = self.source(source_id)?;
        let name = c(&filter.name)?;
        let raw = unsafe { (self.lib.obs_source_get_filter_by_name)(source, name.as_ptr()) };
        let _reference = Owned::new(raw, self.lib.obs_source_release);
        if raw.is_null() {
            return Err(Error::NotFound(filter.name.clone()));
        }
        if enabled {
            let data = Data::new(&self.lib, &filter.settings)?;
            unsafe {
                (optional!(self.lib, obs_source_update))(raw, data.raw);
            }
        } else {
            unsafe {
                (optional!(self.lib, obs_source_filter_remove))(source, raw);
            }
        }
        Ok(())
    }
    fn name(&self) -> &str {
        "libobs"
    }
    fn obs_version(&self) -> String {
        self.lib.version_string()
    }
    fn create_scene(&mut self, scene: &SceneInfo) -> Result<()> {
        let name = c(&scene.name)?;
        let raw = unsafe { (self.lib.obs_scene_create)(name.as_ptr()) };
        if raw.is_null() {
            return Err(Error::Native("scene creation failed".into()));
        }
        if self.scenes.is_empty() {
            unsafe {
                (self.lib.obs_set_output_source)(0, (self.lib.obs_scene_get_source)(raw));
            }
        }
        self.scenes.insert(scene.id.clone(), raw);
        Ok(())
    }
    fn add_source(&mut self, scene_id: &str, item: &SceneItem) -> Result<()> {
        let scene = *self
            .scenes
            .get(scene_id)
            .ok_or_else(|| Error::NotFound(scene_id.into()))?;
        if let Some(module) = module_for_source(item.source.kind.obs_id()) {
            self.ensure_module(module)?;
        }
        let id = c(item.source.kind.obs_id())?;
        let name = c(&item.source.name)?;
        let data = Data::new(&self.lib, &item.source.settings)?;
        let source = if item.source.kind.obs_id() == "scene" {
            let scene = *self
                .scenes
                .get(&item.source.id)
                .ok_or_else(|| Error::NotFound(item.source.id.clone()))?;
            unsafe {
                (optional!(self.lib, obs_source_get_ref))((self.lib.obs_scene_get_source)(scene))
            }
        } else {
            unsafe {
                (self.lib.obs_source_create)(id.as_ptr(), name.as_ptr(), data.raw, ptr::null_mut())
            }
        };
        if source.is_null() {
            return Err(Error::Native(format!(
                "source {} unavailable; module failures: {:?}",
                item.source.kind.obs_id(),
                self.module_failures
            )));
        }
        let raw = unsafe { (self.lib.obs_scene_add)(scene, source) };
        if raw.is_null() {
            unsafe {
                (self.lib.obs_source_release)(source);
            }
            return Err(Error::Native("scene add failed".into()));
        }
        if let Some(previous) = self.sources.insert(item.source.id.clone(), source) {
            unsafe {
                (self.lib.obs_source_release)(previous);
            }
        }
        if let Some(meter) = SourceMeter::new(self.lib.clone(), source) {
            self.meters.insert(item.source.id.clone(), meter);
        }
        self.items.insert(item.id.clone(), raw);
        drop(data);
        self.set_transform(&item.id, &item.transform)?;
        self.set_audio_tracks(&item.source.id, &item.source.audio)
    }
    fn set_transform(&mut self, id: &str, t: &TransformSpec) -> Result<()> {
        t.validate()?;
        let raw = *self
            .items
            .get(id)
            .ok_or_else(|| Error::NotFound(id.into()))?;
        let crop = ffi::obs_sceneitem_crop {
            left: t.crop.left as i32,
            top: t.crop.top as i32,
            right: t.crop.right as i32,
            bottom: t.crop.bottom as i32,
        };
        unsafe {
            (self.lib.obs_sceneitem_set_pos)(raw, &vec2(t.pos));
            (self.lib.obs_sceneitem_set_scale)(raw, &vec2(t.scale));
            (self.lib.obs_sceneitem_set_rot)(raw, t.rot);
            (self.lib.obs_sceneitem_set_crop)(raw, &crop);
            (self.lib.obs_sceneitem_set_bounds)(raw, &vec2(t.bounds));
            (self.lib.obs_sceneitem_set_bounds_type)(
                raw,
                t.bounds_type.obs_value() as ffi::obs_bounds_type,
            );
            (optional!(self.lib, obs_sceneitem_set_bounds_alignment))(raw, 0);
            (self.lib.obs_sceneitem_set_visible)(raw, t.visible);
            (optional!(self.lib, obs_sceneitem_set_order_position))(raw, t.order);
        }
        Ok(())
    }
    fn add_filter(&mut self, id: &str, filter: &FilterSpec) -> Result<()> {
        let source = self.source(id)?;
        let id = c(filter.kind.obs_id())?;
        let name = c(&filter.name)?;
        let data = Data::new(&self.lib, &filter.settings)?;
        unsafe {
            let raw =
                (self.lib.obs_source_create)(id.as_ptr(), name.as_ptr(), data.raw, ptr::null_mut());
            if raw.is_null() {
                return Err(Error::Native(format!(
                    "filter {} unavailable",
                    filter.kind.obs_id()
                )));
            }
            (self.lib.obs_source_filter_add)(source, raw);
            (self.lib.obs_source_release)(raw);
        }
        Ok(())
    }
    fn set_audio_tracks(&mut self, id: &str, a: &AudioTrackConfig) -> Result<()> {
        a.validate()?;
        let source = self.source(id)?;
        unsafe {
            (self.lib.obs_source_set_audio_mixers)(source, tracks_to_mask(&a.tracks)?);
            (self.lib.obs_source_set_volume)(source, a.linear_volume());
            (self.lib.obs_source_set_muted)(source, a.muted);
            (optional!(self.lib, obs_source_set_sync_offset))(source, a.sync_offset_ms * 1_000_000);
        }
        Ok(())
    }
    fn start_recording(&mut self, config: &RecordingConfig) -> Result<()> {
        config.validate()?;
        self.prepare_mux_helper()?;
        self.ensure_module("obs-ffmpeg")?;
        if self.output.is_some() {
            return Err(Error::State("recording already active".into()));
        }
        if !self.features.video_configured && self.video != (config.resolution, config.fps) {
            self.reset_video(config.resolution, config.fps)?;
        }
        std::fs::create_dir_all(config.output_path.parent().unwrap())?;
        let settings = Data::new(
            &self.lib,
            &serde_json::json!({"path":config.output_path,"allow_overwrite":false}),
        )?;
        let output_id = c(match config.container {
            RecordingContainer::HybridMp4 => "mp4_output",
            RecordingContainer::Mkv | RecordingContainer::Mp4 | RecordingContainer::Mov => {
                "ffmpeg_muxer"
            }
        })?;
        let name = c("LogicCut Recording")?;
        let raw = unsafe {
            (self.lib.obs_output_create)(
                output_id.as_ptr(),
                name.as_ptr(),
                settings.raw,
                ptr::null_mut(),
            )
        };
        if raw.is_null() {
            return Err(Error::Native("recording output unavailable".into()));
        }
        let mut output = Output {
            lib: self.lib.clone(),
            raw,
            encoders: vec![],
            service: ptr::null_mut(),
        };
        let encoder_id = c(&if self.features.encoder_configured {
            self.resolve_encoder(&self.features.encoder.encoder_id)?
        } else {
            self.resolve_encoder(config.encoder.obs_id())?
        })?;
        let encoder_settings = Data::new(
            &self.lib,
            &serde_json::json!({"rate_control":if self.features.encoder.encoder_id=="obs_x264"&&self.features.encoder.rate_control=="CQP"{"CRF"}else{&self.features.encoder.rate_control},"bitrate":self.features.encoder.bitrate_kbps,"cqp":self.features.encoder.cqp,"cq":self.features.encoder.cqp,"crf":self.features.encoder.cqp,"keyint_sec":self.features.encoder.keyframe_seconds,"preset":self.features.encoder.preset}),
        )?;
        unsafe {
            let video = (self.lib.obs_video_encoder_create)(
                encoder_id.as_ptr(),
                name.as_ptr(),
                encoder_settings.raw,
                ptr::null_mut(),
            );
            if video.is_null() {
                return Err(Error::Native(format!(
                    "encoder {} unavailable on this GPU/runtime",
                    config.encoder.obs_id()
                )));
            }
            output.encoders.push(video);
            (self.lib.obs_encoder_set_video)(video, (self.lib.obs_get_video)());
            (self.lib.obs_output_set_video_encoder)(raw, video);
            let aac = c("ffmpeg_aac")?;
            for (index, track) in config.audio_tracks.iter().enumerate() {
                let audio_name = c(&format!("Track {track}"))?;
                let audio_settings = Data::new(&self.lib, &serde_json::json!({"bitrate":192}))?;
                let audio = (self.lib.obs_audio_encoder_create)(
                    aac.as_ptr(),
                    audio_name.as_ptr(),
                    audio_settings.raw,
                    (*track - 1) as usize,
                    ptr::null_mut(),
                );
                if audio.is_null() {
                    return Err(Error::Native("AAC encoder unavailable".into()));
                }
                output.encoders.push(audio);
                (self.lib.obs_encoder_set_audio)(audio, (self.lib.obs_get_audio)());
                (self.lib.obs_output_set_audio_encoder)(raw, audio, index);
            }
            if !(self.lib.obs_output_start)(raw) {
                return Err(Error::Native(self.output_error(raw)));
            }
        }
        self.features.recording_path = Some(config.output_path.clone());
        self.output = Some(output);
        Ok(())
    }
    fn stop_recording(&mut self) -> Result<()> {
        if self.output.is_none() && self.features.encoder.auto_remux {
            if let Some(path) = self.features.recording_path.clone() {
                self.remux_recording(&path)?;
                self.features.recording_path = None;
                return Ok(());
            }
        }
        let output = self
            .output
            .as_ref()
            .ok_or_else(|| Error::State("no recording output".into()))?;
        unsafe {
            (self.lib.obs_output_stop)(output.raw);
        }
        // OBS stops asynchronously. Retain every handle until finalization finishes.
        let deadline = Instant::now() + Duration::from_secs(15);
        while unsafe { (self.lib.obs_output_active)(output.raw) } {
            if Instant::now() >= deadline {
                return Err(Error::Native(
                    "recording is still finalizing; retry stop".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.output.take();
        if self.features.encoder.auto_remux {
            if let Some(path) = self
                .features
                .recording_path
                .clone()
                .filter(|p| p.extension().is_some_and(|e| e == "mkv" || e == "mov"))
            {
                self.remux_recording(&path)?;
            }
        }
        self.features.recording_path = None;
        Ok(())
    }
}
impl Drop for LibObsBackend {
    fn drop(&mut self) {
        let trace = std::env::var_os("LOGICCUT_CLEANUP_TRACE").is_some();
        if trace {
            eprintln!("cleanup: features begin");
        }
        self.drop_features();
        if trace {
            eprintln!("cleanup: features done");
        }
        if self.output.is_some() && self.stop_recording().is_err() {
            if let Some(output) = self.output.as_ref() {
                unsafe {
                    (self.lib.obs_output_force_stop)(output.raw);
                }
            }
        }
        self.output.take();
        self.meters.clear();
        if trace {
            eprintln!("cleanup: meters done");
        }
        unsafe {
            (self.lib.obs_set_output_source)(0, ptr::null_mut());
            if trace {
                eprintln!("cleanup: program cleared");
            }
            for scene in self.scenes.values() {
                // OBS 33 canvases retain scenes. Release the canvas reference
                // before shutting video down, so capture threads cannot outlive
                // the video mix they submit frames to.
                if let Some(remove) = self.lib.optional.obs_source_remove {
                    remove((self.lib.obs_scene_get_source)(*scene));
                }
                (self.lib.obs_scene_release)(*scene);
            }
            if trace {
                eprintln!("cleanup: scenes released");
            }
            for source in self.sources.values() {
                if let Some(remove) = self.lib.optional.obs_source_remove {
                    remove(*source);
                }
                (self.lib.obs_source_release)(*source);
            }
            if trace {
                eprintln!("cleanup: sources released");
            }
            (self.lib.obs_wait_for_destroy_queue)();
            if trace {
                eprintln!("cleanup: destruction queue drained");
            }
        }
        // _session shuts down only after all resources above are released.
    }
}
#[cfg(test)]
mod meter_tests {
    use super::*;
    #[test]
    fn text_features_resolve_their_deferred_provider_without_affecting_capture() {
        assert_eq!(module_for_source("text_gdiplus"), Some("obs-text"));
        assert_eq!(
            module_for_source("text_ft2_source_v2"),
            Some("text-freetype2")
        );
        assert_eq!(module_for_source("dshow_input"), None);
    }
    #[test]
    fn ffi_ownership_guard_releases_on_early_error_and_ignores_null() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static RELEASES: AtomicUsize = AtomicUsize::new(0);
        unsafe extern "C" fn release(p: *mut u8) {
            drop(Box::from_raw(p));
            RELEASES.fetch_add(1, Ordering::SeqCst);
        }
        fn fail() -> std::result::Result<(), &'static str> {
            let _owned = Owned::new(Box::into_raw(Box::new(4u8)), release);
            Err("fallible FFI operation")
        }
        assert!(fail().is_err());
        assert_eq!(RELEASES.load(Ordering::SeqCst), 1);
        drop(Owned::<u8>::new(ptr::null_mut(), release));
        assert_eq!(RELEASES.load(Ordering::SeqCst), 1);
    }
    #[test]
    fn audio_callback_reads_measured_peaks_and_sanitizes_json_values() {
        let mut reading: Box<MeterReading> = Box::new(Mutex::new(None));
        let param = (&mut *reading as *mut MeterReading).cast();
        let mut peaks = [f32::NEG_INFINITY; 8];
        peaks[0] = -25.;
        peaks[1] = -12.;
        unsafe {
            meter_updated(param, std::ptr::null(), peaks.as_ptr(), std::ptr::null());
        }
        assert_eq!(reading.lock().unwrap().as_ref().unwrap().1, -12.);
        peaks.fill(f32::NAN);
        unsafe {
            meter_updated(param, std::ptr::null(), peaks.as_ptr(), std::ptr::null());
        }
        assert_eq!(reading.lock().unwrap().as_ref().unwrap().1, -96.);
    }
}
