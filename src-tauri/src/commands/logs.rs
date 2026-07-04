use crate::core::config::wandroid_dir;
use crate::core::error::{Error, Result};
use crate::core::exec;
use crate::core::logging;

#[tauri::command]
pub fn read_log_tail(max_lines: usize, filter: Option<String>) -> Vec<String> {
    logging::read_tail(max_lines.clamp(10, 5000), filter.as_deref())
}

/// Zip ~/.wandroid/logs to the given destination path.
#[tauri::command]
pub async fn export_logs(destination: String) -> Result<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let logs_dir = wandroid_dir().join("logs");
        if !logs_dir.is_dir() {
            return Err(Error::Other("no logs to export yet".into()));
        }
        let dest = if destination.ends_with(".zip") {
            destination
        } else {
            format!("{destination}.zip")
        };
        let _ = std::fs::remove_file(&dest);
        exec::run_ok(
            "/usr/bin/zip",
            &["-r", "-j", &dest, &logs_dir.to_string_lossy()],
            None,
        )?;
        Ok(dest)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}
