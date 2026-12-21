//! Small headless IPC adapter used by the independent browser/Rust integration
//! verifier. It shares all state methods with the registered Tauri commands.
use crate::*;
fn required<T: serde::de::DeserializeOwned>(v: &Value, key: &str) -> StudioResult<T> {
    serde_json::from_value(
        v.get(key)
            .cloned()
            .ok_or_else(|| format!("Missing {key}"))?,
    )
    .map_err(|e| e.to_string())
}
fn optional<T: serde::de::DeserializeOwned>(v: &Value, key: &str) -> StudioResult<Option<T>> {
    v.get(key)
        .filter(|v| !v.is_null())
        .map(|v| serde_json::from_value(v.clone()).map_err(|e| e.to_string()))
        .transpose()
}
pub fn handle_ipc(state: &StudioState, command: &str, args: Value) -> StudioResult<Value> {
    match command {
        "studio_list_cameras" => state.list_cameras(false),
        "studio_refresh_cameras" => state.list_cameras(true),
        "studio_select_camera" => {
            state.select_camera(required(&args, "deviceId")?, required(&args, "name")?)
        }
        "studio_connect_droidcam" => state.connect_droidcam(
            required(&args, "wifiIp")?,
            required(&args, "wifiPort")?,
            required(&args, "mode")?,
            required(&args, "activate")?,
            optional(&args, "usbDevice")?,
        ),
        "studio_bootstrap" => state.bootstrap().map(|v| json!(v)),
        "studio_list_scenes" => state.list_scenes(),
        "studio_create_scene" => state.create_scene(required(&args, "name")?),
        "studio_select_scene" => state.select_scene(required(&args, "name")?),
        "studio_add_source" => state.add_source(
            required(&args, "scene")?,
            required(&args, "name")?,
            required(&args, "kind")?,
            optional(&args, "settings")?,
        ),
        "studio_set_transform" => state.set_transform(
            required(&args, "scene")?,
            required(&args, "source")?,
            required(&args, "transform")?,
        ),
        "studio_add_filter" => state.add_filter(
            required(&args, "scene")?,
            required(&args, "source")?,
            required(&args, "name")?,
            required(&args, "kind")?,
            optional(&args, "settings")?,
        ),
        "studio_set_audio_tracks" => state.set_audio_tracks(
            required(&args, "source")?,
            required(&args, "tracks")?,
            optional(&args, "volumeDb")?,
            optional(&args, "muted")?,
        ),
        "studio_export_scene_collection" => state.export_scene_collection(),
        "studio_start_recording" => state.start_recording(
            optional(&args, "outputPath")?,
            optional(&args, "encoder")?,
            optional(&args, "container")?,
            optional(&args, "tracks")?,
        ),
        "studio_stop_recording" => state.stop_recording(optional(&args, "autoHandoff")?),
        "studio_handoff_to_logiccut" => {
            state.handoff_to_logiccut(required(&args, "command")?, required(&args, "payload")?)
        }
        "studio_run_ai_prompt" => state
            .run_ai_prompt(required(&args, "prompt")?)
            .map(|v| json!(v)),
        "studio_live_preview_frame" => state.live_preview_frame(),
        _ if obs_bridge::feature_tools()
            .iter()
            .any(|t| t["name"] == command.replacen("studio_", "obs_", 1)) =>
        {
            state.feature(command.replacen("studio_", "obs_", 1), args)
        }
        _ => Err(format!("Unknown IPC command: {command}")),
    }
}
pub fn run_headless_ipc() -> StudioResult<()> {
    use std::io::{BufRead, Write};
    let state = StudioState::mock()?;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    for line in std::io::stdin().lock().lines() {
        let result = (|| {
            let v: Value = serde_json::from_str(&line.map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
            handle_ipc(
                &state,
                required::<String>(&v, "command")?.as_str(),
                v.get("args").cloned().unwrap_or(json!({})),
            )
        })();
        let response = match result {
            Ok(v) => json!({"ok":true,"result":v}),
            Err(e) => json!({"ok":false,"error":e}),
        };
        writeln!(out, "{response}").map_err(|e| e.to_string())?;
        out.flush().map_err(|e| e.to_string())?;
    }
    Ok(())
}
