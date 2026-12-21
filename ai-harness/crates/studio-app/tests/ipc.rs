use logiccut_mcp::{DispatchRequest, LogicCutRunner};
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use studio_app::*;
fn mock() -> StudioState {
    StudioState::mock().unwrap()
}
const MAIN: &str = "Main Cam + Green Screen";
#[test]
fn bootstrap_probes_actual_dll_without_startup() {
    let state = mock();
    let s = state.bootstrap().unwrap();
    let lib = libobs_sys::ObsLibrary::load_default().expect("installed OBS DLL");
    assert_eq!(lib.version_string(), "33.0.3");
    assert_eq!(s.runtime.obs_dll_version.as_deref(), Some("33.0.3"));
    let p = libobs_sys::ObsRuntimePaths::discover().unwrap();
    assert_eq!(
        s.runtime.droidcam_detected,
        p.droidcam_dll.is_file() && p.droidcam_data.is_dir()
    );
    assert!(s.runtime.droidcam_detected);
    assert!(!s.runtime.core_plugins.is_empty());
    assert_eq!(s.runtime.obs_mode, "mock_fallback");
    assert!(s.runtime.fallback_reason.unwrap().contains("Headless"));
    // The read-only DLL probe must not initialize a new libobs capture session.
    assert!(!unsafe { (lib.obs_initialized)() });
    assert_eq!(s.scenes.len(), 4);
    assert_eq!(s.sources.len(), 7);
    assert_eq!(s.audio_tracks.as_array().unwrap().len(), 6);
    assert_eq!(s.active_scene, MAIN);
}
#[test]
fn every_scene_source_transform_filter_audio_export_operation() {
    let s = mock();
    s.create_scene("Integration".into()).unwrap();
    s.select_scene("Integration".into()).unwrap();
    assert_eq!(s.list_scenes().unwrap()["active_scene_index"], 4);
    for kind in [
        "camera",
        "droidcam",
        "display",
        "window",
        "browser",
        "media",
        "color",
        "text",
        "audio",
        "audio_output",
        "image",
    ] {
        s.add_source(
            "Integration".into(),
            format!("test-{kind}"),
            kind.into(),
            Some(json!({})),
        )
        .unwrap();
    }
    let item=s.set_transform("Integration".into(),"test-camera".into(),json!({"pos":[20,30],"scale":[0.5,0.7],"rot":15,"crop":{"left":1,"top":2,"right":3,"bottom":4},"bounds":[640,360],"bounds_type":"scale_inner","visible":false,"order":2})).unwrap();
    assert_eq!(item["transform"]["visible"], false);
    // Partial updates retain the rest of the transform.
    let item = s
        .set_transform(
            "Integration".into(),
            "test-camera".into(),
            json!({"visible":true}),
        )
        .unwrap();
    assert_eq!(item["transform"]["pos"], json!([20.0, 30.0]));
    for kind in [
        "ChromaKey",
        "LUT",
        "ColorCorrection",
        "NoiseSuppress",
        "Compressor",
        "CropPad",
    ] {
        s.add_filter(
            "Integration".into(),
            "test-camera".into(),
            kind.into(),
            kind.into(),
            Some(json!({})),
        )
        .unwrap();
    }
    let source = s
        .add_filter(
            "Integration".into(),
            "test-camera".into(),
            "LUT".into(),
            "lut".into(),
            Some(json!({"_enabled":false})),
        )
        .unwrap();
    assert_eq!(source["filters"].as_array().unwrap().len(), 5);
    let a = s
        .set_audio_tracks("test-camera".into(), vec![1, 3, 6], Some(-8.), Some(true))
        .unwrap();
    assert_eq!(a["audio"]["muted"], true);
    assert_eq!(a["audio"]["volume_db"], -8.0);
    let e = s.export_scene_collection().unwrap();
    assert_eq!(e["current_scene"], "Integration");
    assert_eq!(e["current_program_scene"], "Integration");
    let source = e["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "test-camera")
        .unwrap();
    assert_eq!(source["mixers"], 37);
    assert_eq!(source["muted"], true);
    assert!(s
        .set_audio_tracks("test-camera".into(), vec![7], None, None)
        .is_err());
    assert!(s
        .set_audio_tracks("test-camera".into(), vec![1, 1], None, None)
        .is_err());
    assert!(s
        .set_transform("Integration".into(), "missing".into(), json!({}))
        .is_err());
    assert!(s.create_scene("Integration".into()).is_err());
    assert!(s.select_scene("missing".into()).is_err());
    assert!(s
        .add_source("Integration".into(), "Bad".into(), "invalid".into(), None)
        .is_err());
}
#[test]
fn recording_sidecar_and_exact_mock_handoff() {
    let s = mock();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("take.mkv");
    assert!(path.to_string_lossy().to_lowercase().starts_with("c:"));
    let r = s
        .start_recording(
            Some(path.to_string_lossy().into()),
            Some("x264".into()),
            Some("mkv".into()),
            Some(vec![1, 2, 3, 4, 5, 6]),
        )
        .unwrap();
    assert_eq!(r["active"], true);
    assert!(s.start_recording(None, None, None, None).is_err());
    let r = s.stop_recording(Some(true)).unwrap();
    let manifest = path.with_extension("studio.json");
    assert!(manifest.is_file());
    let sidecar: Value = serde_json::from_slice(&std::fs::read(&manifest).unwrap()).unwrap();
    assert_eq!(
        sidecar["recording"]["audio_tracks"],
        json!([1, 2, 3, 4, 5, 6])
    );
    assert_eq!(sidecar["scenes"].as_array().unwrap().len(), 4);
    assert_eq!(r["handoff"]["output"]["request"]["recording"], json!(path));
    assert_eq!(
        r["handoff"]["output"]["request"]["manifest"],
        json!(manifest)
    );
    assert_eq!(r["handoff"]["output"]["request"]["command"], "intake");
    assert!(!path.exists(), "Mock must not fabricate media");
    assert!(s.stop_recording(None).is_err());
    assert!(s
        .start_recording(Some("D:\\never.mkv".into()), None, Some("mkv".into()), None)
        .is_err());
}
#[derive(Clone)]
struct Capture(Arc<Mutex<Vec<DispatchRequest>>>);
impl LogicCutRunner for Capture {
    fn run(&mut self, r: DispatchRequest) -> Result<Value, String> {
        self.0.lock().unwrap().push(r.clone());
        Ok(json!({"request":r}))
    }
}
#[test]
fn runner_receives_exact_typed_dispatch_json() {
    let calls = Arc::new(Mutex::new(vec![]));
    let s = StudioState::with_runner(Capture(calls.clone())).unwrap();
    for command in ["intake", "greenscreen", "editing_craft", "render"] {
        let payload = json!({"recording":"C:\\Temp\\take.mkv","manifest":"C:\\Temp\\take.studio.json","args":["--preset","studio"]});
        let r = s
            .handoff_to_logiccut(command.into(), payload.clone())
            .unwrap();
        assert_eq!(r["request"]["args"], payload["args"]);
    }
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 4);
    assert_eq!(calls[2].command.as_str(), "editing_craft");
    assert_eq!(calls[0].args, vec!["--preset", "studio"]);
    assert!(s.handoff_to_logiccut("publish".into(), json!({})).is_err());
    assert!(s
        .handoff_to_logiccut("render".into(), json!({"unknown":true}))
        .is_err());
}
#[test]
fn prompts_execute_real_mcp_and_stream_exact_cards() {
    let s = mock();
    let events = Arc::new(Mutex::new(Vec::new()));
    let observed = events.clone();
    s.set_tool_events(move |c| observed.lock().unwrap().push(c))
        .unwrap();
    for p in [
        "Build Green Screen Scene",
        "Add DroidCam PiP",
        "Route 3 Audio Tracks",
        "Route six audio tracks",
        "Switch to Intro Slate",
        "Add LUT",
        "Export scene collection",
        "Review the current picture",
        r#"{"name":"obs_create_scene","input":{"name":"Structured"}}"#,
    ] {
        let r = s.run_ai_prompt(p.into()).unwrap();
        assert!(!r.tool_calls.is_empty());
        for c in r.tool_calls {
            assert_eq!(c.status, "complete", "{}: {}", c.name, c.output);
            assert!(!c.name.is_empty());
            assert!(!c.target.is_empty());
            assert!(c.input.is_object());
            assert!(!c.output.is_null());
            let events = events.lock().unwrap();
            let seq = events.iter().filter(|e| e.id == c.id).collect::<Vec<_>>();
            assert_eq!(seq.len(), 2);
            assert_eq!(seq[0].status, "running");
            assert_eq!(seq[1].status, "complete");
        }
    }
    assert_eq!(s.bootstrap().unwrap().active_scene, "Intro Slate");
    assert_eq!(s.bootstrap().unwrap().scenes.len(), 5);
    let r = s.run_ai_prompt("Start Multi-Track Rec".into()).unwrap();
    let path = r.state.recording.as_ref().unwrap().config.manifest_path();
    assert!(r.state.recording.unwrap().active);
    let r = s.run_ai_prompt("Send to LogicCut".into()).unwrap();
    assert_eq!(r.tool_calls[0].name, "obs_stop_recording");
    assert_eq!(r.tool_calls[1].name, "logiccut_dispatch");
    assert!(path.is_file());
    std::fs::remove_file(path).unwrap();
    let r = s
        .run_ai_prompt(r#"{"name":"obs_create_scene","input":{"name":"Structured"}}"#.into())
        .unwrap();
    assert_eq!(r.tool_calls[0].status, "failed");
    assert!(s.run_ai_prompt(" ".into()).is_err());
}
#[test]
fn stop_prompt_and_preview_snapshot_follow_live_state() {
    let s = mock();
    let dir = tempfile::tempdir().unwrap();
    s.start_recording(
        Some(dir.path().join("preview.mp4").to_string_lossy().into()),
        None,
        None,
        None,
    )
    .unwrap();
    let f = s.live_preview_frame().unwrap();
    assert_eq!(f["width"], 1920);
    assert_eq!(f["height"], 1080);
    assert_eq!(f["fps"], 30);
    assert_eq!(f["scene"], MAIN);
    assert_eq!(f["recording"]["active"], true);
    assert!(f["timestamp_ms"].as_i64().unwrap() > 0);
    assert_eq!(f["layers"].as_array().unwrap().len(), 7);
    assert_eq!(f["audio_levels_db"].as_array().unwrap().len(), 6);
    let r = s.run_ai_prompt("Stop Recording".into()).unwrap();
    assert_eq!(r.tool_calls[0].status, "complete");
    assert!(!r.state.recording.unwrap().active);
    s.select_scene("DroidCam Overhead".into()).unwrap();
    assert_eq!(
        s.live_preview_frame().unwrap()["layers"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
}
#[test]
fn state_is_send_sync_and_concurrent_mutations_are_serial() {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<StudioState>();
    let s = mock();
    let threads = (0..8)
        .map(|n| {
            let s = s.clone();
            std::thread::spawn(move || s.create_scene(format!("Concurrent {n}")).unwrap())
        })
        .collect::<Vec<_>>();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(s.bootstrap().unwrap().scenes.len(), 12);
}
#[test]
fn empty_scenes_and_invalid_structured_operations_do_not_kill_owner() {
    let s = mock();
    s.create_scene("Empty".into()).unwrap();
    s.select_scene("Empty".into()).unwrap();
    assert!(s.run_ai_prompt("Add LUT".into()).is_err());
    assert!(s.run_ai_prompt("Route six audio tracks".into()).is_err());
    assert_eq!(s.bootstrap().unwrap().active_scene, "Empty");
    assert_eq!(s.live_preview_frame().unwrap()["layers"], json!([]));
}

#[test]
fn phase3_every_ipc_command_and_stream_key_redaction_in_events_and_status() {
    let state = mock();
    state.create_scene("Preview".into()).unwrap();
    let events = Arc::new(Mutex::new(Vec::<ToolCall>::new()));
    let capture = events.clone();
    state
        .set_tool_events(move |c| capture.lock().unwrap().push(c))
        .unwrap();
    let cases: Vec<(String, Value)> =
        serde_json::from_str(include_str!("../../../scripts/phase3-cases.json")).unwrap();
    for (name, args) in cases {
        let command = name.replacen("obs_", "studio_", 1);
        let result =
            handle_ipc(&state, &command, args).unwrap_or_else(|e| panic!("{command}: {e}"));
        assert!(!result.to_string().contains("PHASE3-SECRET"));
    }
    let events = serde_json::to_string(&*events.lock().unwrap()).unwrap();
    assert!(!events.contains("PHASE3-SECRET"));
    assert!(events.contains("***"));
    assert_eq!(state.bootstrap().unwrap().active_scene, "Imported");
    let raw = state.export_scene_collection().unwrap();
    assert_eq!(raw["unknown"]["keep"], true);
}
#[test]
fn phase3_natural_language_intents_execute_the_matching_tools() {
    let state = mock();
    state.create_scene("Preview".into()).unwrap();
    for (prompt, tool) in [
        ("List plugins", "obs_list_plugins"),
        ("List capabilities", "obs_list_capabilities"),
        (
            "Configure DroidCam 192.168.1.20 port 4747 audio",
            "obs_configure_droidcam",
        ),
        ("Enable Studio Mode", "obs_set_studio_mode"),
        ("Preview Preview", "obs_set_preview_scene"),
        ("Use fade transition 450ms", "obs_set_transition"),
        ("Transition to program", "obs_transition_to_program"),
        (
            "Configure stream rtmps://example.invalid/live key INTENT-SECRET",
            "obs_configure_stream",
        ),
        ("Start streaming", "obs_start_stream"),
        ("Stop streaming", "obs_stop_stream"),
        ("Start virtual camera", "obs_start_virtual_cam"),
        ("Stop virtual camera", "obs_stop_virtual_cam"),
        (
            "Configure replay seconds 30 mb 512",
            "obs_configure_replay_buffer",
        ),
        ("Start replay", "obs_start_replay_buffer"),
        ("Save replay", "obs_save_replay"),
        ("Stop replay", "obs_stop_replay_buffer"),
        ("List profiles", "obs_list_profiles"),
        ("Set profile Intent", "obs_set_profile"),
        (
            "Configure x264 encoder CQP 20 bitrate 8000 mov",
            "obs_configure_encoder",
        ),
        ("List hotkeys", "obs_list_hotkeys"),
        (
            "Set hotkey toggle_studio_mode keys Ctrl+Shift+F9",
            "obs_set_hotkey",
        ),
        ("Trigger hotkey toggle_studio_mode", "obs_trigger_hotkey"),
        ("Show stats", "obs_get_stats"),
    ] {
        let result = state
            .run_ai_prompt(prompt.into())
            .unwrap_or_else(|e| panic!("{prompt}: {e}"));
        assert_eq!(result.tool_calls[0].name, tool);
        assert_eq!(
            result.tool_calls[0].status, "complete",
            "{prompt}: {:?}",
            result.tool_calls
        );
        assert!(!serde_json::to_string(&result)
            .unwrap()
            .contains("INTENT-SECRET"));
    }
    state.select_scene(MAIN.into()).unwrap();
    let result = state
        .run_ai_prompt("Enable audio monitor only".into())
        .unwrap();
    assert_eq!(result.tool_calls[0].name, "obs_set_audio_mixer");
    assert_eq!(result.tool_calls[0].status, "complete");
    let raw = r#"Import scene collection {"sources":[{"name":"Imported","id":"scene","settings":{"items":[]}}]}"#;
    let result = state.run_ai_prompt(raw.into()).unwrap();
    assert_eq!(result.tool_calls[0].name, "obs_import_scene_collection");
    assert_eq!(result.tool_calls[0].status, "complete");
}

#[test]
fn phase3_bootstrap_reflects_ai_output_controls_and_masks_stream_config() {
    let state = mock();
    state
        .run_ai_prompt("Configure stream rtmps://example.invalid/live key STATUS-SECRET".into())
        .unwrap();
    state.run_ai_prompt("Start streaming".into()).unwrap();
    state.run_ai_prompt("Start virtual camera".into()).unwrap();
    state
        .run_ai_prompt("Configure replay seconds 30 mb 512".into())
        .unwrap();
    state.run_ai_prompt("Start replay".into()).unwrap();
    let status = state.bootstrap().unwrap().studio["status"].clone();
    assert_eq!(status["stream"]["active"], true);
    assert_eq!(status["virtual_cam"]["active"], true);
    assert_eq!(status["replay_buffer"]["active"], true);
    assert_eq!(status["stream"]["config"]["stream_key"], "***");
    assert!(!status.to_string().contains("STATUS-SECRET"));
    state.run_ai_prompt("Stop streaming".into()).unwrap();
    assert_eq!(
        state.bootstrap().unwrap().studio["status"]["stream"]["active"],
        false
    );
}
