//! The OBS controller, MCP server and native session live on one owner thread.
//! Tauri shares only an Arc<Mutex<Sender>>; no unsafe Send for native handles.
use chrono::Utc;
use libobs_sys::{ObsLibrary, ObsRuntimePaths};
use logiccut_mcp::{
    DispatchRequest, LogicCutRunner, McpServer, MockLogicCutRunner, ProcessLogicCutRunner,
};
use obs_bridge::*;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
pub mod agent_config;
pub mod memory;
pub mod security;
pub mod session_studio;
pub mod watchdog;
use std::{
    path::PathBuf,
    sync::{mpsc, Arc, Mutex},
    time::Instant,
};
pub type StudioResult<T> = std::result::Result<T, String>;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RuntimeStatus {
    pub obs_version: String,
    pub obs_dll_version: Option<String>,
    pub obs_mode: String,
    pub droidcam_detected: bool,
    pub core_plugins: Vec<PathBuf>,
    pub obs_running: bool,
    pub fallback_reason: Option<String>,
    pub logiccut_path: Option<PathBuf>,
    pub logiccut_available: bool,
}
/// Read-only inventory; never controls obs64.exe or opens its devices.
pub fn obs_process_running() -> bool {
    phase4::process_running("obs64.exe")
}
fn allowed_logiccut_path(p: &std::path::Path) -> bool {
    let text = p.to_string_lossy().replace('/', "\\").to_lowercase();
    p.is_absolute()
        && text.starts_with("c:\\")
        && !text.contains("\\2026-12-11\\i-need-a-lot-of-videos\\logiccut")
        && !text.contains("\\agent-tools\\rvm")
}
pub fn discover_runtime(headless: bool) -> RuntimeStatus {
    let paths = ObsRuntimePaths::discover();
    let (version, _error) = match ObsLibrary::load_default() {
        Ok(lib) => (Some(lib.version_string()), None),
        Err(e) => (None, Some(e.to_string())),
    };
    let running = obs_process_running();
    let mut r = RuntimeStatus {
        obs_version: "33.0.3".into(),
        obs_dll_version: version.clone(),
        obs_mode: "mock_fallback".into(),
        droidcam_detected: paths
            .as_ref()
            .is_ok_and(|p| p.droidcam_dll.is_file() && p.droidcam_data.is_dir()),
        core_plugins: paths
            .as_ref()
            .ok()
            .and_then(|p| p.core_plugins().ok())
            .unwrap_or_default(),
        obs_running: running,
        fallback_reason: None,
        logiccut_path: std::env::var_os("LOGICCUT_SCRIPT").map(PathBuf::from),
        logiccut_available: false,
    };
    r.logiccut_available = r
        .logiccut_path
        .as_ref()
        .is_some_and(|p| allowed_logiccut_path(p) && p.is_file());
    r.fallback_reason = if headless
        || cfg!(test)
        || std::env::var("LOGICCUT_MOCK_OBS").as_deref() == Ok("1")
    {
        Some("Headless/test or explicitly requested mock mode; capture devices untouched".into())
    } else {
        None
    };
    r
}
enum Backend {
    Mock(MockBackend),
    Native(Box<LibObsBackend>),
}
macro_rules! forward {($name:ident($($arg:ident:$ty:ty),*)->$ret:ty)=>{
 fn $name(&mut self,$($arg:$ty),*)->$ret{match self{Self::Mock(b)=>b.$name($($arg),*),Self::Native(b)=>b.$name($($arg),*)}}
}}
impl StudioBackend for Backend {
    forward!(feature(op:&str,args:&Value)->obs_bridge::Result<Value>);
    forward!(pending_hotkeys()->Vec<String>);
    fn capabilities(&self) -> Value {
        match self {
            Self::Mock(b) => b.capabilities(),
            Self::Native(b) => b.capabilities(),
        }
    }

