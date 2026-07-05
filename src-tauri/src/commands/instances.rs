use std::collections::HashMap;
use tauri::State;

use super::sdk::AppState;
use crate::core::db::{Instance, InstanceUpdate, NewInstance};
use crate::core::error::Result;

#[tauri::command]
pub fn list_instances(state: State<'_, AppState>) -> Result<Vec<Instance>> {
    state.db.list_instances()
}

#[tauri::command]
pub fn create_instance_record(state: State<'_, AppState>, data: NewInstance) -> Result<Instance> {
    state.db.create_instance(&data)
}

#[tauri::command]
pub fn update_instance(
    state: State<'_, AppState>,
    id: String,
    data: InstanceUpdate,
) -> Result<Instance> {
    state.db.update_instance(&id, &data)
}

#[tauri::command]
pub fn delete_instance_record(state: State<'_, AppState>, id: String) -> Result<()> {
    state.db.delete_instance(&id)?;
    let groups = state.db.forget_instance_from_sync_groups(&id)?;
    crate::core::sync_manager::replace_groups(groups);
    crate::core::sync_manager::forget_instance(&id);
    Ok(())
}

#[tauri::command]
pub fn get_settings(state: State<'_, AppState>) -> Result<HashMap<String, String>> {
    state.db.get_settings()
}

#[tauri::command]
pub fn update_setting(state: State<'_, AppState>, key: String, value: String) -> Result<()> {
    state.db.update_setting(&key, &value)
}
