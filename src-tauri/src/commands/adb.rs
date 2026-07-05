use tauri::{AppHandle, Manager};

use super::sdk::AppState;
use crate::core::adb::{InstalledApp, RemoteFile};
use crate::core::error::{Error, Result};
use crate::core::exec;

/// Run a blocking closure with (adb, serial) resolved from an instance id.
async fn with_adb<T, F>(app: AppHandle, instance_id: String, f: F) -> Result<T>
where
    T: Send + 'static,
    F: FnOnce(&crate::core::adb::Adb, &str) -> Result<T> + Send + 'static,
{
    // A foreground adb op (install, launch, push, shell…) is an interaction —
    // keep the instance Active so auto farm management won't park it mid-use.
    crate::core::background_loop::mark_interaction(&instance_id);
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        let adb = state.adb()?;
        f(&adb, &serial)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn adb_install_apk(app: AppHandle, instance_id: String, apk_path: String) -> Result<()> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.install_apk(serial, &apk_path)
    })
    .await
}

/// Per-device outcome of a bulk install.
#[derive(serde::Serialize)]
pub struct BulkInstallResult {
    pub instance_id: String,
    pub name: String,
    pub ok: bool,
    pub error: Option<String>,
}

/// Install an APK on EVERY running device at once (in parallel). Stopped /
/// booting / parked devices are skipped — adb needs a live connection. Returns
/// one result per targeted device; never fails as a whole unless there are no
/// running devices.
#[tauri::command]
pub async fn adb_install_apk_all(
    app: AppHandle,
    apk_path: String,
) -> Result<Vec<BulkInstallResult>> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let adb_path = state.adb()?.adb_path;
        // (id, name, serial) for every running device.
        let targets: Vec<(String, String, String)> = state
            .db
            .list_instances()?
            .into_iter()
            .filter(|i| i.status == "running")
            .filter_map(|i| i.adb_serial.clone().map(|s| (i.id, i.name, s)))
            .collect();
        if targets.is_empty() {
            return Err(Error::Other(
                "no running devices — start at least one device first".into(),
            ));
        }
        // Foreground op → keep every target Active so auto-management won't park
        // it mid-install.
        for (id, _, _) in &targets {
            crate::core::background_loop::mark_interaction(id);
        }
        // One thread per device: an APK install is a blocking process spawn, so
        // installing to N devices in parallel is ~N× faster than in sequence.
        let handles: Vec<_> = targets
            .into_iter()
            .map(|(id, name, serial)| {
                let adb = crate::core::adb::Adb::new(adb_path.clone());
                let apk = apk_path.clone();
                std::thread::spawn(move || {
                    let res = adb.install_apk(&serial, &apk);
                    BulkInstallResult {
                        instance_id: id,
                        name,
                        ok: res.is_ok(),
                        error: res.err().map(|e| e.to_string()),
                    }
                })
            })
            .collect();
        let results = handles
            .into_iter()
            .map(|h| {
                h.join().unwrap_or_else(|_| BulkInstallResult {
                    instance_id: String::new(),
                    name: "?".into(),
                    ok: false,
                    error: Some("install thread panicked".into()),
                })
            })
            .collect();
        Ok(results)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn adb_uninstall_package(
    app: AppHandle,
    instance_id: String,
    package: String,
) -> Result<()> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.uninstall_package(serial, &package)
    })
    .await
}

#[tauri::command]
pub async fn adb_list_apps(
    app: AppHandle,
    instance_id: String,
    include_system: bool,
) -> Result<Vec<InstalledApp>> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.list_installed_packages(serial, include_system)
    })
    .await
}

#[tauri::command]
pub async fn adb_app_version(
    app: AppHandle,
    instance_id: String,
    package: String,
) -> Result<Option<String>> {
    with_adb(app, instance_id, move |adb, serial| {
        Ok(adb.package_version(serial, &package))
    })
    .await
}

#[tauri::command]
pub async fn adb_launch_package(
    app: AppHandle,
    instance_id: String,
    package: String,
) -> Result<()> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.launch_package(serial, &package)
    })
    .await
}

#[tauri::command]
pub async fn adb_push_file(
    app: AppHandle,
    instance_id: String,
    host_path: String,
    remote_path: String,
) -> Result<()> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.push_file(serial, &host_path, &remote_path)
    })
    .await
}