    fn source_peak_db(&self, source_id: &str) -> Option<f32> {
        match self {
            Self::Mock(b) => b.source_peak_db(source_id),
            Self::Native(b) => b.source_peak_db(source_id),
        }
    }
    fn name(&self) -> &str {
        match self {
            Self::Mock(b) => b.name(),
            Self::Native(b) => b.name(),
        }
    }
    fn obs_version(&self) -> String {
        match self {
            Self::Mock(b) => b.obs_version(),
            Self::Native(b) => b.obs_version(),
        }
    }
    forward!(create_scene(scene:&SceneInfo)->obs_bridge::Result<()>);
    forward!(select_scene(scene:&str)->obs_bridge::Result<()>);
    forward!(add_source(scene:&str,item:&SceneItem)->obs_bridge::Result<()>);
    forward!(set_transform(item:&str,transform:&TransformSpec)->obs_bridge::Result<()>);
    forward!(add_filter(source:&str,filter:&FilterSpec)->obs_bridge::Result<()>);
    forward!(update_filter(source:&str,filter:&FilterSpec,enabled:bool)->obs_bridge::Result<()>);
    forward!(set_audio_tracks(source:&str,config:&AudioTrackConfig)->obs_bridge::Result<()>);
    forward!(start_recording(config:&RecordingConfig)->obs_bridge::Result<()>);
    forward!(stop_recording()->obs_bridge::Result<()>);
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ToolCall {
    pub id: String,
    pub name: String,
    pub target: String,
    pub status: String,
    pub duration_ms: u64,
    pub input: Value,
    pub output: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct StudioBootstrap {
    #[serde(flatten)]
    pub live: Value,
    #[serde(flatten)]
    pub runtime: RuntimeStatus,
    pub active_scene: String,
    pub active_scene_index: usize,
    pub scenes: Vec<SceneInfo>,
    pub sources: Vec<SourceInfo>,
    pub audio_tracks: Value,
    pub recording: Option<RecordingStatus>,
    pub handoffs: Value,
    pub studio: Value,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct PromptResult {
    pub assistant_reply: String,
    pub tool_calls: Vec<ToolCall>,
    pub state: StudioBootstrap,
}
struct AsyncRunner {
    jobs: Arc<Mutex<Value>>,
    script: Option<PathBuf>,
}
impl LogicCutRunner for AsyncRunner {
    fn run(&mut self, request: DispatchRequest) -> StudioResult<Value> {
        let script=self.script.clone().filter(|p|allowed_logiccut_path(p)&&p.is_file()).ok_or("Set LOGICCUT_SCRIPT to an authorized existing lc.py outside protected production trees")?;
        let id = uuid::Uuid::new_v4().to_string();
        let receipt = json!({"job_id":id,"status":"queued","request":request});
        self.jobs.lock().map_err(|e| e.to_string())?[&id] = receipt.clone();
        let jobs = self.jobs.clone();
        let python = std::env::var_os("LOGICCUT_PYTHON").unwrap_or_else(|| "python".into());
        std::thread::spawn(move || {
            let result = ProcessLogicCutRunner::new(PathBuf::from(python), script).run(request);
            if let Ok(mut j) = jobs.lock() {
                j[&id]["status"] = json!(if result.is_ok() { "complete" } else { "failed" });
                j[&id]["result"] = match result {
                    Ok(v) => v,
                    Err(e) => json!({"error":e}),
                };
            }
        });
        Ok(receipt)
    }
}
struct BoxRunner(Box<dyn LogicCutRunner + Send>);
impl LogicCutRunner for BoxRunner {
    fn run(&mut self, r: DispatchRequest) -> StudioResult<Value> {
        self.0.run(r)
    }
}
pub mod ai_chat;
mod benchmark;
pub mod control_server;
pub mod logiccut_bridge;
pub mod phase6;
pub mod scale;
pub use phase6::{studio_phase6, Phase6};
mod phase4;
pub use benchmark::benchmark_live;
mod preview_server;
mod program_audio;
pub use phase4::*;

struct Inner {
    program_audio: Option<program_audio::ProgramAudio>,
    scene_preview: Option<preview_server::ScenePreview>,
    preview_server: Option<preview_server::ProgramPreview>,
    camera_inventory: Value,
    camera_defaults: Value,
    active_camera: Value,
    droidcam_reachable: bool,
    obs64_running: bool,
    droidcam_probe: Option<phase4::DroidcamProbe>,
    shutting_down: bool,
    server: McpServer<Backend, BoxRunner>,
    runtime: RuntimeStatus,
    active: usize,
    jobs: Arc<Mutex<Value>>,
    events: Option<Arc<dyn Fn(ToolCall) + Send + Sync>>,
}
impl Inner {
    fn snapshot(&self) -> StudioBootstrap {
        let scenes = self.server.controller.list_scenes();
        StudioBootstrap {
            live: self.live_status(),
            runtime: self.runtime.clone(),
            active_scene: scenes
                .get(self.active)
                .map(|s| s.name.clone())
                .unwrap_or_default(),
            active_scene_index: self.active,
            sources: scenes
                .get(self.active)
                .into_iter()
                .flat_map(|s| &s.items)
                .map(|i| i.source.clone())
                .collect(),
            scenes,
            audio_tracks: json!([{"track":1,"name":"Shure MV7+"},{"track":2,"name":"Desktop"},{"track":3,"name":"Full Mix"},{"track":4,"name":"Spare"},{"track":5,"name":"Spare"},{"track":6,"name":"Spare"}]),
            recording: self.server.controller.recording_status(),
            studio: json!({"status":self.server.controller.feature_status(),"audio_sources":self.server.controller.list_audio_sources(),"transitions":self.server.controller.list_transitions(),"profiles":self.server.controller.list_profiles(),"capabilities":self.server.controller.list_capabilities()}),
            handoffs: self.jobs.lock().map(|v| v.clone()).unwrap_or(json!({})),
        }
    }
    fn scene(&self, name: &str) -> StudioResult<SceneInfo> {
        self.server
            .controller
            .list_scenes()
            .into_iter()
            .find(|s| s.name == name || s.id == name)
            .ok_or_else(|| format!("Scene not found: {name}"))
    }
    fn item(&self, scene: &str, source: &str) -> StudioResult<SceneItem> {
        self.scene(scene)?
            .items
            .into_iter()
            .find(|i| i.source.name == source || i.source.id == source || i.id == source)
            .ok_or_else(|| format!("Source not found: {source}"))
    }
    fn tool(&mut self, name: &str, target: &str, input: Value) -> ToolCall {
        let start = Instant::now();
        let id = uuid::Uuid::new_v4().to_string();
        if let Some(sink) = &self.events {
            sink(ToolCall {
                id: id.clone(),
                name: name.into(),
                target: target.into(),
                status: "running".into(),
                duration_ms: 0,
                input: redact(input.clone()),
                output: Value::Null,
            });
        }
        let request = json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":input}});
        // obs_reset_video invalidates video_t. Disconnect/join first and attach
        // a new preview to the new video output after the mutation (or failure).
        let restart_preview = (self.preview_server.is_some() || self.program_audio.is_some())
            && matches!(
                name,
                "obs_configure_video" | "obs_start_recording" | "obs_import_scene_collection"
            );
        if restart_preview {
            self.program_audio.take();
            self.scene_preview.take();
            self.preview_server.take();
        }
        let mut response: Value = self
            .server
            .handle_request(&request.to_string())
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_else(|| json!({"error":{"message":"MCP returned no valid response"}}));
        if restart_preview {
            if let Backend::Native(b) = self.server.controller.backend() {
                match preview_server::ProgramPreview::start(b.library(), self.live_status()) {
                    Ok(preview) => self.preview_server = Some(preview),
                    Err(error) => {
                        response =
                            json!({"error":{"message":format!("Preview restart failed: {error}")}})
                    }
                }
            }
        }
        let failed = response.get("error").is_some() || response["result"]["isError"] == true;
        let card = ToolCall {
            id,
            name: name.into(),
            target: target.into(),
            status: if failed { "failed" } else { "complete" }.into(),
            duration_ms: start.elapsed().as_millis() as u64,
            input: redact(input),
            output: if response.get("error").is_some() {
                response["error"].clone()
            } else {
                response["result"]["structuredContent"]["data"].clone()
            },
        };
        if let Some(sink) = &self.events {
            sink(card.clone());
        }
        card
    }
    fn call(&mut self, name: &str, target: &str, input: Value) -> StudioResult<Value> {
        let c = self.tool(name, target, input);
        if c.status == "failed" {
            Err(c.output.to_string())
        } else {
            Ok(c.output)
        }
    }
    fn select(&mut self, name: &str) -> StudioResult<Value> {
        let scene = self.scene(name)?;
        self.call(
            "obs_select_scene",
            &scene.name,
            json!({"scene_id":scene.id}),
        )?;
        self.active = self
            .server
            .controller
            .list_scenes()
            .iter()
            .position(|s| s.id == scene.id)
            .unwrap();
        Ok(json!({"active_scene":scene.name,"active_scene_index":self.active}))
    }
    fn filter(
        &mut self,
        scene: &str,
        source: &str,
        name: &str,
        kind: &str,
        mut settings: Value,
    ) -> StudioResult<Value> {
        let item = self.item(scene, source)?;
        let enabled = settings
            .as_object_mut()
            .and_then(|o| o.remove("_enabled"))
            .and_then(|v| v.as_bool())
            .unwrap_or(true);
        let kind = filter_kind(kind)?;
        if item.source.filters.iter().any(|f| f.name == name) {
            return self.call("obs_update_filter", source, json!({"source_id":item.source.id,"filter":{"name":name,"kind":kind,"settings":settings},"enabled":enabled}));
        }
        if !enabled {
            return Ok(json!(item.source));
        }
        self.call(
            "obs_add_filter",
            source,
            json!({"source_id":item.source.id,"name":name,"kind":kind,"settings":settings}),
        )
    }
    fn recording_config(
        &self,
        output: Option<String>,
        encoder: Option<String>,
        container: Option<String>,
        tracks: Option<Vec<u8>>,
    ) -> StudioResult<RecordingConfig> {
        let (video, defaults) = self.server.controller.recording_defaults();
        let container = container.unwrap_or_else(|| defaults.container.clone());
        let ext = if container == "mkv" {
            "mkv"
        } else if container == "mov" {
            "mov"
        } else {
            "mp4"
        };
        let path = output.map(PathBuf::from).unwrap_or_else(|| {
            std::env::temp_dir()
                .join("logiccut-studio-recordings")
                .join(format!("take-{}.{}", uuid::Uuid::new_v4(), ext))
        });
        let config:RecordingConfig=serde_json::from_value(json!({"output_path":path,"encoder":encoder.unwrap_or_else(||match defaults.encoder_id.as_str(){"jim_nvenc"=>"nvenc_h264","amd_amf_h264"=>"amf_h264","amd_amf_hevc"=>"amf_hevc",_=>"x264"}.into()),"container":container,"audio_tracks":tracks.unwrap_or_else(||(1..=6).collect()),"fps":(video.fps_num/video.fps_den).max(1),"resolution":[video.output_width,video.output_height]})).map_err(|e|e.to_string())?;
        config.validate().map_err(|e| e.to_string())?;
        if let Some(parent) = config.output_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        Ok(config)
    }
    fn dispatch_input(&self, command: &str, payload: Value) -> StudioResult<Value> {
        if !payload.is_object() {
            return Err("payload must be an object".into());
        }
        let mut input = payload;
        input["command"] = json!(command);
        let _: DispatchRequest =
            serde_json::from_value(input.clone()).map_err(|e| e.to_string())?;
        Ok(input)
    }
    fn preview(&mut self) -> Value {
        if self.program_audio.is_none() {
            if let Backend::Native(backend) = self.server.controller.backend() {
                self.program_audio = program_audio::ProgramAudio::start(backend.library()).ok();
            }
        }
        let transitions = self.server.controller.list_transitions();
        let mut scene_preview = Value::Null;
        if transitions["studio_mode"] == true {
            if let (Backend::Native(backend), Some(name)) = (
                self.server.controller.backend(),
                transitions["preview"].as_str(),
            ) {
                let result = if let Some(preview) = &mut self.scene_preview {
                    preview.select(name)
                } else {
                    preview_server::ScenePreview::start(backend.library(), name)
                        .map(|preview| self.scene_preview = Some(preview))
                };
                scene_preview = match result {
                    Ok(()) => self.scene_preview.as_ref().unwrap().status(),
                    Err(error) => json!({"error":error}),
                };
            }
        } else {
            self.scene_preview.take();
        }
        let scenes = self.server.controller.list_scenes();
        let items = scenes
            .get(self.active)
            .map(|s| s.items.as_slice())
            .unwrap_or(&[]);
        let levels = (1..=6).map(|track| {
            let peaks = items.iter()
                .filter(|i|i.source.audio.tracks.contains(&track) && !i.source.audio.muted)
                .filter_map(|i|self.server.controller.backend().source_peak_db(&i.source.id)).collect::<Vec<_>>();
            json!({"track":track,"db":peaks.iter().copied().fold(-96.0f32,f32::max),"available":!peaks.is_empty(),"measurement":"maximum_routed_source_peak_dbfs"})
        }).collect::<Vec<_>>();
        let source_levels = items.iter().map(|i| {
            let peak = self.server.controller.backend().source_peak_db(&i.source.id);
            json!({"id":i.source.id,"db":peak,"available":peak.is_some(),"measurement":"source_peak_dbfs"})
        }).collect::<Vec<_>>();
        let mut preview = json!({"timestamp_ms":Utc::now().timestamp_millis(),"scene":scenes.get(self.active).map(|s|s.name.as_str()).unwrap_or(""),"width":1920,"height":1080,"fps":30,"obs_mode":self.runtime.obs_mode,"recording":self.server.controller.recording_status(),
  "studio":{"status":self.server.controller.feature_status(),"transitions":self.server.controller.list_transitions()},"audio_levels_db":levels,"source_levels_db":source_levels,"layers":items,"handoffs":self.jobs.lock().map(|v|v.clone()).unwrap_or(json!({})),"telemetry_note":"Live controller layers and individual source peaks; unavailable or stale audio samples are explicitly flagged"});
        if let (Some(out), Some(live)) = (preview.as_object_mut(), self.live_status().as_object()) {
            out.extend(live.clone());
        }
        preview["scene_preview"] = scene_preview;
        preview["program_mix_db"] = json!(self.program_audio.as_ref().and_then(|m| m.db()));
        preview
    }
}
pub fn source_kind(kind: &str) -> StudioResult<SourceKind> {
    Ok(match kind.to_lowercase().as_str() {
        "camera" | "camera_dshow" => SourceKind::CameraDshow,
        "droidcam" | "droid_cam" => SourceKind::DroidCam,
        "display" | "display_capture" => SourceKind::DisplayCapture,
        "window" | "window_capture" => SourceKind::WindowCapture,
        "browser" => SourceKind::Browser,
        "media" => SourceKind::Media,
        "image" => SourceKind::Image,
        "color" => SourceKind::Color,
        "text" => SourceKind::Text,
        "audio" | "audio_input" => SourceKind::AudioInput,
        "audio_output" => SourceKind::AudioOutput,
        _ => return Err(format!("Unsupported source kind: {kind}")),
    })
}
pub fn filter_kind(kind: &str) -> StudioResult<FilterKind> {
    Ok(match kind.to_lowercase().replace([' ', '_'], "").as_str() {
        "chroma" | "chromakey" => FilterKind::ChromaKey,
        "lut" => FilterKind::Lut,
        "colorgrade" | "colorcorrection" => FilterKind::ColorCorrection,
        "noisesuppress" => FilterKind::NoiseSuppress,
        "compressor" => FilterKind::Compressor,
        "croppad" => FilterKind::CropPad,
        _ => return Err(format!("Unsupported filter: {kind}")),
    })
}
fn seed(controller: &mut ObsController<Backend>) -> StudioResult<()> {
    let scenes: Value =
        serde_json::from_str(include_str!("seed.json")).map_err(|e| e.to_string())?;
    for s in scenes.as_array().unwrap() {
        let scene = controller
            .create_scene(s["name"].as_str().unwrap())
            .map_err(|e| e.to_string())?;
        let mut ordered = s["sources"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
            .collect::<Vec<_>>();
        ordered.sort_by_key(|(_, source)| source["kind"] != "color");
        for (ui_index, source) in ordered {
            let kind = source_kind(source["kind"].as_str().unwrap())?;
            let item=controller.add_source(&scene.id,source["name"].as_str().unwrap(),kind,json!({"studio_ui_id":source["id"],"studio_label":source["label"],"studio_index":ui_index,"studio_box":source["box"],"color":4280032592u32,"width":1920,"height":1080,"text":"LEAKS & LOGIC"})).map_err(|e|e.to_string())?;
            let b = source["box"].as_array().unwrap();
            controller
                .set_transform(
                    &item.id,
                    TransformSpec {
                        pos: [b[0].as_f64().unwrap() as f32, b[1].as_f64().unwrap() as f32],
                        bounds: [b[2].as_f64().unwrap() as f32, b[3].as_f64().unwrap() as f32],
                        bounds_type: BoundsType::ScaleInner,
                        visible: source["visible"].as_bool().unwrap(),
                        order: item.transform.order,
                        ..Default::default()
                    },
                )
                .map_err(|e| e.to_string())?;
            for f in source["filters"].as_array().unwrap() {
                let name = f.as_str().unwrap();
                if name == "RVM" {
                    continue;
                }
                controller
                    .add_filter(
                        &item.source.id,
                        FilterSpec {
                            name: name.into(),
                            kind: filter_kind(name)?,
                            settings: if name == "Chroma Key" {
                                json!({"key_color_type":"green","similarity":400})
                            } else {
                                json!({})
                            },
                        },
                    )
                    .map_err(|e| e.to_string())?;
            }
            controller
                .set_audio_tracks(
                    &item.source.id,
                    AudioTrackConfig {
                        tracks: vec![1, 2, 3],
                        ..Default::default()
                    },
                )
                .map_err(|e| e.to_string())?;
        }
    }
    for (i, name) in [
        "Shure MV7+",
        "Desktop",
        "Full Mix",
        "Spare",
        "Spare",
        "Spare",
    ]
    .iter()
    .enumerate()
    {
        controller
            .set_track_name(i as u8 + 1, name)
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}
type Job = Box<dyn FnOnce(&mut Inner) + Send>;
#[derive(Clone)]
pub struct StudioState {
    sender: Arc<Mutex<mpsc::Sender<Job>>>,
    owner: Arc<Mutex<Option<std::thread::JoinHandle<()>>>>,
}
impl StudioState {
    pub fn raw_tool(&self, name: String, args: Value) -> StudioResult<Value> {
        self.execute(move |i| {
            let result = i.call(&name, "Studio", args)?;
            if let Some(program) = i.server.controller.list_transitions()["program"].as_str() {
                if let Some(index) = i
                    .server
                    .controller
                    .list_scenes()
                    .iter()
                    .position(|s| s.name == program)
                {
                    i.active = index;
                }
            }
            Ok(result)
        })
    }
    pub fn tool_catalog(&self) -> StudioResult<Value> {
        self.execute(|i| {
            let raw = i
                .server
                .handle_request(r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#)
                .ok_or("No tool catalog")?;
            let v: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
            Ok(v["result"]["tools"].clone())
        })
    }
    pub fn native_gateway(&self, op: String, args: Value) -> StudioResult<Value> {
        self.execute(move |i| {
            i.server
                .controller
                .backend_mut()
                .feature(&op, &args)
                .map_err(|e| e.to_string())
        })
    }
    pub fn production() -> StudioResult<Self> {
        Self::launch(false, None)
    }
    pub fn mock() -> StudioResult<Self> {
        Self::with_runner(MockLogicCutRunner::default())
    }
    pub fn with_runner(runner: impl LogicCutRunner + Send + 'static) -> StudioResult<Self> {
        Self::launch(true, Some(Box::new(runner)))
    }
    fn launch(
        headless: bool,
        runner: Option<Box<dyn LogicCutRunner + Send>>,
    ) -> StudioResult<Self> {
        let (tx, rx) = mpsc::channel::<Job>();
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let owner = std::thread::Builder::new()
            .name("logiccut-obs-owner".into())
            .spawn(move || {
                let mut runtime = discover_runtime(headless);
                let backend = if runtime.fallback_reason.is_none() {
                    match LibObsBackend::load_default() {
                        Ok(b) => {
                            runtime.obs_mode = "native".into();
                            Backend::Native(Box::new(b))
                        }
                        Err(e) => {
                            let _ = ready_tx
                                .send(Err(format!("Native OBS initialization failed: {e}")));
                            return;
                        }
                    }
                } else {
                    Backend::Mock(MockBackend::default())
                };
                let mut controller = ObsController::new(backend);
                let defaults = phase4::read_camera_defaults();
                let setup = if runtime.obs_mode == "native" {
                    phase4::seed_live(&mut controller, &defaults)
                } else {
                    seed(&mut controller)
                };
                if let Err(e) = setup {
                    let _ = ready_tx.send(Err(e));
                    return;
                }
                let jobs = Arc::new(Mutex::new(json!({})));
                let runner = runner.unwrap_or_else(|| {
                    Box::new(AsyncRunner {
                        jobs: jobs.clone(),
                        script: runtime.logiccut_path.clone(),
                    })
                });
                let mut inner = Inner {
                    program_audio: None,
                    preview_server: None,
                    scene_preview: None,
                    camera_inventory: json!({}),
                    camera_defaults: defaults,
                    active_camera: json!({}),
                    droidcam_reachable: false,
                    obs64_running: runtime.obs_running,
                    droidcam_probe: None,
                    shutting_down: false,
                    server: McpServer::new(controller, BoxRunner(runner)),
                    runtime,
                    active: 0,
                    jobs,
                    events: None,
                };
                if inner.runtime.obs_mode == "native" {
                    if let Err(e) = inner.start_live_preview() {
                        let _ = ready_tx.send(Err(e));
                        return;
                    }
                }
                let _ = ready_tx.send(Ok(()));
                loop {
                    if let Some(preview) = &mut inner.preview_server {
                        let _ = preview.sync_output();
                    }
                    inner.poll_droidcam();
                    let pending = inner.server.controller.backend_mut().pending_hotkeys();
                    for action in pending {
                        let _ =
                            inner.call("obs_trigger_hotkey", "Keyboard", json!({"action":action}));
                        if let Some(name) =
                            inner.server.controller.list_transitions()["program"].as_str()
                        {
                            if let Some(index) = inner
                                .server
                                .controller
                                .list_scenes()
                                .iter()
                                .position(|s| s.name == name)
                            {
                                inner.active = index;
                            }
                        }
                    }
                    let job = match rx.recv_timeout(std::time::Duration::from_millis(100)) {
                        Ok(job) => job,
                        Err(mpsc::RecvTimeoutError::Timeout) => continue,
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    job(&mut inner);
                    if !inner.shutting_down {
                        if let Some(preview) = &mut inner.preview_server {
                            let _ = preview.sync_output();
                        }
                    }
                    if inner.shutting_down {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        ready_rx.recv().map_err(|e| e.to_string())??;
        Ok(Self {
            sender: Arc::new(Mutex::new(tx)),
            owner: Arc::new(Mutex::new(Some(owner))),
        })
    }
    fn execute<T: Send + 'static>(
        &self,
        f: impl FnOnce(&mut Inner) -> StudioResult<T> + Send + 'static,
    ) -> StudioResult<T> {
        let (tx, rx) = mpsc::sync_channel(1);
        self.sender
            .lock()
            .map_err(|e| e.to_string())?
            .send(Box::new(move |i| {
                let _ = tx.send(f(i));
            }))
            .map_err(|e| e.to_string())?;
        rx.recv().map_err(|e| e.to_string())?
    }
    pub fn set_tool_events(
        &self,
        sink: impl Fn(ToolCall) + Send + Sync + 'static,
    ) -> StudioResult<()> {
        self.execute(move |i| {
            i.events = Some(Arc::new(sink));
            Ok(())
        })
    }
    pub fn bootstrap(&self) -> StudioResult<StudioBootstrap> {
        self.execute(|i| Ok(i.snapshot()))
    }
    pub fn list_scenes(&self) -> StudioResult<Value> {
        self.execute(|i|{let s=i.snapshot();Ok(json!({"scenes":s.scenes,"active_scene":s.active_scene,"active_scene_index":s.active_scene_index}))})
    }
    pub fn create_scene(&self, name: String) -> StudioResult<Value> {
        self.execute(move |i| i.call("obs_create_scene", &name, json!({"name":name})))
    }
    pub fn select_scene(&self, name: String) -> StudioResult<Value> {
        self.execute(move |i| i.select(&name))
    }
    pub fn add_source(
        &self,
        scene: String,
        name: String,
        kind: String,
        settings: Option<Value>,
    ) -> StudioResult<Value> {
        self.execute(move|i|{let s=i.scene(&scene)?;let kind=source_kind(&kind)?;i.call("obs_add_source",&name,json!({"scene_id":s.id,"name":name,"kind":kind,"settings":settings.unwrap_or(json!({}))}))})
    }
    pub fn set_transform(
        &self,
        scene: String,
        source: String,
        transform: Value,
    ) -> StudioResult<Value> {
        self.execute(move |i| {
            let item = i.item(&scene, &source)?;
            if !transform.is_object() {
                return Err("transform must be an object".into());
            }
            let mut merged = json!(item.transform);
            for (k, v) in transform.as_object().unwrap() {
                merged[k] = v.clone()
            }
            i.call(
                "obs_set_transform",
                &source,
                json!({"item_id":item.id,"transform":merged}),
            )
        })
    }
    pub fn add_filter(
        &self,
        scene: String,
        source: String,
        name: String,
        kind: String,
        settings: Option<Value>,
    ) -> StudioResult<Value> {
        self.execute(move |i| {
            i.filter(&scene, &source, &name, &kind, settings.unwrap_or(json!({})))
        })
    }
    pub fn set_audio_tracks(
        &self,
        source: String,
        tracks: Vec<u8>,
        volume_db: Option<f32>,
        muted: Option<bool>,
    ) -> StudioResult<Value> {
        self.execute(move |i| {
            let s = i
                .server
                .controller
                .list_scenes()
                .into_iter()
                .flat_map(|s| s.items)
                .find(|s| s.source.id == source || s.source.name == source)
                .ok_or("Audio source not found")?
                .source;
            let mut config = s.audio;
            config.tracks = tracks;
            if let Some(v) = volume_db {
                config.volume_db = v
            }
            if let Some(v) = muted {
                config.muted = v
            }
            i.call(
                "obs_set_audio_tracks",
                &source,
                json!({"source_id":s.id,"config":config}),
            )
        })
    }
    pub fn feature(&self, name: String, args: Value) -> StudioResult<Value> {
        self.execute(move |i| {
            let result = i.call(&name, "Studio", args)?;
            let scenes = i.server.controller.list_scenes();
            let program = i.server.controller.list_transitions()["program"]
                .as_str()
                .map(str::to_owned);
            i.active = program
                .and_then(|name| scenes.iter().position(|s| s.name == name))
                .unwrap_or(0);
            Ok(result)
        })
    }
    pub fn export_scene_collection(&self) -> StudioResult<Value> {
        self.execute(|i| i.call("obs_export_scene_collection", "Studio", json!({})))
    }
    pub fn start_recording(
        &self,
        output_path: Option<String>,
        encoder: Option<String>,
        container: Option<String>,
        tracks: Option<Vec<u8>>,
    ) -> StudioResult<Value> {
        self.execute(move |i| {
            let config = i.recording_config(output_path, encoder, container, tracks)?;
            i.call("obs_start_recording", "Take", json!({"config":config}))
        })
    }
    pub fn stop_recording(&self, auto_handoff: Option<bool>) -> StudioResult<Value> {
        self.execute(move|i|{let status=i.call("obs_stop_recording","Take + studio manifest",json!({}))?;if auto_handoff.unwrap_or(false){let handoff=i.tool("logiccut_dispatch","LogicCut",json!({"command":"intake","recording":status["config"]["output_path"],"manifest":status["manifest_path"]}));return Ok(json!({"recording":status,"handoff":handoff}))}Ok(status)})
    }
    pub fn handoff_to_logiccut(&self, command: String, payload: Value) -> StudioResult<Value> {
        self.execute(move |i| {
            let input = i.dispatch_input(&command, payload)?;
            i.call("logiccut_dispatch", "LogicCut", input)
        })
    }
    pub fn live_preview_frame(&self) -> StudioResult<Value> {
        self.execute(|i| {
            i.refresh_reachability(false);
            Ok(i.preview())
        })
    }
    pub fn run_ai_prompt(&self, prompt: String) -> StudioResult<PromptResult> {
        self.execute(move |i| i.prompt(prompt))
    }
}
mod feature_prompts;
mod prompts;

mod headless;
pub use headless::*;

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn production_runner_is_nonblocking_and_records_completion_and_exact_argv() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("lc.py");
        std::fs::write(
            &script,
            "import sys,json,time\ntime.sleep(0.3)\nprint(json.dumps(sys.argv))\n",
        )
        .unwrap();
        let jobs = Arc::new(Mutex::new(json!({})));
        let mut runner = AsyncRunner {
            jobs: jobs.clone(),
            script: Some(script.clone()),
        };
        let start = Instant::now();
        let request:DispatchRequest=serde_json::from_value(json!({"command":"editing_craft","recording":"C:\\Temp\\take.mkv","manifest":"C:\\Temp\\take.studio.json","args":["--preset","studio ; literal"]})).unwrap();
        let receipt = runner.run(request).unwrap();
        assert!(
            start.elapsed().as_millis() < 250,
            "Dispatch waited for the process"
        );
        assert_eq!(receipt["status"], "queued");
        let id = receipt["job_id"].as_str().unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(10);
        loop {
            let state = jobs.lock().unwrap()[id].clone();
            if state["status"] != "queued" {
                assert_eq!(state["status"], "complete", "{state}");
                let argv: Value =
                    serde_json::from_str(state["result"]["stdout"].as_str().unwrap().trim())
                        .unwrap();
                assert_eq!(
                    argv,
                    json!([
                        script,
                        "editing_craft",
                        "C:\\Temp\\take.mkv",
                        "--studio-manifest",
                        "C:\\Temp\\take.studio.json",
                        "--preset",
                        "studio ; literal"
                    ])
                );
                break;
            }
            assert!(Instant::now() < deadline);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
    }
    #[test]
    fn unavailable_production_runner_is_an_explicit_error() {
        let mut runner = AsyncRunner {
            jobs: Arc::new(Mutex::new(json!({}))),
            script: None,
        };
        let r = serde_json::from_value(json!({"command":"intake"})).unwrap();
        assert!(runner.run(r).is_err());
    }
}
