use super::*;
#[tauri::command]
pub async fn studio_bootstrap(
    state: tauri::State<'_, StudioState>,
) -> StudioResult<StudioBootstrap> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.bootstrap())
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_list_scenes(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.list_scenes())
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_create_scene(
    state: tauri::State<'_, StudioState>,
    name: String,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.create_scene(name))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_select_scene(
    state: tauri::State<'_, StudioState>,
    name: String,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.select_scene(name))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_add_source(
    state: tauri::State<'_, StudioState>,
    scene: String,
    name: String,
    kind: String,
    settings: Option<Value>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.add_source(scene, name, kind, settings))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_set_transform(
    state: tauri::State<'_, StudioState>,
    scene: String,
    source: String,
    transform: Value,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.set_transform(scene, source, transform))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_add_filter(
    state: tauri::State<'_, StudioState>,
    scene: String,
    source: String,
    name: String,
    kind: String,
    settings: Option<Value>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.add_filter(scene, source, name, kind, settings)
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_set_audio_tracks(
    state: tauri::State<'_, StudioState>,
    source: String,
    tracks: Vec<u8>,
    volume_db: Option<f32>,
    muted: Option<bool>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.set_audio_tracks(source, tracks, volume_db, muted)
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_export_scene_collection(
    state: tauri::State<'_, StudioState>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.export_scene_collection())
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_start_recording(
    state: tauri::State<'_, StudioState>,
    output_path: Option<String>,
    encoder: Option<String>,
    container: Option<String>,
    tracks: Option<Vec<u8>>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        state.start_recording(output_path, encoder, container, tracks)
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_stop_recording(
    state: tauri::State<'_, StudioState>,
    auto_handoff: Option<bool>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.stop_recording(auto_handoff))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_handoff_to_logiccut(
    state: tauri::State<'_, StudioState>,
    command: String,
    payload: Value,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.handoff_to_logiccut(command, payload))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_run_ai_prompt(
    state: tauri::State<'_, StudioState>,
    prompt: String,
) -> StudioResult<PromptResult> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.run_ai_prompt(prompt))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_live_preview_frame(
    state: tauri::State<'_, StudioState>,
) -> StudioResult<Value> {
    let state = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || state.live_preview_frame())
        .await
        .map_err(|e| e.to_string())?
}
