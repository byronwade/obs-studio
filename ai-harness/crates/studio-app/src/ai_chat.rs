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
static ACCOUNT: std::sync::Mutex<Option<(PathBuf, Value)>> = std::sync::Mutex::new(None);
pub fn auth_path() -> PathBuf {
    isolated_home()
        .map(|p| p.join("auth.json"))
        .unwrap_or_else(|_| PathBuf::new())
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
    let plan = identity["https://api.openai.com/auth"]["chatgpt_plan_type"]
        .as_str()
        .or(access["https://api.openai.com/auth"]["chatgpt_plan_type"].as_str())
        .filter(|p| {
            [
                "free",
                "plus",
                "pro",
                "promax",
                "team",
                "business",
                "enterprise",
                "edu",
            ]
            .contains(p)
        });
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
    let connected = mode == "chatgpt"
        && ((access.is_object() && present("access_token") && !access_expired) || refreshable);
    let needs_refresh = mode == "chatgpt" && !connected && present("access_token");
    let mut result = json!({"connected":connected,"auth_mode":mode,"plan":plan,"account_label":identity["email"].as_str().or(identity["name"].as_str()).unwrap_or("ChatGPT account"),
        "needs_refresh":needs_refresh,"status":if connected {"ready"} else if needs_refresh {"reauthenticate"} else {"signed_out"},"models":MODELS,"availability":"Local OAuth credentials available; model entitlement is checked by Codex on each turn"});
    if connected {
        if let Some((_, cached)) = ACCOUNT.lock().unwrap().as_ref().filter(|(p, _)| p == path) {
            result["plan"] = cached["plan"].clone();
            result["models"] = cached["models"].clone();
            result["availability"] = cached["verified_by"].clone();
        }
    }
    result
}
pub fn original_auth_path() -> PathBuf {
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap_or_default()).join(".codex/auth.json")
}
pub fn isolated_home() -> Result<PathBuf, String> {
    static INIT: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = INIT.lock().map_err(|_| "Account storage unavailable")?;
    let home = std::env::var_os("LOGICCUT_AUTH_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default())
                .join("LogicCut Studio/Codex")
        });
    // An override can never redirect credential mutations into the shared home.
    let original = original_auth_path().parent().unwrap().to_path_buf();
    if home == original || home.starts_with(&original) {
        return Err("Studio auth storage must be isolated from shared Codex credentials".into());
    }
    std::fs::create_dir_all(&home).map_err(|_| "Cannot create Studio account storage")?;
    if home
        .canonicalize()
        .ok()
        .zip(original.canonicalize().ok())
        .is_some_and(|(h, o)| h.starts_with(o))
        || home
            .join("auth.json")
            .canonicalize()
            .ok()
            .zip(original_auth_path().canonicalize().ok())
            .is_some_and(|(h, o)| h == o)
    {
        return Err("Studio auth storage aliases the shared Codex home".into());
    }
    if !home.join("studio-isolated").exists() {
        crate::security::private_path(&home, true)?;
        if std::env::var_os("LOGICCUT_AUTH_HOME").is_none()
            && original_auth_path().is_file()
            && !home.join("auth.json").exists()
        {
            std::fs::copy(original_auth_path(), home.join("auth.json"))
                .map_err(|_| "Cannot import account into isolated Studio storage")?;
        }
        // Marker also preserves an intentional Studio logout across restarts.
        std::fs::write(home.join("studio-isolated"), [])
            .map_err(|_| "Cannot initialize account storage")?;
    }
    Ok(home)
}
pub fn codex_command() -> Result<Command, String> {
    // Invoke the actual executable, never cmd.exe with user-controlled prompt text.
    let root = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default())
        .join("npm/node_modules/@openai/codex");
    let native = root
        .join("node_modules/@openai/codex-win32-x64/vendor/x86_64-pc-windows-msvc/bin/codex.exe");
    if !native.is_file() {
        return Err("Install the native Codex runtime before connecting Studio".into());
    }
    let mut c = Command::new(native);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    c.env("CODEX_HOME", isolated_home()?).env("RUST_LOG", "off");
    if std::env::var_os("LOGICCUT_AUTH_HOME").is_some() {
        if let Ok(base) = std::env::var("LOGICCUT_TEST_CHATGPT_BASE_URL") {
            if !base.starts_with("http://127.0.0.1:") || base.chars().any(char::is_control) {
                return Err("Mock service must use numeric loopback".into());
            }
            c.args([
                "-c",
                &format!("chatgpt_base_url={}", serde_json::to_string(&base).unwrap()),
            ]);
        }
    }
    if std::env::var_os("LOGICCUT_AUTH_HOME").is_none() {
        for key in [
            "CODEX_APP_SERVER_LOGIN_ISSUER",
            "CODEX_APP_SERVER_LOGIN_CLIENT_ID",
            "CODEX_REFRESH_TOKEN_URL_OVERRIDE",
            "CODEX_REVOKE_TOKEN_URL_OVERRIDE",
        ] {
            c.env_remove(key);
        }
    }
    Ok(c)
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
pub type Progress = std::sync::Arc<dyn Fn(Value) + Send + Sync>;
type Login = (String, std::sync::Arc<std::sync::atomic::AtomicBool>);
static LOGIN: std::sync::Mutex<Option<Login>> = std::sync::Mutex::new(None);
pub fn cancel_login() {
    if let Some((_, stop)) = LOGIN.lock().unwrap().take() {
        stop.store(true, std::sync::atomic::Ordering::Release);
    }
}
pub fn login_start(open_browser: bool) -> Result<Value, String> {
    let mut guard = LOGIN.lock().map_err(|_| "Login state unavailable")?;
    if guard.is_some() {
        return Err("A sign-in is already in progress".into());
    }
    let mut rpc = Rpc::start()?;
    let result = rpc.call(2, "account/login/start", json!({"type":"chatgpt"}))?;
    let url = result["authUrl"]
        .as_str()
        .ok_or("Login URL unavailable")?
        .to_owned();
    let id = result["loginId"]
        .as_str()
        .ok_or("Login identifier unavailable")?
        .to_owned();
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    *guard = Some((id.clone(), stop.clone()));
    drop(guard);
    let task_id = id.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(120);
        while !stop.load(std::sync::atomic::Ordering::Acquire) && Instant::now() < deadline {
            if let Ok(event) = rpc.output.recv_timeout(Duration::from_millis(100)) {
                if event["method"] == "account/login/completed" {
                    break;
                }
            }
        }
        // Drop kills/reaps the child and its callback listener before releasing ownership.
        drop(rpc);
        let mut login = LOGIN.lock().unwrap();
        if login.as_ref().is_some_and(|(id, _)| id == &task_id) {
            *login = None;
        }
    });
    if open_browser {
        if !url.starts_with("https://auth.openai.com/") {
            cancel_login();
            return Err("Unexpected login authority".into());
        }
        #[cfg(windows)]
        unsafe {
            #[link(name = "shell32")]
            extern "system" {
                fn ShellExecuteW(
                    hwnd: *mut std::ffi::c_void,
                    op: *const u16,
                    file: *const u16,
                    args: *const u16,
                    dir: *const u16,
                    show: i32,
                ) -> isize;
            }
            let url: Vec<u16> = url.encode_utf16().chain(Some(0)).collect();
            if ShellExecuteW(
                std::ptr::null_mut(),
                std::ptr::null(),
                url.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            ) <= 32
            {
                cancel_login();
                return Err("Could not open sign-in browser".into());
            }
        }
        return Ok(
            json!({"status":"Sign-in opened in your browser. Refresh account status after signing in."}),
        );
    }
    Ok(json!({"login_id":id,"url":url}))
}

