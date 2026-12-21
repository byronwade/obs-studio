use obs_bridge::*;
use serde_json::{json, Value};
fn studio() -> ObsController<MockBackend> {
    let mut c = ObsController::new(MockBackend::default());
    c.create_scene("Main").unwrap();
    c.create_scene("Preview").unwrap();
    c
}
fn source(c: &mut ObsController<MockBackend>) -> SceneItem {
    let id = c.list_scenes()[0].id.clone();
    c.add_source(
        &id,
        "Camera",
        SourceKind::DroidCam,
        json!({"plugin_unknown":{"keep":true},"enable_aduio":false}),
    )
    .unwrap()
}
#[test]
fn byron_home_plugins_and_collection_are_read_only_and_lossless() {
    let paths = libobs_sys::ObsRuntimePaths::discover().unwrap();
    for name in [
        "droidcam-obs",
        "obs-multi-rtmp",
        "enc-amf",
        "win-dshow",
        "win-wasapi",
        "obs-filters",
        "obs-transitions",
        "obs-x264",
    ] {
        let p = paths
            .plugins
            .iter()
            .find(|p| p.name == name)
            .unwrap_or_else(|| panic!("Missing {name}"));
        assert!(p.dll_path.is_file());
        assert!(p.data_path.is_dir(), "{}", p.data_path.display());
    }
    assert!(paths.plugins.iter().filter(|p| p.origin == "core").count() >= 27);
    let path = std::path::PathBuf::from(std::env::var_os("APPDATA").unwrap())
        .join("obs-studio/basic/scenes/Leaks_and_Logic.json");
    let before = std::fs::read(&path).unwrap();
    let raw: Value = serde_json::from_slice(&before).unwrap();
    let mut c = studio();
    c.import_scene_collection(json!(path)).unwrap();
    assert_eq!(c.export_scene_collection(), raw);
    let droid = raw["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "droidcam_obs")
        .unwrap();
    for key in [
        "wifi_ip",
        "cur_dev_ip",
        "enable_aduio",
        "device_list",
        "resolution",
        "video_format",
        "activated",
        "sync_av",
    ] {
        assert!(
            droid["settings"].get(key).is_some(),
            "Missing real DroidCam key {key}"
        );
    }
    assert!(c
        .list_scenes()
        .iter()
        .flat_map(|s| &s.items)
        .any(|i| i.source.name == "iPhone Main (DroidCam)"));
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "Live collection was modified"
    );
    let p = c.list_profiles();
    assert!(p["profiles"].get("Leaks and Logic").is_some());
    assert!(p["profiles"].get("Untitled").is_some());
}
#[test]
fn extra_packaged_flat_and_user_style_plugin_discovery() {
    let dir = tempfile::tempdir_in(concat!(env!("CARGO_MANIFEST_DIR"), "/../../target")).unwrap();
    for name in [
        "custom/bin/64bit/a.dll",
        "custom/bin/64bit/b.DLL",
        "flat.dll",
    ] {
        let p = dir.path().join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, []).unwrap();
    }
    let paths = libobs_sys::ObsRuntimePaths::discover_with_extra(&[
        dir.path().into(),
        dir.path().join("custom"),
    ])
    .unwrap();
    let extra = paths
        .plugins
        .iter()
        .filter(|p| p.origin == "extra")
        .collect::<Vec<_>>();
    assert_eq!(extra.len(), 3);
    assert!(extra.iter().any(|p| p.name == "b"));
}
#[test]
fn optional_symbols_are_bound_without_starting_obs() {
    let lib = libobs_sys::ObsLibrary::load_default().unwrap();
    let a = &lib.optional;
    assert!(a.obs_load_all_modules2.is_some());
    assert!(a.obs_enum_source_types.is_some());
    assert!(a.obs_enum_input_types.is_some());
    assert!(a.obs_enum_filter_types.is_some());
    assert!(a.obs_enum_transition_types.is_some());
    assert!(a.obs_enum_encoder_types.is_some());
    assert!(a.obs_enum_output_types.is_some());
    assert!(a.obs_enum_service_types.is_some());
    assert!(a.obs_get_active_fps.is_some());
    assert!(a.obs_get_total_frames.is_some());
    assert!(a.obs_get_lagged_frames.is_some());
    assert!(a.obs_source_update.is_some());
    assert!(a.obs_source_set_monitoring_type.is_some());
    assert!(a.obs_source_set_sync_offset.is_some());
    assert!(a.obs_source_set_flags.is_some());
    assert!(a.obs_source_filter_remove.is_some());
    assert!(a.obs_source_set_enabled.is_some());
    assert!(a.obs_sceneitem_set_locked.is_some());
    assert!(a.obs_sceneitem_set_order_position.is_some());
    assert!(a.obs_sceneitem_set_alignment.is_some());
    assert!(a.obs_set_audio_monitoring_device.is_some());
    assert!(!unsafe { (lib.obs_initialized)() });
}
#[test]
fn droidcam_update_preserves_unknown_settings_and_maps_plugin_audio_typo() {
    let mut c = studio();
    source(&mut c);
    let config = DroidCamConfig {
        wifi_ip: Some("192.168.1.20".into()),
        wifi_port: Some(4747),
        enable_audio: true,
        extra_settings: json!({"device_list":["phone"],"plugin_extra":42}),
        ..Default::default()
    };
    let item = c
        .configure_droidcam("Main", "Camera", config.clone())
        .unwrap();
    assert_eq!(item.source.settings["enable_aduio"], true);
    assert_eq!(item.source.settings["cur_dev_ip"], "192.168.1.20");
    assert_eq!(item.source.settings["plugin_unknown"]["keep"], true);
    assert_eq!(item.source.settings["plugin_extra"], 42);
    c.configure_droidcam("Main", "Second phone", config)
        .unwrap();
    assert_eq!(c.list_scenes()[0].items.len(), 2);
}
#[test]
fn preview_and_program_are_independent_until_transition() {
    let mut c = studio();
    assert!(c.set_preview_scene("Preview").is_err());
    c.set_studio_mode(true).unwrap();
    c.set_preview_scene("Preview").unwrap();
    assert_eq!(c.list_transitions()["program"], "Main");
    c.set_transition("swipe_transition", 450, json!({"direction":"left"}))
        .unwrap();
    c.transition_to_program().unwrap();
    assert_eq!(c.list_transitions()["program"], "Preview");
    assert_eq!(c.list_transitions()["preview"], "Main");
    assert!(c.set_transition("unknown", 300, json!({})).is_err());
}
#[test]
fn all_stream_protocols_redact_secrets_and_enforce_output_states() {
    for (protocol, url) in [
        ("rtmp", "rtmps://example.invalid/live"),
        ("whip", "https://example.invalid/whip"),
        ("srt", "srt://example.invalid:9000"),
    ] {
        let mut c = studio();
        let config:StreamConfig=serde_json::from_value(json!({"service":"Custom","protocol":protocol,"server_url":url,"stream_key":"NEVER-EXPOSE-THIS-KEY"})).unwrap();
        assert!(!format!("{config:?}").contains("NEVER-EXPOSE"));
        assert_eq!(json!(config)["stream_key"], "***");
        assert!(c.start_stream().is_err());
        let status = c.configure_stream(config.clone()).unwrap();
        assert_eq!(status["config"]["stream_key"], "***");
        c.start_stream().unwrap();
        assert!(c.configure_stream(config).is_err());
        assert_eq!(c.get_stats().unwrap().active_outputs, vec!["stream"]);
        c.stop_stream().unwrap();
        assert!(c.stop_stream().is_err());
        assert!(!format!("{:?}", c.backend()).contains("NEVER-EXPOSE"));
    }
}
#[test]
fn virtual_camera_replay_and_hotkey_state_machine() {
    let mut c = studio();
    assert!(c.save_replay(None).is_err());
    c.configure_replay_buffer(30, 512).unwrap();
    c.start_replay_buffer().unwrap();
    assert_eq!(c.save_replay(None).unwrap()["saved"], false);
    assert!(c.configure_replay_buffer(20, 100).is_err());
    c.start_virtual_cam().unwrap();
    assert_eq!(c.get_stats().unwrap().active_outputs.len(), 2);
    assert!(c.configure_video(VideoConfig::default()).is_err());
    c.set_hotkey("stop_virtual_cam", vec!["Ctrl+F9".into()])
        .unwrap();
    c.trigger_hotkey("stop_virtual_cam").unwrap();
    c.stop_replay_buffer().unwrap();
    assert!(c.trigger_hotkey("unbound").is_err());
    assert!(c.set_hotkey("unknown", vec![]).is_err());
    assert!(c.configure_replay_buffer(0, 100).is_err());
}
#[test]
fn source_settings_item_filter_audio_and_group_roundtrip() {
    let mut c = studio();
    source(&mut c);
    c.update_source_settings("Main", "Camera", json!({"plugin_unknown":{"new":2}}), false)
        .unwrap();
    let item = c
        .set_scene_item_state(
            "Main",
            "Camera",
            SceneItemState {
                locked: Some(true),
                visible: Some(false),
                alignment: Some(5),
                crop: Some(Crop {
                    left: 1,
                    right: 2,
                    top: 3,
                    bottom: 4,
                }),
                ..Default::default()
            },
        )
        .unwrap();
    assert!(!item.transform.visible);
    for kind in FILTERS {
        c.manage_filter(
            "Main",
            "Camera",
            FilterAction::Add,
            kind,
            Some(kind.to_string()),
            Some(true),
            Some(json!({"plugin_path":"C:/VST/plugin.dll","unknown":42})),
        )
        .unwrap();
    }
    c.manage_filter(
        "Main",
        "Camera",
        FilterAction::Toggle,
        FILTERS[0],
        None,
        Some(false),
        None,
    )
    .unwrap();
    c.manage_filter(
        "Main",
        "Camera",
        FilterAction::Update,
        FILTERS[1],
        None,
        None,
        Some(json!({"ratio":4})),
    )
    .unwrap();
    c.manage_filter(
        "Main",
        "Camera",
        FilterAction::Remove,
        FILTERS[2],
        None,
        None,
        None,
    )
    .unwrap();
    c.set_audio_mixer(
        "Camera",
        AudioMixerPatch {
            gain_db: Some(-6.0),
            muted: Some(true),
            mono: Some(true),
            sync_offset_ms: Some(120),
            monitoring: Some(Monitoring::MonitorAndOutput),
            monitoring_device: Some("default".into()),
            tracks: Some(vec![1, 3, 6]),
        },
    )
    .unwrap();
    let raw = c.export_scene_collection();
    let s = raw["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "Camera")
        .unwrap();
    assert_eq!(s["filters"][0]["enabled"], false);
    assert_eq!(s["mixers"], 37);
    assert_eq!(s["monitoring_type"], 2);
    assert_eq!(s["sync"], 120000000);
    let group = c
        .create_group("Main", "Camera group", vec!["Camera".into()])
        .unwrap();
    assert_eq!(group["settings"]["items"][0]["name"], "Camera");
    let export = c.export_scene_collection();
    let mut imported = studio();
    imported.import_scene_collection(export.clone()).unwrap();
    assert_eq!(imported.export_scene_collection(), export);
}
#[test]
fn imports_preserve_unknown_groups_audio_filters_transitions_and_scene_order() {
    let mut c = studio();
    let raw = json!({"name":"Plugin fixture","unknown":{"future":true},"current_scene":"B","current_program_scene":"A","scene_order":[{"name":"B","plugin":2},{"name":"A"}],"sources":[{"name":"Camera","id":"droidcam_obs","settings":{"enable_aduio":true,"opaque":[1,2]},"filters":[{"name":"VST","id":"vst_filter","enabled":false,"settings":{"plugin_path":"C:/vst.dll","blob":"opaque"}}],"sync":123456789,"volume":0.42,"monitoring_type":2,"flags":37},{"name":"A","id":"scene","settings":{"items":[{"name":"Camera","visible":true,"locked":true,"unknown":"keep"}]}},{"name":"B","id":"scene","settings":{"items":[{"name":"A","visible":true}]}}],"groups":[{"name":"Unused Group","id":"group","settings":{"items":[]},"future":42}],"transitions":[{"name":"Custom Stinger","id":"obs_stinger_transition","settings":{"path":"C:/clip.mov","future":true}}],"AuxAudioDevice1":{"name":"Shure MV7+","id":"wasapi_input_capture","settings":{"device_id":"opaque"},"mixers":63,"monitoring_type":1}});
    c.import_scene_collection(raw.clone()).unwrap();
    assert_eq!(c.list_scenes()[0].name, "B");
    assert_eq!(c.export_scene_collection(), raw);
    c.update_source_settings("A", "Camera", json!({"wifi_ip":"192.168.1.9"}), false)
        .unwrap();
    let updated = c.export_scene_collection();
    assert_eq!(updated["unknown"], raw["unknown"]);
    assert_eq!(updated["groups"], raw["groups"]);
    assert_eq!(
        updated["sources"][0]["filters"],
        raw["sources"][0]["filters"]
    );
    assert_eq!(updated["sources"][0]["settings"]["opaque"], json!([1, 2]));
    assert_eq!(updated["sources"][0]["settings"]["wifi_ip"], "192.168.1.9");
    let before = c.export_scene_collection();
    assert!(c.import_scene_collection(json!({"sources":[]})).is_err());
    assert_eq!(c.export_scene_collection(), before);
}
#[test]
fn fractional_video_encoder_choices_and_memory_profiles() {
    let mut c = studio();
    c.set_profile("A").unwrap();
    let v = VideoConfig {
        fps_num: 30000,
        fps_den: 1001,
        color_format: "P010".into(),
        color_space: "2100_pq".into(),
        ..Default::default()
    };
    c.configure_video(v).unwrap();
    for id in &ENCODERS[..4] {
        for container in ["mkv", "mp4", "hybrid_mp4", "mov"] {
            let config = EncoderConfig {
                encoder_id: (*id).into(),
                container: container.into(),
                ..Default::default()
            };
            c.configure_encoder(config).unwrap();
        }
    }
    assert_eq!(
        c.list_profiles()["profiles"]["A"]["video"]["fps_num"],
        30000
    );
    let invalid = VideoConfig {
        fps_den: 0,
        ..Default::default()
    };
    assert!(c.configure_video(invalid).is_err());
}

#[test]
fn nested_scenes_groups_and_global_audio_remain_editable_after_import() {
    let mut c = studio();
    source(&mut c);
    c.add_nested_scene("Preview", "Main").unwrap();
    assert!(c.add_nested_scene("Main", "Preview").is_err());
    let raw = c.export_scene_collection();
    assert_eq!(
        raw["sources"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["name"] == "Main")
            .count(),
        1
    );
    c.create_group("Main", "Outer", vec!["Camera".into()])
        .unwrap();
    c.update_source_settings("Main", "Camera", json!({"inside_group":true}), false)
        .unwrap();
    c.set_scene_item_state(
        "Main",
        "Camera",
        SceneItemState {
            visible: Some(false),
            locked: Some(true),
            ..Default::default()
        },
    )
    .unwrap();
    let raw = c.export_scene_collection();
    assert_eq!(raw["groups"][0]["settings"]["items"][0]["visible"], false);
    assert_eq!(
        c.list_scenes()[0].items[0].children[0].source.settings["inside_group"],
        true
    );
    let mut imported = studio();
    imported.import_scene_collection(raw.clone()).unwrap();
    imported
        .update_source_settings("Main", "Camera", json!({"after_import":42}), false)
        .unwrap();
    imported
        .set_scene_item_state(
            "Main",
            "Camera",
            SceneItemState {
                visible: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(
        imported.export_scene_collection()["groups"][0]["settings"]["items"][0]["visible"],
        true
    );
    let mut fixture = imported.export_scene_collection();
    fixture["AuxAudioDevice1"] = json!({"name":"Shure MV7+","id":"wasapi_input_capture","settings":{"device_id":"keep"},"flags":37,"sync":123456789,"volume":0.42,"monitoring_type":2,"mixers":63});
    imported.import_scene_collection(fixture.clone()).unwrap();
    imported
        .set_audio_mixer(
            "Shure MV7+",
            AudioMixerPatch {
                muted: Some(true),
                mono: Some(true),
                ..Default::default()
            },
        )
        .unwrap();
    let after = imported.export_scene_collection();
    assert_eq!(after["AuxAudioDevice1"]["flags"], 39);
    assert_eq!(after["AuxAudioDevice1"]["sync"], 123456789);
    assert_eq!(
        after["AuxAudioDevice1"]["volume"],
        fixture["AuxAudioDevice1"]["volume"]
    );
    assert_eq!(after["AuxAudioDevice1"]["monitoring_type"], 2);
}

#[test]
fn droidcam_uses_the_real_plugin_port_device_and_format_contract() {
    let mut c = studio();
    let item = c
        .configure_droidcam(
            "Main",
            "Phone",
            DroidCamConfig {
                wifi_ip: Some("192.168.1.20".into()),
                wifi_port: Some(4748),
                video_format: Some(json!("HEVC")),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(item.source.settings["app_port"], 4748);
    assert_eq!(item.source.settings["cur_dev_type"], 1);
    assert_eq!(item.source.settings["device_list"], "dev_id_wifi");
    assert_eq!(item.source.settings["cur_dev_id"], "dev_id_wifi");
    assert_eq!(item.source.settings["video_format"], 2);
    let item = c
        .configure_droidcam(
            "Main",
            "Phone",
            DroidCamConfig {
                usb_device: Some("ios:phone-serial".into()),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(item.source.settings["cur_dev_type"], 3);
    assert_eq!(item.source.settings["cur_dev_id"], "phone-serial");
    assert_eq!(item.source.settings["app_port"], 4748);
    assert!(c
        .configure_droidcam(
            "Main",
            "Bad",
            DroidCamConfig {
                wifi_ip: Some("4k".into()),
                ..Default::default()
            }
        )
        .is_err());
}

#[test]
fn stream_secret_is_redacted_even_when_repeated_inside_the_endpoint() {
    let config:StreamConfig=serde_json::from_value(json!({"service":"Custom","protocol":"srt","server_url":"srt://example.invalid:9000?passphrase=repeat-secret","stream_key":"repeat-secret"})).unwrap();
    for output in [
        format!("{config:?}"),
        format!("{config}"),
        serde_json::to_string(&config).unwrap(),
    ] {
        assert!(!output.contains("repeat-secret"));
        assert!(output.contains("***"));
    }
}

#[test]
fn imported_uuids_are_preserved_when_adding_nested_scene_references() {
    let mut c = studio();
    let main_id = c.list_scenes()[0].id.clone();
    source(&mut c);
    let export = c.export_scene_collection();
    let main_uuid = export["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "Main")
        .unwrap()["uuid"]
        .clone();
    c.import_scene_collection(export).unwrap();
    let scene = c.create_scene("After import").unwrap();
    assert_ne!(scene.id, main_id);
    c.add_nested_scene("After import", "Main").unwrap();
    let export = c.export_scene_collection();
    let parent = export["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "After import")
        .unwrap();
    assert_eq!(parent["settings"]["items"][0]["source_uuid"], main_uuid);
}
