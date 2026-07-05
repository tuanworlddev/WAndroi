pub mod commands;
pub mod core;

/// Alias for external consumers (examples, integration tests) to avoid any
/// ambiguity with the built-in `core` crate.
pub use crate::core as core_api;

use commands::sdk::AppState;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    core::paths::migrate_legacy_data();
    core::logging::init();
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            commands::sdk::get_sdk_status,
            commands::sdk::accept_licenses,
            commands::sdk::run_internal_setup,
            commands::sdk::download_system_image,
            commands::instances::list_instances,
            commands::instances::create_instance_record,
            commands::instances::update_instance,
            commands::instances::delete_instance_record,
            commands::instances::get_settings,
            commands::instances::update_setting,
            commands::devices::list_system_images,
            commands::devices::create_device,
            commands::devices::create_microvm_instance,
            commands::devices::start_instance,
            commands::devices::stop_instance,
            commands::devices::force_stop_instance,
            commands::devices::stop_all_instances,
            commands::devices::refresh_instances,
            commands::devices::delete_device,
            commands::devices::clone_device,
            commands::devices::clone_device_bulk,
            commands::devices::get_storage_stats,
            commands::devices::get_host_resources,
            commands::devices::get_avd_config,
            commands::snapshot::has_snapshot,
            commands::snapshot::save_instance_snapshot,
            commands::snapshot::restore_instance_snapshot,
            commands::snapshot::delete_snapshot,
            commands::adb::adb_install_apk,
            commands::adb::adb_uninstall_package,
            commands::adb::adb_list_apps,
            commands::adb::adb_app_version,
            commands::adb::adb_launch_package,
            commands::adb::adb_open_play_store,
            commands::adb::adb_push_file,
            commands::adb::adb_pull_file,
            commands::adb::adb_list_dir,
            commands::adb::adb_mkdir,
            commands::adb::adb_delete_path,
            commands::adb::adb_rename_path,
            commands::adb::adb_screenshot,
            commands::adb::adb_screenrecord,
            commands::adb::adb_send_text,
            commands::adb::adb_input_tap,
            commands::adb::adb_input_swipe,
            commands::adb::adb_shell_command,
            commands::adb::get_operation_history,
            commands::host::copy_image_to_clipboard,
            commands::host::reveal_in_finder,
            commands::host::read_image_base64,
            commands::keymaps::list_keymap_profiles,
            commands::keymaps::save_keymap_profile,
            commands::keymaps::delete_keymap_profile,
            commands::stream::start_screen_stream,
            commands::stream::stop_screen_stream,
            commands::stream::get_stream_status,
            commands::stream::send_touch_event,
            commands::stream::send_swipe_event,
            commands::stream::send_key_event,
            commands::stream::send_text_input,
            commands::stream::send_device_control,
            commands::device_extras::set_gps_location,
            commands::device_extras::open_camera,
            commands::device_extras::configure_notification_mirroring,
            commands::microvm::microvm_available,
            commands::microvm::microvm_list,
            commands::microvm::microvm_start,
            commands::microvm::microvm_stop,
            commands::microvm::microvm_start_android,
            commands::microvm::microvm_android_available,
            commands::microvm::microvm_android_provisioned,
            commands::microvm::microvm_base_provisioned,
            commands::microvm::microvm_provision_base,
            commands::microvm::microvm_host_free_mb,
            commands::logs::read_log_tail,
            commands::logs::export_logs,
            commands::sync::create_sync_group,
            commands::sync::update_sync_delay,
            commands::sync::set_sync_active,
            commands::sync::get_sync_groups,
            commands::sync::remove_sync_group,
            commands::sync::sync_machine_count,
            commands::proxy::set_instance_proxy,
            commands::proxy::get_instance_proxy,
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|_app, event| {
            // Power off any running microVMs so VZ child processes don't linger
            // after the app quits.
            if let tauri::RunEvent::ExitRequested { .. } = event {
                crate::core::microvm::stop_all();
            }
        });
}
