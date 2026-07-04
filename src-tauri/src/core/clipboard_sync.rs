//! Bidirectional clipboard sync between macOS and a streamed instance.
//! macOS side uses pbcopy/pbpaste (no extra dependencies).

use std::io::Write;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use super::scrcpy_video;

pub fn read_macos_clipboard() -> Option<String> {
    let out = Command::new("/usr/bin/pbpaste").output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

pub fn write_macos_clipboard(text: &str) -> bool {
    let child = Command::new("/usr/bin/pbcopy")
        .stdin(Stdio::piped())
        .spawn();
    match child {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            child.wait().map(|s| s.success()).unwrap_or(false)
        }
        Err(_) => false,
    }
}

/// Last text that crossed the bridge in either direction — used to break
/// sync loops (device echoes SetClipboard back as a Clipboard message).
static LAST_SYNCED: OnceLock<Mutex<String>> = OnceLock::new();

pub fn last_synced() -> &'static Mutex<String> {
    LAST_SYNCED.get_or_init(|| Mutex::new(String::new()))
}

/// Called from the stream's control-reader when Android's clipboard changes.
pub fn on_device_clipboard(text: &str) {
    {
        let last = last_synced().lock().unwrap();
        if *last == text {
            return; // our own SetClipboard echoing back
        }
    }
    if write_macos_clipboard(text) {
        *last_synced().lock().unwrap() = text.to_string();
        log::info!(target: "clipboard", "device → mac ({} chars)", text.chars().count());
    }
}

/// One monitor thread for the whole app: polls the macOS clipboard and
/// pushes changes to every active stream. Started lazily, stopped via flag.
static MONITOR_RUNNING: AtomicBool = AtomicBool::new(false);

pub fn ensure_monitor(enabled: Arc<AtomicBool>) {
    if MONITOR_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let mut previous = read_macos_clipboard().unwrap_or_default();
        loop {
            std::thread::sleep(Duration::from_millis(1000));
            if !enabled.load(Ordering::Relaxed) {
                continue;
            }
            let streams: Vec<_> = scrcpy_video::registry()
                .lock()
                .unwrap()
                .values()
                .cloned()
                .collect();
            if streams.is_empty() {
                continue;
            }
            let Some(current) = read_macos_clipboard() else {
                continue;
            };
            if current == previous || current.is_empty() {
                continue;
            }
            previous = current.clone();
            {
                let last = last_synced().lock().unwrap();
                if *last == current {
                    continue; // change originated from the device
                }
            }
            *last_synced().lock().unwrap() = current.clone();
            for stream in streams {
                if stream.set_device_clipboard(&current, false).is_ok() {
                    log::info!(target: "clipboard", "mac → device {}", stream.serial);
                }
            }
        }
    });
}
