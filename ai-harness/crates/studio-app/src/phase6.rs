//! One feature gateway for native IPC and the capability-protected loopback API.
use crate::{ai_chat, logiccut_bridge, scale::ChannelStore, StudioResult, StudioState};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};
#[path = "phase7.rs"]
mod phase7;
#[path = "session_gateway.rs"]
mod session_gateway;
pub use session_gateway::ProductionMonitor;

pub fn defaults() -> Value {
    json!({"shortcuts":{"marker":"Ctrl+Shift+M","hide_screen":"Ctrl+Alt+H","palette":"Ctrl+K","ai":"Ctrl+Shift+A","ai_alt":"Ctrl+/","record":"Ctrl+Shift+R","stream":"Ctrl+Shift+S","mute":"Ctrl+M","studio":"Ctrl+Shift+T","transition":"Space","help":"?","left_drawer":"[","right_drawer":"]","theme":"T","room_inputs":"1","room_edit":"2","room_live":"3","room_color":"4","room_audio":"5","room_deliver":"6"},"layout":{"left":264,"right":320,"mixer":210,"left_open":true,"right_open":false},"appearance":{"theme":"dark","room":"inputs"}})
}
struct Data {
    settings: Value,
    scale: ChannelStore,
    destinations: BTreeMap<String, Value>,
    keys: BTreeMap<String, String>,
    active: Vec<String>,
    jobs: Value,
    events: Vec<Value>,
    mapping: Value,
    proposal: Value,
}
#[derive(Clone)]
pub struct Phase6 {
    pub studio: StudioState,
    pub root: PathBuf,
    data: Arc<Mutex<Data>>,
    ai_busy: Arc<std::sync::atomic::AtomicBool>,
    progress: Arc<Mutex<Option<ai_chat::Progress>>>,
    creator: Arc<Mutex<session_gateway::CreatorRuntime>>,
}
impl Phase6 {
    pub fn new(studio: StudioState, root: PathBuf) -> Self {
        // canonicalize() returns extended-length drive paths on Windows. The
        // recording boundary deliberately accepts ordinary C: paths only.
        let root = if cfg!(windows) {
            let text = root.to_string_lossy();
            PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
        } else {
            root
        };
        let saved: Value = std::fs::read(root.join("target/phase6-settings.json"))
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or_else(defaults);
        let mut settings = if valid_settings(&saved).is_ok() {
            saved
        } else {
            defaults()
        };
        // Migrate old operator settings without discarding custom bindings.
        if settings.get("appearance").is_none() {
            settings["appearance"] = defaults()["appearance"].clone();
        }
        for (key, value) in defaults()["shortcuts"].as_object().unwrap() {
            if settings["shortcuts"].get(key).is_none()
                && !settings["shortcuts"]
                    .as_object()
                    .unwrap()
                    .values()
                    .any(|v| v == value)
            {
                settings["shortcuts"][key] = value.clone();
            }
        }
        let persisted: Value = std::fs::read(root.join("target/phase6-destinations.json"))
            .ok()
            .and_then(|v| serde_json::from_slice(&v).ok())
            .unwrap_or(json!({}));
        let destinations =
            serde_json::from_value(persisted["destinations"].clone()).unwrap_or_default();
        let keys = serde_json::from_value(persisted["keys"].clone()).unwrap_or_default();
        let creator = Arc::new(Mutex::new(session_gateway::CreatorRuntime::new(&root)));
        Self {
            studio,
            root,
            data: Arc::new(Mutex::new(Data {
                settings,
                scale: ChannelStore::default(),
                destinations,
                keys,
                active: vec![],
                jobs: json!({}),
                events: vec![],
                mapping: json!([]),
                proposal: Value::Null,
            })),
            ai_busy: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            progress: Arc::new(Mutex::new(None)),
            creator,
        }
    }
    pub fn set_ai_progress(&self, progress: ai_chat::Progress) {
        *self.progress.lock().unwrap() = Some(progress);
    }
    pub fn request(&self, op: &str, args: Value) -> StudioResult<Value> {
        crate::security::validate_paths(&args, &self.root)?;
        match op {
            "watchdog_state"
            | "watchdog_eval"
            | "watchdog_handle"
            | "session_state"
            | "marker_add"
            | "marker_rename"
            | "marker_delete"
            | "marker_undo"
            | "marker_list"
            | "marker_export_sidecar"
            | "replay_config"
            | "save_clip"
            | "hide_screen"
            | "takeover_set"
            | "countdown_set"
            | "sound_list"
            | "sound_add"
            | "sound_update"
            | "sound_remove"
            | "sound_play"
            | "sound_stop"
            | "sound_stop_all"
            | "agent_mcp_plan"
            | "agent_mcp_install" => self.creator_request(op, args),
            "bootstrap" => Ok(
                json!({"studio":self.studio.bootstrap()?,"settings":self.data.lock().unwrap().settings,"subscription":ai_chat::subscription(&ai_chat::auth_path()),"destinations":self.destinations(),"logiccut":logiccut_bridge::inspect(),"catalog":self.studio.tool_catalog()?}),
            ),
            "preview" => self.studio.live_preview_frame(),
            "memory_profile" => Ok(crate::memory::profile()),
            "native_state" => self
                .studio
                .native_gateway("phase8_native_state".into(), args),
            "microphones" => self
                .studio
                .native_gateway("phase4_list_microphones".into(), json!({})),
            "connect_microphone" => {
                let device = args["device_id"]
                    .as_str()
                    .ok_or("Microphone device id required")?;
                let name = args["name"].as_str().ok_or("Microphone name required")?;
                let scene = self.studio.bootstrap()?.active_scene;
                let source = self.studio.add_source(
                    scene,
                    name.into(),
                    "audio_input".into(),
                    Some(json!({"device_id":device})),
                )?;
                self.studio
                    .set_audio_tracks(name.into(), vec![1, 3], Some(0.0), Some(false))?;
                Ok(source)
            }
            "settings" => {
                if args.is_null() || args == json!({}) {
                    return Ok(self.data.lock().unwrap().settings.clone());
                }
                valid_settings(&args)?;
                self.persist("phase6-settings.json", &args)?;
                self.data.lock().unwrap().settings = args.clone();
                Ok(args)
            }
            "subscription" => Ok(ai_chat::subscription(&ai_chat::auth_path())),
            "subscription_probe" => ai_chat::account_probe(),
            "auth" => {
                let action = args["action"].as_str().ok_or("Missing auth action")?;
                match action {
                    "login" => ai_chat::login_start(true),
                    "login_start" => ai_chat::login_start(false),
                    "cancel_login" => {
                        ai_chat::cancel_login();
                        Ok(json!({"cancelled":true}))
                    }
                    "logout" => {
                        ai_chat::cancel_login();
                        let mut c = ai_chat::codex_command()?;
                        c.arg("logout");
                        ai_chat::bounded_process(
                            c,
                            String::new(),
                            std::time::Duration::from_secs(15),
                        )?;
                        Ok(ai_chat::subscription(&ai_chat::auth_path()))
                    }
                    _ => Err("Unknown auth action".into()),
                }
            }
            "tool" => self.tool(
                args["tool"].as_str().ok_or("Missing tool")?,
                args.get("arguments").cloned().unwrap_or(json!({})),
            ),
            "ai_events" => Ok(json!(self.data.lock().unwrap().events)),
            "chat" => self.chat(args),
            "scale_seed" => {
                if self.studio.bootstrap()?.runtime.obs_mode == "native" {
                    return Err("Scale fixtures are available only in mock/test mode".into());
                }
                self.data.lock().unwrap().scale.seed(120);
                Ok(json!({"cameras":120,"microphones":120,"synthetic":true}))
            }
            "scale_window" => Ok(self.data.lock().unwrap().scale.window(
                args["kind"].as_str().unwrap_or(""),
                args["query"].as_str().unwrap_or(""),
                args["offset"].as_u64().unwrap_or(0) as usize,
                args["limit"].as_u64().unwrap_or(24) as usize,
                args["since"].as_u64().unwrap_or(0),
            )),
            "scale_bulk" => {
                let ids: Vec<String> =
                    serde_json::from_value(args["ids"].clone()).map_err(|e| e.to_string())?;
                self.data.lock().unwrap().scale.bulk(&ids, &args["patch"])
            }
            "destinations" => Ok(self.destinations()),
            "destination_save" => self.save_destination(args),
            "destination_remove" => {
                let id = args["id"].as_str().ok_or("Missing destination")?;
                {
                    let mut d = self.data.lock().unwrap();
                    if d.active.contains(&id.to_owned()) {
                        return Err("Stop this destination before removing it".into());
                    }
                    d.destinations.remove(id);
                    d.keys.remove(id);
                }
                self.save_vault()?;
                Ok(self.destinations())
            }
            "destination_start" => self.start_destinations(),
            "destination_stop" => {
                let active = self.data.lock().unwrap().active.clone();
                let mut errors = vec![];
                for id in active {
                    match self
                        .studio
                        .native_gateway("phase6_stop_destination".into(), json!({"id":id}))
                    {
                        Ok(_) => self.data.lock().unwrap().active.retain(|s| s != &id),
                        Err(e) => errors.push(e),
                    }
                }
                if errors.is_empty() {
                    Ok(self.destinations())
                } else {
                    Err(errors.join("; "))
                }
            }
            "destination_test" => {
                let destinations = self.data.lock().unwrap().destinations.clone();
                let mut result = vec![];
                for (id, d) in destinations {
                    let url = d["server_url"].as_str().unwrap_or("");
                    let rest = url.split("://").nth(1).unwrap_or("");
                    let host = rest.split('/').next().unwrap_or("");
                    let address = if host.contains(':') {
                        host.to_owned()
                    } else {
                        format!(
                            "{host}:{}",
                            if url.starts_with("rtmps:") { 443 } else { 1935 }
                        )
                    };
                    use std::net::ToSocketAddrs;
                    let ok = address.to_socket_addrs().ok().is_some_and(|mut a| {
                        a.any(|a| {
                            std::net::TcpStream::connect_timeout(
                                &a,
                                std::time::Duration::from_millis(400),
                            )
                            .is_ok()
                        })
                    });
                    result.push(json!({"id":id,"reachable":ok,"test":"TCP reachability only; no media or key sent"}));
                }
                Ok(json!(result))
            }
            "logiccut_inspect" => Ok(logiccut_bridge::inspect()),
            "logiccut_mapping" => {
                let mapping = args["mapping"]
                    .as_array()
                    .ok_or("mapping must be an array")?;
                if mapping.len() > 240 {
                    return Err("Maximum 240 ingest mappings".into());
                }
                self.data.lock().unwrap().mapping = json!(mapping);
                Ok(json!({"mapping":mapping}))
            }
            "logiccut_run" => self.queue_job(args),
            "logiccut_jobs" => Ok(self.data.lock().unwrap().jobs.clone()),
            "grade" | "recordings" | "proposal" | "proposal_review" | "proposal_dismiss"
            | "proposal_apply" | "export" => self.phase7(op, args),
            _ => Err(format!("Unknown Studio operation: {op}")),
        }
    }
    fn persist(&self, file: &str, value: &Value) -> StudioResult<()> {
        let path = self.root.join("target").join(file);
        std::fs::create_dir_all(path.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(
            path.with_extension("tmp"),
            serde_json::to_vec_pretty(value).unwrap(),
        )
        .map_err(|e| e.to_string())?;
        std::fs::rename(path.with_extension("tmp"), path).map_err(|e| e.to_string())
    }
    fn destinations(&self) -> Value {
        let d = self.data.lock().unwrap();
        json!({"targets":d.destinations.values().collect::<Vec<_>>(),"active":d.active})
    }
    fn save_vault(&self) -> StudioResult<()> {
        let d = self.data.lock().unwrap();
        self.persist(
            "phase6-destinations.json",
            &json!({"destinations":d.destinations,"keys":d.keys}),
        )
    }
    fn save_destination(&self, mut args: Value) -> StudioResult<Value> {
        let name = args["name"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or("Name is required")?
            .to_owned();
        let url = args["server_url"]
            .as_str()
            .ok_or("RTMP URL required")?
            .to_owned();
        let authority = url
            .split("://")
            .nth(1)
            .and_then(|s| s.split('/').next())
            .unwrap_or("");
        if !(url.starts_with("rtmp://") || url.starts_with("rtmps://"))
            || authority.is_empty()
            || authority.contains('@')
            || url.contains('?')
            || url.contains('#')
        {
            return Err(
                "Use an RTMP/RTMPS URL without embedded credentials, query, or fragment".into(),
            );
        }
        let id = args["id"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        let key = args
            .as_object_mut()
            .unwrap()
            .remove("stream_key")
            .and_then(|v| v.as_str().map(str::to_owned));
        {
            let mut d = self.data.lock().unwrap();

            if d.active.contains(&id) {
                return Err("Stop this destination before editing it".into());
            }
            if d.destinations.len() >= 8 && !d.destinations.contains_key(&id) {
                return Err("Maximum 8 simultaneous destinations".into());
            }
            if let Some(key) = key.filter(|s| !s.is_empty()) {
                d.keys.insert(id.clone(), protect(&key)?);
            }
            let key_present = d.keys.contains_key(&id);
            d.destinations.insert(id.clone(),json!({"id":id,"name":name,"server_url":url,"enabled":args["enabled"].as_bool().unwrap_or(true),"key_present":key_present,"stream_key":"********"}));
        }
        self.save_vault()?;
        Ok(self.destinations())
    }
    fn start_destinations(&self) -> StudioResult<Value> {
        let configs = {
            let d = self.data.lock().unwrap();
            d.destinations
                .iter()
                .filter(|(id, v)| v["enabled"] == true && !d.active.contains(id))
                .map(|(id, v)| {
                    let key = d.keys.get(id).ok_or("A stream key is required")?;
                    Ok((id.clone(), v.clone(), unprotect(key)?))
                })
                .collect::<StudioResult<Vec<_>>>()?
        };
        if configs.is_empty() {
            return Err("Add and enable a streaming destination first".into());
        }
        let mut started = vec![];
        for (id, d, key) in configs {
            let result = self.studio.native_gateway(
                "phase6_start_destination".into(),
                json!({"id":id,"server_url":d["server_url"],"stream_key":key}),
            );
            if let Err(e) = result {
                for id in &started {
                    if self
                        .studio
                        .native_gateway("phase6_stop_destination".into(), json!({"id":id}))
                        .is_ok()
                    {
                        self.data.lock().unwrap().active.retain(|s| s != id)
                    }
                }
                return Err(e);
            }
            self.data.lock().unwrap().active.push(id.clone());
            started.push(id);
        }
        Ok(self.destinations())
    }
    fn queue_job(&self, args: Value) -> StudioResult<Value> {
        let preset = args["preset"].as_str().ok_or("Missing preset")?.to_owned();
        if ![
            "crispvoice",
            "speaker-switch",
            "silence-trim",
            "clean-cut",
            "condensed",
            "export",
        ]
        .contains(&preset.as_str())
        {
            return Err("Unknown LogicCut preset".into());
        }
        let id = uuid::Uuid::new_v4().to_string();
        let config = args.get("config").cloned().unwrap_or(json!({}));
        crate::security::validate_paths(&config, &self.root)?;
        if !config["file"].is_string() && !config["mapping"].is_array() {
            return Err("Select a local recording or ingest mapping first".into());
        }
        {
            let mut d = self.data.lock().unwrap();
            if d.jobs.as_object().unwrap().len() >= 100 {
                let old: Vec<_> = d
                    .jobs
                    .as_object()
                    .unwrap()
                    .iter()
                    .filter(|(_, j)| j["status"] == "done" || j["status"] == "error")
                    .take(50)
                    .map(|(id, _)| id.clone())
                    .collect();
                for id in old {
                    d.jobs.as_object_mut().unwrap().remove(&id);
                }
            }
            if d.jobs
                .as_object()
                .unwrap()
                .values()
                .filter(|j| j["status"] == "running" || j["status"] == "queued")
                .count()
                >= 2
            {
                return Err("Two processing jobs are already running".into());
            }
            d.jobs[&id] = json!({"id":id,"preset":preset,"status":"queued"});
        }
        let this = self.clone();
        let job_id = id.clone();
        std::thread::spawn(move || {
            this.data.lock().unwrap().jobs[&job_id]["status"] = json!("running");
            let clip_mark = config["clip_mark"] == true;
            let clip_source = config["file"].clone();
            let result = logiccut_bridge::run(&this.root, &job_id, &preset, config);
            if clip_mark {
                if let Ok(value) = &result {
                    if let Some(end) = value["source_end_s"].as_f64() {
                        let _ = this.creator_request(
                            "marker_add",
                            json!({"timestamp_s":end,"title":"Replay clip","kind":"clip_mark","source":clip_source}),
                        );
                    }
                }
            }
            let mut d = this.data.lock().unwrap();
            let j = &mut d.jobs[&job_id];
            j["status"] = json!(if result.is_ok() { "done" } else { "error" });
            j["result"] = match result {
                Ok(v) => v,
                Err(e) => json!({"error":e}),
            };
        });
        Ok(json!({"id":id,"status":"queued"}))
    }
    pub fn tool(&self, name: &str, args: Value) -> StudioResult<Value> {
        logiccut_mcp::validate_studio_tool(name, &args)?;
        crate::security::validate_paths(&args, &self.root)?;
        // Serialize capture mutations with the privacy toggle; no new capture can
        // become visible between the visibility snapshot and its suppression.
        let _capture_guard = if matches!(
            name,
            "obs_add_source"
                | "obs_set_transform"
                | "obs_set_scene_item_state"
                | "obs_update_source_settings"
                | "obs_import_scene_collection"
                | "obs_create_group"
                | "obs_select_camera"
                | "obs_connect_droidcam"
        ) {
            let runtime = self.creator.lock().unwrap();
            runtime.require_visible_capture()?;
            Some(runtime)
        } else {
            None
        };
        let mut args = args;
        if matches!(
            name,
            "obs_set_audio_mixer"
                | "obs_set_scene_item_state"
                | "obs_configure_encoder"
                | "obs_configure_video"
                | "obs_configure_stream"
        ) {
            for key in ["patch", "state", "config"] {
                if let Some(Value::Object(values)) =
                    args.as_object_mut().and_then(|a| a.remove(key))
                {
                    args.as_object_mut().unwrap().extend(values);
                }
            }
        }
        match name {
            "watchdog_status" => self.request("watchdog_state", args),
            "handle_watchdog_alert" => self.request("watchdog_handle", args),
            "add_session_marker" => self.request("marker_add", args),
            "list_session_markers" => self.request("marker_list", args),
            "set_hide_screen" => self.request("hide_screen", args),
            "set_takeover" => self.request("takeover_set", args),
            "play_sound" => self.request("sound_play", args),
            "stop_sounds" => self.request("sound_stop_all", args),
            "run_clean_cut" => {
                let preset = if args["mode"] == "condensed" {
                    "condensed"
                } else {
                    "clean-cut"
                };
                self.queue_job(json!({"preset":preset,"config":args}))
            }
            "studio_propose_edit" => self.phase7("proposal", args),
            "studio_apply_edit" => self.phase7("proposal_apply", args),
            "studio_grade" => self.phase7("grade", args),
            "obs_list_scenes" => self.studio.list_scenes(),
            "obs_select_scene" => {
                let name = args["name"]
                    .as_str()
                    .or(args["scene_id"].as_str())
                    .ok_or("Scene name or identifier required")?;
                let boot = self.studio.bootstrap()?;
                let scene = boot
                    .scenes
                    .iter()
                    .find(|s| s.name == name || s.id == name)
                    .ok_or("Scene unavailable")?;
                self.studio.select_scene(scene.name.clone())
            }
            "obs_create_scene" => {
                let scene = self
                    .studio
                    .create_scene(args["name"].as_str().ok_or("Scene name required")?.into())?;
                self.refresh_takeover()?;
                Ok(scene)
            }
            "obs_start_recording" => self.studio.start_recording(
                Some(
                    self.root
                        .join("target/recordings")
                        .join(format!("{}.mkv", uuid::Uuid::new_v4()))
                        .to_string_lossy()
                        .into(),
                ),
                None,
                Some("mkv".into()),
                None,
            ),
            "obs_stop_recording" => self.studio.stop_recording(Some(false)),
            "obs_list_cameras" => self
                .studio
                .list_cameras(args["refresh"].as_bool().unwrap_or(false)),
            "obs_select_camera" => self.studio.select_camera(
                args["device_id"]
                    .as_str()
                    .ok_or("Device id required")?
                    .into(),
                args["name"].as_str().unwrap_or("Camera").into(),
            ),
            "obs_connect_droidcam" => self.studio.connect_droidcam(
                args["wifi_ip"]
                    .as_str()
                    .ok_or("Phone address required")?
                    .into(),
                args["wifi_port"]
                    .as_u64()
                    .and_then(|v| u16::try_from(v).ok())
                    .filter(|v| *v > 0)
                    .ok_or("Valid port required")?,
                args["mode"].as_str().unwrap_or("wifi").into(),
                args["activate"].as_bool().unwrap_or(true),
                args["usb_device"].as_str().map(str::to_owned),
            ),
            "logiccut_inspect" | "logiccut_run" | "logiccut_jobs" | "logiccut_mapping" => {
                self.request(name, args)
            }
            "obs_list_microphones" => self.request("microphones", args),
            "obs_connect_microphone" => self.request("connect_microphone", args),
            "studio_start_destinations" => self.request("destination_start", args),
            "studio_stop_destinations" => self.request("destination_stop", args),
            _ if name.starts_with("obs_") => self.studio.raw_tool(name.into(), args),
            _ => Err("Tool is not in the Studio catalog".into()),
        }
    }
    fn chat(&self, args: Value) -> StudioResult<Value> {
        let progress = self
            .progress
            .lock()
            .unwrap()
            .clone()
            .unwrap_or_else(|| Arc::new(|_| {}));
        self.chat_stream(args, progress)
    }
    pub fn chat_stream(&self, args: Value, progress: ai_chat::Progress) -> StudioResult<Value> {
        use std::sync::atomic::Ordering;
        if self.ai_busy.swap(true, Ordering::AcqRel) {
            return Err("An AI turn is already running".into());
        }
        struct Reset(Arc<std::sync::atomic::AtomicBool>);
        impl Drop for Reset {
            fn drop(&mut self) {
                self.0.store(false, Ordering::Release)
            }
        }
        let _reset = Reset(self.ai_busy.clone());
        let prompt = args["prompt"]
            .as_str()
            .filter(|s| !s.trim().is_empty() && s.len() <= 16_000)
            .ok_or("Enter a prompt under 16000 characters")?;
        progress(json!({"type":"progress","stage":"accepted"}));
        let plan = if let Some(plan) = direct_plan(prompt) {
            plan
        } else {
            let mut catalog = self.studio.tool_catalog()?;
            catalog.as_array_mut().ok_or("Invalid tool catalog")?.extend([
                json!({"name":"studio_apply_edit","inputSchema":{"type":"object","properties":{"id":{"type":"string"}},"required":["id"]}}),
                json!({"name":"studio_propose_edit","inputSchema":{"type":"object","properties":{"preset":{"enum":["silence-trim","crispvoice","speaker-switch","clean-cut","condensed"]},"config":{"type":"object","properties":{"file":{"type":"string"}}}},"required":["preset","config"]}}),
                json!({"name":"studio_grade","inputSchema":{"type":"object","properties":{"scene":{"type":"string"},"source":{"type":"string"},"exposure":{"type":"number"},"contrast":{"type":"number"},"temperature":{"type":"number"},"tint":{"type":"number"},"saturation":{"type":"number"},"look":{"enum":["neutral","warm","cool"]}},"required":["scene","source","exposure","contrast","temperature","tint","saturation"]}})
            ]);
            // Release the proposal mutex before waiting for the provider so UI
            // polling, review and status requests stay responsive during turns.
            let proposal = self.data.lock().unwrap().proposal.clone();
            let context = json!({"studio":self.studio.bootstrap()?,"proposal":proposal,"selection":args.get("context").cloned().unwrap_or(Value::Null)});
            ai_chat::plan_turn_stream(
                args["model"].as_str().unwrap_or("gpt-6.1-sol"),
                prompt,
                catalog,
                context,
                progress.clone(),
            )?
        };
        let calls = plan["calls"].as_array().ok_or("Invalid AI plan")?;
        if calls.len() > 8 {
            return Err("Maximum 8 tools per turn".into());
        }
        let mut cards = vec![];
        for call in calls {
            let tool = call["tool"].as_str().ok_or("Invalid tool")?;
            let input: Value =
                serde_json::from_str(call["arguments_json"].as_str().unwrap_or("{}"))
                    .map_err(|_| "Invalid tool arguments")?;
            let id = uuid::Uuid::new_v4().to_string();
            let running = json!({"id":id,"tool":tool,"arguments":obs_bridge::redact(input.clone()),"status":"running"});
            {
                let mut d = self.data.lock().unwrap();
                if d.events.len() >= 100 {
                    d.events.drain(..50);
                }
                d.events.push(running.clone());
            }
            progress(json!({"type":"tool_progress","card":running}));
            let start = std::time::Instant::now();
            let result = self.tool(tool, input);
            let mut card = running;
            card["status"] = json!(if result.is_ok() { "done" } else { "error" });
            card["result"] = match result {
                Ok(v) => obs_bridge::redact(v),
                Err(e) => json!({"error":e}),
            };
            card["duration_ms"] = json!(start.elapsed().as_millis());
            {
                let mut d = self.data.lock().unwrap();
                if let Some(v) = d.events.iter_mut().find(|v| v["id"] == id) {
                    *v = card.clone();
                }
            }
            progress(json!({"type":"tool_progress","card":card}));
            cards.push(card);
        }
        Ok(
            json!({"reply":plan["reply"],"cards":cards,"engine":if direct_plan(prompt).is_some(){"Studio local tools"}else{"ChatGPT subscription"}}),
        )
    }
}
pub fn direct_plan(prompt: &str) -> Option<Value> {
    let text = prompt.trim();
    let p = text.to_lowercase();
    let (tool, args) = if let Some(title) = text.strip_prefix("/marker ") {
        (
            "add_session_marker".into(),
            json!({"title":title,"kind":"marker"}),
        )
    } else if let Some(s) = text.strip_prefix('/') {
        let (name, raw) = s.split_once(' ').unwrap_or((s, "{}"));
        (name.to_owned(), serde_json::from_str(raw).ok()?)
    } else if ["list scenes", "show scenes", "inspect studio"].contains(&p.as_str()) {
        ("obs_list_scenes".into(), json!({}))
    } else if p == "list cameras" {
        ("obs_list_cameras".into(), json!({}))
    } else if p == "inspect logiccut" {
        ("logiccut_inspect".into(), json!({}))
    } else if let Some(name) = text.strip_prefix("switch scene ") {
        ("obs_select_scene".into(), json!({"name":name}))
    } else if p == "start recording" {
        ("obs_start_recording".into(), json!({}))
    } else if p == "stop recording" {
        ("obs_stop_recording".into(), json!({}))
    } else if p == "enable studio mode" || p == "disable studio mode" {
        (
            "obs_set_studio_mode".into(),
            json!({"enabled":p.starts_with("enable")}),
        )
    } else if p == "transition" {
        ("obs_transition_to_program".into(), json!({}))
    } else {
        return None;
    };
    Some(
        json!({"reply":"Studio tool results","calls":[{"tool":tool,"arguments_json":args.to_string()}]}),
    )
}
fn valid_settings(v: &Value) -> StudioResult<()> {
    let shortcuts = v["shortcuts"]
        .as_object()
        .ok_or("Shortcuts must be an object")?;
    let mut seen = std::collections::HashSet::new();
    for (k, value) in shortcuts {
        let s = value.as_str().ok_or("Shortcut must be text")?;
        if s.is_empty() || s.len() > 50 || !seen.insert(s.to_lowercase()) {
            return Err(format!("Invalid or duplicate shortcut: {k}"));
        }
    }
    if !v["layout"].is_object() {
        return Err("Layout must be an object".into());
    }
    if let Some(appearance) = v.get("appearance") {
        if !["dark", "light"].contains(&appearance["theme"].as_str().unwrap_or(""))
            || !["inputs", "edit", "live", "color", "audio", "deliver"]
                .contains(&appearance["room"].as_str().unwrap_or(""))
        {
            return Err("Invalid theme or room".into());
        }
    }
    Ok(())
}
#[cfg(windows)]
fn crypt(text: &[u8], encrypt: bool) -> StudioResult<Vec<u8>> {
    use std::ffi::c_void;
    #[repr(C)]
    struct Blob {
        len: u32,
        data: *mut u8,
    }
    #[link(name = "crypt32")]
    extern "system" {
        fn CryptProtectData(
            input: *const Blob,
            description: *const u16,
            entropy: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            out: *mut Blob,
        ) -> i32;
        fn CryptUnprotectData(
            input: *const Blob,
            description: *mut *mut u16,
            entropy: *const Blob,
            reserved: *mut c_void,
            prompt: *mut c_void,
            flags: u32,
            out: *mut Blob,
        ) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn LocalFree(p: *mut c_void) -> *mut c_void;
    }
    unsafe {
        let input = Blob {
            len: text.len() as u32,
            data: text.as_ptr() as *mut u8,
        };
        let mut out = Blob {
            len: 0,
            data: std::ptr::null_mut(),
        };
        let nil = std::ptr::null_mut();
        let ok = if encrypt {
            CryptProtectData(
                &input,
                std::ptr::null(),
                std::ptr::null(),
                nil,
                nil,
                1,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &input,
                std::ptr::null_mut(),
                std::ptr::null(),
                nil,
                nil,
                1,
                &mut out,
            )
        };
        if ok == 0 {
            return Err("Windows stream key vault unavailable".into());
        }
        let v = std::slice::from_raw_parts(out.data, out.len as usize).to_vec();
        LocalFree(out.data.cast());
        Ok(v)
    }
}
fn protect(s: &str) -> StudioResult<String> {
    use base64::Engine;
    #[cfg(windows)]
    return Ok(base64::engine::general_purpose::STANDARD.encode(crypt(s.as_bytes(), true)?));
    #[cfg(not(windows))]
    {
        let _ = s;
        Err("Windows vault required".into())
    }
}
fn unprotect(s: &str) -> StudioResult<String> {
    use base64::Engine;
    #[cfg(windows)]
    return String::from_utf8(crypt(
        &base64::engine::general_purpose::STANDARD
            .decode(s)
            .map_err(|_| "Invalid vault entry")?,
        false,
    )?)
    .map_err(|_| "Invalid vault text".into());
    #[cfg(not(windows))]
    {
        let _ = s;
        Err("Windows vault required".into())
    }
}
#[tauri::command]
pub async fn studio_phase6(
    state: tauri::State<'_, Phase6>,
    op: String,
    args: Option<Value>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state
            .request(&op, args.unwrap_or(json!({})))
            .map(obs_bridge::redact)
    })
    .await
    .map_err(|e| e.to_string())?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shortcuts_persist_and_reject_duplicates() {
        let d = tempfile::tempdir().unwrap();
        let studio = StudioState::mock().unwrap();
        let s = Phase6::new(studio.clone(), d.path().into());
        let mut v = defaults();
        v["shortcuts"]["ai"] = json!("Alt+A");
        s.request("settings", v.clone()).unwrap();
        let next = Phase6::new(studio.clone(), d.path().into());
        assert_eq!(next.request("settings", Value::Null).unwrap(), v);
        v["shortcuts"]["record"] = json!("Alt+A");
        assert!(s.request("settings", v).is_err());
        studio.shutdown().unwrap();
    }
    #[test]
    fn live_chat_tool_executes_and_unknown_tool_is_error() {
        let d = tempfile::tempdir().unwrap();
        let studio = StudioState::mock().unwrap();
        let s = Phase6::new(studio.clone(), d.path().into());
        let v = s.request("chat", json!({"prompt":"list scenes"})).unwrap();
        assert_eq!(v["cards"][0]["status"], "done");
        assert!(s.tool("shell", json!({})).is_err());
        let v = s
            .request(
                "chat",
                json!({"prompt":"/obs_select_scene {\"name\":\"missing\"}"}),
            )
            .unwrap();
        assert_eq!(v["cards"][0]["status"], "error");
        studio.shutdown().unwrap();
    }
    #[test]
    fn stream_keys_are_masked_and_windows_vault_survives_reload() {
        let d = tempfile::tempdir().unwrap();
        let studio = StudioState::mock().unwrap();
        let s = Phase6::new(studio.clone(), d.path().into());
        let v=s.request("destination_save",json!({"name":"Test","server_url":"rtmp://localhost/live","stream_key":"secret-phase6-key"})).unwrap();
        assert!(!v.to_string().contains("secret-phase6-key"));
        let disk =
            std::fs::read_to_string(d.path().join("target/phase6-destinations.json")).unwrap();
        assert!(!disk.contains("secret-phase6-key"));
        let next = Phase6::new(studio.clone(), d.path().into());
        assert_eq!(next.destinations()["targets"].as_array().unwrap().len(), 1);
        s.request("destination_start", json!({})).unwrap();
        assert!(s
            .request("destination_remove", json!({"id":v["targets"][0]["id"]}))
            .is_err());
        s.request("destination_stop", json!({})).unwrap();
        studio.shutdown().unwrap();
    }
}
