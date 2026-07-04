use log::{Level, Log, Metadata, Record};
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::sync::Mutex;

use super::config::wandroid_dir;

/// JSON-lines logger writing to ~/.wandroid/logs/wandroid.log.
pub struct JsonFileLogger {
    file: Mutex<Option<File>>,
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

impl Log for JsonFileLogger {
    fn enabled(&self, metadata: &Metadata) -> bool {
        metadata.level() <= Level::Debug
    }

    fn log(&self, record: &Record) {
        if !self.enabled(record.metadata()) {
            return;
        }
        // Skip noisy third-party targets.
        let target = record.target();
        if target.starts_with("tao") || target.starts_with("wry") || target.starts_with("hyper") {
            return;
        }
        let line = format!(
            "{{\"ts\":\"{}\",\"level\":\"{}\",\"target\":\"{}\",\"message\":\"{}\"}}\n",
            chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true),
            record.level().to_string().to_lowercase(),
            json_escape(target),
            json_escape(&record.args().to_string()),
        );
        if let Ok(mut guard) = self.file.lock() {
            if let Some(f) = guard.as_mut() {
                let _ = f.write_all(line.as_bytes());
            }
        }
    }

    fn flush(&self) {}
}

pub fn log_file_path() -> std::path::PathBuf {
    wandroid_dir().join("logs/wandroid.log")
}

/// Install the global logger. Errors are non-fatal (app works without logs).
pub fn init() {
    let path = log_file_path();
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .ok();
    let logger = Box::new(JsonFileLogger {
        file: Mutex::new(file),
    });
    if log::set_boxed_logger(logger).is_ok() {
        log::set_max_level(log::LevelFilter::Debug);
        log::info!(target: "app", "WAndroid started (v{})", env!("CARGO_PKG_VERSION"));
    }
}

/// Read the last `max_lines` lines of the log file, newest last, optionally
/// filtered by a case-insensitive substring.
pub fn read_tail(max_lines: usize, filter: Option<&str>) -> Vec<String> {
    let text = std::fs::read_to_string(log_file_path()).unwrap_or_default();
    let filter_lower = filter.map(str::to_lowercase);
    let lines: Vec<&str> = text
        .lines()
        .filter(|l| {
            filter_lower
                .as_deref()
                .map(|f| l.to_lowercase().contains(f))
                .unwrap_or(true)
        })
        .collect();
    lines
        .into_iter()
        .rev()
        .take(max_lines)
        .rev()
        .map(str::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_json_strings() {
        assert_eq!(json_escape("plain"), "plain");
        assert_eq!(json_escape("with \"quotes\""), "with \\\"quotes\\\"");
        assert_eq!(json_escape("line\nbreak\ttab"), "line\\nbreak\\ttab");
        assert_eq!(json_escape("back\\slash"), "back\\\\slash");
    }
}
