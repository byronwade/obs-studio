//! Narrow MCP config merge. Never reads credentials or runs the configured binary.
use crate::{security, StudioResult};
use serde_json::{json, Value};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

fn config_path(target: &str) -> StudioResult<PathBuf> {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .ok_or("Home directory unavailable")?;
    let appdata = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| home.join("AppData/Roaming"));
    match target {
        "claude_desktop" => Ok(appdata.join("Claude/claude_desktop_config.json")),
        "cursor" => Ok(home.join(".cursor/mcp.json")),
        "codex" => Ok(home.join(".codex/config.toml")),
        "vscode" => Ok(appdata.join("Code/User/mcp.json")),
        _ => Err("Choose claude_desktop, cursor, codex or vscode".into()),
    }
}
fn root() -> PathBuf {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap();
    let text = path.to_string_lossy();
    PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(&text))
}
fn entry(target: &str, bin: &Path) -> Value {
    let mut value = json!({"command":bin,"args":["--studio-root",root()]});
    if target == "vscode" {
        value["type"] = json!("stdio");
    }
    value
}
fn commented_toml(text: &str) -> bool {
    let mut quote = None;
    let mut escape = false;
    for ch in text.chars() {
        if escape {
            escape = false;
            continue;
        }
        if quote == Some('"') && ch == '\\' {
            escape = true;
            continue;
        }
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            }
        } else if ch == '"' || ch == '\'' {
            quote = Some(ch);
        } else if ch == '#' {
            return true;
        }
    }
    false
}
fn merge(target: &str, old: &str, bin: &Path) -> StudioResult<String> {
    let entry = entry(target, bin);
    if target == "codex" {
        if commented_toml(old) {
            return Err(
                "Commented TOML is left untouched; merge the displayed snippet manually".into(),
            );
        }
        let mut doc = old
            .parse::<toml_edit::DocumentMut>()
            .map_err(|_| "Unparseable TOML; config left untouched")?;
        if doc.get("mcp_servers").is_some_and(|v| !v.is_table_like()) {
            return Err("mcp_servers must be a table".into());
        }
        doc["mcp_servers"]["logiccut-studio"] = toml_edit::Item::Table(toml_edit::Table::new());
        doc["mcp_servers"]["logiccut-studio"]["command"] =
            toml_edit::value(bin.to_string_lossy().as_ref());
        let mut args = toml_edit::Array::new();
        for arg in entry["args"].as_array().unwrap() {
            args.push(arg.as_str().unwrap());
        }
        doc["mcp_servers"]["logiccut-studio"]["args"] = toml_edit::value(args);
        Ok(doc.to_string())
    } else {
        let mut value: Value = if old.trim().is_empty() {
            json!({})
        } else {
            serde_json::from_str(old)
                .map_err(|_| "Unparseable or commented JSON; config left untouched")?
        };
        let object = value
            .as_object_mut()
            .ok_or("Config must be a JSON object")?;
        let key = if target == "vscode" {
            "servers"
        } else {
            "mcpServers"
        };
        let servers = object
            .entry(key)
            .or_insert(json!({}))
            .as_object_mut()
            .ok_or("MCP servers must be an object")?;
        servers.insert("logiccut-studio".into(), entry);
        serde_json::to_string_pretty(&value).map_err(|e| e.to_string())
    }
}
pub fn plan(target: &str, mcp_bin_path: &Path) -> StudioResult<Value> {
    let path = config_path(target)?;
    security::validate_paths(&json!({"mcp_bin_path":mcp_bin_path}), &root())?;
    let snippet = merge(target, "", mcp_bin_path)?;
    let status = if path.exists() {
        match read_config(&path).and_then(|text| merge(target, &text, mcp_bin_path)) {
            Ok(_) => "ready_to_merge",
            Err(_) => "manual_merge_required",
        }
    } else {
        "ready_to_create"
    };
    Ok(json!({"target":target,"config_path":path,"snippet":snippet,"status":status,"writes":false}))
}
fn read_config(path: &Path) -> StudioResult<String> {
    refuse_links(path)?;
    if std::fs::metadata(path).map_err(|e| e.to_string())?.len() > 2_000_000 {
        return Err("Config exceeds 2 MB".into());
    }
    std::fs::read_to_string(path).map_err(|_| "Config is not UTF-8".into())
}
fn refuse_links(path: &Path) -> StudioResult<()> {
    for p in path.ancestors() {
        if let Ok(meta) = std::fs::symlink_metadata(p) {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if meta.file_attributes() & 0x400 != 0 {
                    return Err("Config links and junctions are refused".into());
                }
            }
            if meta.file_type().is_symlink() {
                return Err("Config links are refused".into());
            }
        }
    }
    Ok(())
}
pub fn install(
    target: &str,
    mcp_bin_path: &Path,
    override_path: Option<PathBuf>,
) -> StudioResult<Value> {
    let mut result = plan(target, mcp_bin_path)?;
    let path = if let Some(path) = override_path {
        security::validate_paths(&json!({"override_path":path}), &root())?;
        path
    } else {
        config_path(target)?
    };
    refuse_links(&path)?;
    let old = if path.exists() {
        Some(read_config(&path)?)
    } else {
        None
    };
    let merged = merge(target, old.as_deref().unwrap_or(""), mcp_bin_path)?;
    let parent = path.parent().ok_or("Config directory missing")?;
    std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    // Exclusive lock serializes Studio installer invocations. Never take over a stale lock.
    let lock_path = path.with_extension("logiccut-lock");
    let lock = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock_path)
        .map_err(|_| "Config installation already in progress")?;
    let operation = (|| {
        if old.as_deref()
            != if path.exists() {
                Some(read_config(&path)?)
            } else {
                None
            }
            .as_deref()
        {
            return Err("Config changed during planning; retry installation".into());
        }
        let mut backup = None;
        if let Some(old) = &old {
            let name = format!(
                "{}.logiccut-{}-{}.bak",
                path.file_name().unwrap().to_string_lossy(),
                chrono::Utc::now().format("%Y%m%dT%H%M%S%3f"),
                uuid::Uuid::new_v4()
            );
            let destination = parent.join(name);
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&destination)
                .map_err(|e| e.to_string())?;
            file.write_all(old.as_bytes()).map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            backup = Some(destination);
        }
        let pending = path.with_extension(format!("logiccut-{}.pending", uuid::Uuid::new_v4()));
        let publish = (|| {
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&pending)
                .map_err(|e| e.to_string())?;
            file.write_all(merged.as_bytes())
                .map_err(|e| e.to_string())?;
            file.sync_all().map_err(|e| e.to_string())?;
            drop(file);
            std::fs::rename(&pending, &path).map_err(|e| e.to_string())
        })();
        if publish.is_err() {
            let _ = std::fs::remove_file(&pending);
        }
        publish?;
        let prefix = format!("{}.logiccut-", path.file_name().unwrap().to_string_lossy());
        let mut backups: Vec<_> = std::fs::read_dir(parent)
            .map_err(|e| e.to_string())?
            .flatten()
            .filter(|e| {
                e.file_type().is_ok_and(|t| t.is_file())
                    && e.file_name().to_string_lossy().starts_with(&prefix)
                    && e.file_name().to_string_lossy().ends_with(".bak")
            })
            .collect();
        backups.sort_by_key(|e| e.file_name());
        let remove_count = backups.len().saturating_sub(3);
        for entry in backups.into_iter().take(remove_count) {
            std::fs::remove_file(entry.path()).map_err(|e| e.to_string())?;
        }
        result["config_path"] = json!(path);
        result["backup"] = json!(backup);
        result["status"] = json!("installed");
        result["writes"] = json!(true);
        Ok(result)
    })();
    drop(lock);
    let _ = std::fs::remove_file(lock_path);
    operation
}
