use crate::{ai_chat::bounded_process, StudioResult};
use serde_json::{json, Value};
use std::{
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};
pub const REPO: &str = r"C:\Users\bcw19\Documents\Codex\2026-12-11\i-need-a-lot-of-videos\logiccut";
pub fn python() -> PathBuf {
    [".runtime/Scripts/python.exe", ".venv/Scripts/python.exe"]
        .iter()
        .map(|p| Path::new(REPO).join(p))
        .find(|p| p.is_file())
        .unwrap_or_else(|| "python".into())
}
pub fn inspect() -> Value {
    let root = Path::new(REPO);
    // Installation health is unrelated to Git. Probe imports without bytecode,
    // subprocess writes, or loading model weights into the Studio process.
    static READY: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let ready = *READY.get_or_init(|| {
        if !root.join("lc.py").is_file() || !python().is_file() { return false; }
        let mut command = Command::new(python());
        command.args(["-B", "-c", "import importlib.util,sys;sys.path.insert(0,sys.argv[1]);assert all(importlib.util.find_spec(m) for m in ['logiccut','numpy','scipy']);print('ready')", REPO])
            .env("PYTHONDONTWRITEBYTECODE", "1");
        bounded_process(command, String::new(), Duration::from_secs(8)).is_ok_and(|s| s.trim() == "ready")
    });
    json!({"path":REPO,"available":ready,"repo_health":if ready {"ready"} else {"unavailable"},"module_ready":ready,"python":python(),
        "environments":[{"name":"Runtime","available":root.join(".runtime/Scripts/python.exe").is_file()},{"name":"Python","available":root.join(".venv/Scripts/python.exe").is_file()}],
        "presets":[{"id":"crispvoice","name":"CrispVoice · −16.0 LUFS"},{"id":"speaker-switch","name":"Multi-cam · active speaker"},{"id":"silence-trim","name":"Silence / approved filler trim"},{"id":"clean-cut","name":"Clean Cut"},{"id":"condensed","name":"Condensed"}],"outputs":"ai-harness/target/logiccut-jobs","writes_to_repo":false})
}
pub fn run(root: &Path, id: &str, preset: &str, config: Value) -> StudioResult<Value> {
    if uuid::Uuid::parse_str(id).is_err() {
        return Err("Invalid job identifier".into());
    }
    crate::security::validate_paths(&config, root)?;
    if ![
        "crispvoice",
        "speaker-switch",
        "silence-trim",
        "clean-cut",
        "condensed",
        "export",
    ]
    .contains(&preset)
    {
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
        assert_eq!(v["presets"].as_array().unwrap().len(), 5);
    }
    #[test]
    fn unknown_preset_does_not_create_job() {
        let d = tempfile::tempdir().unwrap();
        assert!(run(d.path(), "test", "wrong", json!({})).is_err());
        assert!(!d.path().join("target").exists())
    }
}
