use obs_bridge::*;
use serde_json::json;

fn studio() -> ObsController<MockBackend> {
    ObsController::new(MockBackend::default())
}
fn config(dir: &tempfile::TempDir) -> RecordingConfig {
    assert!(dir
        .path()
        .to_string_lossy()
        .get(..3)
        .unwrap()
        .eq_ignore_ascii_case("C:\\"));
    RecordingConfig {
        output_path: dir.path().join("episode.mkv"),
        container: RecordingContainer::Mkv,
        encoder: VideoEncoder::X264,
        audio_tracks: (1..=6).collect(),
        fps: 30,
        resolution: [1920, 1080],
    }
}
#[test]
fn scene_and_source_inventory_covers_every_kind() {
    let mut c = studio();
    let scene = c.create_scene("Main").unwrap();
    for (n, kind) in [
        SourceKind::CameraDshow,
        SourceKind::DroidCam,
        SourceKind::DisplayCapture,
        SourceKind::WindowCapture,
        SourceKind::Browser,
        SourceKind::Media,
        SourceKind::Image,
        SourceKind::Color,
        SourceKind::Text,
        SourceKind::AudioInput,
        SourceKind::AudioOutput,
        SourceKind::Custom("custom_input".into()),
    ]
    .into_iter()
    .enumerate()
    {
        let item = c
            .add_source(
                &scene.id,
                &format!("Source {n}"),
                kind.clone(),
                json!({"device":"fixture"}),
            )
            .unwrap();
        assert_eq!(item.source.kind, kind);
        assert_eq!(item.source.settings["device"], "fixture");
        assert!(!item.source.kind.obs_id().is_empty());
    }
    assert_eq!(c.list_scenes()[0].items.len(), 12);
    assert_eq!(c.backend().scenes[&scene.id].items.len(), 12);
    assert!(c.create_scene("Main").is_err());
    assert!(c.create_scene(" ").is_err());
    assert!(c
        .add_source("missing", "x", SourceKind::Color, json!({}))
        .is_err());
    assert!(c
        .add_source(&scene.id, "Source 0", SourceKind::Color, json!({}))
        .is_err());
    assert!(c
        .add_source(&scene.id, "bad", SourceKind::Color, json!([]))
        .is_err());
}
#[test]
fn transforms_cover_all_fields_and_reject_invalid_values() {
    let mut c = studio();
    let scene = c.create_scene("Main").unwrap();
    let item = c
        .add_source(&scene.id, "Camera", SourceKind::CameraDshow, json!({}))
        .unwrap();
    let t = TransformSpec {
        pos: [125., 42.],
        scale: [0.5, -0.5],
        rot: 15.,
        crop: Crop {
            left: 1,
            top: 2,
            right: 3,
            bottom: 4,
        },
        bounds: [640., 360.],
        bounds_type: BoundsType::ScaleInner,
        visible: false,
        order: 0,
    };
    assert_eq!(c.set_transform(&item.id, t.clone()).unwrap().transform, t);
    assert_eq!(c.backend().scenes[&scene.id].items[0].transform, t);
    for bad in [
        TransformSpec {
            scale: [0., 1.],
            ..t.clone()
        },
        TransformSpec {
            rot: f32::NAN,
            ..t.clone()
        },
        TransformSpec {
            order: -1,
            ..t.clone()
        },
        TransformSpec {
            bounds: [-1., 20.],
            ..t.clone()
        },
    ] {
        assert!(c.set_transform(&item.id, bad).is_err());
    }
    assert!(c.set_transform("missing", t).is_err());
}
#[test]
fn filters_cover_every_mapping_and_settings() {
    let mut c = studio();
    let scene = c.create_scene("Main").unwrap();
    let item = c
        .add_source(&scene.id, "Camera", SourceKind::CameraDshow, json!({}))
        .unwrap();
    for (n, kind) in [
        FilterKind::Lut,
        FilterKind::ColorCorrection,
        FilterKind::ChromaKey,
        FilterKind::NoiseSuppress,
        FilterKind::Compressor,
        FilterKind::CropPad,
        FilterKind::Custom("rvm_filter".into()),
    ]
    .into_iter()
    .enumerate()
    {
        let f = FilterSpec {
            name: format!("Filter {n}"),
            kind,
            settings: json!({"amount":0.7}),
        };
        assert!(!f.kind.obs_id().is_empty());
        c.add_filter(&item.source.id, f).unwrap();
    }
    assert_eq!(c.list_scenes()[0].items[0].source.filters.len(), 7);
    assert_eq!(
        c.backend().scenes[&scene.id].items[0].source.filters[0].settings["amount"],
        0.7
    );
    assert!(c
        .add_filter(
            &item.source.id,
            FilterSpec {
                name: "Filter 0".into(),
                kind: FilterKind::Lut,
                settings: json!({})
            }
        )
        .is_err());
}
#[test]
fn all_six_track_masks_and_audio_validation() {
    for mask in 0..64u32 {
        let tracks = (1..=6u8)
            .filter(|i| mask & (1 << (i - 1)) != 0)
            .collect::<Vec<_>>();
        assert_eq!(tracks_to_mask(&tracks).unwrap(), mask);
    }
    for bad in [vec![0], vec![7], vec![1, 1], vec![255]] {
        assert!(tracks_to_mask(&bad).is_err());
    }
    let mut c = studio();
    let scene = c.create_scene("Main").unwrap();
    let item = c
        .add_source(&scene.id, "Mic", SourceKind::AudioInput, json!({}))
        .unwrap();
    let audio = AudioTrackConfig {
        tracks: vec![1, 2, 3, 4, 5, 6],
        volume_db: -6.,
        muted: true,
        sync_offset_ms: 125,
    };
    c.set_audio_tracks(&item.source.id, audio.clone()).unwrap();
    assert_eq!(c.backend().scenes[&scene.id].items[0].source.audio, audio);
    assert!((audio.linear_volume() - 0.5011872).abs() < 0.00001);
    for bad in [
        AudioTrackConfig {
            volume_db: f32::NAN,
            ..audio.clone()
        },
        AudioTrackConfig {
            volume_db: 27.,
            ..audio.clone()
        },
        AudioTrackConfig {
            sync_offset_ms: i64::MAX,
            ..audio.clone()
        },
    ] {
        assert!(c.set_audio_tracks(&item.source.id, bad).is_err());
    }
}
#[test]
fn recording_sidecar_contains_complete_schema_valid_session() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = studio();
    let scene = c.create_scene("Main").unwrap();
    let item = c
        .add_source(
            &scene.id,
            "DroidCam",
            SourceKind::DroidCam,
            json!({"port":4747}),
        )
        .unwrap();
    c.add_filter(
        &item.source.id,
        FilterSpec {
            name: "Key".into(),
            kind: FilterKind::ChromaKey,
            settings: json!({"key_color_type":"green"}),
        },
    )
    .unwrap();
    c.set_track_name(2, "Presenter ISO").unwrap();
    let cfg = config(&dir);
    let start = c.start_recording(cfg.clone()).unwrap();
    assert!(start.active);
    assert!(c.start_recording(cfg.clone()).is_err());
    c.add_marker("Good take").unwrap();
    let stop = c.stop_recording().unwrap();
    assert!(!stop.active);
    assert!(stop.stopped_utc.unwrap() >= start.started_utc);
    assert_eq!(
        c.recording_status().unwrap().manifest_path,
        stop.manifest_path
    );
    let raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(stop.manifest_path.unwrap()).unwrap()).unwrap();
    let schema = serde_json::to_value(schemars::schema_for!(StudioManifest)).unwrap();
    jsonschema::validator_for(&schema)
        .unwrap()
        .validate(&raw)
        .unwrap();
    let manifest: StudioManifest = serde_json::from_value(raw).unwrap();
    assert_eq!(manifest.format_version, "1.0");
    assert_eq!(manifest.backend, "mock");
    assert_eq!(manifest.recording.audio_tracks, vec![1, 2, 3, 4, 5, 6]);
    assert_eq!(manifest.track_names[&2], "Presenter ISO");
    assert_eq!(manifest.markers[0].label, "Good take");
    assert!(manifest.markers[0].offset_ms <= manifest.duration_ms);
    assert_eq!(manifest.scenes.len(), 1);
    assert_eq!(manifest.sources[0].filters.len(), 1);
    assert!(
        !cfg.output_path.exists(),
        "mock never pretends to write media"
    );
    assert!(c.stop_recording().is_err());
    assert!(c.add_marker("Late").is_err());
    assert!(
        c.start_recording(cfg).is_err(),
        "cannot overwrite an existing sidecar"
    );
}
#[test]
fn sidecar_failure_can_be_retried_without_stopping_twice() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = studio();
    c.create_scene("Main").unwrap();
    let cfg = config(&dir);
    c.start_recording(cfg.clone()).unwrap();
    std::fs::write(cfg.manifest_path(), "existing data").unwrap();
    assert!(c.stop_recording().is_err());
    assert!(!c.recording_status().unwrap().active);
    assert_eq!(
        std::fs::read_to_string(cfg.manifest_path()).unwrap(),
        "existing data"
    );
    assert!(c.start_recording(config(&dir)).is_err());
    std::fs::remove_file(cfg.manifest_path()).unwrap();
    assert!(c.stop_recording().unwrap().manifest_path.unwrap().exists());
    assert_eq!(
        c.backend()
            .operations
            .iter()
            .filter(|&s| s == "stop_recording")
            .count(),
        1
    );
}
#[test]
fn recording_validation_and_path_boundaries() {
    let dir = tempfile::tempdir().unwrap();
    let good = config(&dir);
    good.validate().unwrap();
    for path in [
        "D:/record.mkv",
        "relative.mkv",
        "C:relative.mkv",
        "//server/share/record.mkv",
        "C:/../record.mkv",
        "C:/file:stream.mkv",
        "C:/folder./record.mkv",
        "🌊/clip.mkv",
    ] {
        assert!(
            RecordingConfig {
                output_path: path.into(),
                ..good.clone()
            }
            .validate()
            .is_err(),
            "{path}"
        );
    }
    for bad in [
        RecordingConfig {
            fps: 0,
            ..good.clone()
        },
        RecordingConfig {
            resolution: [1919, 1080],
            ..good.clone()
        },
        RecordingConfig {
            audio_tracks: vec![],
            ..good.clone()
        },
        RecordingConfig {
            container: RecordingContainer::HybridMp4,
            ..good.clone()
        },
    ] {
        assert!(bad.validate().is_err());
    }
    let mut c = studio();
    assert!(c.start_recording(good).is_err());
    assert!(c.stop_recording().is_err());
}
#[test]
fn obs_collection_uses_importable_source_and_scene_shapes() {
    let mut c = studio();
    let scene = c.create_scene("Main").unwrap();
    let item = c
        .add_source(
            &scene.id,
            "Display",
            SourceKind::DisplayCapture,
            json!({"monitor":0}),
        )
        .unwrap();
    c.set_transform(
        &item.id,
        TransformSpec {
            pos: [320., 180.],
            visible: false,
            ..Default::default()
        },
    )
    .unwrap();
    c.set_audio_tracks(
        &item.source.id,
        AudioTrackConfig {
            tracks: vec![1, 6],
            sync_offset_ms: 20,
            ..Default::default()
        },
    )
    .unwrap();
    let collection = c.export_scene_collection();
    assert_eq!(collection["current_scene"], "Main");
    let sources = collection["sources"].as_array().unwrap();
    let source = sources.iter().find(|s| s["name"] == "Display").unwrap();
    assert_eq!(source["id"], "monitor_capture");
    assert_eq!(source["mixers"], 33);
    assert_eq!(source["sync"], 20_000_000);
    let scene = sources.iter().find(|s| s["id"] == "scene").unwrap();
    assert_eq!(scene["settings"]["items"][0]["pos"]["x"], 320.);
    assert_eq!(scene["settings"]["items"][0]["visible"], false);
    assert!(uuid::Uuid::parse_str(source["uuid"].as_str().unwrap()).is_ok());
    assert_eq!(scene["settings"]["items"][0]["source_uuid"], source["uuid"]);
}

