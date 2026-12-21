#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use studio_app::*;
use tauri::{Emitter, Manager};
fn main() {
    if std::env::args().any(|a| a == "--ipc-test") {
        run_headless_ipc().expect("headless IPC");
        return;
    }
    let state = StudioState::production().expect("initialize studio");
    tauri::Builder::default()
        .manage(state)
        .setup(|app| {
            if std::env::args().any(|a| a == "--verify-ui") {
                app.get_webview_window("main").unwrap().hide()?;
            }
            let handle = app.handle().clone();
            app.state::<StudioState>()
                .set_tool_events(move |card| {
                    let _ = handle.emit("studio-tool", card);
                })
                .map_err(std::io::Error::other)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            studio_bootstrap,
            studio_list_scenes,
            studio_create_scene,
            studio_select_scene,
            studio_add_source,
            studio_set_transform,
            studio_add_filter,
            studio_set_audio_tracks,
            studio_export_scene_collection,
            studio_start_recording,
            studio_stop_recording,
            studio_handoff_to_logiccut,
            studio_run_ai_prompt,
            studio_live_preview_frame
        ])
        .run(tauri::generate_context!())
        .expect("run LogicCut Studio");
}
