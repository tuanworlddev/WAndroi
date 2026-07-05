//! Tauri commands for multi-instance input sync.

use std::collections::HashSet;

use tauri::State;

use super::sdk::AppState;
use crate::core::db::Db;
use crate::core::error::{Error, Result};
use crate::core::sync_manager::{self, SyncGroup};

fn validate_sync_group_request(
    db: &Db,
    master_id: &str,
    slave_ids: Vec<String>,
) -> Result<Vec<String>> {
    if db.get_instance(master_id).is_err() {
        return Err(Error::Other(format!(
            "master instance not found: {master_id}"
        )));
    }

    let mut seen = HashSet::new();
    let mut valid_slaves = Vec::new();
    for slave_id in slave_ids {
        if slave_id == master_id {
            return Err(Error::Other(
                "master instance cannot also be a slave".into(),
            ));
        }
        if !seen.insert(slave_id.clone()) {
            continue;
        }
        if db.get_instance(&slave_id).is_err() {
            return Err(Error::Other(format!(
                "slave instance not found: {slave_id}"
            )));
        }
        valid_slaves.push(slave_id);
    }

    if valid_slaves.is_empty() {
        return Err(Error::Other("choose at least one slave instance".into()));
    }
    Ok(valid_slaves)
}

#[tauri::command]
pub fn create_sync_group(
    state: State<'_, AppState>,
    master_id: String,
    slave_ids: Vec<String>,
) -> Result<SyncGroup> {
    state.ensure_sync_groups_loaded()?;
    let slave_ids = validate_sync_group_request(&state.db, &master_id, slave_ids)?;
    let group = state.db.create_sync_group(&master_id, slave_ids)?;
    sync_manager::upsert_group(group.clone());
    Ok(group)
}

#[tauri::command]
pub fn update_sync_delay(
    state: State<'_, AppState>,
    group_id: String,
    min_sec: f64,
    max_sec: f64,
) -> Result<SyncGroup> {
    state.ensure_sync_groups_loaded()?;
    let mut group = state.db.get_sync_group(&group_id)?;
    let lo = min_sec.max(0.0);
    let hi = max_sec.max(lo);
    group.delay_range = if hi <= 0.0 { None } else { Some((lo, hi)) };
    let group = state.db.save_sync_group(&group)?;
    sync_manager::upsert_group(group.clone());
    Ok(group)
}

#[tauri::command]
pub fn set_sync_active(
    state: State<'_, AppState>,
    group_id: String,
    active: bool,
) -> Result<SyncGroup> {
    state.ensure_sync_groups_loaded()?;
    let mut group = state.db.get_sync_group(&group_id)?;
    group.active = active;
    let group = state.db.save_sync_group(&group)?;
    sync_manager::upsert_group(group.clone());
    Ok(group)
}

#[tauri::command]
pub fn get_sync_groups(state: State<'_, AppState>) -> Result<Vec<SyncGroup>> {
    state.ensure_sync_groups_loaded()?;
    Ok(sync_manager::list_groups())
}

#[tauri::command]
pub fn remove_sync_group(state: State<'_, AppState>, group_id: String) -> Result<()> {
    state.ensure_sync_groups_loaded()?;
    state.db.delete_sync_group(&group_id)?;
    sync_manager::remove_group(&group_id);
    Ok(())
}

/// Machine count (slaves + master) for the master's active groups — the display
/// "SYNC: N machines" indicator.
#[tauri::command]
pub fn sync_machine_count(state: State<'_, AppState>, master_id: String) -> Result<usize> {
    state.ensure_sync_groups_loaded()?;
    Ok(sync_manager::active_machine_count(&master_id))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::db::NewInstance;

    fn sample(name: &str) -> NewInstance {
        NewInstance {
            name: name.into(),
            avd_name: format!("wandroid_{name}"),
            engine_type: "qemu".into(),
            android_version: Some("17".into()),
            api_level: Some(37),
            system_image: Some(
                "system-images;android-37.1;google_apis_playstore_ps16k;arm64-v8a".into(),
            ),
            resolution_width: 1080,
            resolution_height: 1920,
            dpi: 420,
            ram_mb: 2048,
            cpu_cores: 4,
        }
    }

    #[test]
    fn validation_rejects_missing_master() {
        let db = Db::open_in_memory().unwrap();
        let err = validate_sync_group_request(&db, "missing", vec!["slave".into()]).unwrap_err();
        assert!(err.to_string().contains("master instance not found"));
    }

    #[test]
    fn validation_rejects_missing_slave() {
        let db = Db::open_in_memory().unwrap();
        let master = db.create_instance(&sample("master")).unwrap();
        let err =
            validate_sync_group_request(&db, &master.id, vec!["missing-slave".into()]).unwrap_err();
        assert!(err.to_string().contains("slave instance not found"));
    }

    #[test]
    fn validation_rejects_self_slave_groups() {
        let db = Db::open_in_memory().unwrap();
        let master = db.create_instance(&sample("master")).unwrap();
        let err =
            validate_sync_group_request(&db, &master.id, vec![master.id.clone()]).unwrap_err();
        assert!(err.to_string().contains("cannot also be a slave"));
    }

    #[test]
    fn validation_dedupes_slaves() {
        let db = Db::open_in_memory().unwrap();
        let master = db.create_instance(&sample("master")).unwrap();
        let slave = db.create_instance(&sample("slave")).unwrap();
        let slaves =
            validate_sync_group_request(&db, &master.id, vec![slave.id.clone(), slave.id.clone()])
                .unwrap();
        assert_eq!(slaves, vec![slave.id]);
    }
}
