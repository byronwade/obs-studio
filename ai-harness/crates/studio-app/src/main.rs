#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
use studio_app::*;
use tauri::{Emitter, Manager};
fn main() {
    if std::env::args().any(|a| a == "--benchmark-live") {
        match benchmark_live() {
            Ok(report) => {
                println!("{report}");
                if report["passed"] != true {
                    std::process::exit(1);
                }
            }
            Err(error) => {
                println!("{}", serde_json::json!({"passed":false,"error":error}));
                std::process::exit(1);
            }
        }
        return;
    }
    if std::env::args().any(|a| a == "--probe-live") {
        match probe_live() {
            Ok(report) => println!("{}", serde_json::to_string(&report).unwrap()),
            Err(error) => {
                println!("{}", serde_json::json!({"passed":false,"error":error}));
                std::process::exit(1);
            }
        }
        return;
    }
    if std::env::args().any(|a| a == "--ipc-test") {
        run_headless_ipc().expect("headless IPC");
        return;
    }
    // Tauri otherwise sizes its async pool to every logical CPU, and its
    // blocking pool defaults to hundreds of threads. OBS already owns its GPU,
    // capture and audio threads; IPC needs only a small bounded executor.
    let async_runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .max_blocking_threads(6)
        .thread_name("studio-ipc")
        .enable_all()
        .build()
        .expect("studio async runtime");
    tauri::async_runtime::set(async_runtime.handle().clone());
    let state = StudioState::production().expect("initialize studio");
    let phase6 = Phase6::new(
        state.clone(),
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../..")
            .canonicalize()
            .expect("harness root"),
    );
    let _production_monitor = phase6.start_production_monitor();
    if std::env::args().any(|a| a == "--phase6-live") {
        if let Ok(cameras) = state.list_cameras(false) {
            if let Some(camera) = cameras["connected_cameras"].as_array().and_then(|c| {
                c.iter().find(|c| {
                    c["name"]
                        .as_str()
                        .is_some_and(|s| s.to_lowercase().contains("c922"))
                })
            }) {
                let _ = state.select_camera(
                    camera["device_id"].as_str().unwrap_or("").into(),
                    camera["name"].as_str().unwrap_or("").into(),
                );
            }
        }
        if let Ok(mics) = phase6.request("microphones", serde_json::json!({})) {
            if let Some(mic) = mics["microphones"].as_array().and_then(|m| {
                m.iter()
                    .find(|m| m["name"].as_str().is_some_and(|s| s.contains("Shure MV7+")))
            }) {
                let _ = phase6.request("connect_microphone", mic.clone());
            }
        }
    }
    memory::optimize_startup();
    if std::env::args().any(|a| a == "--serve-ui") {
        control_server::serve(phase6).expect("control server");
        return;
    }
    #[cfg(windows)]
    unsafe {
        extern "system" {
            fn FreeConsole() -> i32;
        }
        FreeConsole();
    }
    tauri::Builder::default()
        .manage(state)
        .manage(phase6)
        .setup(|app| {
            if std::env::args().any(|a| a == "--verify-ui") {
                app.get_webview_window("main").unwrap().hide()?;
            }
            let ai_handle = app.handle().clone();
            app.state::<Phase6>()
                .set_ai_progress(std::sync::Arc::new(move |event| {
                    let _ = ai_handle.emit("studio-ai", event);
                }));
            let handle = app.handle().clone();
            app.state::<StudioState>()
                .set_tool_events(move |card| {
                    let _ = handle.emit("studio-tool", card);
                })
                .map_err(std::io::Error::other)?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            studio_phase6,
            studio_window_minimize,
            studio_window_toggle_maximize,
            studio_window_close,
            studio_window_start_dragging,
        ])
        .build(tauri::generate_context!())
        .expect("build LogicCut Studio")
        .run(|app, event| {
            if matches!(event, tauri::RunEvent::Exit) {
                let _ = app.state::<StudioState>().shutdown();
            }
        });
}
