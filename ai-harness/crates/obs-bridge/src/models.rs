use crate::{Error, Result};
use chrono::{DateTime, Utc};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    CameraDshow,
    DroidCam,
    DisplayCapture,
    WindowCapture,
    Browser,
    Media,
    Image,
    Color,
    Text,
    AudioInput,
    AudioOutput,
    Custom(String),
}
impl SourceKind {
    pub fn obs_id(&self) -> &str {
        match self {
            Self::CameraDshow => "dshow_input",
            Self::DroidCam => "droidcam_obs",
            Self::DisplayCapture => "monitor_capture",
            Self::WindowCapture => "window_capture",
            Self::Browser => "browser_source",
            Self::Media => "ffmpeg_source",
            Self::Image => "image_source",
            Self::Color => "color_source_v3",
            Self::Text => "text_gdiplus_v3",
            Self::AudioInput => "wasapi_input_capture",
            Self::AudioOutput => "wasapi_output_capture",
            Self::Custom(id) => id,
        }
    }
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum FilterKind {
    Lut,
    ColorCorrection,
    ChromaKey,
    NoiseSuppress,
    Compressor,
    CropPad,
    Custom(String),
}
impl FilterKind {
    pub fn obs_id(&self) -> &str {
        match self {
            Self::Lut => "clut_filter",
            Self::ColorCorrection => "color_filter_v2",
            Self::ChromaKey => "chroma_key_filter_v2",
            Self::NoiseSuppress => "noise_suppress_filter_v2",
            Self::Compressor => "compressor_filter",
            Self::CropPad => "crop_filter",
            Self::Custom(id) => id,
        }
    }
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum BoundsType {
    #[default]
    None,
    Stretch,
    ScaleInner,
    ScaleOuter,
    ScaleToWidth,
    ScaleToHeight,
    MaxOnly,
}
impl BoundsType {
    pub fn obs_value(&self) -> u32 {
        match self {
            Self::None => 0,
            Self::Stretch => 1,
            Self::ScaleInner => 2,
            Self::ScaleOuter => 3,
            Self::ScaleToWidth => 4,
            Self::ScaleToHeight => 5,
            Self::MaxOnly => 6,
        }
    }
}
#[derive(Serialize, Deserialize, Clone, Debug, Default, JsonSchema, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Crop {
    pub left: u32,
    pub top: u32,
    pub right: u32,
    pub bottom: u32,
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct TransformSpec {
    pub pos: [f32; 2],
    pub scale: [f32; 2],
    pub rot: f32,
    pub crop: Crop,
    pub bounds: [f32; 2],
    pub bounds_type: BoundsType,
    pub visible: bool,
    pub order: i32,
}
impl Default for TransformSpec {
    fn default() -> Self {
        Self {
            pos: [0., 0.],
            scale: [1., 1.],
            rot: 0.,
            crop: Crop::default(),
            bounds: [0., 0.],
            bounds_type: BoundsType::None,
            visible: true,
            order: 0,
        }
    }
}
impl TransformSpec {
    pub fn validate(&self) -> Result<()> {
        if self
            .pos
            .iter()
            .chain(self.scale.iter())
            .chain(self.bounds.iter())
            .chain([self.rot].iter())
            .any(|v| !v.is_finite())
            || self.scale.contains(&0.)
            || self.bounds.iter().any(|&v| v < 0.)
            || self.order < 0
            || [
                self.crop.left,
                self.crop.top,
                self.crop.right,
                self.crop.bottom,
            ]
            .iter()
            .any(|&v| v > i32::MAX as u32)
        {
            return Err(Error::Invalid(
                "invalid transform coordinates, crop, scale, bounds, or order".into(),
            ));
        }
        Ok(())
    }
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema, PartialEq)]
#[serde(default, deny_unknown_fields)]
pub struct AudioTrackConfig {
    pub tracks: Vec<u8>,
    pub volume_db: f32,
    pub muted: bool,
    pub sync_offset_ms: i64,
}
impl Default for AudioTrackConfig {
    fn default() -> Self {
        Self {
            tracks: vec![1],
            volume_db: 0.,
            muted: false,
            sync_offset_ms: 0,
        }
    }
}
pub fn tracks_to_mask(tracks: &[u8]) -> Result<u32> {
    let mut mask = 0;
    for &track in tracks {
        if !(1..=6).contains(&track) {
            return Err(Error::Invalid("audio tracks must be in 1..=6".into()));
        }
        let bit = 1 << (track - 1);
        if mask & bit != 0 {
            return Err(Error::Invalid("duplicate audio track".into()));
        }
        mask |= bit;
    }
    Ok(mask)
}
impl AudioTrackConfig {
    pub fn validate(&self) -> Result<()> {
        tracks_to_mask(&self.tracks)?;
        if !self.volume_db.is_finite()
            || !(-96. ..=26.).contains(&self.volume_db)
            || !(-20000..=20000).contains(&self.sync_offset_ms)
        {
            return Err(Error::Invalid(
                "volume must be -96..=26 dB; sync offset -20000..=20000 ms".into(),
            ));
        }
        Ok(())
    }
    pub fn linear_volume(&self) -> f32 {
        10f32.powf(self.volume_db / 20.)
    }
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
pub struct FilterSpec {
    pub name: String,
    pub kind: FilterKind,
    pub settings: Value,
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
pub struct SourceInfo {
    pub id: String,
    pub name: String,
    pub kind: SourceKind,
    pub settings: Value,
    pub filters: Vec<FilterSpec>,
    pub audio: AudioTrackConfig,
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
pub struct SceneItem {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub children: Vec<SceneItem>,
    pub id: String,
    pub source: SourceInfo,
    pub transform: TransformSpec,
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
pub struct SceneInfo {
    pub id: String,
    pub name: String,
    pub items: Vec<SceneItem>,
}

#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum RecordingContainer {
    HybridMp4,
    Mkv,
    Mp4,
    Mov,
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum VideoEncoder {
    NvencH264,
    AmfH264,
    AmfHevc,
    X264,
}
impl VideoEncoder {
    pub fn obs_id(&self) -> &str {
        match self {
            Self::NvencH264 => "obs_nvenc_h264_tex",
            Self::AmfH264 => "h264_texture_amf",
            Self::AmfHevc => "h265_texture_amf",
            Self::X264 => "obs_x264",
        }
    }
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RecordingConfig {
    pub output_path: PathBuf,
    pub container: RecordingContainer,
    pub encoder: VideoEncoder,
    pub audio_tracks: Vec<u8>,
    pub fps: u32,
    pub resolution: [u32; 2],
}
impl RecordingConfig {
    pub fn validate(&self) -> Result<()> {
        validate_c_path(&self.output_path)?;
        if tracks_to_mask(&self.audio_tracks)? == 0 {
            return Err(Error::Invalid(
                "at least one recording audio track is required".into(),
            ));
        }
        if !(1..=240).contains(&self.fps)
            || self
                .resolution
                .iter()
                .any(|&v| !(16..=8192).contains(&v) || v % 2 != 0)
        {
            return Err(Error::Invalid(
                "fps must be 1..=240 and resolution must be even, 16..=8192".into(),
            ));
        }
        let extension = match self.container {
            RecordingContainer::HybridMp4 | RecordingContainer::Mp4 => "mp4",
            RecordingContainer::Mov => "mov",
            RecordingContainer::Mkv => "mkv",
        };
        if self.output_path.extension().and_then(|e| e.to_str()) != Some(extension) {
            return Err(Error::Invalid(format!(
                "container requires .{extension} extension"
            )));
        }
        if self.output_path.exists() || self.manifest_path().exists() {
            return Err(Error::Invalid("recording or sidecar already exists".into()));
        }
        Ok(())
    }
    pub fn manifest_path(&self) -> PathBuf {
        self.output_path.with_extension("studio.json")
    }
}
/// Require a normal, absolute C: path. Reject UNC/device paths, traversal and ADS.
pub fn validate_c_path(path: &Path) -> Result<()> {
    let text = path.to_string_lossy().replace('\\', "/");
    if text.len() < 4
        || !text.get(..3).is_some_and(|s| s.eq_ignore_ascii_case("C:/"))
        || text[3..].split('/').any(|p| {
            p.is_empty()
                || p == "."
                || p == ".."
                || p.ends_with(['.', ' '])
                || p.chars().any(|c| c.is_control() || ":<>\"|?*".contains(c))
        })
    {
        return Err(Error::Invalid(
            "output must be an absolute normal C: path".into(),
        ));
    }
    // Check the nearest existing ancestor, including junctions/symlinks.
    if cfg!(windows) {
        let mut ancestor = path.parent();
        while let Some(p) = ancestor {
            if p.exists() {
                let resolved = p.canonicalize()?;
                let canonical = resolved.to_string_lossy().replace('\\', "/");
                let normal = canonical.strip_prefix("//?/").unwrap_or(&canonical);
                if !normal
                    .get(..3)
                    .is_some_and(|s| s.eq_ignore_ascii_case("C:/"))
                {
                    return Err(Error::Invalid("output parent resolves outside C:".into()));
                }
                break;
            }
            ancestor = p.parent();
        }
    }
    Ok(())
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
pub struct RecordingMarker {
    pub label: String,
    pub offset_ms: u64,
    pub utc: DateTime<Utc>,
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
pub struct RecordingStatus {
    pub active: bool,
    pub config: RecordingConfig,
    pub started_utc: DateTime<Utc>,
    pub stopped_utc: Option<DateTime<Utc>>,
    pub duration_ms: u64,
    pub manifest_path: Option<PathBuf>,
}
#[derive(Serialize, Deserialize, Clone, Debug, JsonSchema)]
pub struct StudioManifest {
    pub format_version: String,
    pub obs_version: String,
    pub backend: String,
    pub recording: RecordingConfig,
    pub audio_sample_rate: u32,
    pub audio_speakers: String,
    pub track_names: BTreeMap<u8, String>,
    pub scenes: Vec<SceneInfo>,
    pub sources: Vec<SourceInfo>,
    pub markers: Vec<RecordingMarker>,
    pub started_utc: DateTime<Utc>,
    pub stopped_utc: DateTime<Utc>,
    pub duration_ms: u64,
}
