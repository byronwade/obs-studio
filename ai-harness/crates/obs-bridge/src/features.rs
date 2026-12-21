//! Phase 3 contracts shared by MCP, IPC and the native host.
use crate::*;
use schemars::{schema_for, JsonSchema};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Deserialize, JsonSchema, Default)]
#[serde(transparent)]
pub struct StreamKey(String);
impl StreamKey {
    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}
impl std::fmt::Debug for StreamKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}
impl std::fmt::Display for StreamKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("***")
    }
}
impl Serialize for StreamKey {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        s.serialize_str("***")
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum StreamProtocol {
    Rtmp,
    Whip,
    Srt,
}
#[derive(Clone, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct StreamConfig {
    pub service: String,
    pub protocol: StreamProtocol,
    pub server_url: String,
    pub stream_key: StreamKey,
}

impl Serialize for StreamConfig {
    fn serialize<S: serde::Serializer>(&self, s: S) -> std::result::Result<S::Ok, S::Error> {
        redact(json!({"service":self.service,"protocol":self.protocol,"server_url":self.server_url,"stream_key":self.stream_key.expose()})).serialize(s)
    }
}
impl std::fmt::Debug for StreamConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}",
            serde_json::to_value(self).map_err(|_| std::fmt::Error)?
        )
    }
}
impl std::fmt::Display for StreamConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        std::fmt::Debug::fmt(self, f)
    }
}

