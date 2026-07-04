mod commands;
mod core;

use commands::sdk::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            commands::sdk::get_android_sdk_status,
            commands::sdk::refresh_android_sdk_status,
            commands::sdk::set_android_sdk_path,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
