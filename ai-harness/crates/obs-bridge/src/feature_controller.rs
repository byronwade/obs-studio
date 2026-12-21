use crate::*;
use std::path::{Path, PathBuf};

impl<B: StudioBackend> ObsController<B> {
    fn native_feature(&mut self, op: &str, args: Value) -> Result<Value> {
        self.backend.feature(op, &args)
    }
    pub fn add_nested_scene(&mut self, scene: &str, nested: &str) -> Result<SceneItem> {
        let parent_id = self.scene_id(scene)?;
        let nested_id = self.scene_id(nested)?;
        fn reaches(scenes: &[SceneInfo], from: &str, to: &str, seen: &mut Vec<String>) -> bool {
            if from == to {
                return true;
            }
            if seen.iter().any(|s| s == from) {
                return false;
            }
            seen.push(from.into());
            scenes.iter().find(|s| s.id == from).is_some_and(|s| {
                items_ref(&s.items)
                    .filter(|i| i.source.kind.obs_id() == "scene")
                    .any(|i| reaches(scenes, &i.source.id, to, seen))
            })
        }
        if reaches(&self.scenes, &nested_id, &parent_id, &mut vec![]) {
            return Err(Error::Invalid("Nested scene cycle".into()));
        }
        let nested_name = self
            .scenes
            .iter()
            .find(|s| s.id == nested_id)
            .unwrap()
            .name
            .clone();
        let item = SceneItem {
            id: self.id("item"),
            source: SourceInfo {
                id: nested_id.clone(),
                name: nested_name,
                kind: SourceKind::Custom("scene".into()),
                settings: json!({"scene_id":nested_id}),
                filters: vec![],
                audio: AudioTrackConfig::default(),
            },
            transform: TransformSpec::default(),
            children: vec![],
        };
        self.backend.add_source(&parent_id, &item)?;
        self.scenes
            .iter_mut()
            .find(|s| s.id == parent_id)
            .unwrap()
            .items
            .push(item.clone());
        self.sync_new_source(&parent_id, &item);
        Ok(item)
    }
    pub(crate) fn sync_new_scene(&mut self, scene: &SceneInfo) {
        if let Some(raw) = &mut self.features.collection {
            raw["sources"].as_array_mut().unwrap().push(json!({"name":scene.name,"uuid":export_uuid(&scene.id),"id":"scene","settings":{"items":[],"id_counter":0}}));
            if !raw["scene_order"].is_array() {
                raw["scene_order"] = json!([]);
            }
            raw["scene_order"]
                .as_array_mut()
                .unwrap()
                .push(json!({"name":scene.name}));
        }
    }
    pub(crate) fn sync_program(&mut self, scene_id: &str) {
        let name = self
            .scenes
            .iter()
            .find(|s| s.id == scene_id)
            .map(|s| s.name.clone());
        if let Some(raw) = &mut self.features.collection {
            raw["current_program_scene"] = json!(name);
            if !self.features.studio_mode {
                raw["current_scene"] = json!(name);
            }
        }
    }
    pub(crate) fn sync_new_source(&mut self, scene_id: &str, item: &SceneItem) {
        let generated = self.generated_scene_collection();
        let scene_name = self
            .scenes
            .iter()
            .find(|s| s.id == scene_id)
            .map(|s| s.name.clone())
            .unwrap_or_default();
        if let Some(raw) = &mut self.features.collection {
            if item.source.kind.obs_id() != "scene" {
                if let Some(source) = generated["sources"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|s| s["name"] == item.source.name)
                {
                    raw["sources"].as_array_mut().unwrap().push(source.clone());
                }
            }
            let new_item = generated["sources"]
                .as_array()
                .unwrap()
                .iter()
                .find(|s| s["name"] == scene_name && s["id"] == "scene")
                .and_then(|s| s["settings"]["items"].as_array())
                .and_then(|a| a.iter().find(|i| i["name"] == item.source.name))
                .cloned();
            if let Some(new_item) = new_item {
                if let Some(scene) = raw["sources"]
                    .as_array_mut()
                    .unwrap()
                    .iter_mut()
                    .find(|s| s["name"] == scene_name)
                {
                    scene["settings"]["items"]
                        .as_array_mut()
                        .unwrap()
                        .push(new_item);
                }
            }
        }
    }
    pub(crate) fn sync_filters(&mut self, id: &str) -> Result<()> {
        let s = self.find_source(id)?;
        if let Some(raw) = &mut self.features.collection {
            for key in ["sources", "groups"] {
                if let Some(def) = raw[key]
                    .as_array_mut()
                    .and_then(|a| a.iter_mut().find(|v| v["name"] == s.name))
                {
                    let old = def["filters"].as_array().cloned().unwrap_or_default();
                    def["filters"]=json!(s.filters.iter().map(|f|{let mut v=old.iter().find(|v|v["name"]==f.name).cloned().unwrap_or(json!({"name":f.name,"id":f.kind.obs_id(),"versioned_id":f.kind.obs_id(),"enabled":true}));v["settings"]=f.settings.clone();v}).collect::<Vec<_>>());
                }
            }
        }
        Ok(())
    }
    pub(crate) fn sync_audio(&mut self, id: &str) -> Result<()> {
        let s = self.find_source(id)?;
        self.patch_raw_source(&s.name,json!({"mixers":tracks_to_mask(&s.audio.tracks)?,"volume":s.audio.linear_volume(),"muted":s.audio.muted,"sync":s.audio.sync_offset_ms*1_000_000}));
        Ok(())
    }
    pub(crate) fn sync_item_transform(&mut self, id: &str) -> Result<()> {
        let scene = self
            .scenes
            .iter()
            .find(|s| items_ref(&s.items).any(|i| i.id == id))
            .cloned()
            .ok_or_else(|| Error::NotFound(id.into()))?;
        let item = items_ref(&scene.items).find(|i| i.id == id).unwrap();
        let t = &item.transform;
        let owner = item_owner(&scene.items, id, &scene.name).unwrap_or_else(|| scene.name.clone());
        if let Some(raw) = &mut self.features.collection {
            patch_item(
                raw,
                &owner,
                &item.source.name,
                &json!({"pos":{"x":t.pos[0],"y":t.pos[1]},"scale":{"x":t.scale[0],"y":t.scale[1]},"rot":t.rot,"visible":t.visible,"bounds":{"x":t.bounds[0],"y":t.bounds[1]},"bounds_type":t.bounds_type.obs_value(),"crop_left":t.crop.left,"crop_top":t.crop.top,"crop_right":t.crop.right,"crop_bottom":t.crop.bottom}),
            );
            reorder_raw(raw, &owner, &item.source.name, t.order as usize);
        }
        Ok(())
    }
    pub fn list_audio_sources(&self) -> Vec<SourceInfo> {
        let mut sources = self.features.detached_sources.clone();
        for s in self
            .scenes
            .iter()
            .flat_map(|s| items_ref(&s.items))
            .map(|i| &i.source)
        {
            sources.insert(s.id.clone(), s.clone());
        }
        sources.into_values().collect()
    }
    pub fn recording_defaults(&self) -> (VideoConfig, EncoderConfig) {
        (self.features.video.clone(), self.features.encoder.clone())
    }
    pub fn feature_status(&self) -> Value {
        let mut mixers = serde_json::Map::new();
        for source in self.list_audio_sources() {
            let raw = self
                .features
                .collection
                .as_ref()
                .and_then(|v| raw_source(v, &source.name));
            let patch = self.features.audio_state.get(&source.id);
            let mono = patch
                .and_then(|p| p.mono)
                .unwrap_or_else(|| raw.and_then(|v| v["flags"].as_u64()).unwrap_or(0) & 2 != 0);
            let monitoring =
                patch.and_then(|p| p.monitoring.clone()).unwrap_or_else(|| {
                    match raw.and_then(|v| v["monitoring_type"].as_u64()).unwrap_or(0) {
                        1 => Monitoring::MonitorOnly,
                        2 => Monitoring::MonitorAndOutput,
                        _ => Monitoring::None,
                    }
                });
            mixers.insert(source.id.clone(),json!({"mono":mono,"monitoring":monitoring,"monitoring_device":patch.and_then(|p|p.monitoring_device.clone()),"gain_db":source.audio.volume_db,"muted":source.audio.muted,"sync_offset_ms":source.audio.sync_offset_ms,"tracks":source.audio.tracks}));
        }
        json!({"stream":{"active":self.features.streaming,"config":self.features.stream},"virtual_cam":{"active":self.features.virtual_cam},"replay_buffer":{"active":self.features.replay_active,"config":self.features.replay.map(|(seconds,mb)|json!({"max_seconds":seconds,"max_mb":mb}))},"video":self.features.video,"encoder":self.features.encoder,"profile":self.features.profile,"hotkeys":self.features.hotkeys,"mixers":mixers,"scene_items":self.features.item_state,"simulated":self.backend.name()=="mock"})
    }
    pub fn list_plugins(&self) -> Vec<libobs_sys::ObsPluginDescriptor> {
        libobs_sys::ObsRuntimePaths::discover()
            .map(|p| p.plugins)
            .unwrap_or_default()
    }
    pub fn list_capabilities(&self) -> Value {
        let mut v = self.backend.capabilities();
        v["plugins"] = json!(self.list_plugins());
        v["backend"] = json!(self.backend.name());
        v["supported"] = json!({"source_types":SOURCES,"filter_types":FILTERS,"transition_types":TRANSITIONS,"encoder_types":ENCODERS});
        v
    }
    fn scene_id(&self, scene: &str) -> Result<String> {
        self.scenes
            .iter()
            .find(|s| s.id == scene || s.name == scene)
            .map(|s| s.id.clone())
            .ok_or_else(|| Error::NotFound(scene.into()))
    }
    fn find_item(&self, scene: &str, source: &str) -> Result<SceneItem> {
        let id = self.scene_id(scene)?;
        self.scenes
            .iter()
            .find(|s| s.id == id)
            .unwrap()
            .items
            .iter()
            .flat_map(|i| std::iter::once(i).chain(items_ref(&i.children)))
            .find(|i| i.id == source || i.source.id == source || i.source.name == source)
            .cloned()
            .ok_or_else(|| Error::NotFound(source.into()))
    }
    fn find_source(&self, source: &str) -> Result<SourceInfo> {
        self.scenes
            .iter()
            .flat_map(|s| items_ref(&s.items))
            .find(|i| i.source.id == source || i.source.name == source)
            .map(|i| i.source.clone())
            .or_else(|| {
                self.features
                    .detached_sources
                    .values()
                    .find(|s| s.id == source || s.name == source)
                    .cloned()
            })
            .ok_or_else(|| Error::NotFound(source.into()))
    }
    fn patch_raw_source(&mut self, name: &str, patch: Value) {
        if let Some(v) = &mut self.features.collection {
            patch_named_source(v, name, &patch);
        }
    }
    pub fn configure_droidcam(
        &mut self,
        scene: &str,
        name: &str,
        config: DroidCamConfig,
    ) -> Result<SceneItem> {
        validate_settings(&config.extra_settings)?;
        validate_name(name)?;
        if config.wifi_port == Some(0) || config.resolution.trim().is_empty() {
            return Err(Error::Invalid("Invalid DroidCam port or resolution".into()));
        }
        let mut settings = self
            .find_item(scene, name)
            .map(|i| i.source.settings)
            .unwrap_or(json!({}));
        merge(&mut settings, &config.extra_settings);
        // dev47apps source.h and plugin_properties.h define these stable on-disk IDs.
        // https://github.com/dev47apps/droidcam-obs-plugin/tree/master/src
        let parts = config
            .resolution
            .split('x')
            .filter_map(|s| s.parse::<u32>().ok())
            .collect::<Vec<_>>();
        if parts.len() != 2 || !(601..4000).contains(&parts[0]) || !(401..3000).contains(&parts[1])
        {
            return Err(Error::Invalid(
                "DroidCam resolution must fit the plugin's supported range".into(),
            ));
        }
        settings["resolution_str"] = json!(config.resolution);
        for (key, val) in [
            ("enable_aduio", config.enable_audio),
            ("activated", config.activated),
            ("allow_hw_accel", config.allow_hw_accel),
            ("deactivate_wns", config.deactivate_wns),
            ("sync_av", config.sync_av),
        ] {
            settings[key] = json!(val);
        }
        if let Some(ip) = config.wifi_ip {
            if ip.parse::<std::net::IpAddr>().is_err() {
                return Err(Error::Invalid(
                    "DroidCam wifi_ip must be an IP address".into(),
                ));
            }
            settings["wifi_ip"] = json!(ip);
            settings["cur_dev_ip"] = json!(ip);
            settings["cur_dev_type"] = json!(1);
            settings["cur_dev_id"] = json!("dev_id_wifi");
            settings["device_list"] = json!("dev_id_wifi");
        }
        if let Some(port) = config.wifi_port {
            settings["app_port"] = json!(port);
        }
        if let Some(usb) = config.usb_device {
            let (serial, kind) = if let Some(s) = usb.strip_prefix("ios:") {
                (s, 3)
            } else {
                (usb.strip_prefix("adb:").unwrap_or(&usb), 2)
            };
            validate_name(serial)?;
            settings["cur_dev_id"] = json!(serial);
            settings["device_list"] = json!(serial);
            settings["cur_dev_ip"] = json!("127.0.0.1");
            settings["cur_dev_type"] = json!(kind);
        }
        if !settings["app_port"].is_number() {
            settings["app_port"] = json!(4747);
        }
        if let Some(format) = config.video_format {
            let index = format
                .as_u64()
                .or_else(|| {
                    format
                        .as_str()
                        .and_then(|s| match s.to_ascii_lowercase().as_str() {
                            "avc" | "h264" | "h.264" | "avc/h.264" => Some(0),
                            "mjpeg" | "mjpg" => Some(1),
                            "hevc" | "h265" | "h.265" | "hevc/h.265" => Some(2),
                            _ => None,
                        })
                })
                .filter(|i| *i <= 2)
                .ok_or_else(|| {
                    Error::Invalid(
                        "DroidCam video_format must be 0, 1, 2, AVC, MJPEG or HEVC".into(),
                    )
                })?;
            settings["video_format"] = json!(index);
        }
        if let Ok(item) = self.find_item(scene, name) {
            if item.source.kind.obs_id() != "droidcam_obs" {
                return Err(Error::Invalid("Existing source is not DroidCam OBS".into()));
            }
            self.update_source_settings(scene, name, settings, false)?;
            self.find_item(scene, name)
        } else {
            let id = self.scene_id(scene)?;
            self.add_source(&id, name, SourceKind::DroidCam, settings)
        }
    }
    pub fn import_scene_collection(&mut self, json_or_path: Value) -> Result<Value> {
        if self.recording.as_ref().is_some_and(|r| r.active)
            || self.features.streaming
            || self.features.replay_active
            || self.features.virtual_cam
        {
            return Err(Error::State(
                "Stop outputs before importing a collection".into(),
            ));
        }
        let raw = match json_or_path {
            Value::String(text) => {
                if text.trim_start().starts_with('{') {
                    serde_json::from_str(&text)?
                } else {
                    serde_json::from_slice(&std::fs::read(Path::new(&text))?)?
                }
            }
            v => v,
        };
        let sources = raw
            .get("sources")
            .and_then(Value::as_array)
            .ok_or_else(|| Error::Invalid("OBS collection requires a sources array".into()))?;
        let mut definitions = BTreeMap::new();
        for source in sources
            .iter()
            .chain(
                raw.get("groups")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten(),
            )
            .chain(raw.as_object().into_iter().flat_map(|o| {
                o.iter()
                    .filter(|(k, _)| {
                        k.starts_with("AuxAudioDevice") || k.starts_with("DesktopAudioDevice")
                    })
                    .map(|(_, v)| v)
            }))
        {
            if let Some(name) = source["name"].as_str() {
                validate_name(name)?;
                if definitions
                    .insert(name.to_owned(), source.clone())
                    .is_some()
                {
                    return Err(Error::Invalid(
                        "Duplicate source name in OBS collection".into(),
                    ));
                }
            }
        }
        let mut scenes = Vec::new();
        let mut imported_item_state = BTreeMap::new();
        let mut order = raw["scene_order"]
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|v| v["name"].as_str().map(str::to_owned))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        for source in sources {
            if source["id"] == "scene" {
                if let Some(name) = source["name"].as_str() {
                    if !order.iter().any(|n| n == name) {
                        order.push(name.into());
                    }
                }
            }
        }
        for name in order {
            let Some(def) = definitions.get(&name).filter(|v| v["id"] == "scene") else {
                return Err(Error::Invalid(
                    "Scene order references missing scene".into(),
                ));
            };
            let id = def["uuid"]
                .as_str()
                .map(str::to_owned)
                .unwrap_or_else(|| self.id("scene"));
            let mut items = vec![];
            for (index, raw_item) in def["settings"]["items"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
            {
                let source_name = raw_item["name"]
                    .as_str()
                    .ok_or_else(|| Error::Invalid("Scene item requires name".into()))?;
                let source = definitions
                    .get(source_name)
                    .ok_or_else(|| Error::Invalid("Scene item references missing source".into()))?;
                let source_id = source["uuid"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("import-source-{source_name}"));
                let filters = source["filters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|f| FilterSpec {
                        name: f["name"].as_str().unwrap_or("Filter").into(),
                        kind: FilterKind::Custom(
                            f["versioned_id"]
                                .as_str()
                                .or(f["id"].as_str())
                                .unwrap_or("unknown")
                                .into(),
                        ),
                        settings: f.get("settings").cloned().unwrap_or(json!({})),
                    })
                    .collect();
                let tracks = (1..=6)
                    .filter(|i| source["mixers"].as_u64().unwrap_or(1) & (1 << (i - 1)) != 0)
                    .collect();
                let volume = source["volume"].as_f64().unwrap_or(1.0);
                let audio = AudioTrackConfig {
                    tracks,
                    volume_db: if volume > 0.0 {
                        (20.0 * volume.log10()) as f32
                    } else {
                        -96.0
                    },
                    muted: source["muted"].as_bool().unwrap_or(false),
                    sync_offset_ms: source["sync"].as_i64().unwrap_or(0) / 1_000_000,
                };
                let pair = |key: &str, default: f32| -> [f32; 2] {
                    [
                        raw_item[key]["x"]
                            .as_f64()
                            .map(|v| v as f32)
                            .unwrap_or(default),
                        raw_item[key]["y"]
                            .as_f64()
                            .map(|v| v as f32)
                            .unwrap_or(default),
                    ]
                };
                let item_id = format!("import-item-{id}-{index}");
                imported_item_state.insert(
                    item_id.clone(),
                    SceneItemState {
                        locked: raw_item["locked"].as_bool(),
                        alignment: raw_item["align"].as_u64().map(|n| n as u32),
                        ..Default::default()
                    },
                );
                items.push(SceneItem {
                    children: vec![],
                    id: item_id,
                    source: SourceInfo {
                        id: source_id,
                        name: source_name.into(),
                        kind: kind_from_obs(
                            source["versioned_id"]
                                .as_str()
                                .or(source["id"].as_str())
                                .unwrap_or("unknown"),
                        ),
                        settings: source.get("settings").cloned().unwrap_or(json!({})),
                        filters,
                        audio,
                    },
                    transform: TransformSpec {
                        pos: pair("pos", 0.0),
                        scale: pair("scale", 1.0),
                        rot: raw_item["rot"].as_f64().unwrap_or(0.0) as f32,
                        visible: raw_item["visible"].as_bool().unwrap_or(true),
                        order: index as i32,
                        crop: Crop {
                            left: raw_item["crop_left"].as_u64().unwrap_or(0) as u32,
                            top: raw_item["crop_top"].as_u64().unwrap_or(0) as u32,
                            right: raw_item["crop_right"].as_u64().unwrap_or(0) as u32,
                            bottom: raw_item["crop_bottom"].as_u64().unwrap_or(0) as u32,
                        },
                        bounds: pair("bounds", 0.0),
                        bounds_type: match raw_item["bounds_type"].as_u64().unwrap_or(0) {
                            1 => BoundsType::Stretch,
                            2 => BoundsType::ScaleInner,
                            3 => BoundsType::ScaleOuter,
                            4 => BoundsType::ScaleToWidth,
                            5 => BoundsType::ScaleToHeight,
                            6 => BoundsType::MaxOnly,
                            _ => BoundsType::None,
                        },
                    },
                });
            }
            scenes.push(SceneInfo { id, name, items });
        }
        if scenes.is_empty() {
            return Err(Error::Invalid("OBS collection has no scenes".into()));
        }
        for scene in &mut scenes {
            for item in &mut scene.items {
                expand_group(item, &definitions, &mut vec![])?;
            }
        }
        self.native_feature(
            "import_scene_collection",
            json!({"collection":raw,"scenes":scenes}),
        )?;
        self.active_scene = scenes
            .iter()
            .find(|s| {
                Some(s.name.as_str())
                    == raw["current_program_scene"]
                        .as_str()
                        .or(raw["current_scene"].as_str())
            })
            .or(scenes.first())
            .map(|s| s.id.clone());
        self.features.detached_sources = definitions
            .values()
            .filter(|s| s["id"] != "scene" && s["id"] != "group")
            .filter_map(|s| source_from_raw(s).ok())
            .map(|s| (s.id.clone(), s))
            .collect();
        self.features.audio_state.clear();
        self.features.item_state = imported_item_state;
        self.features.filter_enabled.clear();
        for scene in &scenes {
            for item in items_ref(&scene.items) {
                if let Some(def) = definitions.get(&item.source.name) {
                    for filter in def["filters"].as_array().into_iter().flatten() {
                        if let Some(name) = filter["name"].as_str() {
                            self.features.filter_enabled.insert(
                                format!("{}:{name}", item.source.id),
                                filter["enabled"].as_bool().unwrap_or(true),
                            );
                        }
                    }
                }
            }
        }
        for scene in &scenes {
            for id in
                std::iter::once(&scene.id).chain(items_ref(&scene.items).map(|i| &i.source.id))
            {
                if let Ok(id) = uuid::Uuid::parse_str(id) {
                    if let Ok(n) = u64::try_from(id.as_u128()) {
                        if n < u64::MAX {
                            self.next_id = self.next_id.max(n + 1);
                        }
                    }
                }
            }
        }
        self.scenes = scenes;
        self.features.preview = raw["current_scene"].as_str().map(str::to_owned);
        if let Some(t) = raw["transitions"]
            .as_array()
            .and_then(|a| a.iter().find(|t| t["name"] == raw["current_transition"]))
        {
            self.features.transition = TransitionConfig {
                kind: t["id"].as_str().unwrap_or("fade_transition").into(),
                duration_ms: raw["transition_duration"].as_u64().unwrap_or(300) as u32,
                settings: t.get("settings").cloned().unwrap_or(json!({})),
            };
        }
        self.features.collection = Some(raw.clone());
        Ok(
            json!({"name":raw["name"],"scenes":self.scenes.len(),"sources":definitions.len(),"imported":true}),
        )
    }
    pub fn export_scene_collection(&self) -> Value {
        if let Some(raw) = &self.features.collection {
            return raw.clone();
        }
        let mut raw = self.generated_scene_collection();
        for scene in &self.scenes {
            for item in &scene.items {
                if let Some(meta) = self.features.item_state.get(&item.id) {
                    patch_item(
                        &mut raw,
                        &scene.name,
                        &item.source.name,
                        &json!({"locked":meta.locked.unwrap_or(false),"align":meta.alignment.unwrap_or(5)}),
                    );
                }
                if let Some(audio) = self.features.audio_state.get(&item.source.id) {
                    patch_named_source(&mut raw, &item.source.name, &audio_raw(audio));
                }
                if let Some(source) = raw["sources"]
                    .as_array_mut()
                    .and_then(|a| a.iter_mut().find(|s| s["name"] == item.source.name))
                {
                    if let Some(filters) = source["filters"].as_array_mut() {
                        for f in filters {
                            let key =
                                format!("{}:{}", item.source.id, f["name"].as_str().unwrap_or(""));
                            if let Some(enabled) = self.features.filter_enabled.get(&key) {
                                f["enabled"] = json!(enabled);
                            }
                        }
                    }
                }
            }
        }
        raw["transitions"] = json!([{"name":self.features.transition.kind,"id":self.features.transition.kind,"settings":self.features.transition.settings}]);
        raw["current_transition"] = json!(self.features.transition.kind);
        raw["transition_duration"] = json!(self.features.transition.duration_ms);
        if let Some(name) = &self.features.preview {
            raw["current_scene"] = json!(name);
        }
        raw
    }
    pub fn list_transitions(&self) -> Value {
        json!({"types":self.list_capabilities()["transition_types"],"supported":TRANSITIONS,"current":self.features.transition,"studio_mode":self.features.studio_mode,"preview":self.features.preview,"program":self.scenes.iter().find(|s|Some(&s.id)==self.active_scene.as_ref()).map(|s|&s.name)})
    }
    pub fn set_transition(
        &mut self,
        kind: &str,
        duration_ms: u32,
        settings: Value,
    ) -> Result<Value> {
        if !TRANSITIONS.contains(&kind) || duration_ms > 60000 {
            return Err(Error::Invalid(
                "Unknown transition or duration exceeds 60000 ms".into(),
            ));
        }
        validate_settings(&settings)?;
        self.native_feature("set_transition",json!({"kind":kind,"duration_ms":duration_ms,"settings":settings,"program":self.active_scene}))?;
        self.features.transition = TransitionConfig {
            kind: kind.into(),
            duration_ms,
            settings,
        };
        if let Some(raw) = &mut self.features.collection {
            raw["current_transition"] = json!(kind);
            raw["transition_duration"] = json!(duration_ms);
            let t = json!({"name":kind,"id":kind,"settings":self.features.transition.settings});
            if let Some(ts) = raw["transitions"].as_array_mut() {
                if let Some(v) = ts.iter_mut().find(|t| t["name"] == kind) {
                    merge(v, &t);
                } else {
                    ts.push(t);
                }
            } else {
                raw["transitions"] = json!([t]);
            }
        }
        Ok(self.list_transitions())
    }
    pub fn set_studio_mode(&mut self, enabled: bool) -> Result<Value> {
        self.native_feature("set_studio_mode", json!({"enabled":enabled}))?;
        self.features.studio_mode = enabled;
        if self.features.preview.is_none() {
            self.features.preview = self
                .scenes
                .iter()
                .find(|s| Some(&s.id) == self.active_scene.as_ref())
                .map(|s| s.name.clone());
        }
        Ok(self.list_transitions())
    }
    pub fn set_preview_scene(&mut self, name: &str) -> Result<Value> {
        if !self.features.studio_mode {
            return Err(Error::State("Enable Studio Mode first".into()));
        }
        self.scene_id(name)?;
        self.native_feature("set_preview_scene", json!({"name":name}))?;
        self.features.preview = Some(name.into());
        if let Some(raw) = &mut self.features.collection {
            raw["current_scene"] = json!(name);
        }
        Ok(self.list_transitions())
    }
    pub fn transition_to_program(&mut self) -> Result<Value> {
        if !self.features.studio_mode {
            return Err(Error::State("Enable Studio Mode first".into()));
        }
        let name = self
            .features
            .preview
            .clone()
            .ok_or_else(|| Error::State("Select a preview scene".into()))?;
        let id = self.scene_id(&name)?;
        let previous = self
            .scenes
            .iter()
            .find(|s| Some(&s.id) == self.active_scene.as_ref())
            .map(|s| s.name.clone());
        self.native_feature("transition_to_program",json!({"scene_id":id,"kind":self.features.transition.kind,"duration_ms":self.features.transition.duration_ms}))?;
        self.active_scene = Some(id);
        self.features.preview = previous;
        if let Some(raw) = &mut self.features.collection {
            raw["current_program_scene"] = json!(name);
            raw["current_scene"] = json!(self.features.preview);
        }
        Ok(self.list_transitions())
    }
    pub fn configure_stream(&mut self, config: StreamConfig) -> Result<Value> {
        if self.features.streaming {
            return Err(Error::State("Stop streaming before reconfiguring".into()));
        }
        validate_name(&config.service)?;
        let valid = match config.protocol {
            StreamProtocol::Rtmp => {
                config.server_url.starts_with("rtmp://")
                    || config.server_url.starts_with("rtmps://")
            }
            StreamProtocol::Whip => config.server_url.starts_with("https://"),
            StreamProtocol::Srt => config.server_url.starts_with("srt://"),
        };
        if !valid
            || config.stream_key.expose().is_empty()
            || config.server_url.chars().any(char::is_control)
            || config.stream_key.expose().contains('\0')
        {
            return Err(Error::Invalid(
                "Invalid stream endpoint or credentials".into(),
            ));
        }
        // Only this internal call carries the credential. No Debug/Serialize implementation reveals it.
        self.native_feature("configure_stream",json!({"service":config.service,"protocol":config.protocol,"server_url":config.server_url,"stream_key":config.stream_key.expose()}))?;
        self.features.stream = Some(config);
        Ok(json!({"config":self.features.stream,"active":false}))
    }
    pub fn start_stream(&mut self) -> Result<Value> {
        if self.features.streaming || self.features.stream.is_none() {
            return Err(Error::State("Stream is active or unconfigured".into()));
        }
        self.native_feature("start_stream", json!({}))?;
        self.features.streaming = true;
        Ok(
            json!({"active":true,"config":self.features.stream,"simulated":self.backend.name()=="mock"}),
        )
    }
    pub fn stop_stream(&mut self) -> Result<Value> {
        if !self.features.streaming {
            return Err(Error::State("Stream is not active".into()));
        }
        self.native_feature("stop_stream", json!({}))?;
        self.features.streaming = false;
        Ok(json!({"active":false,"config":self.features.stream}))
    }
    pub fn start_virtual_cam(&mut self) -> Result<Value> {
        if self.features.virtual_cam {
            return Err(Error::State("Virtual camera already active".into()));
        }
        self.native_feature("start_virtual_cam", json!({}))?;
        self.features.virtual_cam = true;
        Ok(json!({"active":true,"simulated":self.backend.name()=="mock"}))
    }
    pub fn stop_virtual_cam(&mut self) -> Result<Value> {
        if !self.features.virtual_cam {
            return Err(Error::State("Virtual camera not active".into()));
        }
        self.native_feature("stop_virtual_cam", json!({}))?;
        self.features.virtual_cam = false;
        Ok(json!({"active":false}))
    }
    pub fn configure_replay_buffer(&mut self, max_seconds: u32, max_mb: u32) -> Result<Value> {
        if self.features.replay_active {
            return Err(Error::State("Stop replay before reconfiguring".into()));
        }
        if !(1..=3600).contains(&max_seconds) || !(1..=65536).contains(&max_mb) {
            return Err(Error::Invalid("Replay seconds 1..3600, MB 1..65536".into()));
        }
        self.native_feature(
            "configure_replay_buffer",
            json!({"max_seconds":max_seconds,"max_mb":max_mb}),
        )?;
        self.features.replay = Some((max_seconds, max_mb));
        Ok(json!({"max_seconds":max_seconds,"max_mb":max_mb}))
    }
    pub fn start_replay_buffer(&mut self) -> Result<Value> {
        if self.features.replay_active || self.features.replay.is_none() {
            return Err(Error::State("Replay active or unconfigured".into()));
        }
        self.native_feature("start_replay_buffer", json!({}))?;
        self.features.replay_active = true;
        Ok(json!({"active":true,"simulated":self.backend.name()=="mock"}))
    }
    pub fn save_replay(&mut self, output_dir: Option<PathBuf>) -> Result<Value> {
        if !self.features.replay_active {
            return Err(Error::State("Replay buffer is not active".into()));
        }
        if let Some(p) = &output_dir {
            validate_c_path(&p.join("replay.mkv"))?;
        }
        let result = self.native_feature("save_replay", json!({"output_dir":output_dir}))?;
        Ok(if result.is_null() {
            json!({"saved":false,"simulated":true,"output_dir":output_dir})
        } else {
            result
        })
    }
    pub fn stop_replay_buffer(&mut self) -> Result<Value> {
        if !self.features.replay_active {
            return Err(Error::State("Replay buffer is not active".into()));
        }
        self.native_feature("stop_replay_buffer", json!({}))?;
        self.features.replay_active = false;
        Ok(json!({"active":false}))
    }
    pub fn list_profiles(&self) -> Value {
        let mut profiles = self.features.profiles.clone();
        if let Some(appdata) = std::env::var_os("APPDATA") {
            if let Ok(entries) =
                std::fs::read_dir(PathBuf::from(appdata).join("obs-studio/basic/profiles"))
            {
                for e in entries.flatten().filter(|e| e.path().is_dir()) {
                    let name = e.file_name().to_string_lossy().into_owned();
                    profiles
                        .entry(name)
                        .or_insert(json!({"origin":"installed","path":e.path(),"read_only":true}));
                }
            }
        }
        json!({"profiles":profiles,"current":self.features.profile})
    }
    pub fn set_profile(&mut self, name: &str) -> Result<Value> {
        validate_name(name)?;
        if self.features.streaming
            || self.features.replay_active
            || self.features.virtual_cam
            || self.recording.as_ref().is_some_and(|r| r.active)
        {
            return Err(Error::State("Stop outputs before switching profile".into()));
        }
        self.save_profile();
        let stored = self
            .features
            .profiles
            .get(name)
            .cloned()
            .or_else(|| read_installed_profile(name));
        self.native_feature("set_profile", json!({"name":name}))?;
        self.features.profile = Some(name.into());
        if let Some(settings) = stored {
            if let Ok(video) = serde_json::from_value::<VideoConfig>(settings["video"].clone()) {
                self.configure_video(video)?;
            }
            if let Ok(encoder) =
                serde_json::from_value::<EncoderConfig>(settings["encoder"].clone())
            {
                self.configure_encoder(encoder)?;
            }
        }
        self.save_profile();
        Ok(self.list_profiles())
    }
    pub fn configure_video(&mut self, config: VideoConfig) -> Result<Value> {
        if [
            config.base_width,
            config.base_height,
            config.output_width,
            config.output_height,
        ]
        .iter()
        .any(|n| !(16..=8192).contains(n) || n % 2 != 0)
            || config.fps_den == 0
            || config.fps_num == 0
            || config.fps_num as f64 / config.fps_den as f64 > 240.0
            || !["NV12", "I420", "I444", "P010", "BGRA"].contains(&config.color_format.as_str())
            || !["601", "709", "srgb", "2100_pq", "2100_hlg"].contains(&config.color_space.as_str())
            || !["partial", "full"].contains(&config.color_range.as_str())
        {
            return Err(Error::Invalid(
                "Invalid video dimensions, FPS or color configuration".into(),
            ));
        }
        if self.features.streaming
            || self.features.replay_active
            || self.features.virtual_cam
            || self.recording.as_ref().is_some_and(|r| r.active)
        {
            return Err(Error::State("Stop outputs before changing video".into()));
        }
        self.native_feature("configure_video", json!(config))?;
        self.features.video_configured = true;
        self.features.video = config.clone();
        self.save_profile();
        Ok(json!(config))
    }
    pub fn configure_encoder(&mut self, config: EncoderConfig) -> Result<Value> {
        if !ENCODERS[..4].contains(&config.encoder_id.as_str())
            || !["CQP", "CBR", "VBR"].contains(&config.rate_control.as_str())
            || !(50..=1_000_000).contains(&config.bitrate_kbps)
            || config.cqp > 51
            || !(1..=20).contains(&config.keyframe_seconds)
            || !["mkv", "mp4", "hybrid_mp4", "mov"].contains(&config.container.as_str())
        {
            return Err(Error::Invalid("Invalid encoder configuration".into()));
        }
        validate_name(&config.preset)?;
        if self.features.streaming
            || self.features.replay_active
            || self.recording.as_ref().is_some_and(|r| r.active)
        {
            return Err(Error::State(
                "Stop encoded outputs before configuring encoder".into(),
            ));
        }
        self.native_feature("configure_encoder", json!(config))?;
        self.features.encoder_configured = true;
        self.features.encoder = config.clone();
        self.save_profile();
        Ok(json!(config))
    }
    fn save_profile(&mut self) {
        if let Some(name) = &self.features.profile {
            self.features.profiles.insert(name.clone(),json!({"origin":"memory","video":self.features.video,"encoder":self.features.encoder}));
        }
    }
    pub fn update_source_settings(
        &mut self,
        scene: &str,
        source: &str,
        patch: Value,
        refresh_browser: bool,
    ) -> Result<SourceInfo> {
        validate_settings(&patch)?;
        let item = self.find_item(scene, source)?;
        if refresh_browser && item.source.kind.obs_id() != "browser_source" {
            return Err(Error::Invalid(
                "Browser refresh requires browser_source".into(),
            ));
        }
        let mut settings = item.source.settings.clone();
        merge(&mut settings, &patch);
        self.native_feature(if item.source.kind.obs_id()=="droidcam_obs"{"update_droidcam"}else{"update_source_settings"},json!({"source_id":item.source.id,"settings":settings,"refresh_browser":refresh_browser}))?;
        for source in self
            .scenes
            .iter_mut()
            .flat_map(|s| sources_mut(&mut s.items))
            .filter(|s| s.id == item.source.id)
        {
            source.settings = settings.clone();
        }
        if let Some(s) = self.features.detached_sources.get_mut(&item.source.id) {
            s.settings = settings.clone();
        }
        self.patch_raw_source(&item.source.name, json!({"settings":settings}));
        self.find_source(&item.source.id)
    }
    pub fn set_scene_item_state(
        &mut self,
        scene: &str,
        source: &str,
        state: SceneItemState,
    ) -> Result<SceneItem> {
        let item = self.find_item(scene, source)?;
        let mut t = item.transform.clone();
        if let Some(v) = state.visible {
            t.visible = v;
        }
        if let Some(v) = state.order_position {
            t.order = v;
        }
        if let Some(v) = &state.crop {
            t.crop = v.clone();
        }
        if let Some(v) = state.bounds {
            t.bounds = v;
        }
        t.validate()?;
        if state.alignment.is_some_and(|a| a > 15) {
            return Err(Error::Invalid(
                "Alignment must be a valid OBS alignment mask".into(),
            ));
        }
        self.native_feature(
            "set_scene_item_state",
            json!({"item_id":item.id,"state":state,"transform":t}),
        )?;
        let scene_id = self.scene_id(scene)?;
        apply_transform(
            &mut self
                .scenes
                .iter_mut()
                .find(|s| s.id == scene_id)
                .unwrap()
                .items,
            &item.id,
            t.clone(),
        )?;
        let mut meta = self
            .features
            .item_state
            .get(&item.id)
            .cloned()
            .unwrap_or_default();
        if state.locked.is_some() {
            meta.locked = state.locked;
        }
        if state.alignment.is_some() {
            meta.alignment = state.alignment;
        }
        self.features
            .item_state
            .insert(item.id.clone(), meta.clone());
        let parent = self.scenes.iter().find(|s| s.id == scene_id).unwrap();
        let scene_name = item_owner(&parent.items, &item.id, &parent.name)
            .unwrap_or_else(|| parent.name.clone());
        if let Some(raw) = &mut self.features.collection {
            let mut patch = json!({"visible":t.visible,"crop_left":t.crop.left,"crop_top":t.crop.top,"crop_right":t.crop.right,"crop_bottom":t.crop.bottom,"bounds":{"x":t.bounds[0],"y":t.bounds[1]}});
            if let Some(v) = meta.locked {
                patch["locked"] = json!(v);
            }
            if let Some(v) = meta.alignment {
                patch["align"] = json!(v);
            }
            patch_item(raw, &scene_name, &item.source.name, &patch);
            if state.order_position.is_some() {
                reorder_raw(raw, &scene_name, &item.source.name, t.order as usize);
            }
        }
        self.find_item(scene, source)
    }
    pub fn create_group(
        &mut self,
        scene: &str,
        group_name: &str,
        item_names: Vec<String>,
    ) -> Result<Value> {
        validate_name(group_name)?;
        if item_names.is_empty() {
            return Err(Error::Invalid("Group requires at least one item".into()));
        }
        if self.scenes.iter().any(|s| {
            s.name == group_name || items_ref(&s.items).any(|i| i.source.name == group_name)
        }) {
            return Err(Error::Invalid("Duplicate group/source name".into()));
        }
        let scene_id = self.scene_id(scene)?;
        let items = item_names
            .iter()
            .map(|n| self.find_item(scene, n))
            .collect::<Result<Vec<_>>>()?;
        let unique = items
            .iter()
            .map(|i| &i.id)
            .collect::<std::collections::BTreeSet<_>>();
        if unique.len() != items.len() {
            return Err(Error::Invalid("Duplicate group member".into()));
        }
        let group_id = self.id("source");
        let item_id = self.id("item");
        let result=self.native_feature(
            "create_group",
            json!({"scene_id":scene_id,"group_name":group_name,"items":items,"group_id":group_id,"item_id":item_id}),
        )?;
        let mut raw = self.export_scene_collection();
        let scene_name = self
            .scenes
            .iter()
            .find(|s| s.id == scene_id)
            .unwrap()
            .name
            .clone();
        let definitions = raw["sources"].as_array_mut().unwrap();
        let def = definitions
            .iter_mut()
            .find(|s| s["name"] == scene_name)
            .unwrap();
        let list = def["settings"]["items"].as_array_mut().unwrap();
        let mut group_items = vec![];
        list.retain(|i| {
            if items.iter().any(|n| i["name"] == n.source.name) {
                group_items.push(i.clone());
                false
            } else {
                true
            }
        });
        let group_transform = result
            .get("group_transform")
            .cloned()
            .map(serde_json::from_value::<TransformSpec>)
            .transpose()?
            .unwrap_or(TransformSpec {
                order: list.len() as i32,
                ..Default::default()
            });
        for raw_item in &mut group_items {
            if let Some(item) = items.iter().find(|i| raw_item["name"] == i.source.name) {
                if let Some(t) = result["members"].get(&item.id) {
                    let t: TransformSpec = serde_json::from_value(t.clone())?;
                    merge(raw_item, &transform_patch(&t));
                }
            }
        }
        let mut group_item =
            json!({"name":group_name,"source_uuid":export_uuid(&group_id),"is_group":true});
        merge(&mut group_item, &transform_patch(&group_transform));
        list.push(group_item);
        let group = json!({"name":group_name,"uuid":export_uuid(&group_id),"id":"group","versioned_id":"group","settings":{"items":group_items,"id_counter":items.len()}});
        if !raw["groups"].is_array() {
            raw["groups"] = json!([]);
        }
        raw["groups"].as_array_mut().unwrap().push(group.clone());
        self.features.collection = Some(raw);
        let parent = self.scenes.iter_mut().find(|s| s.id == scene_id).unwrap();
        let mut children = vec![];
        parent.items.retain(|i| {
            if items.iter().any(|m| m.id == i.id) {
                children.push(i.clone());
                false
            } else {
                true
            }
        });
        for child in &mut children {
            if let Some(t) = result["members"].get(&child.id) {
                child.transform = serde_json::from_value(t.clone())?;
            }
        }
        parent.items.push(SceneItem {
            id: item_id,
            source: SourceInfo {
                id: group_id,
                name: group_name.into(),
                kind: SourceKind::Custom("group".into()),
                settings: group["settings"].clone(),
                filters: vec![],
                audio: AudioTrackConfig::default(),
            },
            transform: group_transform,
            children,
        });
        Ok(group)
    }
    pub fn manage_filter(
        &mut self,
        target: (&str, &str),
        action: FilterAction,
        name: &str,
        kind: Option<String>,
        enabled: Option<bool>,
        settings: Option<Value>,
    ) -> Result<Value> {
        let (scene, source) = target;
        validate_name(name)?;
        let item = self.find_item(scene, source)?;
        let existing = item.source.filters.iter().find(|f| f.name == name).cloned();
        let key = format!("{}:{name}", item.source.id);
        let mut filter = existing.clone().unwrap_or(FilterSpec {
            name: name.into(),
            kind: FilterKind::Custom(kind.clone().unwrap_or_default()),
            settings: json!({}),
        });
        let previous_enabled = self
            .features
            .filter_enabled
            .get(&key)
            .copied()
            .unwrap_or(true);
        let enable = enabled.unwrap_or(
            !self
                .features
                .filter_enabled
                .get(&key)
                .copied()
                .unwrap_or(true),
        );
        match action {
            FilterAction::Add => {
                if existing.is_some() {
                    return Err(Error::Invalid("Duplicate filter name".into()));
                }
                let id =
                    kind.ok_or_else(|| Error::Invalid("Adding a filter requires kind".into()))?;
                validate_name(&id)?;
                filter.kind = FilterKind::Custom(id);
            }
            _ => {
                if existing.is_none() {
                    return Err(Error::NotFound(name.into()));
                }
            }
        }
        if let Some(s) = settings {
            validate_settings(&s)?;
            merge(&mut filter.settings, &s);
        }
        let action_name = match action {
            FilterAction::Add => "add",
            FilterAction::Update => "update",
            FilterAction::Toggle => "toggle",
            FilterAction::Remove => "remove",
        };
        self.native_feature("manage_filter",json!({"source_id":item.source.id,"action":action_name,"filter":filter,"enabled":enabled.unwrap_or(if matches!(action,FilterAction::Toggle){enable}else{previous_enabled})}))?;
        for source in self
            .scenes
            .iter_mut()
            .flat_map(|s| sources_mut(&mut s.items))
            .filter(|s| s.id == item.source.id)
        {
            if matches!(action, FilterAction::Remove) {
                source.filters.retain(|f| f.name != name);
            } else if let Some(f) = source.filters.iter_mut().find(|f| f.name == name) {
                *f = filter.clone();
            } else {
                source.filters.push(filter.clone());
            }
        }
        if let Some(source) = self.features.detached_sources.get_mut(&item.source.id) {
            source.filters.retain(|f| f.name != name);
            if !matches!(action, FilterAction::Remove) {
                source.filters.push(filter.clone());
            }
        }
        if matches!(action, FilterAction::Remove) {
            self.features.filter_enabled.remove(&key);
        }
        if !matches!(action, FilterAction::Remove) {
            self.features.filter_enabled.insert(
                key,
                enabled.unwrap_or(if matches!(action, FilterAction::Toggle) {
                    enable
                } else {
                    previous_enabled
                }),
            );
        }
        if let Some(raw) = &mut self.features.collection {
            edit_raw_filter(
                raw,
                &item.source.name,
                name,
                action_name,
                &filter,
                enabled.unwrap_or(if matches!(action, FilterAction::Toggle) {
                    enable
                } else {
                    previous_enabled
                }),
            );
        }
        Ok(json!(self.find_source(&item.source.id)?))
    }
    pub fn set_audio_mixer(&mut self, source: &str, patch: AudioMixerPatch) -> Result<Value> {
        let s = self.find_source(source)?;
        let mut audio = s.audio.clone();
        if let Some(v) = patch.gain_db {
            audio.volume_db = v;
        }
        if let Some(v) = patch.muted {
            audio.muted = v;
        }
        if let Some(v) = patch.sync_offset_ms {
            audio.sync_offset_ms = v;
        }
        if let Some(v) = &patch.tracks {
            audio.tracks = v.clone();
        }
        audio.validate()?;
        if let Some(device) = &patch.monitoring_device {
            validate_name(device)?;
        }
        self.native_feature(
            "set_audio_mixer",
            json!({"source_id":s.id,"audio":audio,"patch":patch}),
        )?;
        for source in self
            .scenes
            .iter_mut()
            .flat_map(|s| sources_mut(&mut s.items))
            .filter(|source| source.id == s.id)
        {
            source.audio = audio.clone();
        }
        if let Some(source) = self.features.detached_sources.get_mut(&s.id) {
            source.audio = audio.clone();
        }
        let mut meta = serde_json::to_value(
            self.features
                .audio_state
                .get(&s.id)
                .cloned()
                .unwrap_or_default(),
        )?;
        let mut delta = json!(patch);
        delta.as_object_mut().unwrap().retain(|_, v| !v.is_null());
        merge(&mut meta, &delta);
        self.features
            .audio_state
            .insert(s.id.clone(), serde_json::from_value(meta.clone())?);
        let mut raw = json!({});
        if patch.gain_db.is_some() {
            raw["volume"] = json!(audio.linear_volume());
        }
        if patch.muted.is_some() {
            raw["muted"] = json!(audio.muted);
        }
        if patch.sync_offset_ms.is_some() {
            raw["sync"] = json!(audio.sync_offset_ms * 1_000_000);
        }
        if patch.tracks.is_some() {
            raw["mixers"] = json!(tracks_to_mask(&audio.tracks)?);
        }
        let mut audio_extra = audio_raw(&patch);
        if let Some(mono) = patch.mono {
            let previous = self
                .features
                .collection
                .as_ref()
                .and_then(|raw| raw_source(raw, &s.name))
                .and_then(|v| v["flags"].as_u64())
                .unwrap_or(0);
            audio_extra["flags"] = json!(if mono { previous | 2 } else { previous & !2 });
        }
        merge(&mut raw, &audio_extra);
        self.patch_raw_source(&s.name, raw);
        Ok(json!({"source":self.find_source(&s.id)?,"mixer":self.features.audio_state.get(&s.id)}))
    }
    pub fn list_hotkeys(&self) -> Value {
        json!({"hotkeys":self.features.hotkeys,"supported_actions":["start_recording","stop_recording","start_stream","stop_stream","start_virtual_cam","stop_virtual_cam","start_replay_buffer","save_replay","stop_replay_buffer","transition_to_program","toggle_studio_mode","scene:<name>"]})
    }
    pub fn set_hotkey(&mut self, action: &str, keys: Vec<String>) -> Result<Value> {
        validate_name(action)?;
        if !hotkey_action(action) {
            return Err(Error::Invalid("Unsupported hotkey action".into()));
        }
        if keys.len() > 8
            || keys
                .iter()
                .any(|k| k.trim().is_empty() || k.chars().any(char::is_control))
        {
            return Err(Error::Invalid("Invalid hotkey keys".into()));
        }
        self.native_feature("set_hotkey", json!({"action":action,"keys":keys}))?;
        self.features.hotkeys.insert(action.into(), keys);
        Ok(self.list_hotkeys())
    }
    pub fn trigger_hotkey(&mut self, action: &str) -> Result<Value> {
        if !self.features.hotkeys.contains_key(action) {
            return Err(Error::NotFound("Hotkey action is not bound".into()));
        }
        match action {
            "start_recording" => {
                let container = match self.features.encoder.container.as_str() {
                    "mkv" => RecordingContainer::Mkv,
                    "mp4" => RecordingContainer::Mp4,
                    "mov" => RecordingContainer::Mov,
                    _ => RecordingContainer::HybridMp4,
                };
                let ext = match container {
                    RecordingContainer::Mkv => "mkv",
                    RecordingContainer::Mov => "mov",
                    _ => "mp4",
                };
                let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .unwrap()
                    .parent()
                    .unwrap()
                    .join("target/recordings")
                    .join(format!("take-{}.{}", uuid::Uuid::new_v4(), ext));
                self.start_recording(RecordingConfig {
                    output_path: path,
                    container,
                    encoder: VideoEncoder::X264,
                    audio_tracks: (1..=6).collect(),
                    fps: (self.features.video.fps_num / self.features.video.fps_den).max(1),
                    resolution: [
                        self.features.video.output_width,
                        self.features.video.output_height,
                    ],
                })
                .map(|v| json!(v))
            }
            "stop_recording" => self.stop_recording().map(|v| json!(v)),
            "start_stream" => self.start_stream(),
            "stop_stream" => self.stop_stream(),
            "start_virtual_cam" => self.start_virtual_cam(),
            "stop_virtual_cam" => self.stop_virtual_cam(),
            "start_replay_buffer" => self.start_replay_buffer(),
            "stop_replay_buffer" => self.stop_replay_buffer(),
            "save_replay" => self.save_replay(None),
            "transition_to_program" => self.transition_to_program(),
            "toggle_studio_mode" => self.set_studio_mode(!self.features.studio_mode),
            v if v.starts_with("scene:") => {
                let id = self.scene_id(&v[6..])?;
                self.select_scene(&id)?;
                Ok(json!({"program":&v[6..]}))
            }
            _ => Err(Error::Invalid("Unsupported hotkey action".into())),
        }
    }
    pub fn get_stats(&mut self) -> Result<ObsStats> {
        let v = self.native_feature("get_stats", json!({}))?;
        if !v.is_null() {
            return Ok(serde_json::from_value(v)?);
        }
        Ok(ObsStats {
            fps: self.features.video.fps_num as f64 / self.features.video.fps_den as f64,
            dropped_frames: 0,
            skipped_frames: 0,
            cpu_percent: 0.0,
            memory_mb: 0.0,
            outputs: json!({}),
            active_outputs: [
                ("stream", self.features.streaming),
                ("virtual_cam", self.features.virtual_cam),
                ("replay_buffer", self.features.replay_active),
                (
                    "recording",
                    self.recording.as_ref().is_some_and(|r| r.active),
                ),
            ]
            .into_iter()
            .filter(|(_, active)| *active)
            .map(|(name, _)| name.into())
            .collect(),
        })
    }
    pub fn call_feature(&mut self, name: &str, args: Value) -> Result<Value> {
        use FeatureRequest::*;
        let request = decode_feature(name, args)?;
        match request {
            ListPlugins {} => Ok(json!(self.list_plugins())),
            ListCapabilities {} => Ok(self.list_capabilities()),
            ImportSceneCollection { json_or_path } => self.import_scene_collection(json_or_path),
            ConfigureDroidcam {
                scene,
                name,
                config,
            } => self
                .configure_droidcam(&scene, &name, config)
                .map(|v| json!(v)),
            ListTransitions {} => Ok(self.list_transitions()),
            SetTransition {
                kind,
                duration_ms,
                settings,
            } => self.set_transition(&kind, duration_ms, settings),
            SetStudioMode { enabled } => self.set_studio_mode(enabled),
            SetPreviewScene { name } => self.set_preview_scene(&name),
            TransitionToProgram {} => self.transition_to_program(),
            ConfigureStream { config } => self.configure_stream(config),
            StartStream {} => self.start_stream(),
            StopStream {} => self.stop_stream(),
            StartVirtualCam {} => self.start_virtual_cam(),
            StopVirtualCam {} => self.stop_virtual_cam(),
            ConfigureReplayBuffer {
                max_seconds,
                max_mb,
            } => self.configure_replay_buffer(max_seconds, max_mb),
            StartReplayBuffer {} => self.start_replay_buffer(),
            SaveReplay { output_dir } => self.save_replay(output_dir),
            StopReplayBuffer {} => self.stop_replay_buffer(),
            ListProfiles {} => Ok(self.list_profiles()),
            SetProfile { name } => self.set_profile(&name),
            ConfigureVideo { config } => self.configure_video(config),
            ConfigureEncoder { config } => self.configure_encoder(config),
            UpdateSourceSettings {
                scene,
                source,
                settings_patch,
                refresh_browser,
            } => self
                .update_source_settings(&scene, &source, settings_patch, refresh_browser)
                .map(|v| json!(v)),
            SetSceneItemState {
                scene,
                source,
                state,
            } => self
                .set_scene_item_state(&scene, &source, state)
                .map(|v| json!(v)),
            CreateGroup {
                scene,
                group_name,
                item_names,
            } => self.create_group(&scene, &group_name, item_names),
            ManageFilter {
                scene,
                source,
                action,
                name,
                kind,
                enabled,
                settings,
            } => self.manage_filter((&scene, &source), action, &name, kind, enabled, settings),
            SetAudioMixer { source, patch } => self.set_audio_mixer(&source, patch),
            ListHotkeys {} => Ok(self.list_hotkeys()),
            SetHotkey { action, keys } => self.set_hotkey(&action, keys),
            TriggerHotkey { action } => self.trigger_hotkey(&action),
            GetStats {} => self.get_stats().map(|v| json!(v)),
        }
    }
}
fn hotkey_action(a: &str) -> bool {
    [
        "start_recording",
        "stop_recording",
        "start_stream",
        "stop_stream",
        "start_virtual_cam",
        "stop_virtual_cam",
        "start_replay_buffer",
        "save_replay",
        "stop_replay_buffer",
        "transition_to_program",
        "toggle_studio_mode",
    ]
    .contains(&a)
        || a.starts_with("scene:")
}
pub(crate) fn merge(target: &mut Value, patch: &Value) {
    if let (Some(t), Some(p)) = (target.as_object_mut(), patch.as_object()) {
        for (k, v) in p {
            if v.is_object() && t.get(k).is_some_and(Value::is_object) {
                merge(t.get_mut(k).unwrap(), v);
            } else {
                t.insert(k.clone(), v.clone());
            }
        }
    }
}
fn patch_named_source(raw: &mut Value, name: &str, patch: &Value) {
    if let Some(o) = raw.as_object_mut() {
        for (k, v) in o {
            if k == "sources" || k == "groups" {
                if let Some(a) = v.as_array_mut() {
                    for s in a {
                        if s["name"] == name {
                            merge(s, patch);
                        }
                    }
                }
            } else if v.is_object() && v["name"] == name {
                merge(v, patch);
            }
        }
    }
}
fn patch_item(raw: &mut Value, scene: &str, name: &str, patch: &Value) {
    for key in ["sources", "groups"] {
        if let Some(a) = raw[key].as_array_mut() {
            for def in a {
                if def["name"] == scene {
                    if let Some(items) = def["settings"]["items"].as_array_mut() {
                        for item in items {
                            if item["name"] == name {
                                merge(item, patch);
                            }
                        }
                    }
                }
            }
        }
    }
}
fn reorder_raw(raw: &mut Value, scene: &str, name: &str, pos: usize) {
    for key in ["sources", "groups"] {
        if let Some(a) = raw[key].as_array_mut() {
            for def in a {
                if def["name"] == scene {
                    if let Some(items) = def["settings"]["items"].as_array_mut() {
                        if let Some(index) = items.iter().position(|i| i["name"] == name) {
                            let item = items.remove(index);
                            items.insert(pos.min(items.len()), item);
                        }
                    }
                }
            }
        }
    }
}
fn audio_raw(p: &AudioMixerPatch) -> Value {
    let mut raw = json!({});
    if let Some(m) = &p.monitoring {
        raw["monitoring_type"] = json!(match m {
            Monitoring::None => 0,
            Monitoring::MonitorOnly => 1,
            Monitoring::MonitorAndOutput => 2,
        });
    }
    if let Some(m) = p.mono {
        raw["flags"] = json!(if m { 2 } else { 0 });
    }
    raw
}
fn edit_raw_filter(
    raw: &mut Value,
    source: &str,
    name: &str,
    action: &str,
    filter: &FilterSpec,
    enabled: bool,
) {
    for key in ["sources", "groups"] {
        if let Some(s) = raw[key]
            .as_array_mut()
            .and_then(|a| a.iter_mut().find(|s| s["name"] == source))
        {
            if !s["filters"].is_array() {
                s["filters"] = json!([]);
            }
            let fs = s["filters"].as_array_mut().unwrap();
            if action == "remove" {
                fs.retain(|f| f["name"] != name);
            } else {
                let patch = json!({"name":name,"id":filter.kind.obs_id(),"versioned_id":filter.kind.obs_id(),"settings":filter.settings,"enabled":enabled});
                if let Some(f) = fs.iter_mut().find(|f| f["name"] == name) {
                    merge(f, &patch);
                } else {
                    fs.push(patch);
                }
            }
        }
    }
}

