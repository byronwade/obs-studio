use super::*;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};

const DROID_NAME: &str = "iPhone Main (DroidCam)";
const CONFIG: &str = r"C:\Users\bcw19\AppData\Roaming\obs-studio\basic\scenes\Leaks_and_Logic.json";

#[derive(Clone, Debug, PartialEq)]
struct ProbeTarget {
    source_id: String,
    address: SocketAddr,
}

pub(super) struct DroidcamProbe {
    target: Option<ProbeTarget>,
    last_check: Option<Instant>,
    last_retry: Instant,
}

fn tcp_reachable(address: &SocketAddr) -> bool {
    TcpStream::connect_timeout(address, Duration::from_millis(250)).is_ok()
}

/// Read-only native process inventory: no shell, subprocess, window or process control.
pub(super) fn process_running(name: &str) -> bool {
    #[cfg(windows)]
    unsafe {
        use std::ffi::c_void;
        #[repr(C)]
        struct ProcessEntry {
            size: u32,
            usage: u32,
            pid: u32,
            heap: usize,
            module: u32,
            threads: u32,
            parent: u32,
            priority: i32,
            flags: u32,
            exe: [u16; 260],
        }
        #[link(name = "kernel32")]
        extern "system" {
            fn CreateToolhelp32Snapshot(flags: u32, pid: u32) -> *mut c_void;
            fn Process32FirstW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
            fn Process32NextW(snapshot: *mut c_void, entry: *mut ProcessEntry) -> i32;
            fn CloseHandle(handle: *mut c_void) -> i32;
        }
        struct Snapshot(*mut c_void);
        impl Drop for Snapshot {
            fn drop(&mut self) {
                unsafe {
                    CloseHandle(self.0);
                }
            }
        }
        let raw = CreateToolhelp32Snapshot(2, 0); // TH32CS_SNAPPROCESS
        if raw as isize == -1 {
            return false;
        }
        let snapshot = Snapshot(raw);
        let mut entry: ProcessEntry = std::mem::zeroed();
        entry.size = std::mem::size_of::<ProcessEntry>() as u32;
        let mut valid = Process32FirstW(snapshot.0, &mut entry) != 0;
        while valid {
            let len = entry
                .exe
                .iter()
                .position(|c| *c == 0)
                .unwrap_or(entry.exe.len());
            if String::from_utf16_lossy(&entry.exe[..len]).eq_ignore_ascii_case(name) {
                return true;
            }
            valid = Process32NextW(snapshot.0, &mut entry) != 0;
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = name;
        false
    }
}

pub(super) fn read_camera_defaults() -> Value {
    // Import only camera settings, never write or instantiate the live collection.
    let collection: Value = std::fs::read_to_string(CONFIG)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or(json!({}));
    let sources = collection["sources"].as_array();
    let mut droid = sources
        .and_then(|s| s.iter().find(|s| s["id"] == "droidcam_obs"))
        .map(|s| s["settings"].clone())
        .unwrap_or(json!({}));
    if !droid.is_object() {
        droid = json!({});
    }
    let ip = droid["wifi_ip"]
        .as_str()
        .unwrap_or("192.168.50.138")
        .to_string();
    for (key,value) in json!({"wifi_ip":ip,"cur_dev_ip":ip,"cur_dev_id":"dev_id_wifi","cur_dev_type":1,
        "device_list":"dev_id_wifi","app_port":4747,"resolution":0,"resolution_str":"1920x1080",
        "video_format":0,"activated":true,"enable_aduio":false,"sync_av":false,"allow_hw_accel":true,
        "deactivate_wns":false}).as_object().unwrap() { droid[key]=value.clone(); }
    let camera = sources
        .and_then(|s| s.iter().find(|s| s["id"] == "dshow_input"))
        .map(|s| s["settings"].clone())
        .unwrap_or(json!({}));
    json!({"droidcam":droid,"directshow":camera,"imported_from":CONFIG,"read_only":true})
}

pub(super) fn seed_live(c: &mut ObsController<Backend>, defaults: &Value) -> StudioResult<()> {
    let scene = c.create_scene("Program").map_err(|e| e.to_string())?;
    let item = c
        .add_source(
            &scene.id,
            DROID_NAME,
            SourceKind::DroidCam,
            defaults["droidcam"].clone(),
        )
        .map_err(|e| e.to_string())?;
    fit_camera(c, &scene.id, &item, true)?;
    c.select_scene(&scene.id).map_err(|e| e.to_string())?;
    c.update_source_settings(
        &scene.id,
        &item.source.id,
        defaults["droidcam"].clone(),
        false,
    )
    .map_err(|e| e.to_string())?;
    c.backend_mut()
        .feature(
            "phase4_activate_droidcam",
            &json!({"source_id":item.source.id,"activate":true}),
        )
        .map_err(|e| e.to_string())?;
    Ok(())
}

fn camera_source_name(controller: &ObsController<Backend>, name: &str, scene: &str) -> String {
    if controller
        .list_scenes()
        .iter()
        .flat_map(|s| &s.items)
        .any(|i| i.source.name == name)
    {
        format!("{name} ({scene})")
    } else {
        name.to_string()
    }
}

/// Shared by IPC and HTTP health so frame freshness and conflict messages agree.
pub(super) fn decorate_camera_status(live: &mut Value) {
    let size = &live["active_camera"]["source_status"];
    let width = size["width"].as_u64().unwrap_or(0);
    let height = size["height"].as_u64().unwrap_or(0);
    if live["obs_live"] != true || width == 0 || height == 0 {
        live["has_non_black_frame"] = json!(false);
    }
    let ready = live["has_non_black_frame"] == true;
    let droid = live["active_camera"]["kind"] == "droidcam_obs";
    let busy =
        live["droidcam_reachable"] == true && live["obs64_running"] == true && !ready && droid;
    live["droidcam_busy_by_obs"] = json!(busy);
    live["camera_status_subtitle"] = json!(if busy {
        "DroidCam OBS only allows one app at a time. Close OBS Studio (or deactivate DroidCam in OBS) and LogicCut Studio will connect automatically."
    } else {
        ""
    });
    let settings = &live["camera_defaults"]["droidcam"];
    let address = format!(
        "{}:{}",
        settings["wifi_ip"].as_str().unwrap_or("192.168.50.138"),
        settings["app_port"].as_u64().unwrap_or(4747)
    );
    live["camera_status"] = json!(if ready {
        format!(
            "Connected · {width}x{height} @ {:.1} fps",
            live["fps"].as_f64().unwrap_or(0.)
        )
    } else if busy {
        format!("OBS Studio is currently connected to your iPhone ({address})")
    } else if droid {
        if settings["activated"] == false {
            "DroidCam disconnected".into()
        } else if settings["cur_dev_type"] == 3 {
            "Waiting for DroidCam app on iPhone (USB)".into()
        } else if live["droidcam_reachable"] == true {
            format!("Connecting to DroidCam at {address}...")
        } else {
            format!("Waiting for DroidCam app on iPhone ({address} not reachable yet)")
        }
    } else {
        "Waiting for camera".into()
    });
}

fn fit_camera(
    c: &mut ObsController<Backend>,
    scene: &str,
    item: &SceneItem,
    visible: bool,
) -> StudioResult<()> {
    let video = c.feature_status()["video"].clone();
    let width = video["base_width"].as_u64().unwrap_or(1920) as f32;
    let height = video["base_height"].as_u64().unwrap_or(1080) as f32;
    c.set_transform(
        &item.id,
        TransformSpec {
            pos: [width / 2., height / 2.],
            bounds: [width, height],
            bounds_type: BoundsType::ScaleInner,
            visible,
            order: item.transform.order,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    c.set_scene_item_state(
        scene,
        &item.source.id,
        SceneItemState {
            alignment: Some(0),
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

impl Inner {
    pub(super) fn start_live_preview(&mut self) -> StudioResult<()> {
        self.refresh_camera_inventory(false)?;
        let source = self.server.controller.list_scenes()[0].items[0]
            .source
            .clone();
        self.active_camera = json!({"device_id":"droidcam_obs","name":DROID_NAME,"source_id":source.id,"kind":"droidcam_obs"});
        let lib = match self.server.controller.backend() {
            Backend::Native(b) => b.library(),
            _ => return Err("Native OBS required".into()),
        };
        self.droidcam_probe = Some(DroidcamProbe {
            target: None,
            last_check: None,
            last_retry: Instant::now(),
        });
        self.refresh_reachability(true);
        self.preview_server = Some(preview_server::PreviewServer::start(
            lib,
            self.live_status(),
        )?);
        self.poll_droidcam();
        Ok(())
    }
    fn droidcam_target(&self) -> Option<ProbeTarget> {
        if self.runtime.obs_mode != "native" || self.active_camera["kind"] != "droidcam_obs" {
            return None;
        }
        let id = self.active_camera["source_id"].as_str()?;
        let source = self
            .server
            .controller
            .list_scenes()
            .into_iter()
            .flat_map(|s| s.items)
            .find(|i| i.source.id == id)?
            .source;
        if source.settings["activated"] != true {
            return None;
        }
        let ip = source.settings["wifi_ip"].as_str()?.parse().ok()?;
        let port = u16::try_from(source.settings["app_port"].as_u64()?).ok()?;
        Some(ProbeTarget {
            source_id: id.into(),
            address: SocketAddr::new(ip, port),
        })
    }

    pub(super) fn poll_droidcam(&mut self) {
        self.refresh_reachability(false);
        let target = self.droidcam_target();
        let live = self.live_status();
        if let (Some(probed), Some(probe)) = (target, &mut self.droidcam_probe) {
            if live["has_non_black_frame"] != true
                && probe.last_retry.elapsed() >= Duration::from_secs(3)
            {
                probe.last_retry = Instant::now();
                match self.server.controller.backend_mut().feature(
                    "phase4_activate_droidcam",
                    &json!({"source_id":probed.source_id,"activate":true}),
                ) {
                    Ok(report) => self.camera_inventory["droidcam_activation"] = report,
                    Err(error) => {
                        self.camera_inventory["droidcam_activation"] =
                            json!({"error":error.to_string()})
                    }
                }
            }
        }
        self.live_status();
    }

    pub(super) fn refresh_reachability(&mut self, force: bool) {
        if self.runtime.obs_mode != "native" {
            return;
        }
        // Probe the phone even while a different camera is selected, so diagnostics
        // describe TCP availability independently of exclusive video ownership.
        let settings = &self.camera_defaults["droidcam"];
        let target = settings["wifi_ip"]
            .as_str()
            .and_then(|ip| ip.parse().ok())
            .zip(
                settings["app_port"]
                    .as_u64()
                    .and_then(|p| u16::try_from(p).ok()),
            )
            .map(|(ip, port)| ProbeTarget {
                source_id: String::new(),
                address: SocketAddr::new(ip, port),
            });
        let Some(probe) = &mut self.droidcam_probe else {
            return;
        };
        if !force
            && probe.target == target
            && probe
                .last_check
                .is_some_and(|t| t.elapsed() < Duration::from_secs(2))
        {
            return;
        }
        self.droidcam_reachable = target.as_ref().is_some_and(|t| tcp_reachable(&t.address));
        self.obs64_running = obs_process_running();
        self.runtime.obs_running = self.obs64_running;
        probe.target = target;
        probe.last_check = Some(Instant::now());
    }
    pub(super) fn live_status(&self) -> Value {
        let mut live = self.camera_inventory.clone();
        if !live.is_object() {
            live = json!({});
        }
        for key in ["droidcam_loaded", "dshow_loaded", "droidcam_source_created"] {
            if live[key].is_null() {
                live[key] = json!(false);
            }
        }
        if live["connected_cameras"].is_null() {
            live["connected_cameras"] = json!([]);
        }
        live["obs_live"] = json!(self.runtime.obs_mode == "native");
        live["droidcam_reachable"] = json!(self.droidcam_reachable);
        live["obs64_running"] = json!(self.obs64_running);
        live["active_camera"] = self.active_camera.clone();
        if let (Backend::Native(b), Some(id)) = (
            self.server.controller.backend(),
            self.active_camera["source_id"].as_str(),
        ) {
            if let Ok(status) = b.camera_status(id) {
                live["active_camera"]["source_status"] = status;
            }
        }
        live["camera_defaults"] = self.camera_defaults.clone();
        if let Some(preview) = &self.preview_server {
            let h = preview.status();
            for key in [
                "preview_url",
                "frames_rendered",
                "non_black_frames",
                "has_non_black_frame",
                "fps",
            ] {
                live[key] = h[key].clone();
            }
        } else {
            live["preview_url"] = Value::Null;
            live["frames_rendered"] = json!(0);
            live["non_black_frames"] = json!(0);
            live["has_non_black_frame"] = json!(false);
        }
        decorate_camera_status(&mut live);
        if let Some(preview) = &self.preview_server {
            preview.update(live.clone());
        }
        live
    }
    fn refresh_camera_inventory(&mut self, refresh: bool) -> StudioResult<Value> {
        if self.runtime.obs_mode != "native" {
            return Err(
                "Camera discovery requires live OBS; offline mode has no detected devices".into(),
            );
        }
        if refresh {
            if let Some(item) = self
                .server
                .controller
                .list_scenes()
                .iter()
                .flat_map(|s| &s.items)
                .find(|i| i.source.kind == SourceKind::DroidCam)
            {
                let id = item.source.id.clone();
                self.server
                    .controller
                    .backend_mut()
                    .feature("phase4_refresh_droidcam", &json!({"source_id":id}))
                    .map_err(|e| e.to_string())?;
            }
        }
        self.camera_inventory = self
            .server
            .controller
            .backend_mut()
            .feature("phase4_list_cameras", &json!({}))
            .map_err(|e| e.to_string())?;
        if let Some(p) = &self.preview_server {
            p.update(self.live_status());
        }
        Ok(self.live_status())
    }
    fn activate_camera(&mut self, device_id: String, name: String) -> StudioResult<Value> {
        if self.runtime.obs_mode != "native" {
            return Err("Camera activation requires live OBS".into());
        }
        let droid = device_id == "droidcam_obs";
        let display = device_id == "monitor_capture";
        let found = self.camera_inventory["connected_cameras"]
            .as_array()
            .is_some_and(|v| v.iter().any(|c| c["device_id"] == device_id));
        if !found {
            return Err("Camera is no longer in the detected device list; refresh devices".into());
        }
        let scene = self.server.controller.list_scenes()[self.active].clone();
        let existing = scene
            .items
            .iter()
            .find(|i| {
                if droid {
                    i.source.kind == SourceKind::DroidCam
                } else if display {
                    i.source.kind == SourceKind::DisplayCapture
                } else {
                    i.source.settings["video_device_id"] == device_id
                }
            })
            .cloned();
        let source_name = camera_source_name(
            &self.server.controller,
            if droid { DROID_NAME } else { &name },
            &scene.name,
        );
        let item = if let Some(item) = existing {
            item
        } else {
            let settings = if droid {
                self.camera_defaults["droidcam"].clone()
            } else if display {
                let monitor = self.camera_inventory["display_monitors"]
                    .as_array()
                    .and_then(|monitors| monitors.first())
                    .ok_or("No display is available for capture; refresh devices")?;
                // Windows Graphics Capture handles HDR displays where DXGI
                // duplication can return DXGI_ERROR_UNSUPPORTED.
                json!({"monitor_id":monitor["device_id"],"capture_cursor":true,"method":2,"force_sdr":true})
            } else {
                // Use the actual enumerated identifier; a saved identifier may be stale.
                let mut defaults = self.camera_defaults["directshow"].clone();
                if !defaults.is_object() {
                    defaults = json!({});
                }
                defaults["video_device_id"] = json!(device_id);
                defaults["deactivate_when_not_showing"] = json!(true);
                defaults["studio_index"] = json!(0);
                defaults
            };
            self.server
                .controller
                .add_source(
                    &scene.id,
                    &source_name,
                    if droid {
                        SourceKind::DroidCam
                    } else if display {
                        SourceKind::DisplayCapture
                    } else {
                        SourceKind::CameraDshow
                    },
                    settings,
                )
                .map_err(|e| e.to_string())?
        };
        for previous in self.server.controller.list_scenes()[self.active]
            .items
            .clone()
        {
            if matches!(
                previous.source.kind,
                SourceKind::DroidCam | SourceKind::CameraDshow | SourceKind::DisplayCapture
            ) {
                fit_camera(
                    &mut self.server.controller,
                    &scene.id,
                    &previous,
                    previous.id == item.id,
                )?;
            }
        }
        self.server
            .controller
            .select_scene(&scene.id)
            .map_err(|e| e.to_string())?;
        if let Some(preview) = &self.preview_server {
            preview.reset_camera();
        }
        self.active_camera = json!({"device_id":device_id,"name":if droid {DROID_NAME} else {&name},"source_id":item.source.id,"kind":if droid {"droidcam_obs"} else if display {"monitor_capture"} else {"dshow_input"}});
        if droid && item.source.settings["activated"] != true {
            self.server
                .controller
                .update_source_settings(
                    &scene.id,
                    &item.source.id,
                    json!({"activated":true}),
                    false,
                )
                .map_err(|e| e.to_string())?;
        }
        if droid {
            self.camera_defaults["droidcam"]["activated"] = json!(true);
            self.server
                .controller
                .backend_mut()
                .feature(
                    "phase4_activate_droidcam",
                    &json!({"source_id":item.source.id,"activate":true}),
                )
                .map_err(|e| e.to_string())?;
        }
        let dimensions = self
            .server
            .controller
            .backend_mut()
            .feature("phase4_camera_status", &json!({"source_id":item.source.id}))
            .map_err(|e| e.to_string())?;
        self.active_camera["source_status"] = dimensions;
        self.refresh_reachability(true);
        if let Some(p) = &self.preview_server {
            p.update(self.live_status());
        }
        Ok(self.live_status())
    }
    fn connect_droidcam(
        &mut self,
        ip: String,
        port: u16,
        mode: String,
        activate: bool,
        usb_device: Option<String>,
    ) -> StudioResult<Value> {
        if port == 0 || ip.parse::<std::net::IpAddr>().is_err() {
            return Err("Enter a valid phone IP and a port from 1 to 65535".into());
        }
        if mode != "wifi" && mode != "usb" {
            return Err("DroidCam mode must be wifi or usb".into());
        }
        self.refresh_camera_inventory(mode == "usb")?;
        let device = if mode == "wifi" {
            "dev_id_wifi".to_string()
        } else {
            let choices = self.camera_inventory["droidcam_devices"]
                .as_array()
                .ok_or("No USB device list")?;
            let choice = choices
                .iter()
                .find(|d| {
                    d["device_id"] != "dev_id_wifi"
                        && usb_device.as_ref().is_some_and(|id| d["device_id"] == *id)
                })
                .ok_or("Select a detected USB phone after Refresh Devices")?;
            choice["device_id"]
                .as_str()
                .ok_or("Invalid USB device identifier")?
                .into()
        };
        let scene = self.server.controller.list_scenes()[self.active].clone();
        let item = scene
            .items
            .iter()
            .find(|i| i.source.kind == SourceKind::DroidCam)
            .cloned();
        let source_name = camera_source_name(&self.server.controller, DROID_NAME, &scene.name);
        let item = if let Some(item) = item {
            item
        } else {
            self.server
                .controller
                .add_source(
                    &scene.id,
                    &source_name,
                    SourceKind::DroidCam,
                    self.camera_defaults["droidcam"].clone(),
                )
                .map_err(|e| e.to_string())?
        };
        self.server.controller.update_source_settings(&scene.id,&item.source.id,json!({"wifi_ip":ip,"cur_dev_ip":ip,"app_port":port,
            "cur_dev_id":device,"device_list":device,"cur_dev_type":if mode=="wifi" {1} else {3},
            "activated":activate,"resolution":0,"video_format":0,"enable_aduio":false,"sync_av":false,"allow_hw_accel":true}),false).map_err(|e|e.to_string())?;
        self.camera_defaults["droidcam"] = self.server.controller.list_scenes()[self.active]
            .items
            .iter()
            .find(|i| i.source.id == item.source.id)
            .unwrap()
            .source
            .settings
            .clone();
        self.refresh_reachability(true);
        if activate {
            self.activate_camera("droidcam_obs".into(), DROID_NAME.into())
        } else {
            self.server
                .controller
                .backend_mut()
                .feature(
                    "phase4_activate_droidcam",
                    &json!({"source_id":item.source.id,"activate":false}),
                )
                .map_err(|e| e.to_string())?;
            Ok(self.live_status())
        }
    }
}
impl Drop for Inner {
    fn drop(&mut self) {
        self.droidcam_probe.take();
        self.preview_server.take();
    }
}

impl StudioState {
    pub fn list_cameras(&self, refresh: bool) -> StudioResult<Value> {
        self.execute(move |i| i.refresh_camera_inventory(refresh))
    }
    pub fn select_camera(&self, device_id: String, name: String) -> StudioResult<Value> {
        self.execute(move |i| i.activate_camera(device_id, name))
    }
    pub fn connect_droidcam(
        &self,
        ip: String,
        port: u16,
        mode: String,
        activate: bool,
        usb_device: Option<String>,
    ) -> StudioResult<Value> {
        self.execute(move |i| i.connect_droidcam(ip, port, mode, activate, usb_device))
    }
    pub fn shutdown(&self) -> StudioResult<()> {
        self.execute(|i| {
            i.shutting_down = true;
            Ok(())
        })?;
        if let Some(owner) = self.owner.lock().map_err(|e| e.to_string())?.take() {
            owner
                .join()
                .map_err(|_| "OBS owner thread panicked".to_string())?;
        }
        Ok(())
    }
}

#[tauri::command]
pub async fn studio_list_cameras(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let s = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || s.list_cameras(false))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_refresh_cameras(state: tauri::State<'_, StudioState>) -> StudioResult<Value> {
    let s = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || s.list_cameras(true))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_select_camera(
    state: tauri::State<'_, StudioState>,
    device_id: String,
    name: String,
) -> StudioResult<Value> {
    let s = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || s.select_camera(device_id, name))
        .await
        .map_err(|e| e.to_string())?
}
#[tauri::command]
pub async fn studio_connect_droidcam(
    state: tauri::State<'_, StudioState>,
    wifi_ip: String,
    wifi_port: u16,
    mode: String,
    activate: bool,
    usb_device: Option<String>,
) -> StudioResult<Value> {
    let s = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        s.connect_droidcam(wifi_ip, wifi_port, mode, activate, usb_device)
    })
    .await
    .map_err(|e| e.to_string())?
}
#[tauri::command]
pub fn studio_window_minimize(window: tauri::Window) -> StudioResult<()> {
    window.minimize().map_err(|e| e.to_string())
}
#[tauri::command]
pub fn studio_window_toggle_maximize(window: tauri::Window) -> StudioResult<()> {
    if window.is_maximized().map_err(|e| e.to_string())? {
        window.unmaximize()
    } else {
        window.maximize()
    }
    .map_err(|e| e.to_string())
}
#[tauri::command]
pub fn studio_window_close(window: tauri::Window) -> StudioResult<()> {
    window.close().map_err(|e| e.to_string())
}
#[tauri::command]
pub fn studio_window_is_maximized(window: tauri::Window) -> StudioResult<bool> {
    window.is_maximized().map_err(|e| e.to_string())
}
#[tauri::command]
pub fn studio_window_start_dragging(window: tauri::Window) -> StudioResult<()> {
    window.start_dragging().map_err(|e| e.to_string())
}

fn get(url: &str, path: &str) -> StudioResult<Vec<u8>> {
    let address = url
        .strip_prefix("http://")
        .and_then(|s| s.split('/').next())
        .ok_or("Invalid preview URL")?;
    let mut s = TcpStream::connect(address).map_err(|e| e.to_string())?;
    s.set_read_timeout(Some(Duration::from_secs(5)))
        .map_err(|e| e.to_string())?;
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\n\r\n"
    )
    .map_err(|e| e.to_string())?;
    let mut buf = vec![];
    if path == "/health" || path.starts_with("/frame.jpg") {
        s.read_to_end(&mut buf).map_err(|e| e.to_string())?;
    } else {
        let mut part = [0; 8192];
        while buf.len() < 2 * 1024 * 1024 {
            let n = s.read(&mut part).map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            buf.extend_from_slice(&part[..n]);
            if buf.windows(2).any(|w| w == [0xff, 0xd9]) {
                break;
            }
        }
    }
    Ok(buf)
}

pub fn probe_live() -> StudioResult<Value> {
    let state = StudioState::production()?;
    let result = (|| {
        let bootstrap = serde_json::to_value(state.bootstrap()?).map_err(|e| e.to_string())?;
        for key in [
            "obs_live",
            "droidcam_loaded",
            "dshow_loaded",
            "droidcam_source_created",
        ] {
            if bootstrap[key] != true {
                return Err(format!("Live probe failed {key}: {bootstrap}"));
            }
        }
        let cameras = bootstrap["connected_cameras"]
            .as_array()
            .ok_or("Missing camera inventory")?;
        if !cameras.iter().any(|c| {
            c["name"]
                .as_str()
                .is_some_and(|s| s.to_lowercase().contains("c922 pro stream webcam"))
        }) {
            return Err(format!(
                "C922 missing from live DirectShow list: {cameras:?}"
            ));
        }
        let url = bootstrap["preview_url"]
            .as_str()
            .ok_or("Missing MJPEG URL")?;
        let deadline = Instant::now() + Duration::from_secs(10);
        let health = loop {
            let response = get(url, "/health")?;
            let body = response
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .ok_or("Invalid health HTTP response")?
                + 4;
            let health: Value =
                serde_json::from_slice(&response[body..]).map_err(|e| e.to_string())?;
            if health["frames_rendered"].as_u64().unwrap_or(0) > 0 {
                break health;
            }
            if Instant::now() > deadline {
                return Err("OBS raw video produced no frames".into());
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let display = cameras
            .iter()
            .find(|c| c["kind"] == "monitor_capture")
            .ok_or("Display Capture missing from live sources")?;
        state.select_camera(
            "monitor_capture".into(),
            display["name"].as_str().unwrap_or("Display Capture").into(),
        )?;
        let deadline = Instant::now() + Duration::from_secs(15);
        let starting_frames = health["frames_rendered"].as_u64().unwrap_or(0);
        let display_health = loop {
            let frame = state.live_preview_frame()?;
            // Allow WGC to warm up, then prove sustained video near the configured
            // 30 FPS instead of accepting one early non-black startup frame.
            if frame["has_non_black_frame"] == true
                && frame["frames_rendered"].as_u64().unwrap_or(0) >= starting_frames + 45
                && frame["fps"].as_f64().unwrap_or(0.) >= 27.
            {
                break frame;
            }
            if Instant::now() >= deadline {
                return Err(format!(
                    "Display Capture produced no live non-black video: {frame}"
                ));
            }
            std::thread::sleep(Duration::from_millis(100));
        };
        let snapshot = get(url, "/frame.jpg?t=probe")?;
        let body = snapshot
            .windows(4)
            .position(|w| w == b"\r\n\r\n")
            .ok_or("Invalid frame HTTP response")?
            + 4;
        if !snapshot.starts_with(b"HTTP/1.1 200 OK")
            || !snapshot[body..].starts_with(&[0xff, 0xd8, 0xff])
            || !snapshot[body..].ends_with(&[0xff, 0xd9])
        {
            return Err("/frame.jpg did not return a complete JPEG".into());
        }
        let multipart = get(url, "/preview.mjpg")?;
        if !multipart.starts_with(b"HTTP/1.1 200 OK")
            || !multipart.windows(3).any(|w| w == [0xff, 0xd8, 0xff])
            || !multipart.windows(2).any(|w| w == [0xff, 0xd9])
        {
            return Err("MJPEG response did not contain a complete JPEG".into());
        }
        Ok(
            json!({"passed":true,"obs_live":true,"droidcam_loaded":true,"dshow_loaded":true,"droidcam_source_created":true,
            "droidcam_reachable":health["droidcam_reachable"],"obs64_running":health["obs64_running"],
            "droidcam_busy_by_obs":health["droidcam_busy_by_obs"],
            "connected_cameras":cameras,"health":health,"display_health":display_health,
            "display_non_black_verified":true,"frame_jpeg_verified":true,"frame_jpeg_bytes":snapshot.len()-body,
            "mjpeg_verified":true,"clean_shutdown":true}),
        )
    })();
    state.shutdown()?;
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reachability_is_immediate_and_tracks_a_closed_listener() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        assert!(tcp_reachable(&address));
        drop(listener);
        assert!(!tcp_reachable(&address));
    }

    #[test]
    fn startup_and_connect_probes_bypass_the_two_second_preview_cache() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let state = StudioState::mock().unwrap();
        state
            .execute(move |i| {
                // Exercise the polling state with a real local TCP endpoint and a mock
                // controller; this test never initializes OBS or touches camera hardware.
                i.runtime.obs_mode = "native".into();
                i.camera_defaults["droidcam"] =
                    json!({"wifi_ip":"127.0.0.1","app_port":address.port()});
                i.droidcam_probe = Some(DroidcamProbe {
                    target: None,
                    last_check: None,
                    last_retry: Instant::now(),
                });
                i.refresh_reachability(true);
                assert!(
                    i.droidcam_reachable,
                    "startup must not wait for a background worker"
                );
                drop(listener);
                i.refresh_reachability(false);
                assert!(
                    i.droidcam_reachable,
                    "preview checks must respect the two second throttle"
                );
                i.refresh_reachability(true);
                assert!(
                    !i.droidcam_reachable,
                    "connect must immediately replace cached reachability"
                );
                let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
                i.camera_defaults["droidcam"]["app_port"] =
                    json!(listener.local_addr().unwrap().port());
                i.refresh_reachability(false);
                assert!(
                    i.droidcam_reachable,
                    "an endpoint change must invalidate the cache"
                );
                i.runtime.obs_mode = "mock_fallback".into();
                Ok(())
            })
            .unwrap();
        state.shutdown().unwrap();
    }

    #[test]
    fn reconnect_targets_wifi_and_usb_but_respects_disconnect_and_camera_selection() {
        let state = StudioState::mock().unwrap();
        state.execute(|i| {
            let (scene, item) = i.server.controller.list_scenes().into_iter()
                .find_map(|s| s.items.into_iter().find(|item| item.source.kind == SourceKind::DroidCam).map(|item| (s.id, item)))
                .unwrap();
            i.runtime.obs_mode = "native".into();
            i.active_camera = json!({"kind":"droidcam_obs","source_id":item.source.id});
            for mode in [1, 3] {
                i.server.controller.update_source_settings(&scene, &item.source.id,
                    json!({"activated":true,"cur_dev_type":mode,"wifi_ip":"127.0.0.1","app_port":4747}), false).unwrap();
                assert!(i.droidcam_target().is_some(), "reconnect must support mode {mode}");
            }
            i.server.controller.update_source_settings(&scene, &item.source.id, json!({"activated":false}), false).unwrap();
            assert!(i.droidcam_target().is_none(), "explicit disconnect must stop retrying");
            i.active_camera["kind"] = json!("monitor_capture");
            assert!(i.droidcam_target().is_none());
            i.runtime.obs_mode = "mock_fallback".into();
            Ok(())
        }).unwrap();
        state.shutdown().unwrap();
    }

    #[test]
    fn status_distinguishes_busy_connecting_unreachable_and_live_video() {
        let mut live = json!({"obs_live":true,"droidcam_reachable":true,"obs64_running":true,
            "has_non_black_frame":false,"fps":29.8,"active_camera":{"kind":"droidcam_obs",
            "source_status":{"width":1920,"height":1080}},
            "camera_defaults":{"droidcam":{"wifi_ip":"192.168.50.138","app_port":4747}}});
        decorate_camera_status(&mut live);
        assert_eq!(live["droidcam_busy_by_obs"], true);
        assert_eq!(
            live["camera_status"],
            "OBS Studio is currently connected to your iPhone (192.168.50.138:4747)"
        );
        assert!(live["camera_status_subtitle"]
            .as_str()
            .unwrap()
            .contains("connect automatically"));
        live["obs64_running"] = json!(false);
        decorate_camera_status(&mut live);
        assert_eq!(
            live["camera_status"],
            "Connecting to DroidCam at 192.168.50.138:4747..."
        );
        assert_eq!(live["camera_status_subtitle"], "");
        live["droidcam_reachable"] = json!(false);
        decorate_camera_status(&mut live);
        assert!(live["camera_status"]
            .as_str()
            .unwrap()
            .contains("not reachable yet"));
        live["obs64_running"] = json!(true);
        live["droidcam_reachable"] = json!(true);
        live["has_non_black_frame"] = json!(true);
        decorate_camera_status(&mut live);
        assert_eq!(live["droidcam_busy_by_obs"], false);
        assert_eq!(live["camera_status"], "Connected · 1920x1080 @ 29.8 fps");
        live["active_camera"]["kind"] = json!("monitor_capture");
        live["has_non_black_frame"] = json!(false);
        decorate_camera_status(&mut live);
        assert_eq!(live["droidcam_busy_by_obs"], false);
        live["has_non_black_frame"] = json!(true);
        live["active_camera"]["source_status"]["width"] = json!(0);
        decorate_camera_status(&mut live);
        assert_eq!(live["has_non_black_frame"], false);
    }

    #[test]
    fn camera_fit_resets_crop_scale_and_centers_all_capture_kinds() {
        let mut c = ObsController::new(Backend::Mock(MockBackend::default()));
        let scene = c.create_scene("Program").unwrap();
        for (n, kind) in [
            SourceKind::DroidCam,
            SourceKind::CameraDshow,
            SourceKind::DisplayCapture,
        ]
        .into_iter()
        .enumerate()
        {
            let mut item = c
                .add_source(&scene.id, &format!("Camera {n}"), kind, json!({}))
                .unwrap();
            item.transform.crop.left = 30;
            item.transform.scale = [0.1, 0.1];
            fit_camera(&mut c, &scene.id, &item, true).unwrap();
            let current = c.list_scenes()[0].items[n].clone();
            assert_eq!(current.transform.bounds, [1920., 1080.]);
            assert_eq!(current.transform.pos, [960., 540.]);
            assert_eq!(current.transform.bounds_type, BoundsType::ScaleInner);
            assert_eq!(current.transform.crop, Crop::default());
            assert_eq!(current.transform.scale, [1., 1.]);
        }
    }

    #[cfg(windows)]
    #[test]
    fn native_process_snapshot_finds_this_process_without_a_subprocess() {
        let exe = std::env::current_exe().unwrap();
        assert!(process_running(
            &exe.file_name().unwrap().to_string_lossy().to_uppercase()
        ));
        assert!(!process_running("logiccut-nonexistent-process-fixture.exe"));
    }
}
