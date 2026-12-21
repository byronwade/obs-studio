//! Session annotations and production controls; only derived state lives in target.
use crate::{security, StudioResult};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Marker {
    pub id: String,
    pub timestamp_s: f64,
    pub title: String,
    pub kind: String,
    pub source: String,
}
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SoundPad {
    pub id: String,
    pub name: String,
    pub path: String,
    pub volume_db: f64,
    pub mode: String,
    pub hotkey: Option<u8>,
    #[serde(skip)]
    pub playing: bool,
    #[serde(skip)]
    pub trigger_generation: u64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ReplayConfig {
    pub enabled: bool,
    pub default_seconds: u32,
}
impl Default for ReplayConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            default_seconds: 30,
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Countdown {
    pub title: String,
    pub duration_s: f64,
    pub active: bool,
    pub started_s: f64,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Takeover {
    pub kind: String,
    pub title: String,
    pub media_path: Option<String>,
}
impl Default for Takeover {
    fn default() -> Self {
        Self {
            kind: "none".into(),
            title: String::new(),
            media_path: None,
        }
    }
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SessionStudio {
    pub markers: Vec<Marker>,
    undo: Vec<Vec<Marker>>,
    pub replay: ReplayConfig,
    pub screen_hidden: bool,
    pub takeover: Takeover,
    pub countdown: Countdown,
    pub sounds: Vec<SoundPad>,
}
pub fn title(value: &Value, key: &str) -> StudioResult<String> {
    let s = value[key]
        .as_str()
        .ok_or("A single-line title is required")?
        .trim();
    if s.chars().count() > 120 || s.chars().any(char::is_control) {
        return Err("Use a single line of at most 120 characters".into());
    }
    Ok(s.into())
}
fn seconds(value: &Value, key: &str, max: f64) -> StudioResult<f64> {
    value[key]
        .as_f64()
        .filter(|n| n.is_finite() && *n >= 0. && *n <= max)
        .ok_or_else(|| format!("{key} must be a finite number in 0..{max}"))
}
impl SessionStudio {
    pub fn load(root: &Path) -> StudioResult<Self> {
        let path = root.join("target/session-studio.json");
        if !path.exists() {
            return Ok(Self::default());
        }
        security::validate_paths(&json!({"output_path":path}), root)?;
        let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
        if bytes.len() > 4_000_000 {
            return Err("Session state is too large".into());
        }
        let state: Self = serde_json::from_slice(&bytes)
            .map_err(|_| "Session state is invalid; original retained")?;
        if state.markers.len() > 10000 || state.sounds.len() > 24 {
            return Err("Session state exceeds limits".into());
        }
        for sound in &state.sounds {
            security::validate_paths(&json!({"local_file":sound.path}), root)?;
        }
        Ok(state)
    }
    pub fn persist(&self, root: &Path) -> StudioResult<()> {
        let path = root.join("target/session-studio.json");
        write_state(root, &path, &json!(self), false)
    }
    pub fn snapshot(&self, now: f64) -> Value {
        let mut value = json!(self);
        value["sounds"] = json!(self
            .sounds
            .iter()
            .map(|s| {
                let mut v = json!(s);
                v["playing"] = json!(s.playing);
                v
            })
            .collect::<Vec<_>>());
        value["countdown"]["remaining_s"] = json!(if self.countdown.active {
            (self.countdown.duration_s - (now - self.countdown.started_s).max(0.)).max(0.)
        } else {
            self.countdown.duration_s
        });
        value["undo_available"] = json!(!self.undo.is_empty());
        value.as_object_mut().unwrap().remove("undo");
        value
    }
    fn checkpoint(&mut self) {
        while self.undo.len() >= 20
            || !self.undo.is_empty()
                && self.undo.iter().map(Vec::len).sum::<usize>() + self.markers.len() > 10000
        {
            self.undo.remove(0);
        }
        self.undo.push(self.markers.clone());
    }
    pub fn apply(&mut self, op: &str, args: &Value, now: f64, root: &Path) -> StudioResult<Value> {
        match op {
            "session_state" => return Ok(self.snapshot(now)),
            "marker_list" => return Ok(json!(self.markers)),
            "marker_add" => {
                if self.markers.len() >= 10000 {
                    return Err("Session marker limit reached".into());
                }
                let kind = args["kind"].as_str().unwrap_or("marker");
                if !["marker", "clip_mark"].contains(&kind) {
                    return Err("Invalid marker kind".into());
                }
                let marker = Marker {
                    id: uuid::Uuid::new_v4().to_string(),
                    timestamp_s: seconds(args, "timestamp_s", 604800.)?,
                    title: title(args, "title")?,
                    kind: kind.into(),
                    source: args["source"].as_str().unwrap_or("session").into(),
                };
                self.checkpoint();
                self.markers.push(marker.clone());
                self.markers
                    .sort_by(|a, b| a.timestamp_s.total_cmp(&b.timestamp_s));
                return Ok(json!(marker));
            }
            "marker_rename" | "marker_delete" => {
                let index = self
                    .markers
                    .iter()
                    .position(|m| Some(m.id.as_str()) == args["id"].as_str())
                    .ok_or("Marker not found")?;
                let name = if op == "marker_rename" {
                    Some(title(args, "title")?)
                } else {
                    None
                };
                self.checkpoint();
                if let Some(name) = name {
                    self.markers[index].title = name;
                } else {
                    self.markers.remove(index);
                }
            }
            "marker_undo" => {
                self.markers = self.undo.pop().ok_or("No marker change to undo")?;
            }
            "marker_export_sidecar" => {
                let recording = Path::new(args["recording"].as_str().ok_or("Recording required")?);
                security::validate_paths(&json!({"recording":recording}), root)?;
                let allowed = root
                    .join("target/recordings")
                    .canonicalize()
                    .map_err(|_| "No recordings directory")?;
                if !recording
                    .canonicalize()
                    .map_err(|_| "Recording unavailable")?
                    .starts_with(allowed)
                {
                    return Err("Marker sidecars belong in target/recordings".into());
                }
                let path = recording.with_file_name(format!(
                    "{}.markers.json",
                    recording.file_name().unwrap().to_string_lossy()
                ));
                let marks: Vec<_> = self
                    .markers
                    .iter()
                    .filter(|m| m.source == "session" || Path::new(&m.source) == recording)
                    .collect();
                write_state(root, &path, &json!({"version":1,"markers":marks}), true)?;
                return Ok(json!({"output":path,"markers":marks.len()}));
            }
            "replay_config" => {
                let enabled = args["enabled"].as_bool().ok_or("enabled must be boolean")?;
                let duration = args["default_seconds"]
                    .as_u64()
                    .unwrap_or(self.replay.default_seconds.into());
                if ![30, 60].contains(&duration) {
                    return Err("Replay clips are 30 or 60 seconds".into());
                }
                self.replay = ReplayConfig {
                    enabled,
                    default_seconds: duration as u32,
                };
            }
            "hide_screen" => {
                self.screen_hidden = args["enabled"].as_bool().ok_or("enabled must be boolean")?;
            }
            "takeover_set" => {
                let kind = args["kind"].as_str().ok_or("Takeover kind required")?;
                if !["none", "brb", "starting_soon", "custom"].contains(&kind) {
                    return Err("Invalid takeover kind".into());
                }
                security::validate_paths(args, root)?;
                self.takeover = Takeover {
                    kind: kind.into(),
                    title: if args["title"].is_string() {
                        title(args, "title")?
                    } else {
                        String::new()
                    },
                    media_path: args["media_path"].as_str().map(str::to_owned),
                };
            }
            "countdown_set" => {
                let duration = seconds(args, "duration_s", 86400.)?;
                self.countdown = Countdown {
                    title: title(args, "title")?,
                    duration_s: duration,
                    active: args["active"].as_bool().ok_or("active must be boolean")?,
                    started_s: now,
                };
            }
            "sound_list" => return Ok(self.snapshot(now)["sounds"].clone()),
            "sound_add" | "sound_update" => {
                let existing = self
                    .sounds
                    .iter()
                    .position(|p| Some(p.id.as_str()) == args["id"].as_str());
                if op == "sound_update" && existing.is_none() {
                    return Err("Sound pad not found".into());
                }
                if op == "sound_add" && self.sounds.len() >= 24 {
                    return Err("Soundboard supports at most 24 pads".into());
                }
                let mut row = existing.map(|i| json!(self.sounds[i])).unwrap_or(json!({"id":uuid::Uuid::new_v4().to_string(),"volume_db":0.,"mode":"play_once","hotkey":null}));
                for key in ["name", "path", "volume_db", "mode", "hotkey"] {
                    if let Some(v) = args.get(key) {
                        row[key] = v.clone();
                    }
                }
                let mut pad: SoundPad =
                    serde_json::from_value(row.clone()).map_err(|_| "Invalid sound pad")?;
                if let Some(index) = existing {
                    pad.playing = self.sounds[index].playing;
                    pad.trigger_generation = self.sounds[index].trigger_generation;
                }
                title(&row, "name")?;
                security::validate_paths(&json!({"local_file":pad.path}), root)?;
                if !pad.volume_db.is_finite()
                    || !(-60. ..=12.).contains(&pad.volume_db)
                    || !["play_once", "play_stop", "loop"].contains(&pad.mode.as_str())
                    || pad.hotkey.is_some_and(|v| !(1..=9).contains(&v))
                {
                    return Err("Invalid sound volume, mode or hotkey".into());
                }
                if self
                    .sounds
                    .iter()
                    .any(|p| p.id != pad.id && pad.hotkey.is_some() && p.hotkey == pad.hotkey)
                {
                    return Err("Sound hotkey already assigned".into());
                }
                if let Some(index) = existing {
                    self.sounds[index] = pad;
                } else {
                    self.sounds.push(pad);
                }
            }
            "sound_remove" => {
                let index = self
                    .sounds
                    .iter()
                    .position(|p| Some(p.id.as_str()) == args["id"].as_str())
                    .ok_or("Sound pad not found")?;
                self.sounds.remove(index);
            }
            "sound_play" | "sound_stop" => {
                let pad = self
                    .sounds
                    .iter_mut()
                    .find(|p| Some(p.id.as_str()) == args["id"].as_str())
                    .ok_or("Sound pad not found")?;
                pad.playing = op == "sound_play" && !(pad.playing && pad.mode == "play_stop");
                if pad.playing {
                    pad.trigger_generation = pad.trigger_generation.wrapping_add(1);
                }
            }
            "sound_stop_all" => {
                for pad in &mut self.sounds {
                    pad.playing = false;
                }
            }
            _ => return Err("Unknown session operation".into()),
        }
        Ok(self.snapshot(now))
    }
}
pub fn write_state(root: &Path, path: &Path, value: &Value, exclusive: bool) -> StudioResult<()> {
    std::fs::create_dir_all(root.join("target")).map_err(|e| e.to_string())?;
    security::validate_paths(&json!({"output_path":path}), root)?;
    let bytes = serde_json::to_vec_pretty(value).map_err(|e| e.to_string())?;
    if bytes.len() > 4_000_000 {
        return Err("Session state exceeds 4 MB; export markers before adding more".into());
    }
    if exclusive {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .map_err(|e| e.to_string())?;
        file.write_all(&bytes).map_err(|e| e.to_string())?;
    } else {
        let pending = root
            .join("target")
            .join(format!("session-{}.pending", uuid::Uuid::new_v4()));
        security::validate_paths(&json!({"output_path":pending}), root)?;
        std::fs::write(&pending, bytes).map_err(|e| e.to_string())?;
        let result = std::fs::rename(&pending, path).map_err(|e| e.to_string());
        if result.is_err() {
            let _ = std::fs::remove_file(pending);
        }
        result?;
    }
    Ok(())
}
