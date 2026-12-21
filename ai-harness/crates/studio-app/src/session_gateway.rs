//! Owner-thread OBS effects for session controls and a bounded live watchdog poller.
fn session_now() -> f64 {
    chrono::Utc::now().timestamp_millis() as f64 / 1000.
}
use super::*;
use crate::{
    session_studio::SessionStudio,
    watchdog::{Watchdog, WatchdogSignals},
};
use std::{
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};

pub(super) struct CreatorRuntime {
    session: StudioResult<SessionStudio>,
    watchdog: Watchdog,
    origin: Instant,
    live_started: Option<Instant>,
    generation: u64,
    visibility: BTreeMap<(String, String), bool>,
    last_countdown: Option<u64>,
    resume_error: Option<String>,
}
impl CreatorRuntime {
    pub(super) fn require_visible_capture(&self) -> StudioResult<()> {
        let state = self.session.as_ref().map_err(Clone::clone)?;
        if state.screen_hidden || state.takeover.kind != "none" || state.countdown.active {
            return Err("Clear the privacy screen or takeover before changing capture sources or importing scenes".into());
        }
        Ok(())
    }
    pub(super) fn new(root: &std::path::Path) -> Self {
        Self {
            session: SessionStudio::load(root),
            watchdog: Watchdog::default(),
            origin: Instant::now(),
            live_started: None,
            generation: 0,
            visibility: BTreeMap::new(),
            last_countdown: None,
            resume_error: None,
        }
    }
}
pub struct ProductionMonitor {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}
impl Drop for ProductionMonitor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}
impl Phase6 {
    pub fn start_production_monitor(&self) -> ProductionMonitor {
        if let Err(error) = self.restore_session_outputs() {
            self.creator.lock().unwrap().resume_error = Some(error);
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let state = self.clone();
        let thread = std::thread::spawn(move || {
            while !flag.load(Ordering::Acquire) {
                // Unknown telemetry remains absent. Never probe devices or the network here.
                let _ = state.creator_request("watchdog_eval", json!({}));
                let _ = state.tick_countdown();
                for _ in 0..4 {
                    if flag.load(Ordering::Acquire) {
                        break;
                    }
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        });
        ProductionMonitor {
            stop,
            thread: Some(thread),
        }
    }
    fn telemetry(&self, runtime: &mut CreatorRuntime) -> StudioResult<WatchdogSignals> {
        let preview = self.studio.live_preview_frame()?;
        let boot = self.studio.bootstrap()?;
        let stats = self.studio.raw_tool("obs_get_stats".into(), json!({}))?;
        let recording = preview["recording"]["active"] == true;
        let active = self.data.lock().unwrap().active.clone();
        let streaming = !active.is_empty();
        if recording || streaming {
            if runtime.live_started.is_none() {
                runtime.live_started = Some(Instant::now());
                runtime.generation += 1;
            }
        } else {
            runtime.live_started = None;
        }
        let session = runtime.session.as_ref().map_err(Clone::clone)?;
        let microphones: Vec<_> = boot
            .sources
            .iter()
            .filter(|s| s.kind == obs_bridge::SourceKind::AudioInput)
            .collect();
        let master = preview["program_mix_db"].as_f64();
        let outputs: Vec<_> = active
            .iter()
            .filter_map(|id| stats["outputs"].get(format!("destination:{id}")))
            .collect();
        Ok(WatchdogSignals {
            session_id: format!("live-{}", runtime.generation),
            now_s: runtime.origin.elapsed().as_secs_f64(),
            session_elapsed_s: runtime
                .live_started
                .map(|s| s.elapsed().as_secs_f64())
                .unwrap_or(0.),
            recording,
            streaming,
            mic_muted: (!microphones.is_empty()).then(|| microphones.iter().all(|m| m.audio.muted)),
            master_db: master,
            mean_luma: preview["watchdog_mean_luma"].as_f64(),
            picture_frozen: preview["watchdog_picture_frozen"].as_bool(),
            render_stalled: preview["frame_age_ms"].as_u64().map(|ms| ms > 1500),
            destination_unhealthy: (streaming && stats["outputs"].is_object()).then(|| {
                outputs.len() != active.len()
                    || outputs
                        .iter()
                        .any(|o| o["active"] == false || o["error"].is_string())
            }),
            bitrate_kbps: outputs
                .iter()
                .filter_map(|o| o["bitrate_kbps"].as_f64())
                .min_by(f64::total_cmp),
            av_skew_ms: preview["av_skew_ms"].as_f64(),
            screen_hidden: session.screen_hidden,
            takeover_active: session.takeover.kind != "none" || session.countdown.active,
            dark_takeover: (session.takeover.kind != "none" || session.countdown.active)
                && session.takeover.media_path.is_none(),
        })
    }
    pub(super) fn creator_request(&self, op: &str, args: Value) -> StudioResult<Value> {
        if op.starts_with("agent_mcp_") {
            let target = args["target"].as_str().ok_or("Agent target required")?;
            let default_bin = std::env::current_exe()
                .map_err(|e| e.to_string())?
                .with_file_name(if cfg!(windows) {
                    "logiccut-mcp.exe"
                } else {
                    "logiccut-mcp"
                });
            let bin = args["mcp_bin_path"]
                .as_str()
                .map(PathBuf::from)
                .unwrap_or(default_bin);
            return if op == "agent_mcp_plan" {
                crate::agent_config::plan(target, &bin)
            } else {
                crate::agent_config::install(
                    target,
                    &bin,
                    args["override_path"].as_str().map(PathBuf::from),
                )
            };
        }
        if op == "save_clip" {
            return self.save_clip(args);
        }
        let mut runtime = self.creator.lock().unwrap();
        let now = session_now();
        if op == "watchdog_state" {
            return Ok(
                json!({"alerts":runtime.watchdog.alerts.values().collect::<Vec<_>>(),"thresholds":runtime.watchdog.thresholds}),
            );
        }
        if op == "watchdog_eval" {
            let mut watchdog = runtime.watchdog.clone();
            if let Some(value) = args.get("thresholds") {
                watchdog.thresholds = serde_json::from_value(value.clone())
                    .map_err(|_| "Invalid watchdog thresholds")?;
            }
            let mut signals: WatchdogSignals = if let Some(s) = args.get("signals") {
                serde_json::from_value(s.clone()).map_err(|_| "Invalid watchdog signals")?
            } else {
                self.telemetry(&mut runtime)?
            };
            let session = runtime.session.as_ref().map_err(Clone::clone)?;
            signals.screen_hidden |= session.screen_hidden;
            signals.takeover_active |= session.takeover.kind != "none" || session.countdown.active;
            signals.dark_takeover |= (session.takeover.kind != "none" || session.countdown.active)
                && session.takeover.media_path.is_none();
            let alerts = watchdog.eval(&signals)?;
            runtime.watchdog = watchdog;
            return Ok(json!({"alerts":alerts,"signals":signals}));
        }
        if op == "watchdog_handle" {
            let action = args["action"].as_str().ok_or("Alert action required")?;
            let alert = runtime
                .watchdog
                .handle(args["id"].as_str().ok_or("Alert id required")?, action)?;
            if action == "fix" {
                let kind = alert.fix_kind.as_deref().unwrap();
                drop(runtime);
                self.fix_watchdog(kind)?;
                return Ok(json!({"alert":alert,"fix_requested":true}));
            }
            return Ok(json!(alert));
        }
        let before = runtime.session.as_ref().map_err(Clone::clone)?.clone();
        let mut next = before.clone();
        let mut args = args;
        if op == "marker_add" && args.get("timestamp_s").is_none() {
            args["timestamp_s"] = json!(self.recording_clock()?);
        }
        if op == "marker_add" && args.get("source").is_none() {
            if let Some(recording) = self.studio.bootstrap()?.recording {
                args["source"] = json!(recording.config.output_path);
            }
        }
        let result = next.apply(op, &args, now, &self.root)?;
        let mut result = result;
        if op == "session_state" {
            result["resume_error"] = json!(runtime.resume_error);
        }
        if matches!(
            op,
            "session_state" | "marker_list" | "sound_list" | "marker_export_sidecar"
        ) {
            return Ok(result);
        }
        if op == "hide_screen" {
            self.apply_privacy(next.screen_hidden, &mut runtime.visibility)?;
        }
        if matches!(op, "takeover_set" | "countdown_set") {
            self.apply_takeover(&next, now)?;
        }
        if op.starts_with("sound_") {
            self.apply_sounds(&before, &next)?;
        }
        if let Err(error) = next.persist(&self.root) {
            // Restore reversible owner-thread effects if the disk transaction fails.
            if op == "hide_screen" {
                let _ = self.apply_privacy(before.screen_hidden, &mut runtime.visibility);
            }
            if matches!(op, "takeover_set" | "countdown_set") {
                let _ = self.apply_takeover(&before, now);
            }
            if op.starts_with("sound_") {
                let _ = self.apply_sounds(&next, &before);
            }
            return Err(error);
        }
        runtime.session = Ok(next);
        if matches!(op, "hide_screen" | "takeover_set" | "countdown_set") {
            runtime.resume_error = None;
        }
        Ok(result)
    }
    fn recording_clock(&self) -> StudioResult<f64> {
        let recording =
            serde_json::to_value(self.studio.bootstrap()?.recording).map_err(|e| e.to_string())?;
        if recording["active"] == true {
            let started = recording["started_utc"]
                .as_str()
                .and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok())
                .ok_or("Recording clock unavailable")?;
            Ok(
                (chrono::Utc::now().timestamp_millis() - started.timestamp_millis()).max(0) as f64
                    / 1000.,
            )
        } else {
            recording["duration_ms"]
                .as_u64()
                .map(|v| v as f64 / 1000.)
                .ok_or_else(|| "Start a recording or supply timestamp_s".into())
        }
    }
    fn apply_privacy(
        &self,
        enabled: bool,
        saved: &mut BTreeMap<(String, String), bool>,
    ) -> StudioResult<()> {
        let boot = self.studio.bootstrap()?;
        if enabled {
            for scene in boot.scenes {
                for item in scene.items {
                    if matches!(
                        item.source.kind,
                        obs_bridge::SourceKind::DisplayCapture
                            | obs_bridge::SourceKind::WindowCapture
                    ) || item.source.kind.obs_id() == "game_capture"
                    {
                        let key = (scene.name.clone(), item.source.name.clone());
                        saved.entry(key).or_insert(item.transform.visible);
                        self.studio.raw_tool(
                            "obs_set_scene_item_state".into(),
                            json!({"scene":scene.name,"source":item.source.name,"visible":false}),
                        )?;
                    }
                }
            }
        } else {
            for ((scene, source), visible) in saved.iter() {
                self.studio.raw_tool(
                    "obs_set_scene_item_state".into(),
                    json!({"scene":scene,"source":source,"visible":visible}),
                )?;
            }
            saved.clear();
        }
        Ok(())
    }
    fn overlay_source(
        &self,
        scene: &str,
        name: &str,
        kind: &str,
        settings: Value,
        visible: bool,
        order: i32,
    ) -> StudioResult<()> {
        let exists = self
            .studio
            .bootstrap()?
            .scenes
            .iter()
            .find(|s| s.name == scene)
            .is_some_and(|s| s.items.iter().any(|i| i.source.name == name));
        if exists {
            self.studio.raw_tool(
                "obs_update_source_settings".into(),
                json!({"scene":scene,"source":name,"settings_patch":settings}),
            )?;
        } else {
            self.studio
                .add_source(scene.into(), name.into(), kind.into(), Some(settings))?;
        }
        self.studio.raw_tool(
            "obs_set_scene_item_state".into(),
            json!({"scene":scene,"source":name,"visible":visible,"order_position":order}),
        )?;
        Ok(())
    }
    fn apply_takeover(&self, state: &SessionStudio, now: f64) -> StudioResult<()> {
        crate::security::validate_paths(
            &json!({"media_path":state.takeover.media_path}),
            &self.root,
        )?;
        let visible = state.takeover.kind != "none" || state.countdown.active;
        let title = if state.countdown.active {
            let remaining = (state.countdown.duration_s - (now - state.countdown.started_s))
                .max(0.)
                .ceil() as u64;
            format!(
                "{}  {:02}:{:02}",
                state.countdown.title,
                remaining / 60,
                remaining % 60
            )
        } else if !state.takeover.title.is_empty() {
            state.takeover.title.clone()
        } else {
            match state.takeover.kind.as_str() {
                "brb" => "Be right back",
                "starting_soon" => "Starting soon",
                _ => "",
            }
            .into()
        };
        for scene in self.studio.bootstrap()?.scenes {
            let prefix = format!("Studio takeover {}", scene.id);
            self.overlay_source(
                &scene.name,
                &format!("{prefix} background"),
                "color",
                json!({"color":4279242768u32,"width":1920,"height":1080}),
                visible,
                10000,
            )?;
            if let Some(path) = &state.takeover.media_path {
                self.overlay_source(&scene.name, &format!("{prefix} media"), if PathBuf::from(path).extension().is_some_and(|s| ["png","jpg","jpeg"].iter().any(|e| s.eq_ignore_ascii_case(e))) { "image" } else { "media" }, json!({"file":path,"local_file":path,"is_local_file":true,"looping":true,"close_when_inactive":true}), visible, 10001)?;
            } else if scene
                .items
                .iter()
                .any(|i| i.source.name == format!("{prefix} media"))
            {
                self.studio.raw_tool(
                    "obs_set_scene_item_state".into(),
                    json!({"scene":scene.name,"source":format!("{prefix} media"),"visible":false}),
                )?;
            }
            self.overlay_source(
                &scene.name,
                &format!("{prefix} title"),
                "text",
                json!({"text":title,"color":4294967295u32,"font":{"face":"Arial","size":64}}),
                visible,
                10002,
            )?;
        }
        Ok(())
    }
    pub(super) fn refresh_takeover(&self) -> StudioResult<()> {
        let runtime = self.creator.lock().unwrap();
        let state = runtime.session.as_ref().map_err(Clone::clone)?;
        if state.takeover.kind != "none" || state.countdown.active {
            self.apply_takeover(state, session_now())?;
        }
        Ok(())
    }
    fn restore_session_outputs(&self) -> StudioResult<()> {
        let mut runtime = self.creator.lock().unwrap();
        let state = runtime.session.as_ref().map_err(Clone::clone)?.clone();
        if state.screen_hidden {
            self.apply_privacy(true, &mut runtime.visibility)?;
        }
        if state.takeover.kind != "none" || state.countdown.active {
            self.apply_takeover(&state, session_now())?;
        }
        Ok(())
    }
    fn apply_sounds(&self, before: &SessionStudio, after: &SessionStudio) -> StudioResult<()> {
        for scene in self.studio.bootstrap()?.scenes {
            for old in &before.sounds {
                if !after.sounds.iter().any(|p| p.id == old.id && p.playing) {
                    let name = format!("Studio sound {} {}", scene.id, old.id);
                    if scene.items.iter().any(|i| i.source.name == name) {
                        self.studio.raw_tool(
                            "obs_set_scene_item_state".into(),
                            json!({"scene":scene.name,"source":name,"visible":false}),
                        )?;
                    }
                }
            }
            for pad in &after.sounds {
                if !pad.playing || before.sounds.iter().any(|old| old == pad) {
                    continue;
                }
                crate::security::validate_paths(&json!({"local_file":pad.path}), &self.root)?;
                let name = format!("Studio sound {} {}", scene.id, pad.id);
                if scene.items.iter().any(|i| i.source.name == name) {
                    self.studio.raw_tool(
                        "obs_set_scene_item_state".into(),
                        json!({"scene":scene.name,"source":name,"visible":false}),
                    )?;
                }
                self.overlay_source(&scene.name, &name, "media", json!({"local_file":pad.path,"is_local_file":true,"looping":pad.mode == "loop","restart_on_activate":true,"close_when_inactive":true}), true, 0)?;
                self.studio.raw_tool(
                    "obs_set_audio_mixer".into(),
                    json!({"source":name,"gain_db":pad.volume_db,"muted":false,"tracks":[1,3]}),
                )?;
            }
        }
        Ok(())
    }
    fn tick_countdown(&self) -> StudioResult<()> {
        let mut runtime = self.creator.lock().unwrap();
        let now = session_now();
        let state = runtime.session.as_ref().map_err(Clone::clone)?;
        if state.countdown.active {
            let remaining = (state.countdown.duration_s - (now - state.countdown.started_s))
                .max(0.)
                .ceil() as u64;
            if runtime.last_countdown != Some(remaining) {
                self.apply_takeover(state, now)?;
                runtime.last_countdown = Some(remaining);
            }
        }
        Ok(())
    }
    fn fix_watchdog(&self, kind: &str) -> StudioResult<()> {
        match kind {
            "show_screen" => {
                self.creator_request("hide_screen", json!({"enabled":false}))?;
            }
            "clear_takeover" => {
                self.creator_request("takeover_set", json!({"kind":"none"}))?;
                self.creator_request(
                    "countdown_set",
                    json!({"title":"","duration_s":0,"active":false}),
                )?;
            }
            "unmute_mic" => {
                for mic in self
                    .studio
                    .bootstrap()?
                    .sources
                    .into_iter()
                    .filter(|s| s.kind == obs_bridge::SourceKind::AudioInput)
                {
                    self.studio.raw_tool(
                        "obs_set_audio_mixer".into(),
                        json!({"source":mic.name,"muted":false}),
                    )?;
                }
            }
            "retry_capture" => {
                let boot = self.studio.bootstrap()?;
                for source in boot.sources.into_iter().filter(|s| {
                    matches!(
                        s.kind,
                        obs_bridge::SourceKind::CameraDshow
                            | obs_bridge::SourceKind::DroidCam
                            | obs_bridge::SourceKind::DisplayCapture
                            | obs_bridge::SourceKind::WindowCapture
                    )
                }) {
                    self.studio.raw_tool("obs_update_source_settings".into(), json!({"scene":boot.active_scene,"source":source.name,"settings_patch":source.settings}))?;
                }
            }
            "reconnect_destination" => {
                let configs = {
                    let data = self.data.lock().unwrap();
                    if data.active.is_empty() {
                        return Err("No active destinations to reconnect".into());
                    }
                    data.active
                        .iter()
                        .map(|id| {
                            let config = data
                                .destinations
                                .get(id)
                                .ok_or("Active destination configuration is unavailable")?;
                            let key = unprotect(
                                data.keys
                                    .get(id)
                                    .ok_or("Active destination key is unavailable")?,
                            )?;
                            Ok((id.clone(), config.clone(), key))
                        })
                        .collect::<StudioResult<Vec<_>>>()?
                };
                for (id, config, key) in configs {
                    self.studio
                        .native_gateway("phase6_stop_destination".into(), json!({"id":id}))?;
                    if let Err(error) = self.studio.native_gateway(
                        "phase6_start_destination".into(),
                        json!({"id":id,"server_url":config["server_url"],"stream_key":key}),
                    ) {
                        self.data
                            .lock()
                            .unwrap()
                            .active
                            .retain(|active| active != &id);
                        return Err(error);
                    }
                }
            }
            _ => return Err("No automatic fix available".into()),
        }
        Ok(())
    }
    fn save_clip(&self, args: Value) -> StudioResult<Value> {
        let runtime = self.creator.lock().unwrap();
        let state = runtime.session.as_ref().map_err(Clone::clone)?;
        if !state.replay.enabled {
            return Err("Enable replay clips first".into());
        }
        let seconds = args["seconds"]
            .as_u64()
            .unwrap_or(state.replay.default_seconds.into());
        if ![30, 60].contains(&seconds) {
            return Err("Choose a 30 or 60 second clip".into());
        }
        drop(runtime);
        let rows = self.phase7("recordings", json!({}))?;
        let file = rows
            .as_array()
            .and_then(|r| r.first())
            .and_then(|r| r["path"].as_str())
            .ok_or("Record a take before saving a replay clip")?;
        self.queue_job(json!({"preset":"export","config":{"file":file,"preset":"clip","seconds":seconds,"tail":true,"clip_mark":true}}))
    }
}
