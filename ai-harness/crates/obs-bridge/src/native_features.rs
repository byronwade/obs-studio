use super::*;
use std::path::PathBuf;

fn required_str<'a>(args: &'a Value, key: &str) -> Result<&'a str> {
    args[key]
        .as_str()
        .ok_or_else(|| Error::Invalid(format!("{key} must be a string")))
}

struct HotkeyBinding {
    id: ffi::obs_hotkey_id,
    data: Box<HotkeyData>,
}
struct HotkeyData {
    action: String,
    queue: Arc<Mutex<Vec<String>>>,
}
struct BitrateSample {
    at: Instant,
    bytes: u64,
    rate: Option<f64>,
}
impl BitrateSample {
    fn new(at: Instant, bytes: u64) -> Self {
        Self {
            at,
            bytes,
            rate: None,
        }
    }
    fn observe(&mut self, now: Instant, bytes: u64, active: bool) -> Option<f64> {
        let elapsed = now.saturating_duration_since(self.at).as_secs_f64();
        if !active || bytes < self.bytes {
            *self = Self::new(now, bytes);
            return None;
        }
        if elapsed >= 0.25 {
            self.rate = Some((bytes - self.bytes) as f64 * 8. / elapsed / 1000.);
            self.at = now;
            self.bytes = bytes;
        }
        self.rate
    }
}
unsafe extern "C" fn hotkey(
    data: *mut c_void,
    _id: ffi::obs_hotkey_id,
    _key: *mut ffi::obs_hotkey_t,
    pressed: bool,
) {
    if pressed && !data.is_null() {
        let data = unsafe { &*data.cast::<HotkeyData>() };
        if let Ok(mut q) = data.queue.lock() {
            q.push(data.action.clone());
        }
    }
}
pub(super) struct NativeFeatures {
    outputs: BTreeMap<String, Output>,
    service: *mut ffi::obs_service_t,
    stream: Option<Value>,
    pub(super) transition: *mut ffi::obs_source_t,
    pub(super) program: Option<String>,
    pub(super) video: VideoConfig,
    pub(super) encoder: EncoderConfig,
    pub(super) encoder_configured: bool,
    pub(super) recording_path: Option<PathBuf>,
    pub(super) video_configured: bool,
    replay: Option<(u32, u32)>,
    replay_dir: Option<PathBuf>,
    cpu: *mut ffi::os_cpu_usage_info_t,
    hotkeys: BTreeMap<String, HotkeyBinding>,
    pub(super) hotkey_queue: Arc<Mutex<Vec<String>>>,
    stats_samples: BTreeMap<String, BitrateSample>,
}
impl Default for NativeFeatures {
    fn default() -> Self {
        Self {
            outputs: BTreeMap::new(),
            service: ptr::null_mut(),
            stream: None,
            transition: ptr::null_mut(),
            program: None,
            video: VideoConfig::default(),
            encoder: EncoderConfig::default(),
            encoder_configured: false,
            recording_path: None,
            video_configured: false,
            replay: None,
            replay_dir: None,
            cpu: ptr::null_mut(),
            hotkeys: BTreeMap::new(),
            hotkey_queue: Arc::new(Mutex::new(vec![])),
            stats_samples: BTreeMap::new(),
        }
    }
}

