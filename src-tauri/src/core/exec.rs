use serde::Serialize;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::Instant;

use super::error::{Error, Result};

#[derive(Debug, Clone, Serialize)]
pub struct CmdOutput {
    pub stdout: String,
    pub stderr: String,
    pub code: i32,
    pub success: bool,
    pub duration_ms: u64,
}

/// One entry of the "last N commands" history shown in the UI.
#[derive(Debug, Clone, Serialize)]
pub struct OperationRecord {
    pub id: u64,
    pub ts: String,
    pub command: String,
    pub status: String, // "ok" | "error"
    pub detail: Option<String>,
}

const MAX_HISTORY: usize = 50;

static HISTORY: Mutex<Vec<OperationRecord>> = Mutex::new(Vec::new());
static NEXT_ID: Mutex<u64> = Mutex::new(1);

pub fn history() -> Vec<OperationRecord> {
    HISTORY.lock().unwrap().clone()
}

fn record(command: String, ok: bool, detail: Option<String>) {
    let mut id_guard = NEXT_ID.lock().unwrap();
    let id = *id_guard;
    *id_guard += 1;
    drop(id_guard);

    let mut hist = HISTORY.lock().unwrap();
    hist.push(OperationRecord {
        id,
        ts: chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
        command,
        status: if ok { "ok".into() } else { "error".into() },
        detail,
    });
    let len = hist.len();
    if len > MAX_HISTORY {
        hist.drain(0..len - MAX_HISTORY);
    }
}

fn display_cmd(program: &str, args: &[&str]) -> String {
    let name = std::path::Path::new(program)
        .file_name()
        .map(|f| f.to_string_lossy().into_owned())
        .unwrap_or_else(|| program.to_string());
    format!("{} {}", name, args.join(" "))
}

/// Run a CLI tool to completion, capturing output and recording history.
/// `stdin_text` is piped to the child when provided (license prompts etc.).
pub fn run(program: &str, args: &[&str], stdin_text: Option<&str>) -> Result<CmdOutput> {
    let started = Instant::now();
    let shown = display_cmd(program, args);
    log::info!(target: "exec", "$ {shown}");

    let mut cmd = Command::new(program);
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin_text.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });

    let mut child = cmd.spawn().map_err(|e| {
        record(shown.clone(), false, Some(e.to_string()));
        Error::Other(format!("failed to start {shown}: {e}"))
    })?;

    if let Some(text) = stdin_text {
        use std::io::Write;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
    }

    let out = child.wait_with_output()?;
    let output = CmdOutput {
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        code: out.status.code().unwrap_or(-1),
        success: out.status.success(),
        duration_ms: started.elapsed().as_millis() as u64,
    };

    record(
        shown.clone(),
        output.success,
        if output.success {
            None
        } else {
            Some(truncate(
                &format!("{}\n{}", output.stdout, output.stderr),
                2000,
            ))
        },
    );

    if !output.success {
        log::warn!(target: "exec", "exit {} for {shown}", output.code);
    }
    Ok(output)
}

/// Like `run` but returns Err on non-zero exit.
pub fn run_ok(program: &str, args: &[&str], stdin_text: Option<&str>) -> Result<CmdOutput> {
    let out = run(program, args, stdin_text)?;
    if !out.success {
        return Err(Error::CommandFailed {
            command: display_cmd(program, args),
            stdout: truncate(&out.stdout, 4000),
            stderr: truncate(&out.stderr, 4000),
        });
    }
    Ok(out)
}

pub fn truncate(s: &str, max: usize) -> String {
    if s.len() <= max {
        return s.to_string();
    }
    let mut end = max;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &s[..end])
}
