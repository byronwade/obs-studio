use crate::{ai_chat::bounded_process, StudioResult};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
pub const REPO: &str = r"C:\Users\bcw19\Documents\Codex\2026-12-11\i-need-a-lot-of-videos\logiccut";
pub fn python() -> PathBuf {
    [".venv/Scripts/python.exe", ".audio-env/Scripts/python.exe"]
        .iter()
        .map(|p| Path::new(REPO).join(p))
        .find(|p| p.is_file())
        .unwrap_or_else(|| "python".into())
}
pub fn inspect() -> Value {
    let root = Path::new(REPO);
    let mut command = Command::new("git");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let health = command
        .args(["-C", REPO, "status", "--porcelain", "--untracked-files=no"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            if o.stdout.is_empty() {
                "clean"
            } else {
                "modified"
            }
        })
        .unwrap_or("unavailable");
    json!({"path":REPO,"available":root.join("lc.py").is_file(),"repo_health":health,"python":python(),
        "environments":[{"name":"Audio","available":root.join(".audio-env/Scripts/python.exe").is_file()},{"name":"Python","available":root.join(".venv/Scripts/python.exe").is_file()}],
        "presets":[{"id":"crispvoice","name":"CrispVoice · −16.0 LUFS"},{"id":"speaker-switch","name":"Multi-cam · active speaker"},{"id":"silence-trim","name":"Silence / approved filler trim"}],"outputs":"ai-harness/target/logiccut-jobs","writes_to_repo":false})
}
pub fn run(root: &Path, id: &str, preset: &str, config: Value) -> StudioResult<Value> {
    if !["crispvoice", "speaker-switch", "silence-trim", "export"].contains(&preset) {
        return Err("Unknown LogicCut preset".into());
    }
    let output = root.join("target/logiccut-jobs").join(id);
    std::fs::create_dir_all(&output).map_err(|e| e.to_string())?;
    let mut command = Command::new(python());
    command
        .arg(root.join("scripts/logiccut_worker.py"))
        .arg(preset)
        .arg(&output)
        .env("PYTHONDONTWRITEBYTECODE", "1")
        .env("OPENBLAS_NUM_THREADS", "1")
        .env("OMP_NUM_THREADS", "1");
    let text = bounded_process(command, config.to_string(), Duration::from_secs(600))?;
    let v: Value = serde_json::from_str(text.trim())
        .map_err(|_| "LogicCut returned invalid result".to_string())?;
    if let Some(e) = v.get("error") {
        return Err(e.as_str().unwrap_or("LogicCut failed").to_string());
    }
    Ok(v)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bridge_inspection_is_read_only_and_has_requested_presets() {
        let v = inspect();
        assert_eq!(v["writes_to_repo"], false);
        assert_eq!(v["presets"].as_array().unwrap().len(), 3);
    }
    #[test]
    fn unknown_preset_does_not_create_job() {
        let d = tempfile::tempdir().unwrap();
        assert!(run(d.path(), "test", "wrong", json!({})).is_err());
        assert!(!d.path().join("target").exists())
    }
}