fn object() -> Value {
    json!({})
}
fn resolution() -> String {
    "1920x1080".into()
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DroidCamConfig {
    pub wifi_ip: Option<String>,
    pub wifi_port: Option<u16>,
    pub usb_device: Option<String>,
    pub resolution: String,
    pub video_format: Option<Value>,
    pub enable_audio: bool,
    pub activated: bool,
    pub allow_hw_accel: bool,
    pub deactivate_wns: bool,
    pub sync_av: bool,
    pub extra_settings: Value,
}
impl Default for DroidCamConfig {
    fn default() -> Self {
        Self {
            wifi_ip: None,
            wifi_port: None,
            usb_device: None,
            resolution: resolution(),
            video_format: None,
            enable_audio: false,
            activated: true,
            allow_hw_accel: true,
            deactivate_wns: false,
            sync_av: true,
            extra_settings: object(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Monitoring {
    None,
    MonitorOnly,
    MonitorAndOutput,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SceneItemState {
    pub visible: Option<bool>,
    pub locked: Option<bool>,
    pub order_position: Option<i32>,
    pub alignment: Option<u32>,
    pub crop: Option<Crop>,
    pub bounds: Option<[f32; 2]>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct AudioMixerPatch {
    pub gain_db: Option<f32>,
    pub muted: Option<bool>,
    pub mono: Option<bool>,
    pub sync_offset_ms: Option<i64>,
    pub monitoring: Option<Monitoring>,
    pub monitoring_device: Option<String>,
    pub tracks: Option<Vec<u8>>,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VideoConfig {
    pub base_width: u32,
    pub base_height: u32,
    pub output_width: u32,
    pub output_height: u32,
    pub fps_num: u32,
    pub fps_den: u32,
    pub color_format: String,
    pub color_space: String,
    pub color_range: String,
}
impl Default for VideoConfig {
    fn default() -> Self {
        Self {
            base_width: 1920,
            base_height: 1080,
            output_width: 1920,
            output_height: 1080,
            fps_num: 30,
            fps_den: 1,
            color_format: "NV12".into(),
            color_space: "709".into(),
            color_range: "partial".into(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EncoderConfig {
    pub encoder_id: String,
    pub rate_control: String,
    pub bitrate_kbps: u32,
    #[serde(default = "default_keyframe_seconds")]
    pub keyframe_seconds: u32,
    pub cqp: u8,
    pub preset: String,
    pub container: String,
    pub auto_remux: bool,
}
impl Default for EncoderConfig {
    fn default() -> Self {
        Self {
            encoder_id: "obs_x264".into(),
            rate_control: "CBR".into(),
            bitrate_kbps: 12000,
            keyframe_seconds: 2,
            cqp: 20,
            preset: "veryfast".into(),
            container: "hybrid_mp4".into(),
            auto_remux: false,
        }
    }
}
fn default_keyframe_seconds() -> u32 {
    2
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FilterAction {
    Add,
    Update,
    Toggle,
    Remove,
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TransitionConfig {
    pub kind: String,
    pub duration_ms: u32,
    #[serde(default = "object")]
    pub settings: Value,
}
impl Default for TransitionConfig {
    fn default() -> Self {
        Self {
            kind: "fade_transition".into(),
            duration_ms: 300,
            settings: object(),
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
pub struct ObsStats {
    pub fps: f64,
    pub dropped_frames: u64,
    pub skipped_frames: u64,
    pub cpu_percent: f64,
    pub memory_mb: f64,
    pub active_outputs: Vec<String>,
    #[serde(default)]
    pub outputs: Value,
}

/// Variant schemas are the single source of truth for all public command surfaces.
#[derive(Clone, Debug, Deserialize, JsonSchema)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum FeatureRequest {
    ListPlugins {},
    ListCapabilities {},
    ImportSceneCollection {
        json_or_path: Value,
    },
    ConfigureDroidcam {
        scene: String,
        name: String,
        config: DroidCamConfig,
    },
    ListTransitions {},
    SetTransition {
        kind: String,
        duration_ms: u32,
        #[serde(default = "object")]
        settings: Value,
    },
    SetStudioMode {
        enabled: bool,
    },
    SetPreviewScene {
        name: String,
    },
    TransitionToProgram {},
    ConfigureStream {
        config: StreamConfig,
    },
    StartStream {},
    StopStream {},
    StartVirtualCam {},
    StopVirtualCam {},
    ConfigureReplayBuffer {
        max_seconds: u32,
        max_mb: u32,
    },
    StartReplayBuffer {},
    SaveReplay {
        output_dir: Option<PathBuf>,
    },
    StopReplayBuffer {},
    ListProfiles {},
    SetProfile {
        name: String,
    },
    ConfigureVideo {
        #[serde(flatten)]
        config: VideoConfig,
    },
    ConfigureEncoder {
        #[serde(flatten)]
        config: EncoderConfig,
    },
    UpdateSourceSettings {
        scene: String,
        source: String,
        settings_patch: Value,
        #[serde(default)]
        refresh_browser: bool,
    },
    SetSceneItemState {
        scene: String,
        source: String,
        #[serde(flatten)]
        state: SceneItemState,
    },
    CreateGroup {
        scene: String,
        group_name: String,
        item_names: Vec<String>,
    },
    ManageFilter {
        scene: String,
        source: String,
        action: FilterAction,
        name: String,
        kind: Option<String>,
        enabled: Option<bool>,
        settings: Option<Value>,
    },
    SetAudioMixer {
        source: String,
        #[serde(flatten)]
        patch: AudioMixerPatch,
    },
    ListHotkeys {},
    SetHotkey {
        action: String,
        keys: Vec<String>,
    },
    TriggerHotkey {
        action: String,
    },
    GetStats {},
}
pub fn feature_tools() -> Vec<Value> {
    let root = serde_json::to_value(schema_for!(FeatureRequest)).unwrap();
    root["oneOf"].as_array().unwrap().iter().map(|variant| {
        let mut schema=variant.clone();
        let op=schema["properties"]["op"]["const"].as_str().unwrap().to_owned();
        schema["properties"].as_object_mut().unwrap().remove("op");
        schema["required"].as_array_mut().unwrap().retain(|v|v!="op");
        schema["$defs"]=root["$defs"].clone();
        schema["additionalProperties"]=json!(false);
        feature_schema_constraints(&mut schema,&op);
        json!({"name":format!("obs_{op}"),"description":format!("OBS {}. Native execution requires an available capability; mock mode is simulated.",op.replace('_'," ")),"inputSchema":schema})
    }).collect()
}
pub fn decode_feature(name: &str, mut args: Value) -> Result<FeatureRequest> {
    let op = name
        .strip_prefix("obs_")
        .ok_or_else(|| Error::Invalid("Unknown OBS tool".into()))?;
    validate_settings(&args)?;
    args["op"] = json!(op);
    // Do not echo attacker-controlled argument values (especially credentials) in parse errors.
    serde_json::from_value(args)
        .map_err(|_| Error::Invalid(format!("Invalid arguments for obs_{op}")))
}
pub fn redact(value: Value) -> Value {
    fn sensitive(key: &str) -> bool {
        matches!(
            key.to_ascii_lowercase().as_str(),
            "stream_key"
                | "streamkey"
                | "password"
                | "bearer_token"
                | "access_token"
                | "refresh_token"
                | "id_token"
                | "authorization"
                | "client_secret"
        )
    }
    fn collect(value: &Value, secrets: &mut Vec<String>) {
        match value {
            Value::Object(o) => {
                for (k, v) in o {
                    if sensitive(k) {
                        if let Some(v) = v.as_str().filter(|v| !v.is_empty() && *v != "***") {
                            secrets.push(v.into());
                        }
                    } else {
                        collect(v, secrets);
                    }
                }
            }
            Value::Array(a) => {
                for v in a {
                    collect(v, secrets);
                }
            }
            _ => {}
        }
    }
    fn scrub(value: Value, secrets: &[String]) -> Value {
        match value {
            Value::Object(o) => Value::Object(
                o.into_iter()
                    .map(|(k, v)| {
                        let v = if sensitive(&k) {
                            json!("***")
                        } else {
                            scrub(v, secrets)
                        };
                        (k, v)
                    })
                    .collect(),
            ),
            Value::Array(a) => Value::Array(a.into_iter().map(|v| scrub(v, secrets)).collect()),
            Value::String(mut s) => {
                for secret in secrets {
                    s = s.replace(secret, "***");
                }
                json!(s)
            }
            v => v,
        }
    }
    let mut secrets = vec![];
    collect(&value, &mut secrets);
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    scrub(value, &secrets)
}
#[derive(Default)]
pub(crate) struct FeatureState {
    pub detached_sources: BTreeMap<String, SourceInfo>,
    pub encoder_configured: bool,
    pub video_configured: bool,
    pub collection: Option<Value>,
    pub studio_mode: bool,
    pub preview: Option<String>,
    pub transition: TransitionConfig,
    pub stream: Option<StreamConfig>,
    pub streaming: bool,
    pub virtual_cam: bool,
    pub replay: Option<(u32, u32)>,
    pub replay_active: bool,
    pub profiles: BTreeMap<String, Value>,
    pub profile: Option<String>,
    pub video: VideoConfig,
    pub encoder: EncoderConfig,
    pub hotkeys: BTreeMap<String, Vec<String>>,
    pub item_state: BTreeMap<String, SceneItemState>,
    pub audio_state: BTreeMap<String, AudioMixerPatch>,
    pub filter_enabled: BTreeMap<String, bool>,
}
pub const SOURCES: &[&str] = &[
    "droidcam_obs",
    "dshow_input",
    "wasapi_input_capture",
    "wasapi_output_capture",
    "browser_source",
    "monitor_capture",
    "window_capture",
    "game_capture",
    "ffmpeg_source",
    "vlc_source",
    "image_source",
    "text_gdiplus",
    "color_source",
    "group",
    "scene",
];
pub const FILTERS: &[&str] = &[
    "noise_suppress_filter_v2",
    "compressor_filter",
    "limiter_filter",
    "expander_filter",
    "gain_filter",
    "eq_filter",
    "vst_filter",
    "chroma_key_filter_v2",
    "color_filter_v2",
    "clut_filter",
    "sharpness_filter_v2",
];
pub const TRANSITIONS: &[&str] = &[
    "cut_transition",
    "fade_transition",
    "swipe_transition",
    "slide_transition",
    "obs_stinger_transition",
    "luma_wipe_transition",
];
pub const ENCODERS: &[&str] = &[
    "jim_nvenc",
    "amd_amf_h264",
    "amd_amf_hevc",
    "obs_x264",
    "ffmpeg_aac",
];

fn feature_schema_constraints(schema: &mut Value, op: &str) {
    let props = schema["properties"].as_object_mut().unwrap();
    for key in ["settings", "settings_patch"] {
        if let Some(p) = props.get_mut(key) {
            *p = if key == "settings" && op == "manage_filter" {
                json!({"anyOf":[{"type":"object","additionalProperties":true},{"type":"null"}]})
            } else {
                json!({"type":"object","additionalProperties":true})
            };
        }
    }
    if let Some(p) = props.get_mut("json_or_path") {
        *p = json!({"anyOf":[{"type":"string","minLength":1},{"type":"object","required":["sources"],"properties":{"sources":{"type":"array"}}}]});
    }
    for (key, min, max) in [
        ("duration_ms", 0, 60000),
        ("max_seconds", 1, 3600),
        ("max_mb", 1, 65536),
        ("bitrate_kbps", 50, 1_000_000),
        ("cqp", 0, 51),
        ("fps_num", 1, u32::MAX as u64),
        ("fps_den", 1, u32::MAX as u64),
    ] {
        if let Some(p) = props.get_mut(key) {
            p["minimum"] = json!(min);
            p["maximum"] = json!(max);
        }
    }
    for key in ["base_width", "base_height", "output_width", "output_height"] {
        if let Some(p) = props.get_mut(key) {
            p["minimum"] = json!(16);
            p["maximum"] = json!(8192);
            p["multipleOf"] = json!(2);
        }
    }
    for (key, values) in [
        ("encoder_id", json!(&ENCODERS[..4])),
        ("rate_control", json!(["CQP", "CBR", "VBR"])),
        ("container", json!(["mkv", "mp4", "hybrid_mp4", "mov"])),
        (
            "color_format",
            json!(["NV12", "I420", "I444", "P010", "BGRA"]),
        ),
        (
            "color_space",
            json!(["601", "709", "srgb", "2100_pq", "2100_hlg"]),
        ),
        ("color_range", json!(["partial", "full"])),
    ] {
        if let Some(p) = props.get_mut(key) {
            p["enum"] = values;
        }
    }
    if op == "set_transition" {
        props.get_mut("kind").unwrap()["enum"] = json!(TRANSITIONS);
    }
    if let Some(p) = props.get_mut("tracks") {
        *p = json!({"anyOf":[{"type":"array","maxItems":6,"uniqueItems":true,"items":{"type":"integer","minimum":1,"maximum":6}},{"type":"null"}]});
    }
    let defs = &mut schema["$defs"];
    if let Some(config) = defs.get_mut("DroidCamConfig") {
        config["properties"]["extra_settings"] =
            json!({"type":"object","additionalProperties":true,"default":{}});
        config["properties"]["video_format"] = json!({"anyOf":[{"type":"integer","minimum":0,"maximum":2},{"type":"string","enum":["AVC","H264","H.264","MJPEG","MJPG","HEVC","H265","H.265"]},{"type":"null"}]});
    }
    if let Some(config) = defs.get_mut("StreamConfig") {
        config["properties"]["stream_key"] =
            json!({"type":"string","minLength":1,"writeOnly":true});
    }
}
