use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use studio_app::{agent_config, security, Phase6, StudioState};

fn harness() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .into()
}
fn fixture() -> (tempfile::TempDir, StudioState, Phase6) {
    let dir = tempfile::tempdir().unwrap();
    let studio = StudioState::mock().unwrap();
    let gateway = Phase6::new(studio.clone(), dir.path().into());
    (dir, studio, gateway)
}
#[test]
fn marker_crud_undo_sidecars_persistence_and_path_boundary() {
    let (dir, studio, gateway) = fixture();
    let marker = gateway
        .tool(
            "add_session_marker",
            json!({"timestamp_s":8,"title":"First beat"}),
        )
        .unwrap();
    gateway
        .request(
            "marker_rename",
            json!({"id":marker["id"],"title":"Revised"}),
        )
        .unwrap();
    gateway
        .request("marker_delete", json!({"id":marker["id"]}))
        .unwrap();
    assert!(gateway
        .request("marker_list", json!({}))
        .unwrap()
        .as_array()
        .unwrap()
        .is_empty());
    gateway.request("marker_undo", json!({})).unwrap();
    let restored = Phase6::new(studio.clone(), dir.path().into());
    assert_eq!(
        restored.tool("list_session_markers", json!({})).unwrap()[0]["title"],
        "Revised"
    );
    assert!(gateway
        .request("marker_add", json!({"timestamp_s":-1,"title":"bad"}))
        .is_err());
    assert!(gateway
        .request("marker_add", json!({"timestamp_s":1,"title":"bad\nline"}))
        .is_err());
    std::fs::create_dir_all(dir.path().join("target/recordings")).unwrap();
    let recording = dir.path().join("target/recordings/take.mkv");
    std::fs::write(&recording, "fixture source").unwrap();
    let result = gateway
        .request("marker_export_sidecar", json!({"recording":recording}))
        .unwrap();
    let saved: Value =
        serde_json::from_slice(&std::fs::read(result["output"].as_str().unwrap()).unwrap())
            .unwrap();
    assert_eq!(saved["markers"][0]["timestamp_s"], 8.);
    assert_eq!(std::fs::read(&recording).unwrap(), b"fixture source");
    assert!(gateway
        .request("marker_export_sidecar", json!({"recording":recording}))
        .is_err());
    let outside = dir.path().join("outside.mkv");
    std::fs::write(&outside, "source").unwrap();
    assert!(gateway
        .request("marker_export_sidecar", json!({"recording":outside}))
        .is_err());
    studio.shutdown().unwrap();
}
#[test]
fn privacy_takeover_countdown_and_soundboard_change_obs_and_persist() {
    let (dir, studio, gateway) = fixture();
    let boot = studio.bootstrap().unwrap();
    let scene = boot.active_scene;
    studio
        .add_source(
            scene.clone(),
            "Privacy fixture".into(),
            "display_capture".into(),
            Some(json!({})),
        )
        .unwrap();
    gateway
        .tool("set_hide_screen", json!({"enabled":true}))
        .unwrap();
    let reloaded = Phase6::new(studio.clone(), dir.path().into());
    assert_eq!(
        reloaded.request("session_state", json!({})).unwrap()["screen_hidden"],
        true
    );
    let boot = studio.bootstrap().unwrap();
    assert!(
        !boot
            .scenes
            .iter()
            .flat_map(|s| &s.items)
            .find(|i| i.source.name == "Privacy fixture")
            .unwrap()
            .transform
            .visible
    );
    gateway
        .tool("set_hide_screen", json!({"enabled":false}))
        .unwrap();
    assert!(
        studio
            .bootstrap()
            .unwrap()
            .scenes
            .iter()
            .flat_map(|s| &s.items)
            .find(|i| i.source.name == "Privacy fixture")
            .unwrap()
            .transform
            .visible
    );
    gateway.tool("set_takeover", json!({"kind":"brb"})).unwrap();
    assert!(studio
        .bootstrap()
        .unwrap()
        .scenes
        .iter()
        .all(|s| s
            .items
            .iter()
            .any(|i| i.source.name.ends_with("background") && i.transform.visible)));
    gateway
        .request(
            "countdown_set",
            json!({"title":"Starting","duration_s":60,"active":true}),
        )
        .unwrap();
    let state = gateway.request("session_state", json!({})).unwrap();
    assert!(state["countdown"]["remaining_s"].as_f64().unwrap() <= 60.);
    let reloaded = Phase6::new(studio.clone(), dir.path().into());
    let restored = reloaded.request("session_state", json!({})).unwrap();
    assert_eq!(restored["takeover"]["kind"], "brb");
    assert!(restored["countdown"]["remaining_s"].as_f64().unwrap() > 55.);
    let audio = dir.path().join("pad.wav");
    std::fs::write(&audio, "fixture audio").unwrap();
    gateway
        .request(
            "sound_add",
            json!({"name":"Cue","path":audio,"volume_db":-3,"mode":"play_stop","hotkey":1}),
        )
        .unwrap();
    let pad = gateway.request("sound_list", json!({})).unwrap()[0].clone();
    assert!(gateway
        .request(
            "sound_add",
            json!({"name":"Duplicate","path":audio,"volume_db":0,"mode":"loop","hotkey":1})
        )
        .is_err());
    gateway.tool("play_sound", json!({"id":pad["id"]})).unwrap();
    assert_eq!(
        gateway.request("sound_list", json!({})).unwrap()[0]["playing"],
        true
    );
    gateway.tool("stop_sounds", json!({})).unwrap();
    assert_eq!(
        gateway.request("sound_list", json!({})).unwrap()[0]["playing"],
        false
    );
    gateway
        .request("sound_update", json!({"id":pad["id"],"volume_db":-6}))
        .unwrap();
    let restored = Phase6::new(studio.clone(), dir.path().into());
    assert_eq!(
        restored.request("sound_list", json!({})).unwrap()[0]["volume_db"],
        -6.
    );
    assert!(gateway
        .request(
            "takeover_set",
            json!({"kind":"custom","media_path":"../../private.png"})
        )
        .is_err());
    assert!(gateway
        .request(
            "replay_config",
            json!({"enabled":true,"default_seconds":20})
        )
        .is_err());
    assert!(gateway.request("save_clip", json!({})).is_err());
    studio.shutdown().unwrap();
}
#[test]
fn watchdog_gateway_lifecycle_and_fix() {
    let (_dir, studio, gateway) = fixture();
    let signals = |now| json!({"session_id":"test","now_s":now,"session_elapsed_s":now,"recording":true,"mic_muted":true});
    gateway
        .request("watchdog_eval", json!({"signals":signals(6)}))
        .unwrap();
    assert_eq!(
        gateway.tool("watchdog_status", json!({})).unwrap()["alerts"][0]["id"],
        "mic_muted"
    );
    gateway
        .tool(
            "handle_watchdog_alert",
            json!({"id":"mic_muted","action":"snooze_10m"}),
        )
        .unwrap();
    gateway
        .request("watchdog_eval", json!({"signals":signals(607)}))
        .unwrap();
    assert_eq!(
        gateway.request("watchdog_state", json!({})).unwrap()["alerts"][0]["status"],
        "active"
    );
    gateway
        .tool(
            "handle_watchdog_alert",
            json!({"id":"mic_muted","action":"fix"}),
        )
        .unwrap();
    assert!(studio
        .bootstrap()
        .unwrap()
        .sources
        .iter()
        .filter(|s| s.kind == obs_bridge::SourceKind::AudioInput)
        .all(|s| !s.audio.muted));
    assert!(gateway
        .request("watchdog_handle", json!({"id":"missing","action":"fix"}))
        .is_err());
    gateway.request("watchdog_eval", json!({"signals":{"session_id":"test","now_s":608,"session_elapsed_s":608,"recording":true,"mic_muted":false}})).unwrap();
    assert!(
        gateway.request("watchdog_state", json!({})).unwrap()["alerts"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    studio.shutdown().unwrap();
}
#[test]
fn recording_clock_markers_stay_responsive_during_monitor_polling() {
    let (_dir, studio, gateway) = fixture();
    gateway.tool("obs_start_recording", json!({})).unwrap();
    let monitor = gateway.start_production_monitor();
    let workers = (0..3)
        .map(|worker| {
            let gateway = gateway.clone();
            std::thread::spawn(move || {
                for index in 0..5 {
                    let marker = gateway
                        .request("marker_add", json!({"title":format!("{worker}:{index}")}))
                        .unwrap();
                    assert!(marker["timestamp_s"].as_f64().unwrap() >= 0.);
                    assert!(marker["source"].as_str().unwrap().ends_with(".mkv"));
                    gateway.request("session_state", json!({})).unwrap();
                }
            })
        })
        .collect::<Vec<_>>();
    for worker in workers {
        worker.join().unwrap();
    }
    drop(monitor);
    assert_eq!(
        gateway
            .request("marker_list", json!({}))
            .unwrap()
            .as_array()
            .unwrap()
            .len(),
        15
    );
    gateway.tool("obs_stop_recording", json!({})).unwrap();
    studio.shutdown().unwrap();
}
#[test]
fn watchdog_reconnect_never_starts_an_inactive_enabled_destination() {
    let (_dir, studio, gateway) = fixture();
    gateway.request("destination_save",json!({"name":"Inactive fixture","server_url":"rtmp://127.0.0.1:9/live","stream_key":"fixture-only","enabled":true})).unwrap();
    gateway.request("watchdog_eval",json!({"signals":{"session_id":"stream-test","now_s":10,"session_elapsed_s":10,"streaming":true,"destination_unhealthy":true}})).unwrap();
    let error = gateway
        .tool(
            "handle_watchdog_alert",
            json!({"id":"destination_down","action":"fix"}),
        )
        .unwrap_err();
    assert_eq!(error, "No active destinations to reconnect");
    assert!(
        gateway.request("destinations", json!({})).unwrap()["active"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    studio.shutdown().unwrap();
}
#[test]
fn installer_merges_each_target_preserves_unrelated_values_and_keeps_three_backups() {
    let base = harness().join("target");
    std::fs::create_dir_all(&base).unwrap();
    let dir = tempfile::tempdir_in(&base).unwrap();
    let bin = dir.path().join("logiccut-mcp.exe");
    std::fs::write(&bin, "inert fixture, never executed").unwrap();
    for target in ["claude_desktop", "cursor", "codex", "vscode"] {
        let path = dir.path().join(if target == "codex" {
            "config.toml".into()
        } else {
            format!("{target}.json")
        });
        let original = if target == "codex" {
            "model = \"existing\"\n[mcp_servers.other]\ncommand = \"keep\"\n"
        } else if target == "vscode" {
            r#"{"inputs":[{"id":"keep"}],"servers":{"other":{"command":"keep"}}}"#
        } else {
            r#"{"other_setting":true,"mcpServers":{"other":{"command":"keep"}}}"#
        };
        std::fs::write(&path, original).unwrap();
        for _ in 0..5 {
            agent_config::install(target, &bin, Some(path.clone())).unwrap();
        }
        let saved = std::fs::read_to_string(&path).unwrap();
        assert!(saved.contains("keep"));
        assert!(saved.contains("logiccut-studio"));
        if target != "codex" {
            let value: Value = serde_json::from_str(&saved).unwrap();
            let key = if target == "vscode" {
                "servers"
            } else {
                "mcpServers"
            };
            assert_eq!(value[key]["other"]["command"], "keep");
            assert_eq!(value[key]["logiccut-studio"]["args"][0], "--studio-root");
        } else {
            assert_eq!(
                saved.parse::<toml_edit::DocumentMut>().unwrap()["model"].as_str(),
                Some("existing")
            );
        }
        let prefix = format!("{}.logiccut-", path.file_name().unwrap().to_string_lossy());
        let backups = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .filter(|p| {
                p.file_name().to_string_lossy().starts_with(&prefix)
                    && p.path().extension().is_some_and(|e| e == "bak")
            })
            .count();
        assert_eq!(backups, 3);
        let invalid = if target == "codex" {
            "# preserve this comment\nmodel = \"existing\"\n"
        } else {
            "{ // keep comment\n}"
        };
        std::fs::write(&path, invalid).unwrap();
        assert!(agent_config::install(target, &bin, Some(path.clone())).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), invalid);
    }
    assert!(agent_config::plan("unknown", &bin).is_err());
    assert!(security::validate_paths(
        &json!({"override_path":dir.path().join("../../outside.json")}),
        &harness()
    )
    .is_err());
}
