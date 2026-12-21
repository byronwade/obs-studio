//! Newline-delimited JSON-RPC 2.0 MCP requests with schema-validated studio tools.
mod runner;
mod studio_tools;
use obs_bridge::*;
pub use runner::*;
use schemars::{schema_for, JsonSchema};
use serde::Deserialize;
use serde_json::{json, Value};
pub use studio_tools::{studio_tools, validate_studio_tool};

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct Empty {}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CreateScene {
    name: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SelectScene {
    scene_id: String,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct UpdateFilter {
    source_id: String,
    filter: FilterSpec,
    enabled: bool,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AddSource {
    scene_id: String,
    name: String,
    kind: SourceKind,
    #[serde(default = "object")]
    settings: Value,
}
fn object() -> Value {
    json!({})
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetTransform {
    item_id: String,
    transform: TransformSpec,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct AddFilter {
    source_id: String,
    name: String,
    kind: FilterKind,
    #[serde(default = "object")]
    settings: Value,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SetAudio {
    source_id: String,
    config: AudioTrackConfig,
}
#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct StartRecording {
    config: RecordingConfig,
}

fn tool<T: JsonSchema>(name: &str, description: &str) -> Value {
    let mut schema = serde_json::to_value(schema_for!(T)).unwrap();
    if schema.get("properties").is_none() {
        schema["properties"] = json!({});
    }
    // Arbitrary OBS settings still have an object contract rather than accepting arrays/scalars.
    if let Some(settings) = schema.pointer_mut("/properties/settings") {
        *settings = json!({"type":"object","additionalProperties":true,"default":{}});
    }
    constrain_schema(&mut schema);
    json!({"name":name,"description":description,"inputSchema":schema})
}
fn constrain_schema(schema: &mut Value) {
    if let Some(properties) = schema.get_mut("properties").and_then(Value::as_object_mut) {
        for (name, property) in properties {
            match name.as_str() {
                "tracks" | "audio_tracks" => {
                    property["items"]["minimum"] = json!(1);
                    property["items"]["maximum"] = json!(6);
                    property["maxItems"] = json!(6);
                    property["uniqueItems"] = json!(true);
                    if name == "audio_tracks" {
                        property["minItems"] = json!(1);
                    }
                }
                "volume_db" => {
                    property["minimum"] = json!(-96);
                    property["maximum"] = json!(26);
                }
                "sync_offset_ms" => {
                    property["minimum"] = json!(-20000);
                    property["maximum"] = json!(20000);
                }
                "fps" => {
                    property["minimum"] = json!(1);
                    property["maximum"] = json!(240);
                }
                "resolution" => {
                    property["items"]["minimum"] = json!(16);
                    property["items"]["maximum"] = json!(8192);
                    property["items"]["multipleOf"] = json!(2);
                }
                "output_path" => {
                    property["pattern"] = json!(r"^[Cc]:[/\\]");
                    property["description"] = json!("New absolute C: output path, with .mp4 for hybrid_mp4 or .mkv for mkv. Existing recordings/sidecars and traversal are rejected.");
                }
                "order" => {
                    property["minimum"] = json!(0);
                }
                _ => {}
            }
        }
    }
    match schema {
        Value::Object(map) => {
            for child in map.values_mut() {
                constrain_schema(child);
            }
        }
        Value::Array(items) => {
            for child in items {
                constrain_schema(child);
            }
        }
        _ => {}
    }
}
pub fn tools() -> Vec<Value> {
    let mut list=vec![
    tool::<Empty>("obs_list_scenes","List studio scenes, sources, transforms, filters, and audio routes."),
    tool::<CreateScene>("obs_create_scene","Create a named OBS scene; names must be unique."),
    tool::<SelectScene>("obs_select_scene","Switch the program output to a scene."),
    tool::<UpdateFilter>("obs_update_filter","Update or remove an existing source filter."),
    tool::<AddSource>("obs_add_source","Add a camera, DroidCam, display, window, browser, media, image, text, color, audio, or custom source to a scene."),
    tool::<SetTransform>("obs_set_transform","Set position, scale, rotation, crop, bounds, visibility, and stack order of a scene item."),
    tool::<AddFilter>("obs_add_filter","Attach LUT, color correction, chroma key, noise suppression, compressor, crop/pad, or a custom filter."),
    tool::<SetAudio>("obs_set_audio_tracks","Route source audio to tracks 1..6, set volume in dB, mute, and sync offset in milliseconds."),
    tool::<StartRecording>("obs_start_recording","Record to a new absolute C: path using Hybrid MP4 or MKV, H.264, and selected audio tracks."),
    tool::<Empty>("obs_stop_recording","Stop recording, wait for output finalization, and write <stem>.studio.json. Retry if sidecar persistence fails."),
    tool::<Empty>("obs_export_scene_collection","Export an OBS-compatible scene collection JSON object."),
    tool::<DispatchRequest>("logiccut_dispatch","Send intake, greenscreen, editing_craft, or render to the configured LogicCut runner with recording and studio manifest paths."),
];
    list.extend(feature_tools());
    list.extend(studio_tools());
    list
}

pub struct McpServer<B: StudioBackend = MockBackend, R: LogicCutRunner = MockLogicCutRunner> {
    pub controller: ObsController<B>,
    pub runner: R,
    pub initialized: bool,
}
impl Default for McpServer {
    fn default() -> Self {
        Self::new(
            ObsController::new(MockBackend::default()),
            MockLogicCutRunner::default(),
        )
    }
}
impl<B: StudioBackend, R: LogicCutRunner> McpServer<B, R> {
    pub fn new(controller: ObsController<B>, runner: R) -> Self {
        Self {
            controller,
            runner,
            initialized: false,
        }
    }
    /// None means a JSON-RPC notification: no output line must be emitted.
    pub fn handle_request(&mut self, line: &str) -> Option<String> {
        let value: Value = match serde_json::from_str(line) {
            Ok(value) => value,
            Err(_) => return Some(rpc_error(Value::Null, -32700, "Parse error").to_string()),
        };
        let id = value.get("id").cloned().unwrap_or(Value::Null);
        if !value.is_object()
            || value.get("jsonrpc") != Some(&json!("2.0"))
            || !value.get("method").is_some_and(Value::is_string)
            || value
                .get("id")
                .is_some_and(|v| !v.is_null() && !v.is_string() && !v.is_number())
        {
            return Some(rpc_error(Value::Null, -32600, "Invalid Request").to_string());
        }
        let notification = value.get("id").is_none();
        let method = value["method"].as_str().unwrap();
        let params = value.get("params").cloned().unwrap_or_else(object);
        let response = if !params.is_object() {
            Err((-32602, "params must be an object".into()))
        } else {
            self.route(method, params)
        };
        if notification {
            return None;
        }
        Some(
            match response {
                Ok(result) => json!({"jsonrpc":"2.0","id":id,"result":result}),
                Err((code, message)) => rpc_error(id, code, &message),
            }
            .to_string(),
        )
    }
    fn route(&mut self, method: &str, params: Value) -> std::result::Result<Value, (i32, String)> {
        match method {
            "initialize" => {
                #[derive(Deserialize)]
                struct Initialize {
                    #[serde(rename = "protocolVersion")]
                    protocol_version: String,
                    capabilities: Value,
                    #[serde(rename = "clientInfo")]
                    client_info: Value,
                }
                let p: Initialize = serde_json::from_value(params).map_err(invalid)?;
                if !p.capabilities.is_object()
                    || !p.client_info.get("name").is_some_and(Value::is_string)
                    || !p.client_info.get("version").is_some_and(Value::is_string)
                {
                    return Err((
                        -32602,
                        "initialize requires capabilities and clientInfo name/version".into(),
                    ));
                }
                let version = match p.protocol_version.as_str() {
                    "2024-11-05" => "2024-11-05",
                    "2025-03-26" => "2025-03-26",
                    _ => "2025-06-18",
                };
                Ok(
                    json!({"protocolVersion":version,"capabilities":{"tools":{"listChanged":false}},"serverInfo":{"name":"logiccut-obs-studio","version":env!("CARGO_PKG_VERSION")},"instructions":"Studio tools execute on the selected backend. The default backend and LogicCut runner are mock simulations."}),
                )
            }
            "notifications/initialized" => {
                self.initialized = true;
                Ok(json!({}))
            }
            "ping" => Ok(json!({})),
            "tools/list" => Ok(json!({"tools":tools()})),
            "tools/call" => {
                #[derive(Deserialize)]
                #[serde(deny_unknown_fields)]
                struct Call {
                    name: String,
                    #[serde(default = "object")]
                    arguments: Value,
                    #[serde(default, rename = "_meta")]
                    _meta: Value,
                }
                let call: Call = serde_json::from_value(params).map_err(invalid)?;
                if !call.arguments.is_object() {
                    return Err((-32602, "arguments must be an object".into()));
                }
                self.call(&call.name, call.arguments)
            }
            _ => Err((-32601, format!("Method not found: {method}"))),
        }
    }
    fn call(&mut self, name: &str, args: Value) -> std::result::Result<Value, (i32, String)> {
        if studio_tools().iter().any(|t| t["name"] == name) {
            validate_studio_tool(name, &args).map_err(|message| (-32602, message))?;
            return Err((
                -32602,
                "Connect these session tools to the running Studio using --studio-root".into(),
            ));
        }
        let result: obs_bridge::Result<Value> = match name {
            "obs_select_scene" => {
                let p: SelectScene = decode(args)?;
                self.controller
                    .select_scene(&p.scene_id)
                    .map(|_| json!({"scene_id":p.scene_id}))
            }
            "obs_update_filter" => {
                let p: UpdateFilter = decode(args)?;
                self.controller
                    .update_filter(&p.source_id, p.filter, p.enabled)
                    .map(|v| json!(v))
            }
            "obs_list_scenes" => {
                let _: Empty = decode(args)?;
                Ok(json!(self.controller.list_scenes()))
            }
            "obs_create_scene" => {
                let p: CreateScene = decode(args)?;
                self.controller.create_scene(&p.name).map(|v| json!(v))
            }
            "obs_add_source" => {
                let p: AddSource = decode(args)?;
                self.controller
                    .add_source(&p.scene_id, &p.name, p.kind, p.settings)
                    .map(|v| json!(v))
            }
            "obs_set_transform" => {
                let p: SetTransform = decode(args)?;
                self.controller
                    .set_transform(&p.item_id, p.transform)
                    .map(|v| json!(v))
            }
            "obs_add_filter" => {
                let p: AddFilter = decode(args)?;
                self.controller
                    .add_filter(
                        &p.source_id,
                        FilterSpec {
                            name: p.name,
                            kind: p.kind,
                            settings: p.settings,
                        },
                    )
                    .map(|v| json!(v))
            }
            "obs_set_audio_tracks" => {
                let p: SetAudio = decode(args)?;
                self.controller
                    .set_audio_tracks(&p.source_id, p.config)
                    .map(|v| json!(v))
            }
            "obs_start_recording" => {
                let p: StartRecording = decode(args)?;
                self.controller.start_recording(p.config).map(|v| json!(v))
            }
            "obs_stop_recording" => {
                let _: Empty = decode(args)?;
                self.controller.stop_recording().map(|v| json!(v))
            }
            "obs_export_scene_collection" => {
                let _: Empty = decode(args)?;
                Ok(self.controller.export_scene_collection())
            }
            "logiccut_dispatch" => {
                let p: DispatchRequest = decode(args)?;
                return Ok(match self.runner.run(p) {
                    Ok(value) => tool_result(value, false),
                    Err(message) => tool_result(json!({"error":message}), true),
                });
            }
            _ if feature_tools().iter().any(|t| t["name"] == name) => {
                let schema = feature_tools()
                    .into_iter()
                    .find(|t| t["name"] == name)
                    .unwrap()["inputSchema"]
                    .clone();
                if !jsonschema::validator_for(&schema)
                    .map_err(|_| (-32603, "Invalid tool schema".into()))?
                    .is_valid(&args)
                {
                    return Err((-32602, format!("Invalid arguments for {name}")));
                }
                self.controller.call_feature(name, args)
            }
            _ => return Err((-32602, format!("Unknown tool: {name}"))),
        };
        match result {
            Ok(value) => Ok(tool_result(value, false)),
            Err(Error::Invalid(message)) => Err((-32602, message)),
            Err(error) => Ok(tool_result(json!({"error":error.to_string()}), true)),
        }
    }
}
fn invalid(error: serde_json::Error) -> (i32, String) {
    (-32602, error.to_string())
}
fn decode<T: for<'a> Deserialize<'a>>(value: Value) -> std::result::Result<T, (i32, String)> {
    serde_json::from_value(value).map_err(invalid)
}
fn rpc_error(id: Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc":"2.0","id":id,"error":{"code":code,"message":message}})
}
fn tool_result(data: Value, error: bool) -> Value {
    let structured = json!({"data":data});
    json!({"content":[{"type":"text","text":structured.to_string()}],"structuredContent":structured,"isError":error})
}