#[test]
fn stack_order_stays_consistent_between_backend_models_and_export() {
    let mut c = studio();
    let scene = c.create_scene("Main").unwrap();
    let mut items = vec![];
    for name in ["Backdrop", "Presenter", "Overlay"] {
        items.push(
            c.add_source(&scene.id, name, SourceKind::Color, json!({}))
                .unwrap(),
        );
    }
    assert_eq!(
        items.iter().map(|i| i.transform.order).collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    c.set_transform(
        &items[2].id,
        TransformSpec {
            order: 0,
            ..Default::default()
        },
    )
    .unwrap();
    let scenes = c.list_scenes();
    assert_eq!(
        scenes[0]
            .items
            .iter()
            .map(|i| i.source.name.as_str())
            .collect::<Vec<_>>(),
        vec!["Overlay", "Backdrop", "Presenter"]
    );
    assert_eq!(
        scenes[0]
            .items
            .iter()
            .map(|i| i.transform.order)
            .collect::<Vec<_>>(),
        vec![0, 1, 2]
    );
    assert_eq!(c.backend().scenes[&scene.id].items[0].id, items[2].id);
    let export = c.export_scene_collection();
    let scene = export["sources"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["id"] == "scene")
        .unwrap();
    assert_eq!(scene["settings"]["items"][0]["name"], "Overlay");
}
