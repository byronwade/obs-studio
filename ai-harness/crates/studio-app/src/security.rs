//! Shared policy for HTTP, native IPC, AI tools and media workers.
use crate::StudioResult;
use serde_json::Value;
use std::{
    path::Path,
    sync::{Mutex, OnceLock},
};
use subtle::ConstantTimeEq;

pub const CSP: &str = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; font-src 'self'; img-src 'self' data: blob: http://127.0.0.1:*; connect-src 'self' ipc: http://ipc.localhost; base-uri 'none'; frame-ancestors 'none'; form-action 'none'; object-src 'none'";
pub fn token_equal(a: &str, b: &str) -> bool {
    bool::from(a.as_bytes().ct_eq(b.as_bytes()))
}
fn origins() -> &'static Mutex<Vec<String>> {
    static ORIGINS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    ORIGINS.get_or_init(|| {
        Mutex::new(vec![
            "http://tauri.localhost".into(),
            "https://tauri.localhost".into(),
            "tauri://localhost".into(),
        ])
    })
}
pub fn register_origin(origin: String) {
    origins().lock().unwrap().push(origin);
}
pub fn header<'a>(headers: &'a str, key: &str) -> Result<Option<&'a str>, u16> {
    let mut values = headers
        .lines()
        .skip(1)
        .filter_map(|s| s.split_once(':'))
        .filter(|(k, _)| k.eq_ignore_ascii_case(key));
    let value = values.next().map(|(_, v)| v.trim());
    if values.next().is_some() {
        return Err(400);
    }
    Ok(value)
}
pub fn validate_headers(headers: &str, port: u16, preview: bool) -> Result<(), u16> {
    if header(headers, "host")? != Some(format!("127.0.0.1:{port}").as_str()) {
        return Err(403);
    }
    if header(headers, "transfer-encoding")?.is_some() {
        return Err(400);
    }
    if let Some(length) = header(headers, "content-length")? {
        let n = length.parse::<usize>().map_err(|_| 400u16)?;
        if n > if preview { 0 } else { 65536 } {
            return Err(413);
        }
    }
    if let Some(origin) = header(headers, "origin")? {
        let same = origin == format!("http://127.0.0.1:{port}");
        if !(same || preview && origins().lock().unwrap().iter().any(|s| s == origin)) {
            return Err(403);
        }
    }
    Ok(())
}
fn normal_local(text: &str) -> bool {
    let text = text.replace('\\', "/");
    let absolute = if cfg!(windows) {
        text.as_bytes().get(1) == Some(&b':') && text.as_bytes().get(2) == Some(&b'/')
    } else {
        text.starts_with('/')
    };
    absolute
        && !text.starts_with("//")
        && !text.chars().any(char::is_control)
        && !text
            .split('/')
            .any(|s| s == ".." || s == "." || s.ends_with([' ', '.']))
        && !text.get(3..).unwrap_or("").contains(':')
}
fn contained(path: &Path, root: &Path) -> bool {
    let Ok(root) = root.canonicalize() else {
        return false;
    };
    let mut ancestor = path;
    while !ancestor.exists() {
        let Some(parent) = ancestor.parent() else {
            return false;
        };
        ancestor = parent;
    }
    ancestor.canonicalize().is_ok_and(|p| p.starts_with(root))
}
pub fn validate_paths(value: &Value, root: &Path) -> StudioResult<()> {
    fn walk(value: &Value, root: &Path, depth: usize) -> StudioResult<()> {
        if depth > 32 {
            return Err("Invalid path: nesting limit".into());
        }
        match value {
            Value::Object(o) => {
                for (key, v) in o {
                    let k = key.to_ascii_lowercase();
                    if matches!(
                        k.as_str(),
                        "mcp_bin_path" | "override_path" | "markers_file"
                    ) {
                        if v.is_null() {
                            continue;
                        }
                        let text = v.as_str().ok_or("Invalid path value")?;
                        if !normal_local(text) {
                            return Err("Invalid local config path".into());
                        }
                        let path = Path::new(text);
                        match k.as_str() {
                            "mcp_bin_path" => {
                                let name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
                                if !path.is_file()
                                    || !matches!(name, "logiccut-mcp.exe" | "logiccut-mcp")
                                {
                                    return Err("Select the built logiccut-mcp executable".into());
                                }
                            }
                            "override_path" => {
                                if !path.starts_with(root.join("target"))
                                    || !contained(path, &root.join("target"))
                                    || !matches!(
                                        path.extension().and_then(|s| s.to_str()),
                                        Some("json" | "toml")
                                    )
                                {
                                    return Err(
                                        "Config test overrides must stay inside Studio target"
                                            .into(),
                                    );
                                }
                            }
                            _ => {
                                if !path.is_file()
                                    || path.extension().and_then(|s| s.to_str()) != Some("json")
                                    || !contained(path, &root.join("target/recordings"))
                                {
                                    return Err(
                                        "Marker sidecars must be JSON in target/recordings".into(),
                                    );
                                }
                            }
                        }
                        continue;
                    }
                    if k == "json_or_path" && v.is_string() {
                        return Err(
                            "Invalid path: import a collection object through the Studio interface"
                                .into(),
                        );
                    }
                    let is_path = matches!(
                        k.as_str(),
                        "file"
                            | "path"
                            | "camera"
                            | "mic"
                            | "image_path"
                            | "local_file"
                            | "output"
                            | "output_dir"
                            | "output_path"
                            | "directory"
                            | "script"
                            | "manifest"
                            | "recording"
                    ) || k.ends_with("_path");
                    if let Some(text) = v.as_str().filter(|s| !s.is_empty() && is_path) {
                        if !normal_local(text) {
                            return Err(
                                "Invalid path: choose a normal absolute local media path".into()
                            );
                        }
                        let p = Path::new(text);
                        let output = matches!(
                            k.as_str(),
                            "output" | "output_dir" | "output_path" | "directory"
                        );
                        if output {
                            if !p.starts_with(root.join("target"))
                                || !contained(p, root)
                                || !contained(p, &root.join("target"))
                            {
                                return Err(
                                    "Invalid path: outputs must stay inside Studio target".into()
                                );
                            }
                        } else {
                            let ext = p
                                .extension()
                                .and_then(|e| e.to_str())
                                .unwrap_or("")
                                .to_ascii_lowercase();
                            if ![
                                "mp4", "mkv", "mov", "webm", "avi", "wav", "flac", "mp3", "m4a",
                                "aac", "ogg", "png", "jpg", "jpeg", "cube",
                            ]
                            .contains(&ext.as_str())
                                || !p.is_file()
                            {
                                return Err(
                                    "Invalid path: select an existing media or LUT file".into()
                                );
                            }
                            let resolved = p
                                .canonicalize()
                                .map_err(|_| "Invalid path: inaccessible media")?;
                            if resolved
                                .extension()
                                .and_then(|e| e.to_str())
                                .is_none_or(|e| !e.eq_ignore_ascii_case(&ext))
                            {
                                return Err(
                                    "Invalid path: media links must retain their media extension"
                                        .into(),
                                );
                            }
                        }
                    }
                    walk(v, root, depth + 1)?;
                }
            }
            Value::Array(a) => {
                for v in a {
                    walk(v, root, depth + 1)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    walk(value, root, 0)
}
/// Credentials and capabilities are written only after restricting the container.
pub fn private_path(path: &Path, directory: bool) -> StudioResult<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let user = format!(
            "{}\\{}",
            std::env::var("USERDOMAIN").map_err(|_| "Account domain unavailable")?,
            std::env::var("USERNAME").map_err(|_| "Account name unavailable")?
        );
        let grant = format!("{user}:{}F", if directory { "(OI)(CI)" } else { "" });
        let ok = std::process::Command::new("icacls.exe")
            .arg(path)
            .args(["/inheritance:r", "/grant:r", &grant])
            .creation_flags(0x08000000)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|_| "Could not protect local storage")?;
        if !ok.success() {
            return Err("Could not restrict local storage permissions".into());
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(
            path,
            std::fs::Permissions::from_mode(if directory { 0o700 } else { 0o600 }),
        )
        .map_err(|_| "Could not protect local storage")?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    #[test]
    fn frontend_requires_external_scripts_and_safe_dom_rendering() {
        assert!(!include_str!("../../../studio-ui/studio.js").contains("innerHTML"));
        assert!(CSP.contains("script-src 'self';"));
        assert!(!CSP.contains("unsafe-eval"));
    }
    #[test]
    fn strict_host_origin_and_token() {
        for value in ["127.0.0.1:45.evil.test", "127.0.0.1:456", "evil.test"] {
            assert_eq!(
                validate_headers(
                    &format!("POST /api HTTP/1.1\r\nHost: {value}\r\n"),
                    45,
                    false
                ),
                Err(403)
            );
        }
        assert_eq!(
            validate_headers(
                "POST /api HTTP/1.1\r\nHost: 127.0.0.1:45\r\nOrigin: https://evil.test\r\n",
                45,
                false
            ),
            Err(403)
        );
        assert_eq!(
            header("GET / HTTP/1.1\r\nHost: a\r\nHost: b\r\n", "host"),
            Err(400)
        );
        assert!(token_equal("same", "same"));
        assert!(!token_equal("same", "samp"));
        assert!(!token_equal("", "same"));
    }
    #[test]
    fn paths_reject_traversal_unc_arbitrary_files_and_escaping_links() {
        let d = tempfile::tempdir().unwrap();
        assert!(validate_paths(&json!({"json_or_path":"{\"sources\":[]}"}), d.path()).is_err());
        for path in [
            r"C:\a\..\auth.json",
            r"\\server\share\movie.mp4",
            r"\\?\C:\a\x.mp4",
            r"C:\Users\a\.codex\auth.json",
            "-i",
            "relative.mp4",
        ] {
            assert!(validate_paths(&json!({"config":{"file":path}}), d.path()).is_err());
        }
        assert!(validate_paths(
            &json!({"output_path":d.path().join("outside.mkv")}),
            d.path()
        )
        .is_err());
        let media = d.path().join("a.wav");
        std::fs::write(&media, []).unwrap();
        assert!(validate_paths(&json!({"file":media}), d.path()).is_ok());
    }
}