#[tauri::command]
pub async fn adb_pull_file(
    app: AppHandle,
    instance_id: String,
    remote_path: String,
    host_path: String,
) -> Result<()> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.pull_file(serial, &remote_path, &host_path)
    })
    .await
}

#[tauri::command]
pub async fn adb_list_dir(
    app: AppHandle,
    instance_id: String,
    path: String,
) -> Result<Vec<RemoteFile>> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.list_dir(serial, &path)
    })
    .await
}

#[tauri::command]
pub async fn adb_mkdir(app: AppHandle, instance_id: String, path: String) -> Result<()> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.mkdir(serial, &path)
    })
    .await
}

#[tauri::command]
pub async fn adb_delete_path(
    app: AppHandle,
    instance_id: String,
    path: String,
    recursive: bool,
) -> Result<()> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.rm(serial, &path, recursive)
    })
    .await
}

#[tauri::command]
pub async fn adb_rename_path(
    app: AppHandle,
    instance_id: String,
    from: String,
    to: String,
) -> Result<()> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.mv(serial, &from, &to)
    })
    .await
}

/// Take a screenshot; returns the saved host path.
#[tauri::command]
pub async fn adb_screenshot(app: AppHandle, instance_id: String) -> Result<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        let inst = state.db.get_instance(&instance_id)?;
        let adb = state.adb()?;

        let dir = state
            .db
            .get_settings()?
            .get("screenshot_dir")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                dirs::home_dir()
                    .unwrap_or_default()
                    .join("Pictures/WAndroid")
            });
        let filename = format!(
            "{}-{}.png",
            inst.name.replace(['/', ':'], "_"),
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        );
        let path = dir.join(filename);
        adb.screenshot(&serial, &path.to_string_lossy())?;
        Ok(path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Record the screen for up to `seconds` (max 180); returns the saved path.
#[tauri::command]
pub async fn adb_screenrecord(app: AppHandle, instance_id: String, seconds: u32) -> Result<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        let inst = state.db.get_instance(&instance_id)?;
        let adb = state.adb()?;

        let secs = seconds.clamp(1, 180);
        let remote = "/sdcard/Download/.wandroid_recording.mp4";
        adb.shell(
            &serial,
            &format!("screenrecord --time-limit {secs} {remote}"),
        )?;

        let dir = dirs::home_dir()
            .unwrap_or_default()
            .join("Pictures/WAndroid");
        std::fs::create_dir_all(&dir)?;
        let filename = format!(
            "{}-{}.mp4",
            inst.name.replace(['/', ':'], "_"),
            chrono::Local::now().format("%Y%m%d-%H%M%S")
        );
        let path = dir.join(filename);
        adb.pull_file(&serial, remote, &path.to_string_lossy())?;
        let _ = adb.rm(&serial, remote, false);
        Ok(path.to_string_lossy().into_owned())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn adb_send_text(app: AppHandle, instance_id: String, text: String) -> Result<()> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.input_text(serial, &text)
    })
    .await
}

#[tauri::command]
pub async fn adb_input_tap(app: AppHandle, instance_id: String, x: i32, y: i32) -> Result<()> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.input_tap(serial, x, y)
    })
    .await
}

#[tauri::command]
pub async fn adb_input_swipe(
    app: AppHandle,
    instance_id: String,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    duration_ms: u32,
) -> Result<()> {
    with_adb(app, instance_id, move |adb, serial| {
        adb.input_swipe(serial, x1, y1, x2, y2, duration_ms)
    })
    .await
}

/// Raw shell — gated behind the developer_mode setting.
#[tauri::command]
pub async fn adb_shell_command(
    app: AppHandle,
    instance_id: String,
    command: String,
) -> Result<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let dev_mode = state
            .db
            .get_settings()?
            .get("developer_mode")
            .map(|v| v == "true")
            .unwrap_or(false);
        if !dev_mode {
            return Err(Error::Other(
                "raw shell access requires Developer mode (Settings)".into(),
            ));
        }
        let serial = state.serial_of(&instance_id)?;
        state.adb()?.shell(&serial, &command)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub fn get_operation_history() -> Vec<exec::OperationRecord> {
    exec::history()
}
