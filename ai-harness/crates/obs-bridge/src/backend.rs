use crate::*;
use std::collections::BTreeMap;

pub trait StudioBackend {
    fn pending_hotkeys(&mut self) -> Vec<String> {
        vec![]
    }
    /// Phase 3 native dispatch. Implementors must not acknowledge an unexecuted operation.
    fn feature(&mut self, op: &str, _args: &serde_json::Value) -> Result<serde_json::Value> {
        Err(Error::Native(format!(
            "{op} is unavailable on this backend"
        )))
    }
    fn capabilities(&self) -> serde_json::Value {
        serde_json::json!({"source_types":[],"filter_types":[],"transition_types":[],"encoder_types":[],"output_types":[],"service_types":[],"available":false})
    }

    /// Most recent measured source peak in dBFS, None when unavailable/stale.
    fn source_peak_db(&self, _source_id: &str) -> Option<f32> {
        None
    }
    fn name(&self) -> &str;
    fn obs_version(&self) -> String;
    fn create_scene(&mut self, scene: &SceneInfo) -> Result<()>;
    fn select_scene(&mut self, _scene_id: &str) -> Result<()> {
        Ok(())
    }
    fn update_filter(
        &mut self,
        _source_id: &str,
        _filter: &FilterSpec,
        _enabled: bool,
    ) -> Result<()> {
        Ok(())
    }
    fn add_source(&mut self, scene_id: &str, item: &SceneItem) -> Result<()>;
    fn set_transform(&mut self, item_id: &str, transform: &TransformSpec) -> Result<()>;
    fn add_filter(&mut self, source_id: &str, filter: &FilterSpec) -> Result<()>;
    fn set_audio_tracks(&mut self, source_id: &str, config: &AudioTrackConfig) -> Result<()>;
    fn start_recording(&mut self, config: &RecordingConfig) -> Result<()>;
    fn stop_recording(&mut self) -> Result<()>;
}
/// Complete in-memory execution. Does not fabricate a media recording on disk.
#[derive(Default, Debug)]
pub struct MockBackend {
    pub scenes: BTreeMap<String, SceneInfo>,
    pub recording: Option<RecordingConfig>,
    pub operations: Vec<String>,
}
impl MockBackend {
    fn item_mut(&mut self, id: &str) -> Result<&mut SceneItem> {
        self.scenes
            .values_mut()
            .flat_map(|s| s.items.iter_mut())
            .find(|i| i.id == id || i.source.id == id)
            .ok_or_else(|| Error::NotFound(id.into()))
    }
}
impl StudioBackend for MockBackend {
    fn capabilities(&self) -> serde_json::Value {
        serde_json::json!({"source_types":SOURCES,"filter_types":FILTERS,"transition_types":TRANSITIONS,"encoder_types":ENCODERS,"output_types":["rtmp_output","whip_output","ffmpeg_mpegts_muxer","virtualcam_output","replay_buffer"],"service_types":["rtmp_custom","whip_custom"],"available":false,"simulated":true})
    }
    fn feature(&mut self, op: &str, args: &serde_json::Value) -> Result<serde_json::Value> {
        self.operations
            .push(format!("{op}:{}", redact(args.clone())));
        Ok(serde_json::Value::Null)
    }

    fn select_scene(&mut self, scene_id: &str) -> Result<()> {
        if !self.scenes.contains_key(scene_id) {
            return Err(Error::NotFound(scene_id.into()));
        }
        self.operations.push(format!("select_scene:{scene_id}"));
        Ok(())
    }
    fn update_filter(&mut self, source_id: &str, filter: &FilterSpec, enabled: bool) -> Result<()> {
        let source = &mut self.item_mut(source_id)?.source;
        source.filters.retain(|f| f.name != filter.name);
        if enabled {
            source.filters.push(filter.clone());
        }
        self.operations.push("update_filter".into());
        Ok(())
    }
    fn name(&self) -> &str {
        "mock"
    }
    fn obs_version(&self) -> String {
        "33.0.3 (mock)".into()
    }
    fn create_scene(&mut self, scene: &SceneInfo) -> Result<()> {
        self.scenes.insert(scene.id.clone(), scene.clone());
        self.operations.push("create_scene".into());
        Ok(())
    }
    fn add_source(&mut self, scene_id: &str, item: &SceneItem) -> Result<()> {
        self.scenes
            .get_mut(scene_id)
            .ok_or_else(|| Error::NotFound(scene_id.into()))?
            .items
            .push(item.clone());
        self.operations.push("add_source".into());
        Ok(())
    }
    fn set_transform(&mut self, id: &str, t: &TransformSpec) -> Result<()> {
        t.validate()?;
        let scene = self
            .scenes
            .values_mut()
            .find(|s| s.items.iter().any(|i| i.id == id))
            .ok_or_else(|| Error::NotFound(id.into()))?;
        apply_transform(&mut scene.items, id, t.clone())?;
        self.operations.push("set_transform".into());
        Ok(())
    }
    fn add_filter(&mut self, id: &str, f: &FilterSpec) -> Result<()> {
        self.item_mut(id)?.source.filters.push(f.clone());
        self.operations.push("add_filter".into());
        Ok(())
    }
    fn set_audio_tracks(&mut self, id: &str, a: &AudioTrackConfig) -> Result<()> {
        a.validate()?;
        self.item_mut(id)?.source.audio = a.clone();
        self.operations.push("set_audio_tracks".into());
        Ok(())
    }
    fn start_recording(&mut self, c: &RecordingConfig) -> Result<()> {
        c.validate()?;
        if self.recording.is_some() {
            return Err(Error::State("already recording".into()));
        }
        self.recording = Some(c.clone());
        self.operations.push("start_recording".into());
        Ok(())
    }
    fn stop_recording(&mut self) -> Result<()> {
        if self.recording.take().is_none() {
            return Err(Error::State("not recording".into()));
        }
        self.operations.push("stop_recording".into());
        Ok(())
    }
}
