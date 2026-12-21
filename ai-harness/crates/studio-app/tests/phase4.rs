use serde_json::json;
use studio_app::{handle_ipc, StudioState};

#[test]
fn offline_session_never_reports_fake_cameras_or_preview_frames() {
    let state = StudioState::mock().unwrap();
    let bootstrap = serde_json::to_value(state.bootstrap().unwrap()).unwrap();
    for key in [
        "obs_live",
        "droidcam_loaded",
        "dshow_loaded",
        "droidcam_source_created",
        "has_non_black_frame",
    ] {
        assert_eq!(bootstrap[key], false, "{key}");
    }
    assert!(bootstrap["preview_url"].is_null());
    assert_eq!(bootstrap["connected_cameras"], json!([]));
    let frame = state.live_preview_frame().unwrap();
    assert_eq!(frame["frames_rendered"], 0);
    for command in [
        "studio_list_cameras",
        "studio_refresh_cameras",
        "studio_select_camera",
        "studio_connect_droidcam",
    ] {
        let result = handle_ipc(
            &state,
            command,
            json!({"deviceId":"invented","name":"Fake camera","wifiIp":"192.168.50.138","wifiPort":4747,"mode":"wifi","activate":true}),
        );
        assert!(
            result.is_err(),
            "{command} must reject offline device access"
        );
    }
    state.shutdown().unwrap();
    assert!(
        state.bootstrap().is_err(),
        "shutdown must join and close the owner thread"
    );
}

#[test]
fn camera_inputs_are_validated_without_touching_devices() {
    let s = StudioState::mock().unwrap();
    assert!(s
        .connect_droidcam("not-an-ip".into(), 4747, "wifi".into(), true, None)
        .unwrap_err()
        .contains("valid phone IP"));
    assert!(s
        .connect_droidcam("192.168.50.138".into(), 0, "wifi".into(), true, None)
        .is_err());
    assert!(s
        .connect_droidcam("192.168.50.138".into(), 4747, "invalid".into(), true, None)
        .unwrap_err()
        .contains("wifi or usb"));
    s.shutdown().unwrap();
}
