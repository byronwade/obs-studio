use super::*;
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_list_plugins(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_list_plugins".into(), json!({}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_list_capabilities(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_list_capabilities".into(), json!({}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_import_scene_collection(
    state: tauri::State<'_, StudioState>,
    json_or_path: Value,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature(
            "obs_import_scene_collection".into(),
            json!({"json_or_path":json_or_path}),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_configure_droidcam(
    state: tauri::State<'_, StudioState>,
    scene: String,
    name: String,
    config: Value,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature(
            "obs_configure_droidcam".into(),
            json!({"scene":scene,"name":name,"config":config}),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_list_transitions(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_list_transitions".into(), json!({}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_set_transition(
    state: tauri::State<'_, StudioState>,
    kind: String,
    duration_ms: u32,
    settings: Option<Value>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature(
            "obs_set_transition".into(),
            json!({"kind":kind,"duration_ms":duration_ms,"settings":settings.unwrap_or(json!({}))}),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_set_studio_mode(
    state: tauri::State<'_, StudioState>,
    enabled: bool,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_set_studio_mode".into(), json!({"enabled":enabled}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_set_preview_scene(
    state: tauri::State<'_, StudioState>,
    name: String,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_set_preview_scene".into(), json!({"name":name}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_transition_to_program(
    state: tauri::State<'_, StudioState>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_transition_to_program".into(), json!({}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_configure_stream(
    state: tauri::State<'_, StudioState>,
    config: Value,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_configure_stream".into(), json!({"config":config}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_start_stream(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_start_stream".into(), json!({}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_stop_stream(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.feature("obs_stop_stream".into(), json!({})))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_start_virtual_cam(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_start_virtual_cam".into(), json!({}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_stop_virtual_cam(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_stop_virtual_cam".into(), json!({}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_configure_replay_buffer(
    state: tauri::State<'_, StudioState>,
    max_seconds: u32,
    max_mb: u32,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature(
            "obs_configure_replay_buffer".into(),
            json!({"max_seconds":max_seconds,"max_mb":max_mb}),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_start_replay_buffer(
    state: tauri::State<'_, StudioState>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_start_replay_buffer".into(), json!({}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_save_replay(
    state: tauri::State<'_, StudioState>,
    output_dir: Option<String>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_save_replay".into(), json!({"output_dir":output_dir}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_stop_replay_buffer(
    state: tauri::State<'_, StudioState>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_stop_replay_buffer".into(), json!({}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_list_profiles(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_list_profiles".into(), json!({}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_set_profile(
    state: tauri::State<'_, StudioState>,
    name: String,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_set_profile".into(), json!({"name":name}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_configure_video(
    state: tauri::State<'_, StudioState>,
    base_width: u32,
    base_height: u32,
    output_width: u32,
    output_height: u32,
    fps_num: u32,
    fps_den: u32,
    color_format: String,
    color_space: String,
    color_range: String,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move||state.feature("obs_configure_video".into(),json!({"base_width":base_width,"base_height":base_height,"output_width":output_width,"output_height":output_height,"fps_num":fps_num,"fps_den":fps_den,"color_format":color_format,"color_space":color_space,"color_range":color_range}))).await.map_err(|e|e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_configure_encoder(
    state: tauri::State<'_, StudioState>,
    encoder_id: String,
    rate_control: String,
    bitrate_kbps: u32,
    cqp: u8,
    preset: String,
    container: String,
    auto_remux: bool,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move||state.feature("obs_configure_encoder".into(),json!({"encoder_id":encoder_id,"rate_control":rate_control,"bitrate_kbps":bitrate_kbps,"cqp":cqp,"preset":preset,"container":container,"auto_remux":auto_remux}))).await.map_err(|e|e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_update_source_settings(
    state: tauri::State<'_, StudioState>,
    scene: String,
    source: String,
    settings_patch: Value,
    refresh_browser: Option<bool>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move||state.feature("obs_update_source_settings".into(),json!({"scene":scene,"source":source,"settings_patch":settings_patch,"refresh_browser":refresh_browser.unwrap_or(false)}))).await.map_err(|e|e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_set_scene_item_state(
    state: tauri::State<'_, StudioState>,
    scene: String,
    source: String,
    visible: Option<bool>,
    locked: Option<bool>,
    order_position: Option<i32>,
    alignment: Option<u32>,
    crop: Option<Value>,
    bounds: Option<[f32; 2]>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move||state.feature("obs_set_scene_item_state".into(),json!({"scene":scene,"source":source,"visible":visible,"locked":locked,"order_position":order_position,"alignment":alignment,"crop":crop,"bounds":bounds}))).await.map_err(|e|e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_create_group(
    state: tauri::State<'_, StudioState>,
    scene: String,
    group_name: String,
    item_names: Vec<String>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature(
            "obs_create_group".into(),
            json!({"scene":scene,"group_name":group_name,"item_names":item_names}),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_manage_filter(
    state: tauri::State<'_, StudioState>,
    scene: String,
    source: String,
    action: String,
    name: String,
    kind: Option<String>,
    enabled: Option<bool>,
    settings: Option<Value>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move||state.feature("obs_manage_filter".into(),json!({"scene":scene,"source":source,"action":action,"name":name,"kind":kind,"enabled":enabled,"settings":settings}))).await.map_err(|e|e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_set_audio_mixer(
    state: tauri::State<'_, StudioState>,
    source: String,
    gain_db: Option<f32>,
    muted: Option<bool>,
    mono: Option<bool>,
    sync_offset_ms: Option<i64>,
    monitoring: Option<String>,
    monitoring_device: Option<String>,
    tracks: Option<Vec<u8>>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move||state.feature("obs_set_audio_mixer".into(),json!({"source":source,"gain_db":gain_db,"muted":muted,"mono":mono,"sync_offset_ms":sync_offset_ms,"monitoring":monitoring,"monitoring_device":monitoring_device,"tracks":tracks}))).await.map_err(|e|e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_list_hotkeys(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_list_hotkeys".into(), json!({}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_set_hotkey(
    state: tauri::State<'_, StudioState>,
    action: String,
    keys: Vec<String>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature(
            "obs_set_hotkey".into(),
            json!({"action":action,"keys":keys}),
        )
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_trigger_hotkey(
    state: tauri::State<'_, StudioState>,
    action: String,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.feature("obs_trigger_hotkey".into(), json!({"action":action}))
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command(rename_all = "snake_case")]
pub async fn studio_get_stats(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.feature("obs_get_stats".into(), json!({})))
        .await
        .map_err(|e| e.to_string())?
}
