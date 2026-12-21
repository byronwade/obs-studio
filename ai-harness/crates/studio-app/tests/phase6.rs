use serde_json::json;
use studio_app::{logiccut_bridge, Phase6, StudioState};
#[test]
fn canonical_workspace_root_can_start_and_flush_recording() {
    let dir = tempfile::tempdir().unwrap();
    let studio = StudioState::mock().unwrap();
    let gateway = Phase6::new(studio.clone(), dir.path().canonicalize().unwrap());
    let recording = gateway.tool("obs_start_recording", json!({})).unwrap();
    assert_eq!(recording["active"], true);
    let stopped = gateway.tool("obs_stop_recording", json!({})).unwrap();
    assert_eq!(stopped["active"], false);
    studio.shutdown().unwrap();
}
#[test]
fn encoder_keyframes_validate_and_individual_meters_remain_honest() {
    let dir = tempfile::tempdir().unwrap();
    let studio = StudioState::mock().unwrap();
    let gateway = Phase6::new(studio.clone(), dir.path().into());
    let mut config = serde_json::to_value(obs_bridge::EncoderConfig::default()).unwrap();
    config["keyframe_seconds"] = json!(4);
    assert_eq!(
        gateway
            .tool("obs_configure_encoder", json!({"config":config}))
            .unwrap()["keyframe_seconds"],
        4
    );
    config["keyframe_seconds"] = json!(0);
    assert!(gateway
        .tool("obs_configure_encoder", json!({"config":config}))
        .is_err());
    config.as_object_mut().unwrap().remove("keyframe_seconds");
    assert_eq!(
        gateway
            .tool("obs_configure_encoder", json!({"config":config}))
            .unwrap()["keyframe_seconds"],
        2
    );
    let preview = gateway.request("preview", json!({})).unwrap();
    for row in preview["source_levels_db"].as_array().unwrap() {
        assert_eq!(row["available"], false);
        assert!(row["db"].is_null());
    }
    studio.shutdown().unwrap();
}
#[test]
fn gateway_preserves_obs_features_and_scale_queries() {
    let dir = tempfile::tempdir().unwrap();
    let studio = StudioState::mock().unwrap();
    let gateway = Phase6::new(studio.clone(), dir.path().into());
    let boot = gateway.request("bootstrap", json!({})).unwrap();
    assert!(boot["catalog"].as_array().unwrap().len() > 40);
    gateway
        .tool("obs_set_studio_mode", json!({"enabled":true}))
        .unwrap();
    let name = boot["studio"]["scenes"][1]["name"].clone();
    gateway
        .tool("obs_set_preview_scene", json!({"name":name}))
        .unwrap();
    gateway
        .tool("obs_transition_to_program", json!({}))
        .unwrap();
    assert_eq!(
        studio.bootstrap().unwrap().active_scene,
        name.as_str().unwrap()
    );
    gateway.request("scale_seed", json!({})).unwrap();
    assert_eq!(
        gateway
            .request("scale_window", json!({"kind":"microphone","query":"119"}))
            .unwrap()["total"],
        1
    );
    studio.shutdown().unwrap();
}

#[test]
fn actual_logiccut_silence_preset_executes_to_new_output() {
    // The integration is explicitly local. No external package installation or repository writes.
    if !std::path::Path::new(logiccut_bridge::REPO)
        .join(".venv/Scripts/python.exe")
        .is_file()
    {
        return;
    }
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let id = uuid::Uuid::new_v4().to_string();
    let root = std::path::PathBuf::from(
        root.to_string_lossy()
            .strip_prefix(r"\\?\")
            .unwrap_or(&root.to_string_lossy()),
    );
    let fixture = root.join("target").join(format!("phase6-{id}.wav"));
    let rate = 16000u32;
    let samples = (0..rate * 3)
        .map(|i| {
            if i < rate || i >= rate * 2 {
                ((i as f32 * 220. * std::f32::consts::TAU / rate as f32).sin() * 6000.) as i16
            } else {
                0
            }
        })
        .collect::<Vec<_>>();
    let mut wav = Vec::new();
    wav.extend(b"RIFF");
    wav.extend((36 + samples.len() as u32 * 2).to_le_bytes());
    wav.extend(b"WAVEfmt ");
    wav.extend(16u32.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(1u16.to_le_bytes());
    wav.extend(rate.to_le_bytes());
    wav.extend((rate * 2).to_le_bytes());
    wav.extend(2u16.to_le_bytes());
    wav.extend(16u16.to_le_bytes());
    wav.extend(b"data");
    wav.extend((samples.len() as u32 * 2).to_le_bytes());
    for n in samples {
        wav.extend(n.to_le_bytes())
    }
    std::fs::write(&fixture, &wav).unwrap();
    let result = logiccut_bridge::run(&root, &id, "silence-trim", json!({"file":fixture})).unwrap();
    assert_eq!(result["original_preserved"], true);
    assert_eq!(result["segments"].as_array().unwrap().len(), 2);
    assert!(std::path::Path::new(result["output"].as_str().unwrap()).is_file());
    assert_eq!(std::fs::read(fixture).unwrap(), wav);
}
