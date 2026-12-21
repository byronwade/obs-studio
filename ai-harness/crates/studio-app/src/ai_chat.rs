//! Subscription credentials stay in Codex. Only safe account claims cross IPC.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};
pub const MODELS: &[&str] = &["gpt-6.1-sol", "gpt-5.4", "gpt-5.3-codex", "o3"];
pub fn auth_path() -> PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".codex/auth.json")
}
pub fn subscription(path: &Path) -> Value {
    let auth: Value = std::fs::read(path)
        .ok()
        .and_then(|s| serde_json::from_slice(&s).ok())
        .unwrap_or(Value::Null);
    let mode = auth["auth_mode"].as_str().unwrap_or("signed_out");
    fn claims(token: &Value) -> Value {
        token
            .as_str()
            .and_then(|s| s.split('.').nth(1))
            .and_then(|s| URL_SAFE_NO_PAD.decode(s).ok())
            .and_then(|s| serde_json::from_slice(&s).ok())
            .unwrap_or(Value::Null)
    }
    let identity = claims(&auth["tokens"]["id_token"]);
    let access = claims(&auth["tokens"]["access_token"]);
    let present = |key: &str| {
        auth["tokens"][key]
            .as_str()
            .is_some_and(|s| !s.trim().is_empty())
    };
    // An ID token describes identity, not authorization. Codex owns refresh;
    // an expired identity claim must never mark a working OAuth session stale.
    let access_expired = access["exp"]
        .as_i64()
        .is_some_and(|t| t <= chrono::Utc::now().timestamp());
    let refreshable = present("refresh_token");
    let connected =
        mode == "chatgpt" && ((present("access_token") && !access_expired) || refreshable);
    let needs_refresh = mode == "chatgpt" && !connected && present("access_token");
    json!({"connected":connected,"auth_mode":mode,"account_label":identity["email"].as_str().or(identity["name"].as_str()).unwrap_or("ChatGPT account"),
        "needs_refresh":needs_refresh,"status":if connected {"ready"} else if needs_refresh {"reauthenticate"} else {"signed_out"},"models":MODELS,"availability":"Local OAuth credentials available; model entitlement is checked by Codex on each turn"})
}
pub fn codex_command() -> Command {
    // Invoke the actual executable, never cmd.exe with user-controlled prompt text.
    let root = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default())
        .join("npm/node_modules/@openai/codex");
    let native = root
        .join("node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/codex/codex.exe");
    let mut c = if native.is_file() {
        Command::new(native)
    } else {
        let mut c = Command::new("node");
        c.arg(root.join("bin/codex.js"));
        c
    };
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c
}
/// Pipes are drained concurrently and capped, so a child cannot deadlock on a full pipe.
pub fn bounded_process(
    mut command: Command,
    input: String,
    timeout: Duration,
) -> Result<String, String> {
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command
        .spawn()
        .map_err(|_| "Could not launch local runtime".to_string())?;
    let mut stdin = child.stdin.take().unwrap();
    let writer = std::thread::spawn(move || {
        let _ = stdin.write_all(input.as_bytes());
    });
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    fn drain(reader: impl Read) -> Vec<u8> {
        let mut keep = Vec::new();
        let mut reader = reader;
        let mut b = [0u8; 4096];
        while let Ok(n) = reader.read(&mut b) {
            if n == 0 {
                break;
            }
            let remain = 1_048_576usize.saturating_sub(keep.len());
            keep.extend_from_slice(&b[..n.min(remain)]);
        }
        keep
    }
    let out = std::thread::spawn(move || drain(stdout));
    let err = std::thread::spawn(move || drain(stderr));
    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        if let Some(s) = child.try_wait().map_err(|e| e.to_string())? {
            break s;
        }
        if start.elapsed() > timeout {
            timed_out = true;
            let _ = child.kill();
            break child.wait().map_err(|e| e.to_string())?;
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let _ = writer.join();
    let stdout = out.join().unwrap_or_default();
    let _ = err.join();
    if timed_out {
        return Err("Local runtime timed out".into());
    }
    if !status.success() {
        return Err("Local runtime rejected the request. Check sign-in, model entitlement, and runtime availability.".into());
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}
pub fn plan_turn(model: &str, prompt: &str, tools: Value, context: Value) -> Result<Value, String> {
    if !MODELS.contains(&model) {
        return Err("Unsupported model".into());
    }
    if subscription(&auth_path())["connected"] != true {
        return Err("Sign in to ChatGPT with Codex first".into());
    }
    let mut cmd = codex_command();
    cmd.args([
        "exec",
        "--ignore-user-config",
        "--ephemeral",
        "--sandbox",
        "read-only",
        "--json",
        "--model",
        model,
        "--output-schema",
    ])
    .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../studio-ui/ai-response.schema.json"))
    .arg("-")
    .current_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let input=format!("You are the LogicCut Studio assistant. Do not run shell tools or read files. Return JSON only, conforming to the supplied schema. Propose up to 8 Studio tool calls from the provided catalog. Never invent tool names. For questions answer concisely. Catalog: {tools}\nStudio context: {context}\nUser: {prompt}");
    let output = bounded_process(cmd, input, Duration::from_secs(90))?;
    let result = output
        .lines()
        .filter_map(|s| serde_json::from_str::<Value>(s).ok())
        .filter(|v| v["type"] == "item.completed" && v["item"]["type"] == "agent_message")
        .next_back()
        .ok_or("Codex returned no assistant response")?;
    serde_json::from_str(result["item"]["text"].as_str().unwrap_or(""))
        .map_err(|_| "Codex returned an invalid Studio response".into())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn subscription_reader_never_exposes_tokens() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("auth.json");
        let claim = URL_SAFE_NO_PAD.encode(br#"{"email":"byron@example.test","exp":1}"#);
        std::fs::write(&p,json!({"auth_mode":"chatgpt","tokens":{"access_token":"secret-access","refresh_token":"secret-refresh","account_id":"secret-account","id_token":format!("x.{claim}.y")}}).to_string()).unwrap();
        let v = subscription(&p);
        assert_eq!(v["connected"], true);
        assert_eq!(v["account_label"], "byron@example.test");
        assert_eq!(v["needs_refresh"], false);
        assert_eq!(v["status"], "ready");
        assert!(!v.to_string().contains("secret"));
    }
    #[test]
    fn malformed_and_missing_auth_are_signed_out() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("auth.json");
        assert_eq!(subscription(&p)["connected"], false);
        std::fs::write(&p, "invalid").unwrap();
        assert_eq!(subscription(&p)["connected"], false);
    }
    #[test]
    fn expired_access_can_refresh_but_unusable_sessions_require_sign_in() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("auth.json");
        let claim = URL_SAFE_NO_PAD.encode(br#"{"exp":1}"#);
        let mut auth =
            json!({"auth_mode":"chatgpt","tokens":{"access_token":format!("x.{claim}.y")}});
        std::fs::write(&p, auth.to_string()).unwrap();
        assert_eq!(subscription(&p)["connected"], false);
        assert_eq!(subscription(&p)["needs_refresh"], true);
        auth["tokens"]["refresh_token"] = json!("private-refresh");
        std::fs::write(&p, auth.to_string()).unwrap();
        assert_eq!(subscription(&p)["connected"], true);
        assert!(!subscription(&p).to_string().contains("private-refresh"));
        auth["auth_mode"] = json!("signed_out");
        std::fs::write(&p, auth.to_string()).unwrap();
        assert_eq!(subscription(&p)["connected"], false);
        std::fs::write(&p, json!({"auth_mode":"chatgpt","tokens":{}}).to_string()).unwrap();
        assert_eq!(subscription(&p)["status"], "signed_out");
    }
    #[test]
    fn unsupported_model_rejected_before_process() {
        assert!(plan_turn("invented", "hi", json!([]), json!({})).is_err())
    }
}