fn expand_group(
    item: &mut SceneItem,
    defs: &BTreeMap<String, Value>,
    stack: &mut Vec<String>,
) -> Result<()> {
    if item.source.kind.obs_id() != "group" {
        return Ok(());
    }
    if stack.contains(&item.source.name) || stack.len() > 32 {
        return Err(Error::Invalid("Cyclic or excessively nested group".into()));
    }
    stack.push(item.source.name.clone());
    for (index, member) in item.source.settings["items"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let name = member["name"]
            .as_str()
            .ok_or_else(|| Error::Invalid("Group item name missing".into()))?;
        let def = defs
            .get(name)
            .ok_or_else(|| Error::Invalid("Missing group member source".into()))?;
        let mut child = SceneItem {
            id: format!("{}-child-{index}", item.id),
            source: SourceInfo {
                id: def["uuid"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("import-source-{name}")),
                name: name.into(),
                kind: kind_from_obs(
                    def["versioned_id"]
                        .as_str()
                        .or(def["id"].as_str())
                        .unwrap_or("unknown"),
                ),
                settings: def["settings"].clone(),
                filters: def["filters"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|f| FilterSpec {
                        name: f["name"].as_str().unwrap_or("Filter").into(),
                        kind: FilterKind::Custom(
                            f["versioned_id"]
                                .as_str()
                                .or(f["id"].as_str())
                                .unwrap_or("unknown")
                                .into(),
                        ),
                        settings: f["settings"].clone(),
                    })
                    .collect(),
                audio: AudioTrackConfig {
                    tracks: (1..=6)
                        .filter(|i| def["mixers"].as_u64().unwrap_or(1) & (1 << (i - 1)) != 0)
                        .collect(),
                    volume_db: (20.0 * def["volume"].as_f64().unwrap_or(1.0).max(0.00001).log10())
                        as f32,
                    muted: def["muted"].as_bool().unwrap_or(false),
                    sync_offset_ms: def["sync"].as_i64().unwrap_or(0) / 1000000,
                },
            },
            transform: transform_from_raw(member, index),
            children: vec![],
        };
        expand_group(&mut child, defs, stack)?;
        item.children.push(child);
    }
    stack.pop();
    Ok(())
}

