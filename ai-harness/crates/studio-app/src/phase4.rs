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
    target: Arc<Mutex<Option<ProbeTarget>>>,
    results: mpsc::Receiver<(ProbeTarget, bool)>,
    stop: mpsc::Sender<()>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl DroidcamProbe {
    fn start() -> StudioResult<Self> {
        let target = Arc::new(Mutex::new(None::<ProbeTarget>));
        let shared = target.clone();
        let (send, results) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let worker = std::thread::Builder::new()
            .name("logiccut-droidcam-probe".into())
            .spawn(move || loop {
                let target = shared.lock().unwrap_or_else(|p| p.into_inner()).clone();
                if let Some(target) = target {
                    let reachable = TcpStream::connect_timeout(
                        &target.address, Duration::from_millis(300),
                    ).is_ok();
                    if send.send((target, reachable)).is_err() {
                        break;
                    }
                }
                match stopped.recv_timeout(Duration::from_secs(3)) {
                    Err(mpsc::RecvTimeoutError::Timeout) => {},
                    _ => break,
                }
            }).map_err(|e| e.to_string())?;
        Ok(Self { target, results, stop, worker: Some(worker) })
    }
}

impl Drop for DroidcamProbe {
    fn drop(&mut self) {
        let _ = self.stop.send(());
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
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
    c.set_transform(
        &item.id,
        TransformSpec {
            bounds: [1920., 1080.],
            bounds_type: BoundsType::ScaleInner,
            ..Default::default()
        },
    )
    .map_err(|e| e.to_string())?;
    c.select_scene(&scene.id).map_err(|e| e.to_string())?;
    c.update_source_settings(&scene.id, &item.source.id, defaults["droidcam"].clone(), false)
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
        self.preview_server = Some(preview_server::PreviewServer::start(
            lib,
            self.live_status(),
        )?);
        self.droidcam_probe = Some(DroidcamProbe::start()?);
        self.poll_droidcam();
        Ok(())
    }
    fn droidcam_target(&self) -> Option<ProbeTarget> {
        if self.runtime.obs_mode != "native" || self.active_camera["kind"] != "droidcam_obs" {
            return None;
        }
        let id = self.active_camera["source_id"].as_str()?;
        let source = self.server.controller.list_scenes().into_iter()
            .flat_map(|s| s.items).find(|i| i.source.id == id)?.source;
        if source.settings["activated"] != true || source.settings["cur_dev_type"] != 1 {
            return None;
        }
        let ip = source.settings["wifi_ip"].as_str()?.parse().ok()?;
        let port = u16::try_from(source.settings["app_port"].as_u64()?).ok()?;
        Some(ProbeTarget { source_id: id.into(), address: SocketAddr::new(ip, port) })
    }

    pub(super) fn poll_droidcam(&mut self) {
        let target = self.droidcam_target();
        let live = self.live_status();
        let needs_video = live["non_black_frames"].as_u64().unwrap_or(0) == 0
            || live["active_camera"]["source_status"]["width"] == 0
            || live["has_non_black_frame"] != true;
        let mut results = vec![];
        if let Some(probe) = &self.droidcam_probe {
            let mut requested = probe.target.lock().unwrap_or_else(|p| p.into_inner());
            let next = if needs_video { target.clone() } else { None };
            if *requested != next {
                self.droidcam_reachable = !needs_video && target.is_some();
                *requested = next;
            }
            results.extend(probe.results.try_iter());
        }
        for (probed, reachable) in results {
            // Ignore replies for a source/address changed while the TCP attempt ran.
            if target.as_ref() != Some(&probed) || !needs_video {
                continue;
            }
            self.droidcam_reachable = reachable;
            if reachable {
                match self.server.controller.backend_mut().feature(
                    "phase4_activate_droidcam",
                    &json!({"source_id":probed.source_id,"activate":true}),
                ) {
                    Ok(report) => self.camera_inventory["droidcam_activation"] = report,
                    Err(error) => self.camera_inventory["droidcam_activation"] = json!({"error":error.to_string()}),
                }
            }
        }
        self.live_status();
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
        if self.runtime.obs_mode == "native" {
            let status = &live["active_camera"]["source_status"];
            if status["width"].as_u64().unwrap_or(0) == 0
                || status["height"].as_u64().unwrap_or(0) == 0
            {
                live["has_non_black_frame"] = json!(false);
            }
        }
        let settings = &self.camera_defaults["droidcam"];
        let address = format!("{}:{}", settings["wifi_ip"].as_str().unwrap_or_default(),
            settings["app_port"].as_u64().unwrap_or(4747));
        live["camera_status"] = json!(if live["has_non_black_frame"] == true {
            "Connected".to_string()
        } else if self.active_camera["kind"] == "droidcam_obs" {
            if settings["activated"] == false {
                "DroidCam disconnected".to_string()
            } else if settings["cur_dev_type"] == 3 {
                "Waiting for DroidCam app on iPhone (USB)".to_string()
            } else if self.droidcam_reachable {
                format!("Connecting to DroidCam at {address}...")
            } else {
                format!("Waiting for DroidCam app on iPhone ({address} not reachable yet)")
            }
        } else {
            "Waiting for camera".to_string()
        });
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
                SourceKind::DroidCam | SourceKind::CameraDshow
            ) {
                let mut t = previous.transform;
                t.visible = previous.id == item.id;
                t.bounds = [1920., 1080.];
                t.bounds_type = BoundsType::ScaleInner;
                self.server
                    .controller
                    .set_transform(&previous.id, t)
                    .map_err(|e| e.to_string())?;
            }
        }
        self.server
            .controller
            .select_scene(&scene.id)
            .map_err(|e| e.to_string())?;
        if let Some(preview) = &self.preview_server {
            preview.reset_camera();
        }
        self.active_camera = json!({"device_id":device_id,"name":if droid {DROID_NAME} else {&name},"source_id":item.source.id,"kind":if droid {"droidcam_obs"} else {"dshow_input"}});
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
            self.server.controller.backend_mut().feature("phase4_activate_droidcam",
                &json!({"source_id":item.source.id,"activate":true}))
                .map_err(|e| e.to_string())?;
        }
        let dimensions = self
            .server
            .controller
            .backend_mut()
            .feature("phase4_camera_status", &json!({"source_id":item.source.id}))
            .map_err(|e| e.to_string())?;
        self.active_camera["source_status"] = dimensions;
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
        self.refresh_camera_inventory(true)?;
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
        self.camera_defaults["droidcam"] = self.server.controller.list_scenes()[self.active].items
            .iter().find(|i| i.source.id == item.source.id).unwrap().source.settings.clone();
        self.droidcam_reachable = false;
        if activate {
            self.activate_camera("droidcam_obs".into(), DROID_NAME.into())
        } else {
            self.server.controller.backend_mut().feature("phase4_activate_droidcam",
                &json!({"source_id":item.source.id,"activate":false}))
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
    if path == "/health" {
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
        let multipart = get(url, "/preview.mjpg")?;
        if !multipart.starts_with(b"HTTP/1.1 200 OK")
            || !multipart.windows(3).any(|w| w == [0xff, 0xd8, 0xff])
            || !multipart.windows(2).any(|w| w == [0xff, 0xd9])
        {
            return Err("MJPEG response did not contain a complete JPEG".into());
        }
        Ok(
            json!({"passed":true,"obs_live":true,"droidcam_loaded":true,"dshow_loaded":true,"droidcam_source_created":true,
            "connected_cameras":cameras,"health":health,"mjpeg_verified":true,"clean_shutdown":true}),
        )
    })();
    state.shutdown()?;
    result
}
