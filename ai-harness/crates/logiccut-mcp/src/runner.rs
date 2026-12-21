use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    io::Read,
    path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LogicCutCommand {
    Intake,
    Greenscreen,
    EditingCraft,
    Render,
}
impl LogicCutCommand {
    pub fn as_str(&self) -> &str {
        match self {
            Self::Intake => "intake",
            Self::Greenscreen => "greenscreen",
            Self::EditingCraft => "editing_craft",
            Self::Render => "render",
        }
    }
}
#[derive(Clone, Debug, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DispatchRequest {
    pub command: LogicCutCommand,
    #[serde(default)]
    pub recording: Option<PathBuf>,
    #[serde(default)]
    pub manifest: Option<PathBuf>,
    #[serde(default)]
    pub args: Vec<String>,
}
pub trait LogicCutRunner {
    fn run(&mut self, request: DispatchRequest) -> Result<Value, String>;
}
#[derive(Default, Debug)]
pub struct MockLogicCutRunner {
    pub calls: Vec<DispatchRequest>,
}
impl LogicCutRunner for MockLogicCutRunner {
    fn run(&mut self, request: DispatchRequest) -> Result<Value, String> {
        self.calls.push(request.clone());
        Ok(json!({"backend":"mock","accepted":true,"request":request}))
    }
}
/// Explicitly configured process runner. No shell interpolation or implicit checkout discovery.
pub struct ProcessLogicCutRunner {
    pub python: PathBuf,
    pub script: PathBuf,
    pub timeout: Duration,
}
impl ProcessLogicCutRunner {
    pub fn new(python: impl Into<PathBuf>, script: impl Into<PathBuf>) -> Self {
        Self {
            python: python.into(),
            script: script.into(),
            timeout: Duration::from_secs(300),
        }
    }
    pub fn from_env() -> Result<Self, String> {
        let script = std::env::var_os("LOGICCUT_SCRIPT")
            .ok_or("set LOGICCUT_SCRIPT to an explicitly authorized lc.py")?;
        Ok(Self::new(
            std::env::var_os("LOGICCUT_PYTHON").unwrap_or_else(|| "python".into()),
            script,
        ))
    }
}
fn drain(mut pipe: impl Read) -> std::io::Result<(String, bool)> {
    let mut retained = Vec::new();
    pipe.by_ref()
        .take(1024 * 1024 + 1)
        .read_to_end(&mut retained)?;
    let truncated = retained.len() > 1024 * 1024;
    retained.truncate(1024 * 1024);
    Ok((String::from_utf8_lossy(&retained).into_owned(), truncated))
}
impl LogicCutRunner for ProcessLogicCutRunner {
    fn run(&mut self, request: DispatchRequest) -> Result<Value, String> {
        if !self.script.is_absolute() || !self.script.is_file() {
            return Err("LOGICCUT_SCRIPT must name an existing absolute Python script".into());
        }
        let mut command = Command::new(&self.python);
        command.arg(&self.script).arg(request.command.as_str());
        if let Some(recording) = &request.recording {
            command.arg(recording);
        }
        if let Some(manifest) = &request.manifest {
            command.arg("--studio-manifest").arg(manifest);
        }
        // Files avoid pipe deadlocks if a CLI descendant inherits stdout/stderr.
        // Capture artifacts and all temporary files remain in the OS C: temp dir.
        let stdout_file =
            tempfile::NamedTempFile::new_in(std::env::temp_dir()).map_err(|e| e.to_string())?;
        let stderr_file =
            tempfile::NamedTempFile::new_in(std::env::temp_dir()).map_err(|e| e.to_string())?;
        command
            .args(&request.args)
            .stdin(Stdio::null())
            .stdout(Stdio::from(
                stdout_file.reopen().map_err(|e| e.to_string())?,
            ))
            .stderr(Stdio::from(
                stderr_file.reopen().map_err(|e| e.to_string())?,
            ));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        let mut child = command.spawn().map_err(|e| e.to_string())?;
        let deadline = Instant::now() + self.timeout;
        let (status, timed_out) = loop {
            match child.try_wait() {
                Ok(Some(status)) => break (status, false),
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                Ok(None) => {
                    let _ = child.kill();
                    break (child.wait().map_err(|e| e.to_string())?, true);
                }
                Err(e) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(e.to_string());
                }
            }
        };
        let (stdout, out_truncated) =
            drain(stdout_file.reopen().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        let (stderr, err_truncated) =
            drain(stderr_file.reopen().map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        if timed_out {
            return Err(format!("LogicCut timed out after {:?}", self.timeout));
        }
        if !status.success() {
            return Err(format!("LogicCut exited with {}: {stderr}", status));
        }
        Ok(
            json!({"backend":"process","exit_code":status.code(),"stdout":stdout,"stderr":stderr,"truncated":out_truncated || err_truncated}),
        )
    }
}