fn read_installed_profile(name: &str) -> Option<Value> {
    // Match discovered directory names, never interpolate untrusted path segments.
    let root = PathBuf::from(std::env::var_os("APPDATA")?).join("obs-studio/basic/profiles");
    let dir = std::fs::read_dir(root)
        .ok()?
        .flatten()
        .find(|e| e.path().is_dir() && e.file_name().to_string_lossy() == name)?
        .path();
    let text = std::fs::read_to_string(dir.join("basic.ini")).ok()?;
    let mut section = String::new();
    let mut fields = BTreeMap::new();
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') && l.ends_with(']') {
            section = l[1..l.len() - 1].into();
        } else if let Some((k, v)) = l.split_once('=') {
            fields.insert(format!("{section}.{}", k.trim()), v.trim().to_string());
        }
    }
    let mut video = VideoConfig::default();
    let num = |k: &str, default: u32| {
        fields
            .get(k)
            .and_then(|v| v.parse::<u32>().ok())
            .unwrap_or(default)
    };
    video.base_width = num("Video.BaseCX", video.base_width);
    video.base_height = num("Video.BaseCY", video.base_height);
    video.output_width = num("Video.OutputCX", video.output_width);
    video.output_height = num("Video.OutputCY", video.output_height);
    video.fps_num = num("Video.FPSCommon", video.fps_num);
    if num("Video.FPSType", 0) == 2 {
        video.fps_num = num("Video.FPSNum", 30);
        video.fps_den = num("Video.FPSDen", 1);
    }
    if let Some(v) = fields.get("Video.ColorFormat") {
        video.color_format = v.clone();
    }
    if let Some(v) = fields.get("Video.ColorSpace") {
        video.color_space = v.to_lowercase();
    }
    if let Some(v) = fields.get("Video.ColorRange") {
        video.color_range = if v.eq_ignore_ascii_case("Full") {
            "full"
        } else {
            "partial"
        }
        .into();
    }
    let mut encoder = EncoderConfig::default();
    if let Some(id) = fields
        .get("AdvOut.RecEncoder")
        .or(fields.get("SimpleOutput.RecEncoder"))
    {
        encoder.encoder_id = if id.contains("nvenc") {
            "jim_nvenc"
        } else if id.contains("amf") || id.contains("amd") {
            if id.contains("hevc") || id.contains("h265") {
                "amd_amf_hevc"
            } else {
                "amd_amf_h264"
            }
        } else {
            "obs_x264"
        }
        .into();
    }
    encoder.bitrate_kbps = num("SimpleOutput.VBitrate", 12000);
    if let Some(v) = fields
        .get("AdvOut.RecFormat2")
        .or(fields.get("SimpleOutput.RecFormat2"))
    {
        if ["mkv", "mp4", "hybrid_mp4", "mov"].contains(&v.as_str()) {
            encoder.container = v.clone();
        }
    }
    encoder.auto_remux = fields.get("Video.AutoRemux").is_some_and(|s| s == "true");
    Some(json!({"video":video,"encoder":encoder,"origin":"installed","read_only":true}))
}