/// Only newline JSON crosses the child boundary; arbitrary child logs are discarded.
pub struct Rpc {
    child: std::process::Child,
    input: std::process::ChildStdin,
    output: std::sync::mpsc::Receiver<Value>,
    reader: Option<std::thread::JoinHandle<()>>,
    started: Instant,
}
impl Rpc {
    pub fn start() -> Result<Self, String> {
        let mut c = codex_command()?;
        c.args([
            "app-server",
            "--listen",
            "stdio://",
            "-c",
            "cli_auth_credentials_store=\"file\"",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
        let mut child = c.spawn().map_err(|_| "Could not start account runtime")?;
        let input = child.stdin.take().unwrap();
        let stdout = child.stdout.take().unwrap();
        let (tx, output) = std::sync::mpsc::sync_channel(256);
        let reader = std::thread::spawn(move || {
            use std::io::BufRead;
            let mut reader = std::io::BufReader::new(stdout);
            loop {
                let mut line = String::new();
                match reader.by_ref().take(1_048_577).read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    _ if line.len() > 1_048_576 => break,
                    _ => {
                        if let Ok(value) = serde_json::from_str(&line) {
                            if tx.send(value).is_err() {
                                break;
                            }
                        }
                    }
                }
            }
        });
        let mut rpc = Self {
            child,
            input,
            output,
            reader: Some(reader),
            started: Instant::now(),
        };
        rpc.call(
            1,
            "initialize",
            json!({"clientInfo":{"name":"logiccut_studio","version":"0.1.0"}}),
        )?;
        rpc.send(json!({"method":"initialized"}))?;
        Ok(rpc)
    }
    pub fn send(&mut self, v: Value) -> Result<(), String> {
        writeln!(self.input, "{v}").map_err(|_| "Account runtime disconnected".to_string())?;
        self.input
            .flush()
            .map_err(|_| "Account runtime disconnected".to_string())
    }
    pub fn recv_event(&mut self) -> Result<Value, String> {
        let left = Duration::from_secs(120)
            .checked_sub(self.started.elapsed())
            .ok_or("Account runtime timed out")?;
        self.output
            .recv_timeout(left)
            .map_err(|_| "Account runtime timed out or disconnected".to_string())
    }
    pub fn call(&mut self, id: u64, method: &str, params: Value) -> Result<Value, String> {
        self.send(json!({"id":id,"method":method,"params":params}))?;
        loop {
            let v = self.recv_event()?;
            if v["id"] == id {
                return if v.get("error").is_some() {
                    Err(format!(
                        "Account runtime rejected {method} ({}); check sign-in and entitlement",
                        v["error"]["code"]
                    ))
                } else {
                    Ok(v["result"].clone())
                };
            }
        }
    }
}
impl Drop for Rpc {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        // Drop receiver before joining a reader blocked by its bounded channel.
        let (_, empty) = std::sync::mpsc::channel();
        let old = std::mem::replace(&mut self.output, empty);
        drop(old);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}
pub fn account_probe() -> Result<Value, String> {
    let mut rpc = Rpc::start()?;
    let account = rpc.call(2, "account/read", json!({"refreshToken":true}))?;
    let models = rpc.call(3, "model/list", json!({"limit":100,"includeHidden":false}))?;
    let names = models["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["model"].as_str())
        .collect::<Vec<_>>();
    let details = json!({"account_type":account["account"]["type"],"plan":account["account"]["planType"],"models":names,"verified_by":"Codex account/read and model/list"});
    *ACCOUNT.lock().unwrap() = Some((auth_path(), details.clone()));
    let mut status = subscription(&auth_path());
    status
        .as_object_mut()
        .unwrap()
        .extend(details.as_object().unwrap().clone());
    Ok(status)
}
fn compact(value: Value) -> Value {
    match value {
        Value::Object(o) => Value::Object(
            o.into_iter()
                .filter(|(k, _)| {
                    !["description", "title", "$schema", "examples"].contains(&k.as_str())
                })
                .map(|(k, v)| (k, compact(v)))
                .collect(),
        ),
        Value::Array(a) => Value::Array(a.into_iter().map(compact).collect()),
        v => v,
    }
}
pub fn plan_turn(model: &str, prompt: &str, tools: Value, context: Value) -> Result<Value, String> {
    plan_turn_stream(model, prompt, tools, context, std::sync::Arc::new(|_| {}))
}
pub fn plan_turn_stream(
    model: &str,
    prompt: &str,
    tools: Value,
    context: Value,
    progress: Progress,
) -> Result<Value, String> {
    let cached = subscription(&auth_path());
    if !cached["models"]
        .as_array()
        .is_some_and(|models| models.iter().any(|v| v == model))
    {
        return Err("Unsupported model".into());
    }
    if subscription(&auth_path())["connected"] != true {
        return Err("Sign in to ChatGPT first".into());
    }
    let mut rpc = Rpc::start()?;
    progress(json!({"type":"progress","stage":"model_started"}));
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let instructions="You control LogicCut Studio through the supplied catalog only. Return the required JSON with up to 8 proposed calls. Do not use shell, files, network or other runtime tools. Never invent names. Answer briefly. Processing edits require a proposal and explicit review before apply.";
    let thread=rpc.call(2,"thread/start",json!({"model":model,"cwd":root,"ephemeral":true,"approvalPolicy":"never","sandbox":"read-only","baseInstructions":instructions,"config":{"features.shell_tool":false,"web_search":"disabled"}}))?;
    let input = format!(
        "Catalog: {}\nStudio: {}\nUser: {prompt}",
        compact(tools),
        obs_bridge::redact(context)
    );
    let schema: Value =
        serde_json::from_str(include_str!("../../../studio-ui/ai-response.schema.json"))
            .map_err(|_| "Invalid AI schema")?;
    rpc.send(json!({"id":3,"method":"turn/start","params":{"threadId":thread["thread"]["id"],"input":[{"type":"text","text":input}],"model":model,"effort":"low","outputSchema":schema}}))?;
    let mut text = String::new();
    loop {
        let v = rpc.recv_event()?;
        if v.get("error").is_some() {
            return Err("AI runtime rejected the turn".into());
        }
        match v["method"].as_str().unwrap_or("") {
            "item/agentMessage/delta" => {
                if let Some(delta) = v["params"]["delta"].as_str() {
                    if text.len() + delta.len() > 65536 {
                        return Err("AI response too large".into());
                    }
                    text.push_str(delta);
                    // Report actual provider output arrival without exposing raw
                    // structured arguments or credential-like content mid-token.
                    progress(
                        json!({"type":"model_delta","characters":delta.chars().count(),"total_characters":text.chars().count()}),
                    );
                }
            }
            "item/completed" => {
                if v["params"]["item"]["type"] == "agentMessage" {
                    if let Some(s) = v["params"]["item"]["text"].as_str() {
                        text = s.to_owned();
                    }
                }
            }
            "turn/completed" => {
                if v["params"]["turn"]["status"] != "completed" {
                    return Err("AI turn did not complete".into());
                }
                break;
            }
            _ => {
                if v.get("id").is_some() && v.get("method").is_some() {
                    rpc.send(json!({"id":v["id"],"error":{"code":-32601,"message":"Runtime tools are disabled; return Studio calls only"}}))?;
                }
            }
        }
    }
    serde_json::from_str(&text).map_err(|_| "AI returned invalid Studio response".into())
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
