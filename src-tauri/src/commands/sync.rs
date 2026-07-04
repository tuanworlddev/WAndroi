//! Tauri commands for multi-instance input sync.

use crate::core::error::Result;
use crate::core::sync_manager::{self, SyncGroup};

#[tauri::command]
pub fn create_sync_group(master_id: String, slave_ids: Vec<String>) -> SyncGroup {
    sync_manager::create_group(&master_id, slave_ids)
}

#[tauri::command]
pub fn update_sync_delay(group_id: String, min_sec: f64, max_sec: f64) -> Result<SyncGroup> {
    sync_manager::set_delay(&group_id, min_sec, max_sec)
        .ok_or_else(|| crate::core::error::Error::Other("sync group not found".into()))
}

#[tauri::command]
pub fn set_sync_active(group_id: String, active: bool) -> Result<SyncGroup> {
    sync_manager::set_active(&group_id, active)
        .ok_or_else(|| crate::core::error::Error::Other("sync group not found".into()))
}

#[tauri::command]
pub fn get_sync_groups() -> Vec<SyncGroup> {
    sync_manager::list_groups()
}

#[tauri::command]
pub fn remove_sync_group(group_id: String) {
    sync_manager::remove_group(&group_id);
}

/// Machine count (slaves + master) for the master's active groups — the display
/// "SYNC: N machines" indicator.
#[tauri::command]
pub fn sync_machine_count(master_id: String) -> usize {
    sync_manager::active_machine_count(&master_id)
}