fn source_from_raw(raw: &Value) -> Result<SourceInfo> {
    let name = raw["name"]
        .as_str()
        .ok_or_else(|| Error::Invalid("Source name missing".into()))?;
    Ok(SourceInfo {
        id: raw["uuid"]
            .as_str()
            .map(str::to_owned)
            .unwrap_or_else(|| format!("import-source-{name}")),
        name: name.into(),
        kind: kind_from_obs(
            raw["versioned_id"]
                .as_str()
                .or(raw["id"].as_str())
                .unwrap_or("unknown"),
        ),
        settings: raw.get("settings").cloned().unwrap_or(json!({})),
        filters: raw["filters"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|f| FilterSpec {
                name: f["name"].as_str().unwrap_or("Filter").into(),
                kind: FilterKind::Custom(
                    f["versioned_id"]
                        .as_str()
                        .or(f["id"].as_str())
                        .unwrap_or("unknown")
                        .into(),
                ),
                settings: f.get("settings").cloned().unwrap_or(json!({})),
            })
            .collect(),
        audio: AudioTrackConfig {
            tracks: (1..=6)
                .filter(|i| raw["mixers"].as_u64().unwrap_or(1) & (1 << (i - 1)) != 0)
                .collect(),
            volume_db: (20.0 * raw["volume"].as_f64().unwrap_or(1.0).max(0.00001).log10()) as f32,
            muted: raw["muted"].as_bool().unwrap_or(false),
            sync_offset_ms: raw["sync"].as_i64().unwrap_or(0) / 1_000_000,
        },
    })
}
fn raw_source<'a>(raw: &'a Value, name: &str) -> Option<&'a Value> {
    raw.as_object()?.values().find_map(|v| {
        if v.is_object() && v["name"] == name {
            Some(v)
        } else {
            v.as_array()
                .and_then(|a| a.iter().find(|s| s["name"] == name))
        }
    })
}