impl LibObsBackend {
    pub(super) fn native_capabilities(&self) -> Value {
        if let Some(value) = self.capability_cache.borrow().as_ref() {
            return value.clone();
        }
        let value = self.enumerate_capabilities();
        *self.capability_cache.borrow_mut() = Some(value.clone());
        value
    }
    fn enumerate_capabilities(&self) -> Value {
        type Enum = Option<unsafe extern "C" fn(usize, *mut *const std::ffi::c_char) -> bool>;
        fn enumerate(f: Enum) -> Vec<String> {
            let mut out = vec![];
            if let Some(f) = f {
                for index in 0..16384 {
                    let mut id = ptr::null();
                    if !unsafe { f(index, &mut id) } {
                        break;
                    }
                    if !id.is_null() {
                        out.push(unsafe { CStr::from_ptr(id) }.to_string_lossy().into_owned());
                    }
                }
            }
            out
        }
        let api = &self.lib.optional;
        json!({"source_types":enumerate(api.obs_enum_source_types),"input_types":enumerate(api.obs_enum_input_types),"filter_types":enumerate(api.obs_enum_filter_types),"transition_types":enumerate(api.obs_enum_transition_types),"encoder_types":enumerate(api.obs_enum_encoder_types),"output_types":enumerate(api.obs_enum_output_types),"service_types":enumerate(api.obs_enum_service_types),"available":true,"simulated":false,"module_failures":self.module_failures,"deferred_modules":*self.deferred_modules.borrow()})
    }
    fn scene_source(&self, id: &str) -> Result<*mut ffi::obs_source_t> {
        self.scenes
            .get(id)
            .map(|s| unsafe { (self.lib.obs_scene_get_source)(*s) })
            .ok_or_else(|| Error::NotFound(id.into()))
    }
    pub(super) fn resolve_encoder(&self, id: &str) -> Result<String> {
        if id.starts_with("amd_amf") || id.ends_with("_amf") {
            self.ensure_module("enc-amf")?;
        }
        if id.contains("nvenc") {
            self.ensure_module("obs-nvenc")?;
        }
        if id.contains("qsv") {
            self.ensure_module("obs-qsv11")?;
        }
        let caps = self.native_capabilities();
        let available = caps["encoder_types"].as_array().unwrap();
        let candidates: &[&str] = match id {
            "jim_nvenc" => &["jim_nvenc", "obs_nvenc_h264_tex", "obs_nvenc_h264"],
            "amd_amf_h264" => &["amd_amf_h264", "h264_texture_amf"],
            "amd_amf_hevc" => &["amd_amf_hevc", "h265_texture_amf"],
            _ => &[id],
        };
        candidates
            .iter()
            .find(|id| available.iter().any(|v| v == **id))
            .map(|id| id.to_string())
            .ok_or_else(|| {
                Error::Native("Requested encoder is unavailable on this runtime/GPU".into())
            })
    }
    fn apply_video(&mut self, config: VideoConfig) -> Result<()> {
        let graphics = path_c(&self.paths.dll.parent().unwrap().join("libobs-d3d11.dll"))?;
        let mut info = ffi::obs_video_info {
            graphics_module: graphics.as_ptr(),
            fps_num: config.fps_num,
            fps_den: config.fps_den,
            base_width: config.base_width,
            base_height: config.base_height,
            output_width: config.output_width,
            output_height: config.output_height,
            output_format: match config.color_format.as_str() {
                "I420" => ffi::VIDEO_FORMAT_I420,
                "I444" => ffi::VIDEO_FORMAT_I444,
                "P010" => ffi::VIDEO_FORMAT_P010,
                "BGRA" => ffi::VIDEO_FORMAT_BGRA,
                _ => ffi::VIDEO_FORMAT_NV12,
            },
            adapter: 0,
            gpu_conversion: true,
            colorspace: match config.color_space.as_str() {
                "601" => ffi::VIDEO_CS_601,
                "srgb" => ffi::VIDEO_CS_SRGB,
                "2100_pq" => ffi::VIDEO_CS_2100_PQ,
                "2100_hlg" => ffi::VIDEO_CS_2100_HLG,
                _ => ffi::VIDEO_CS_709,
            },
            range: if config.color_range == "full" {
                ffi::VIDEO_RANGE_FULL
            } else {
                ffi::VIDEO_RANGE_PARTIAL
            },
            scale_type: ffi::OBS_SCALE_BICUBIC,
        };
        let code = unsafe { (self.lib.obs_reset_video)(&mut info) };
        if code != 0 {
            return Err(Error::Native(format!("Video reset failed: {code}")));
        }
        self.video = (
            [config.output_width, config.output_height],
            config.fps_num / config.fps_den,
        );
        unsafe {
            (optional!(self.lib, obs_set_video_levels))(300., 1000.);
        }
        self.features.video_configured = true;
        self.features.video = config;
        Ok(())
    }
    fn make_output(&self, id: &str, settings: Value, encoded: bool) -> Result<Output> {
        if id == "replay_buffer" || id == "ffmpeg_muxer" {
            self.prepare_mux_helper()?;
        }
        if encoded {
            self.ensure_module("obs-ffmpeg")?;
        }
        if id == "whip_output" {
            self.ensure_module("obs-webrtc")?;
        }
        let audio_id = if id == "whip_output" {
            "ffmpeg_opus"
        } else {
            "ffmpeg_aac"
        };
        if id == "whip_output" && self.features.encoder.encoder_id == "amd_amf_hevc" {
            return Err(Error::Invalid("WHIP requires an H.264 encoder".into()));
        }
        let data = Data::new(&self.lib, &settings)?;
        let id = c(id)?;
        let name = c("LogicCut Output")?;
        let raw = unsafe {
            (self.lib.obs_output_create)(id.as_ptr(), name.as_ptr(), data.raw, ptr::null_mut())
        };
        if raw.is_null() {
            return Err(Error::Native("Requested output is unavailable".into()));
        }
        let mut out = Output {
            lib: self.lib.clone(),
            raw,
            encoders: vec![],
            service: ptr::null_mut(),
        };
        if encoded {
            let id = c(&self.resolve_encoder(&self.features.encoder.encoder_id)?)?;
            let settings = Data::new(
                &self.lib,
                &json!({"rate_control":if self.features.encoder.encoder_id=="obs_x264"&&self.features.encoder.rate_control=="CQP"{"CRF"}else{&self.features.encoder.rate_control},"bitrate":self.features.encoder.bitrate_kbps,"cqp":self.features.encoder.cqp,"cq":self.features.encoder.cqp,"crf":self.features.encoder.cqp,"preset":self.features.encoder.preset,"keyint_sec":self.features.encoder.keyframe_seconds}),
            )?;
            let video = unsafe {
                (self.lib.obs_video_encoder_create)(
                    id.as_ptr(),
                    name.as_ptr(),
                    settings.raw,
                    ptr::null_mut(),
                )
            };
            if video.is_null() {
                return Err(Error::Native("Video encoder initialization failed".into()));
            }
            out.encoders.push(video);
            unsafe {
                (self.lib.obs_encoder_set_video)(video, (self.lib.obs_get_video)());
                (self.lib.obs_output_set_video_encoder)(raw, video);
            }
            let id = c(audio_id)?;
            let data = Data::new(&self.lib, &json!({"bitrate":192}))?;
            let audio = unsafe {
                (self.lib.obs_audio_encoder_create)(
                    id.as_ptr(),
                    name.as_ptr(),
                    data.raw,
                    0,
                    ptr::null_mut(),
                )
            };
            if audio.is_null() {
                return Err(Error::Native("Audio encoder initialization failed".into()));
            }
            out.encoders.push(audio);
            unsafe {
                (self.lib.obs_encoder_set_audio)(audio, (self.lib.obs_get_audio)());
                (self.lib.obs_output_set_audio_encoder)(raw, audio, 0);
            }
        } else {
            unsafe {
                (optional!(self.lib, obs_output_set_media))(
                    raw,
                    (self.lib.obs_get_video)(),
                    (self.lib.obs_get_audio)(),
                );
            }
        }
        Ok(out)
    }
    fn stop_feature_output(&mut self, name: &str) -> Result<Value> {
        let out = self
            .features
            .outputs
            .get(name)
            .ok_or_else(|| Error::State("Output is not active".into()))?;
        unsafe {
            (self.lib.obs_output_stop)(out.raw);
        }
        let deadline = Instant::now() + Duration::from_secs(15);
        while unsafe { (self.lib.obs_output_active)(out.raw) } {
            if Instant::now() > deadline {
                return Err(Error::Native(
                    "Output stop timed out; retained for retry".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        self.features.outputs.remove(name);
        Ok(json!({"active":false}))
    }
    fn start_feature_output(&mut self, name: &str, out: Output) -> Result<Value> {
        if !unsafe { (self.lib.obs_output_start)(out.raw) } {
            return Err(Error::Native(
                "Output start failed; check endpoint, credentials, drivers and capability catalog"
                    .into(),
            ));
        }
        self.features.outputs.insert(name.into(), out);
        Ok(json!({"active":true}))
    }
    fn call_proc(&self, handler: *mut ffi::proc_handler_t, name: &str) -> Result<Value> {
        let mut storage = [0u8; 4096];
        let mut data: ffi::calldata_t = unsafe { std::mem::zeroed() };
        data.stack = storage.as_mut_ptr();
        data.capacity = storage.len();
        data.fixed = true;
        let name = c(name)?;
        if !unsafe { (optional!(self.lib, proc_handler_call))(handler, name.as_ptr(), &mut data) } {
            return Err(Error::Native("Output/source procedure unavailable".into()));
        }
        let mut text = ptr::null();
        let key = c("path")?;
        let result = if unsafe {
            (optional!(self.lib, calldata_get_string))(&data, key.as_ptr(), &mut text)
        } && !text.is_null()
        {
            json!({"path":unsafe{CStr::from_ptr(text)}.to_string_lossy()})
        } else {
            json!({})
        };
        Ok(result)
    }
    fn item_transform(&self, raw: *mut ffi::obs_sceneitem_t) -> Result<TransformSpec> {
        let mut info: ffi::obs_transform_info = unsafe { std::mem::zeroed() };
        let mut crop: ffi::obs_sceneitem_crop = unsafe { std::mem::zeroed() };
        unsafe {
            (optional!(self.lib, obs_sceneitem_get_info2))(raw, &mut info);
            (optional!(self.lib, obs_sceneitem_get_crop))(raw, &mut crop);
        }
        let pair = |v: &ffi::vec2| unsafe { *(v as *const ffi::vec2).cast::<[f32; 2]>() };
        Ok(TransformSpec {
            pos: pair(&info.pos),
            scale: pair(&info.scale),
            rot: info.rot,
            crop: Crop {
                left: crop.left.max(0) as u32,
                top: crop.top.max(0) as u32,
                right: crop.right.max(0) as u32,
                bottom: crop.bottom.max(0) as u32,
            },
            bounds: pair(&info.bounds),
            bounds_type: match info.bounds_type {
                ffi::OBS_BOUNDS_STRETCH => BoundsType::Stretch,
                ffi::OBS_BOUNDS_SCALE_INNER => BoundsType::ScaleInner,
                ffi::OBS_BOUNDS_SCALE_OUTER => BoundsType::ScaleOuter,
                ffi::OBS_BOUNDS_SCALE_TO_WIDTH => BoundsType::ScaleToWidth,
                ffi::OBS_BOUNDS_SCALE_TO_HEIGHT => BoundsType::ScaleToHeight,
                ffi::OBS_BOUNDS_MAX_ONLY => BoundsType::MaxOnly,
                _ => BoundsType::None,
            },
            visible: unsafe { (optional!(self.lib, obs_sceneitem_visible))(raw) },
            order: unsafe { (optional!(self.lib, obs_sceneitem_get_order_position))(raw) },
        })
    }
    fn update_droidcam_native(&self, args: &Value) -> Result<Value> {
        let source = self.source(required_str(args, "source_id")?)?;
        let get = optional!(self.lib, obs_properties_get);
        let click = optional!(self.lib, obs_property_button_clicked);
        let modified = optional!(self.lib, obs_property_modified);
        let destroy = optional!(self.lib, obs_properties_destroy);
        let update = optional!(self.lib, obs_source_update);
        let props = unsafe { (optional!(self.lib, obs_source_properties))(source) };
        let _properties = Owned::new(props, destroy);
        if props.is_null() {
            return Err(Error::Native("DroidCam properties unavailable".into()));
        }
        let result = (|| {
            let activated = args["settings"]["activated"].as_bool().unwrap_or(false);
            let mut settings = args["settings"].clone();
            settings["activated"] = json!(false);
            let data = Data::new(&self.lib, &settings)?;
            unsafe {
                update(source, data.raw);
            }
            for key in ["device_list", "resolution_str", "video_format"] {
                let key = c(key)?;
                let property = unsafe { get(props, key.as_ptr()) };
                if !property.is_null() {
                    unsafe {
                        modified(property, data.raw);
                    }
                }
            }
            if activated {
                if settings["cur_dev_type"]
                    .as_u64()
                    .is_some_and(|t| t == 2 || t == 3)
                {
                    let key = c("refresh")?;
                    let refresh = unsafe { get(props, key.as_ptr()) };
                    if !refresh.is_null() {
                        unsafe {
                            click(refresh, source.cast());
                        }
                    }
                }
                let key = c("connect")?;
                let connect = unsafe { get(props, key.as_ptr()) };
                if connect.is_null() {
                    return Err(Error::Native("DroidCam connect control unavailable".into()));
                }
                unsafe {
                    click(connect, source.cast());
                }
                let actual = unsafe { (optional!(self.lib, obs_source_get_settings))(source) };
                if actual.is_null() {
                    return Err(Error::Native("DroidCam settings unavailable".into()));
                }
                let _settings = Owned::new(actual, self.lib.obs_data_release);
                let key = c("activated")?;
                let active =
                    unsafe { (optional!(self.lib, obs_data_get_bool))(actual, key.as_ptr()) };
                if !active {
                    return Err(Error::Native(
                        "DroidCam could not activate the selected device".into(),
                    ));
                }
            }
            Ok(json!({"activated":activated}))
        })();
        result
    }
    fn refresh_browser_native(&self, source: *mut ffi::obs_source_t) -> Result<()> {
        let get = optional!(self.lib, obs_properties_get);
        let click = optional!(self.lib, obs_property_button_clicked);
        let destroy = optional!(self.lib, obs_properties_destroy);
        let props = unsafe { (optional!(self.lib, obs_source_properties))(source) };
        let _properties = Owned::new(props, destroy);
        if props.is_null() {
            return Err(Error::Native("Browser properties unavailable".into()));
        }
        let mut refreshed = false;
        for name in ["refreshnocache", "refresh"] {
            let key = c(name)?;
            let p = unsafe { get(props, key.as_ptr()) };
            if !p.is_null() {
                unsafe {
                    click(p, source.cast());
                }
                refreshed = true;
                break;
            }
        }
        if refreshed {
            Ok(())
        } else {
            Err(Error::Native("Browser refresh control unavailable".into()))
        }
    }
    pub(super) fn feature_operation(&mut self, op: &str, args: &Value) -> Result<Value> {
        match op {
            "phase8_native_state" => {
                let output = unsafe { (optional!(self.lib, obs_get_output_source))(0) };
                if output.is_null() {
                    return Err(Error::State("Program output unavailable".into()));
                }
                let mut active = output;
                let kind = unsafe { CStr::from_ptr((self.lib.obs_source_get_id)(output)) }
                    .to_string_lossy();
                if kind.ends_with("_transition") {
                    active =
                        unsafe { (optional!(self.lib, obs_transition_get_active_source))(output) };
                }
                let program = if active.is_null() {
                    None
                } else {
                    Some(
                        unsafe {
                            CStr::from_ptr((optional!(self.lib, obs_source_get_name))(active))
                        }
                        .to_string_lossy()
                        .into_owned(),
                    )
                };
                if active != output && !active.is_null() {
                    unsafe { (self.lib.obs_source_release)(active) };
                }
                unsafe { (self.lib.obs_source_release)(output) };
                let mut result =
                    json!({"program":program,"read_from":"libobs getters","simulated":false});
                if let Some(id) = args["source_id"].as_str() {
                    let source = self.source(id)?;
                    let volume = unsafe { (optional!(self.lib, obs_source_get_volume))(source) };
                    result["audio"] = json!({"source_id":id,"volume":volume,"gain_db":if volume>0. {20.*volume.log10()}else{-96.},"muted":unsafe{(optional!(self.lib,obs_source_muted))(source)},"mixers":unsafe{(optional!(self.lib,obs_source_get_audio_mixers))(source)}});
                    if let Some(name) = args["filter"].as_str() {
                        let name = c(name)?;
                        let filter = unsafe {
                            (self.lib.obs_source_get_filter_by_name)(source, name.as_ptr())
                        };
                        if filter.is_null() {
                            result["filter"] = Value::Null;
                        } else {
                            let data =
                                unsafe { (optional!(self.lib, obs_source_get_settings))(filter) };
                            let raw = unsafe { (optional!(self.lib, obs_data_get_json))(data) };
                            let settings = if raw.is_null() {
                                json!({})
                            } else {
                                serde_json::from_str(
                                    unsafe { CStr::from_ptr(raw) }.to_str().unwrap_or("{}"),
                                )
                                .unwrap_or(json!({}))
                            };
                            result["filter"] = crate::redact(
                                json!({"enabled":unsafe{(optional!(self.lib,obs_source_enabled))(filter)},"settings":settings}),
                            );
                            unsafe {
                                (self.lib.obs_data_release)(data);
                                (self.lib.obs_source_release)(filter);
                            }
                        }
                    }
                }
                Ok(result)
            }
            "phase6_start_destination" => {
                let id = required_str(args, "id")?;
                let name = format!("destination:{id}");
                if self.features.outputs.contains_key(&name) {
                    return Err(Error::State("Destination is already active".into()));
                }
                if self
                    .features
                    .outputs
                    .keys()
                    .filter(|n| n.starts_with("destination:"))
                    .count()
                    >= 8
                {
                    return Err(Error::State("Maximum 8 destinations".into()));
                }
                let server = required_str(args, "server_url")?;
                let key = required_str(args, "stream_key")?;
                self.feature("configure_stream",&json!({"service":"Custom RTMP","protocol":"rtmp","server_url":server,"stream_key":key}))?;
                let mut out = self.make_output("rtmp_output", json!({}), true)?;
                unsafe {
                    out.service = (optional!(self.lib, obs_service_get_ref))(self.features.service);
                    (optional!(self.lib, obs_output_set_service))(out.raw, out.service);
                }
                self.start_feature_output(&name, out)
            }
            "phase6_stop_destination" => {
                self.stop_feature_output(&format!("destination:{}", required_str(args, "id")?))
            }
            "update_droidcam" => self.update_droidcam_native(args),
            "set_profile" | "set_studio_mode" | "set_preview_scene" => Ok(json!({"applied":true})),
            "configure_video" => {
                self.apply_video(serde_json::from_value(args.clone())?)?;
                Ok(args.clone())
            }
            "configure_encoder" => {
                let config: EncoderConfig = serde_json::from_value(args.clone())?;
                self.resolve_encoder(&config.encoder_id)?;
                self.features.encoder = config;
                self.features.encoder_configured = true;
                Ok(args.clone())
            }
            "update_source_settings" => {
                let source = self.source(required_str(args, "source_id")?)?;
                let data = Data::new(&self.lib, &args["settings"])?;
                unsafe {
                    (optional!(self.lib, obs_source_update))(source, data.raw);
                }
                if args["refresh_browser"] == true {
                    self.refresh_browser_native(source)?;
                }
                Ok(json!({}))
            }
            "set_scene_item_state" => {
                let id = required_str(args, "item_id")?;
                let raw = *self
                    .items
                    .get(id)
                    .ok_or_else(|| Error::NotFound(id.into()))?;
                let state: SceneItemState = serde_json::from_value(args["state"].clone())?;
                // Resolve optional symbols before applying any part of the mutation.
                let lock = if state.locked.is_some() {
                    Some(optional!(self.lib, obs_sceneitem_set_locked))
                } else {
                    None
                };
                let align = if state.alignment.is_some() {
                    Some(optional!(self.lib, obs_sceneitem_set_alignment))
                } else {
                    None
                };
                self.set_transform(id, &serde_json::from_value(args["transform"].clone())?)?;
                unsafe {
                    if let (Some(f), Some(v)) = (lock, state.locked) {
                        f(raw, v);
                    }
                    if let (Some(f), Some(v)) = (align, state.alignment) {
                        f(raw, v);
                    }
                }
                Ok(json!({}))
            }
            "manage_filter" => {
                let id = required_str(args, "source_id")?;
                let source = self.source(id)?;
                let filter: FilterSpec = serde_json::from_value(args["filter"].clone())?;
                if args["action"] == "add" {
                    self.add_filter(id, &filter)?;
                }
                let name = c(&filter.name)?;
                let raw =
                    unsafe { (self.lib.obs_source_get_filter_by_name)(source, name.as_ptr()) };
                if raw.is_null() {
                    return Err(Error::NotFound(filter.name));
                }
                let result = (|| {
                    if args["action"] == "remove" {
                        unsafe {
                            (optional!(self.lib, obs_source_filter_remove))(source, raw);
                        }
                    } else {
                        let data = Data::new(&self.lib, &filter.settings)?;
                        unsafe {
                            (optional!(self.lib, obs_source_update))(raw, data.raw);
                            (optional!(self.lib, obs_source_set_enabled))(
                                raw,
                                args["enabled"].as_bool().unwrap_or(true),
                            );
                        }
                    }
                    Ok(json!({}))
                })();
                unsafe {
                    (self.lib.obs_source_release)(raw);
                }
                result
            }
            "set_audio_mixer" => {
                let id = required_str(args, "source_id")?;
                let source = self.source(id)?;
                let patch: AudioMixerPatch = serde_json::from_value(args["patch"].clone())?;
                let flags = if patch.mono.is_some() {
                    Some((
                        optional!(self.lib, obs_source_get_flags),
                        optional!(self.lib, obs_source_set_flags),
                    ))
                } else {
                    None
                };
                let monitoring = if patch.monitoring.is_some() {
                    Some(optional!(self.lib, obs_source_set_monitoring_type))
                } else {
                    None
                };
                if let Some(device) = &patch.monitoring_device {
                    let d = c(device)?;
                    if !unsafe {
                        (optional!(self.lib, obs_set_audio_monitoring_device))(
                            d.as_ptr(),
                            d.as_ptr(),
                        )
                    } {
                        return Err(Error::Native("Audio monitoring device unavailable".into()));
                    }
                }
                self.set_audio_tracks(id, &serde_json::from_value(args["audio"].clone())?)?;
                unsafe {
                    if let (Some(mono), Some((get, set))) = (patch.mono, flags) {
                        let bits = get(source);
                        set(
                            source,
                            if mono {
                                bits | ffi::OBS_SOURCE_FLAG_FORCE_MONO
                            } else {
                                bits & !ffi::OBS_SOURCE_FLAG_FORCE_MONO
                            },
                        );
                    }
                    if let (Some(f), Some(m)) = (monitoring, patch.monitoring) {
                        f(
                            source,
                            match m {
                                Monitoring::None => ffi::OBS_MONITORING_TYPE_NONE,
                                Monitoring::MonitorOnly => ffi::OBS_MONITORING_TYPE_MONITOR_ONLY,
                                Monitoring::MonitorAndOutput => {
                                    ffi::OBS_MONITORING_TYPE_MONITOR_AND_OUTPUT
                                }
                            },
                        );
                    }
                }
                Ok(json!({}))
            }
            "create_group" => {
                let scene_id = required_str(args, "scene_id")?;
                let scene = *self
                    .scenes
                    .get(scene_id)
                    .ok_or_else(|| Error::NotFound(scene_id.into()))?;
                let add = optional!(self.lib, obs_sceneitem_group_add_item);
                let name = c(required_str(args, "group_name")?)?;
                let items: Vec<SceneItem> = serde_json::from_value(args["items"].clone())?;
                let raws = items
                    .iter()
                    .map(|i| {
                        self.items
                            .get(&i.id)
                            .copied()
                            .ok_or_else(|| Error::NotFound(i.id.clone()))
                    })
                    .collect::<Result<Vec<_>>>()?;
                let group =
                    unsafe { (optional!(self.lib, obs_scene_add_group))(scene, name.as_ptr()) };
                if group.is_null() {
                    return Err(Error::Native("Group creation failed".into()));
                }
                let source = unsafe {
                    (optional!(self.lib, obs_source_get_ref))((optional!(
                        self.lib,
                        obs_sceneitem_get_source
                    ))(group))
                };
                self.sources
                    .insert(required_str(args, "group_id")?.into(), source);
                self.items
                    .insert(required_str(args, "item_id")?.into(), group);
                for item in &raws {
                    unsafe {
                        add(group, *item);
                    }
                }
                let members = items
                    .iter()
                    .zip(raws)
                    .map(|(item, raw)| self.item_transform(raw).map(|t| (item.id.clone(), t)))
                    .collect::<Result<BTreeMap<_, _>>>()?;
                Ok(json!({"group_transform":self.item_transform(group)?,"members":members}))
            }
            "set_transition" => {
                let id = c(required_str(args, "kind")?)?;
                let name = c("LogicCut Transition")?;
                let settings = Data::new(&self.lib, &args["settings"])?;
                let set = optional!(self.lib, obs_transition_set);
                let transition = unsafe {
                    (self.lib.obs_source_create)(
                        id.as_ptr(),
                        name.as_ptr(),
                        settings.raw,
                        ptr::null_mut(),
                    )
                };
                if transition.is_null() {
                    return Err(Error::Native("Transition plugin unavailable".into()));
                }
                let program = args["program"]
                    .as_str()
                    .and_then(|id| self.scene_source(id).ok());
                if let Some(source) = program {
                    unsafe {
                        set(transition, source);
                        (self.lib.obs_set_output_source)(0, transition);
                    }
                }
                if !self.features.transition.is_null() {
                    unsafe {
                        (self.lib.obs_source_release)(self.features.transition);
                    }
                }
                self.features.transition = transition;
                Ok(json!({}))
            }
            "transition_to_program" => {
                let id = required_str(args, "scene_id")?;
                let source = self.scene_source(id)?;
                if self.features.transition.is_null() {
                    self.feature_operation(
                        "set_transition",
                        &json!({"kind":args["kind"],"settings":{},"program":self.features.program}),
                    )?;
                }
                if !unsafe {
                    (optional!(self.lib, obs_transition_start))(
                        self.features.transition,
                        ffi::OBS_TRANSITION_MODE_AUTO,
                        args["duration_ms"].as_u64().unwrap_or(300) as u32,
                        source,
                    )
                } {
                    return Err(Error::Native(
                        "Transition is already running or cannot start".into(),
                    ));
                }
                unsafe {
                    (self.lib.obs_set_output_source)(0, self.features.transition);
                }
                self.features.program = Some(id.into());
                Ok(json!({}))
            }
            "configure_stream" => {
                let service = match required_str(args, "protocol")? {
                    "whip" => "whip_custom",
                    _ => "rtmp_custom",
                };
                let id = c(service)?;
                let name = c("LogicCut Service")?;
                let settings = Data::new(
                    &self.lib,
                    &json!({"service":args["service"],"server":args["server_url"],"key":args["stream_key"],"bearer_token":args["stream_key"],"use_auth":true,"password":args["stream_key"]}),
                )?;
                let raw = unsafe {
                    (optional!(self.lib, obs_service_create))(
                        id.as_ptr(),
                        name.as_ptr(),
                        settings.raw,
                        ptr::null_mut(),
                    )
                };
                if raw.is_null() {
                    return Err(Error::Native("Streaming service unavailable".into()));
                }
                if !self.features.service.is_null() {
                    unsafe {
                        (optional!(self.lib, obs_service_release))(self.features.service);
                    }
                    self.features.service = ptr::null_mut();
                }
                self.features.service = raw;
                self.features.stream = Some(args.clone());
                Ok(json!({}))
            }
            "start_stream" => {
                let config = self
                    .features
                    .stream
                    .clone()
                    .ok_or_else(|| Error::State("Configure stream first".into()))?;
                let protocol = config["protocol"].as_str().unwrap();
                let id = match protocol {
                    "whip" => "whip_output",
                    "srt" => "ffmpeg_mpegts_muxer",
                    _ => "rtmp_output",
                };
                let mut out=self.make_output(id,json!({"url":config["server_url"],"server":config["server_url"],"key":config["stream_key"]}),true)?;
                {
                    unsafe {
                        out.service =
                            (optional!(self.lib, obs_service_get_ref))(self.features.service);
                        (optional!(self.lib, obs_output_set_service))(out.raw, out.service);
                    }
                }
                self.start_feature_output("stream", out)
            }
            "stop_stream" => self.stop_feature_output("stream"),
            "start_virtual_cam" => {
                let out = self.make_output("virtualcam_output", json!({}), false)?;
                self.start_feature_output("virtual_cam", out)
            }
            "stop_virtual_cam" => self.stop_feature_output("virtual_cam"),
            "configure_replay_buffer" => {
                self.features.replay = Some((
                    args["max_seconds"].as_u64().unwrap() as u32,
                    args["max_mb"].as_u64().unwrap() as u32,
                ));
                Ok(json!({}))
            }
            "start_replay_buffer" => {
                let (seconds, mb) = self
                    .features
                    .replay
                    .ok_or_else(|| Error::State("Configure replay first".into()))?;
                let dir = self.features.replay_dir.clone().unwrap_or_else(|| {
                    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/replays")
                });
                std::fs::create_dir_all(&dir)?;
                let out=self.make_output("replay_buffer",json!({"directory":dir,"format":"Replay %CCYY-%MM-%DD %hh-%mm-%ss","extension":"mkv","max_time_sec":seconds,"max_size_mb":mb,"allow_spaces":true}),true)?;
                self.start_feature_output("replay_buffer", out)
            }
            "save_replay" => {
                let out = self
                    .features
                    .outputs
                    .get("replay_buffer")
                    .ok_or_else(|| Error::State("Replay not active".into()))?;
                if let Some(dir) = args["output_dir"].as_str() {
                    let path = PathBuf::from(dir);
                    validate_c_path(&path.join("replay.mkv"))?;
                    std::fs::create_dir_all(&path)?;
                    let data = Data::new(&self.lib, &json!({"directory":path}))?;
                    unsafe {
                        (optional!(self.lib, obs_output_update))(out.raw, data.raw);
                    }
                }
                let handler =
                    unsafe { (optional!(self.lib, obs_output_get_proc_handler))(out.raw) };
                self.call_proc(handler, "save")?;
                Ok(
                    json!({"queued":true,"saved":false,"note":"Replay save is asynchronous; path becomes available after output completion"}),
                )
            }
            "stop_replay_buffer" => self.stop_feature_output("replay_buffer"),
            "import_scene_collection" => self.import_native(args),
            "set_hotkey" => {
                let action = required_str(args, "action")?;
                let keys: Vec<String> = serde_json::from_value(args["keys"].clone())?;
                let load = optional!(self.lib, obs_hotkey_load_bindings);
                let from = optional!(self.lib, obs_key_from_name);
                let mut combinations = vec![];
                for key in &keys {
                    let mut modifiers = 0;
                    let mut main = None;
                    for token in key.split('+') {
                        match token.to_ascii_lowercase().as_str() {
                            "ctrl" | "control" => modifiers |= ffi::INTERACT_CONTROL_KEY,
                            "alt" => modifiers |= ffi::INTERACT_ALT_KEY,
                            "shift" => modifiers |= ffi::INTERACT_SHIFT_KEY,
                            "cmd" | "meta" | "super" => modifiers |= ffi::INTERACT_COMMAND_KEY,
                            _ => main = Some(token),
                        }
                    }
                    let token = main
                        .ok_or_else(|| Error::Invalid("Hotkey needs a non-modifier key".into()))?;
                    let name = c(&format!("OBS_KEY_{}", token.to_ascii_uppercase()))?;
                    let key = unsafe { from(name.as_ptr()) };
                    if key == ffi::OBS_KEY_NONE {
                        return Err(Error::Invalid("Unknown hotkey key".into()));
                    }
                    combinations.push(ffi::obs_key_combination_t {
                        modifiers: modifiers as u32,
                        key,
                    });
                }
                // Resolve removal before releasing callback storage. A missing
                // optional symbol must never leave OBS pointing at a freed Box.
                let unregister = optional!(self.lib, obs_hotkey_unregister);
                let register = optional!(self.lib, obs_hotkey_register_frontend);
                if let Some(old) = self.features.hotkeys.remove(action) {
                    unsafe {
                        unregister(old.id);
                    }
                }
                let name = c(&format!("logiccut.{action}"))?;
                let mut data = Box::new(HotkeyData {
                    action: action.into(),
                    queue: self.features.hotkey_queue.clone(),
                });
                let id = unsafe {
                    register(
                        name.as_ptr(),
                        name.as_ptr(),
                        Some(hotkey),
                        (&mut *data as *mut HotkeyData).cast(),
                    )
                };
                if id == usize::MAX {
                    return Err(Error::Native("Hotkey registration failed".into()));
                }
                unsafe {
                    load(id, combinations.as_mut_ptr(), combinations.len());
                }
                self.features
                    .hotkeys
                    .insert(action.into(), HotkeyBinding { id, data });
                Ok(json!({}))
            }
            "get_stats" => {
                if self.features.cpu.is_null() {
                    self.features.cpu = unsafe { (optional!(self.lib, os_cpu_usage_info_start))() };
                }
                let fps = unsafe { (optional!(self.lib, obs_get_active_fps))() };
                let skipped = unsafe { (optional!(self.lib, obs_get_lagged_frames))() };
                let dropped_fn = optional!(self.lib, obs_output_get_frames_dropped);
                let dropped = self
                    .features
                    .outputs
                    .values()
                    .chain(self.output.iter())
                    .map(|o| unsafe { dropped_fn(o.raw) }.max(0) as u64)
                    .sum::<u64>();
                let cpu = if self.features.cpu.is_null() {
                    0.0
                } else {
                    unsafe { (optional!(self.lib, os_cpu_usage_info_query))(self.features.cpu) }
                };
                let memory = unsafe { (optional!(self.lib, os_get_proc_resident_size))() } as f64
                    / 1048576.0;
                let mut outputs = self
                    .features
                    .outputs
                    .iter()
                    .filter(|(_, o)| unsafe { (self.lib.obs_output_active)(o.raw) })
                    .map(|(name, _)| name.clone())
                    .collect::<Vec<_>>();
                if self
                    .output
                    .as_ref()
                    .is_some_and(|o| unsafe { (self.lib.obs_output_active)(o.raw) })
                {
                    outputs.push("recording".into());
                }
                let mut output_stats = serde_json::Map::new();
                let now = Instant::now();
                let total_bytes = optional!(self.lib, obs_output_get_total_bytes);
                let total_frames = optional!(self.lib, obs_output_get_total_frames);
                for (name, output) in &self.features.outputs {
                    let active = unsafe { (self.lib.obs_output_active)(output.raw) };
                    let bytes = unsafe { total_bytes(output.raw) };
                    let bitrate = self
                        .features
                        .stats_samples
                        .entry(name.clone())
                        .or_insert_with(|| BitrateSample::new(now, bytes))
                        .observe(now, bytes, active);
                    output_stats.insert(name.clone(), json!({"active":active,"total_bytes":bytes,
                        "total_frames":unsafe { total_frames(output.raw) },
                        "dropped_frames":unsafe { dropped_fn(output.raw) },"bitrate_kbps":bitrate,"rtt_ms":null}));
                }
                Ok(json!(ObsStats {
                    fps,
                    dropped_frames: dropped,
                    skipped_frames: skipped as u64,
                    cpu_percent: cpu,
                    memory_mb: memory,
                    active_outputs: outputs,
                    outputs: Value::Object(output_stats)
                }))
            }
            _ => Err(Error::Native(format!("Unknown native operation {op}"))),
        }
    }
    fn import_native(&mut self, args: &Value) -> Result<Value> {
        let load = optional!(self.lib, obs_load_sources);
        let get = optional!(self.lib, obs_get_source_by_name);
        let from = optional!(self.lib, obs_scene_from_source);
        let find = optional!(self.lib, obs_scene_find_source_recursive);
        let array = optional!(self.lib, obs_data_get_array);
        let release = optional!(self.lib, obs_data_array_release);
        let scenes: Vec<SceneInfo> = serde_json::from_value(args["scenes"].clone())?;
        let mut raw = args["collection"].clone();
        let mut sources = raw["sources"]
            .as_array()
            .ok_or_else(|| Error::Invalid("Collection requires a sources array".into()))?
            .clone();
        sources.extend(raw["groups"].as_array().into_iter().flatten().cloned());
        for (k, v) in raw
            .as_object()
            .ok_or_else(|| Error::Invalid("Collection must be an object".into()))?
        {
            if (k.starts_with("AuxAudioDevice") || k.starts_with("DesktopAudioDevice"))
                && v.is_object()
            {
                sources.push(v.clone());
            }
        }
        raw["sources"] = json!(sources);
        for source in &sources {
            if let Some(id) = source["id"].as_str() {
                if let Some(module) = module_for_source(id) {
                    self.ensure_module(module)?;
                }
            }
        }
        let data = Data::new(&self.lib, &raw)?;
        let key = c("sources")?;
        unsafe {
            (self.lib.obs_set_output_source)(0, ptr::null_mut());
        }
        if !self.features.transition.is_null() {
            unsafe {
                (self.lib.obs_source_release)(self.features.transition);
            }
            self.features.transition = ptr::null_mut();
        }
        for slot in 1..=6 {
            unsafe {
                (self.lib.obs_set_output_source)(slot, ptr::null_mut());
            }
        }
        self.meters.clear();
        for (_, scene) in std::mem::take(&mut self.scenes) {
            unsafe {
                (optional!(self.lib, obs_source_remove))((self.lib.obs_scene_get_source)(scene));
                (self.lib.obs_scene_release)(scene);
            }
        }
        self.items.clear();
        for (_, source) in std::mem::take(&mut self.sources) {
            unsafe {
                (optional!(self.lib, obs_source_remove))(source);
                (self.lib.obs_source_release)(source);
            }
        }
        // Release removed sources before resolving the incoming collection by
        // name. A live preview reference can otherwise retain the old graph.
        unsafe {
            (self.lib.obs_wait_for_destroy_queue)();
        }
        let mut retained: Vec<*mut ffi::obs_source_t> = vec![];
        struct ImportRefs {
            get: unsafe extern "C" fn(*mut ffi::obs_source_t) -> *mut ffi::obs_source_t,
            sources: *mut Vec<*mut ffi::obs_source_t>,
        }
        unsafe extern "C" fn retain(param: *mut c_void, source: *mut ffi::obs_source_t) {
            let refs = unsafe { &mut *param.cast::<ImportRefs>() };
            unsafe {
                (*refs.sources).push((refs.get)(source));
            }
        }
        let mut refs = ImportRefs {
            get: optional!(self.lib, obs_source_get_ref),
            sources: &mut retained,
        };
        let a = unsafe { array(data.raw, key.as_ptr()) };
        if a.is_null() {
            return Err(Error::Native("Collection source array failed".into()));
        }
        unsafe {
            load(a, Some(retain), (&mut refs as *mut ImportRefs).cast());
            release(a);
        }
        drop(data);
        // obs_load_sources retains references only through scene relationships. Resolve
        // and retain all handles while callbacks are active (see callback below).
        let result = (|| {
            for scene in &scenes {
                let name = c(&scene.name)?;
                let source = unsafe { get(name.as_ptr()) };
                if source.is_null() {
                    return Err(Error::Native("Imported scene unavailable".into()));
                }
                let raw_scene = unsafe { from(source) };
                if raw_scene.is_null() {
                    unsafe {
                        (self.lib.obs_source_release)(source);
                    }
                    return Err(Error::Native("Imported source is not a scene".into()));
                }
                // obs_scene_from_source borrows; the get-by-name reference is
                // transferred into scenes and released with obs_scene_release.
                if let Some(previous) = self.scenes.insert(scene.id.clone(), raw_scene) {
                    unsafe {
                        (self.lib.obs_scene_release)(previous);
                    }
                }
                for item in items_ref(&scene.items) {
                    let name = c(&item.source.name)?;
                    let source = unsafe { get(name.as_ptr()) };
                    if source.is_null() {
                        return Err(Error::Native("Imported plugin/source unavailable".into()));
                    }
                    if let Some(previous) = self.sources.insert(item.source.id.clone(), source) {
                        unsafe {
                            (self.lib.obs_source_release)(previous);
                        }
                    }
                    let i = unsafe { find(raw_scene, name.as_ptr()) };
                    if !i.is_null() {
                        self.items.insert(item.id.clone(), i);
                    }
                    if let Some(meter) = SourceMeter::new(self.lib.clone(), source) {
                        self.meters.insert(item.source.id.clone(), meter);
                    }
                }
            }
            for definition in raw["sources"].as_array().unwrap() {
                if let Some(name) = definition["name"].as_str() {
                    let id = definition["uuid"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| format!("import-source-{name}"));
                    if let std::collections::btree_map::Entry::Vacant(entry) =
                        self.sources.entry(id)
                    {
                        let name = c(name)?;
                        let source = unsafe { get(name.as_ptr()) };
                        if !source.is_null() {
                            entry.insert(source);
                        }
                    }
                }
            }
            for (slot, key) in [
                (1, "DesktopAudioDevice1"),
                (2, "DesktopAudioDevice2"),
                (3, "AuxAudioDevice1"),
                (4, "AuxAudioDevice2"),
                (5, "AuxAudioDevice3"),
                (6, "AuxAudioDevice4"),
            ] {
                if let Some(name) = raw[key]["name"].as_str() {
                    let name = c(name)?;
                    let source = unsafe { get(name.as_ptr()) };
                    if !source.is_null() {
                        unsafe {
                            (self.lib.obs_set_output_source)(slot, source);
                            (self.lib.obs_source_release)(source);
                        }
                    }
                }
            }
            if let Some(scene) = scenes
                .iter()
                .find(|s| Some(s.name.as_str()) == raw["current_program_scene"].as_str())
                .or(scenes.first())
            {
                self.select_scene(&scene.id)?;
            }
            Ok(json!({}))
        })();
        for source in retained {
            unsafe {
                (self.lib.obs_source_release)(source);
            }
        }
        result
    }
    pub(super) fn remux_recording(&self, path: &Path) -> Result<()> {
        let target = path.with_extension("mp4");
        if target.exists() {
            return Err(Error::State(
                "Auto-remux destination already exists; original recording retained".into(),
            ));
        }
        let create = optional!(self.lib, media_remux_job_create);
        let process = optional!(self.lib, media_remux_job_process);
        let destroy = optional!(self.lib, media_remux_job_destroy);
        let input = path_c(path)?;
        let output = path_c(&target)?;
        let mut job = ptr::null_mut();
        if !unsafe { create(&mut job, input.as_ptr(), output.as_ptr()) } {
            return Err(Error::Native(
                "Auto-remux creation failed; original retained".into(),
            ));
        }
        unsafe extern "C" fn progress(_data: *mut c_void, _percent: f32) -> bool {
            true
        }
        let ok = unsafe { process(job, Some(progress), ptr::null_mut()) };
        unsafe {
            destroy(job);
        }
        if !ok {
            return Err(Error::Native("Auto-remux failed; original retained".into()));
        }
        Ok(())
    }
    pub(super) fn drop_features(&mut self) {
        let trace = std::env::var_os("LOGICCUT_CLEANUP_TRACE").is_some();
        for (_, binding) in std::mem::take(&mut self.features.hotkeys) {
            if let Some(f) = self.lib.optional.obs_hotkey_unregister {
                unsafe {
                    f(binding.id);
                }
            }
            drop(binding.data);
        }
        for (_, out) in std::mem::take(&mut self.features.outputs) {
            unsafe {
                if (self.lib.obs_output_active)(out.raw) {
                    (self.lib.obs_output_force_stop)(out.raw);
                }
            }
            drop(out);
        }
        unsafe {
            if trace {
                eprintln!("cleanup: service release");
            }
            if !self.features.service.is_null() {
                if let Some(f) = self.lib.optional.obs_service_release {
                    f(self.features.service);
                }
            }
            if trace {
                eprintln!("cleanup: transition release");
            }
            if !self.features.transition.is_null() {
                (self.lib.obs_source_release)(self.features.transition);
            }
            if !self.features.cpu.is_null() {
                if trace {
                    eprintln!("cleanup: cpu release");
                }
                if let Some(f) = self.lib.optional.os_cpu_usage_info_destroy {
                    f(self.features.cpu);
                }
            }
        }
    }
}

#[cfg(test)]
mod phase5_tests {
    use super::*;
    #[test]
    fn concurrent_pollers_reuse_a_stable_bitrate_window() {
        let now = Instant::now();
        let mut sample = BitrateSample::new(now, 0);
        assert_eq!(sample.observe(now, 0, true), None);
        assert_eq!(
            sample.observe(now + std::time::Duration::from_secs(1), 125000, true),
            Some(1000.)
        );
        assert_eq!(
            sample.observe(now + std::time::Duration::from_millis(1010), 126250, true),
            Some(1000.)
        );
        assert_eq!(
            sample.observe(now + std::time::Duration::from_secs(2), 250000, true),
            Some(1000.)
        );
        assert_eq!(
            sample.observe(now + std::time::Duration::from_secs(3), 0, false),
            None
        );
    }
    #[test]
    fn missing_or_wrong_native_feature_arguments_report_errors() {
        for args in [Value::Null, json!({}), json!({"source_id":17})] {
            assert!(required_str(&args, "source_id").is_err());
        }
        assert_eq!(
            required_str(&json!({"source_id":"camera"}), "source_id").unwrap(),
            "camera"
        );
    }
}
