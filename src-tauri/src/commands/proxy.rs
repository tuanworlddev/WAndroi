//! Tauri commands for the per-instance HTTP proxy.

use tauri::{AppHandle, Manager};

use crate::commands::sdk::AppState;
use crate::core::db::InstanceUpdate;
use crate::core::error::{Error, Result};
use crate::core::proxy_manager::{self, ProxyConfig};

/// Set (or clear with `None`) the HTTP proxy for an instance. Applies live if
/// the instance is running, and persists it so it's reapplied on next start.
#[tauri::command]
pub async fn set_instance_proxy(
    app: AppHandle,
    instance_id: String,
    proxy: Option<ProxyConfig>,
) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let inst = state.db.get_instance(&instance_id)?;
        if let Some(serial) = &inst.adb_serial {
            proxy_manager::apply_proxy(serial, proxy.as_ref())?;
        }
        let json = match &proxy {
            Some(p) => Some(serde_json::to_string(p).map_err(|e| Error::Other(e.to_string()))?),
            None => None,
        };
        state.db.update_instance(
            &instance_id,
            &InstanceUpdate {
                proxy_config: Some(json),
                ..Default::default()
            },
        )?;
        Ok(())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// The stored proxy for an instance, if any.
#[tauri::command]
pub fn get_instance_proxy(app: AppHandle, instance_id: String) -> Result<Option<ProxyConfig>> {
    let state = app.state::<AppState>();
    let inst = state.db.get_instance(&instance_id)?;
    Ok(inst
        .proxy_config
        .and_then(|json| serde_json::from_str(&json).ok()))
}

/// Reapply an instance's stored proxy after it boots (called from the start
/// flow). No-op if there's no stored proxy.
pub fn reapply_proxy(inst_proxy_json: Option<&str>, serial: &str) {
    if let Some(json) = inst_proxy_json {
        if let Ok(cfg) = serde_json::from_str::<ProxyConfig>(json) {
            let _ = proxy_manager::apply_proxy(serial, Some(&cfg));
        }
    }
}