fn item_owner(items: &[SceneItem], id: &str, parent: &str) -> Option<String> {
    for item in items {
        if item.id == id {
            return Some(parent.into());
        }
        if let Some(owner) = item_owner(&item.children, id, &item.source.name) {
            return Some(owner);
        }
    }
    None
}
fn kind_from_obs(id: &str) -> SourceKind {
    match id {
        "droidcam_obs" => SourceKind::DroidCam,
        "dshow_input" => SourceKind::CameraDshow,
        "monitor_capture" => SourceKind::DisplayCapture,
        "window_capture" => SourceKind::WindowCapture,
        "browser_source" => SourceKind::Browser,
        "ffmpeg_source" => SourceKind::Media,
        "image_source" => SourceKind::Image,
        "color_source" | "color_source_v2" | "color_source_v3" => SourceKind::Color,
        "text_gdiplus" | "text_gdiplus_v2" | "text_gdiplus_v3" => SourceKind::Text,
        "wasapi_input_capture" => SourceKind::AudioInput,
        "wasapi_output_capture" => SourceKind::AudioOutput,
        _ => SourceKind::Custom(id.into()),
    }
}
fn transform_from_raw(raw: &Value, index: usize) -> TransformSpec {
    let pair = |key: &str, default: f32| {
        [
            raw[key]["x"].as_f64().map(|n| n as f32).unwrap_or(default),
            raw[key]["y"].as_f64().map(|n| n as f32).unwrap_or(default),
        ]
    };
    TransformSpec {
        pos: pair("pos", 0.0),
        scale: pair("scale", 1.0),
        rot: raw["rot"].as_f64().unwrap_or(0.0) as f32,
        visible: raw["visible"].as_bool().unwrap_or(true),
        order: index as i32,
        bounds: pair("bounds", 0.0),
        bounds_type: match raw["bounds_type"].as_u64().unwrap_or(0) {
            1 => BoundsType::Stretch,
            2 => BoundsType::ScaleInner,
            3 => BoundsType::ScaleOuter,
            4 => BoundsType::ScaleToWidth,
            5 => BoundsType::ScaleToHeight,
            6 => BoundsType::MaxOnly,
            _ => BoundsType::None,
        },
        crop: Crop {
            left: raw["crop_left"].as_u64().unwrap_or(0) as u32,
            top: raw["crop_top"].as_u64().unwrap_or(0) as u32,
            right: raw["crop_right"].as_u64().unwrap_or(0) as u32,
            bottom: raw["crop_bottom"].as_u64().unwrap_or(0) as u32,
        },
    }
}

fn transform_patch(t: &TransformSpec) -> Value {
    json!({"pos":{"x":t.pos[0],"y":t.pos[1]},"scale":{"x":t.scale[0],"y":t.scale[1]},"rot":t.rot,"visible":t.visible,"bounds":{"x":t.bounds[0],"y":t.bounds[1]},"bounds_type":t.bounds_type.obs_value(),"crop_left":t.crop.left,"crop_top":t.crop.top,"crop_right":t.crop.right,"crop_bottom":t.crop.bottom})
}
