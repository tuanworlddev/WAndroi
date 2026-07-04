use tauri::State;

use super::sdk::AppState;
use crate::core::db::KeymapProfile;
use crate::core::error::Result;

#[tauri::command]
pub fn list_keymap_profiles(state: State<'_, AppState>) -> Result<Vec<KeymapProfile>> {
    state.db.list_keymap_profiles()
}

#[tauri::command]
pub fn save_keymap_profile(
    state: State<'_, AppState>,
    profile: KeymapProfile,
) -> Result<KeymapProfile> {
    state.db.save_keymap_profile(&profile)
}

#[tauri::command]
pub fn delete_keymap_profile(state: State<'_, AppState>, id: String) -> Result<()> {
    state.db.delete_keymap_profile(&id)
}
