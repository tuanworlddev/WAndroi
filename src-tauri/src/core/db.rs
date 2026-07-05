use rusqlite::{params, Connection, Row};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use super::config::wandroid_dir;
use super::error::{Error, Result};
use super::sync_manager::SyncGroup;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Instance {
    pub id: String,
    pub name: String,
    /// The backing identifier. For `engine_type = "qemu"` this is the AVD name;
    /// for `engine_type = "microvm"` it is the container/VM id used by
    /// `container_android`.
    pub avd_name: String,
    /// `"qemu"` (standard emulator, Google Play) or `"microvm"` (lightweight
    /// Waydroid Android in a VZ Linux microVM, no Google Play).
    #[serde(default = "default_engine")]
    pub engine_type: String,
    pub android_version: Option<String>,
    pub api_level: Option<i64>,
    pub system_image: Option<String>,
    pub resolution_width: i64,
    pub resolution_height: i64,
    pub dpi: i64,
    pub ram_mb: i64,
    pub cpu_cores: i64,
    pub adb_serial: Option<String>,
    pub emulator_pid: Option<i64>,
    pub status: String,
    /// JSON-serialized `ProxyConfig`, or `None` for no proxy.
    pub proxy_config: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

fn default_engine() -> String {
    "qemu".into()
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewInstance {
    pub name: String,
    pub avd_name: String,
    #[serde(default = "default_engine")]
    pub engine_type: String,
    pub android_version: Option<String>,
    pub api_level: Option<i64>,
    pub system_image: Option<String>,
    pub resolution_width: i64,
    pub resolution_height: i64,
    pub dpi: i64,
    pub ram_mb: i64,
    pub cpu_cores: i64,
}

/// Partial update; only `Some` fields are written.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct InstanceUpdate {
    pub name: Option<String>,
    pub status: Option<String>,
    pub adb_serial: Option<Option<String>>,
    pub emulator_pid: Option<Option<i64>>,
    pub proxy_config: Option<Option<String>>,
    pub ram_mb: Option<i64>,
    pub cpu_cores: Option<i64>,
    pub resolution_width: Option<i64>,
    pub resolution_height: Option<i64>,
    pub dpi: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeyMapping {
    pub id: String,
    pub key: String,
    pub kind: String, // "tap" | "swipe" | "hold"
    pub x: i64,
    pub y: i64,
    pub x2: Option<i64>,
    pub y2: Option<i64>,
    pub duration_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeymapProfile {
    pub id: String,
    pub name: String,
    pub package: String,
    pub mappings: Vec<KeyMapping>,
}

pub struct Db {
    conn: Mutex<Connection>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS instances (
  id TEXT PRIMARY KEY,
  name TEXT NOT NULL,
  avd_name TEXT NOT NULL,
  engine_type TEXT NOT NULL DEFAULT 'qemu',
  android_version TEXT,
  api_level INTEGER,
  system_image TEXT,
  resolution_width INTEGER NOT NULL DEFAULT 1080,
  resolution_height INTEGER NOT NULL DEFAULT 1920,
  dpi INTEGER NOT NULL DEFAULT 420,
  ram_mb INTEGER NOT NULL DEFAULT 4096,
  cpu_cores INTEGER NOT NULL DEFAULT 4,
  adb_serial TEXT,
  emulator_pid INTEGER,
  status TEXT NOT NULL DEFAULT 'stopped',
  proxy_config TEXT,
  created_at TEXT NOT NULL,
  updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS settings (
  key TEXT PRIMARY KEY,
  value TEXT NOT NULL
);
	CREATE TABLE IF NOT EXISTS keymap_profiles (
	  id TEXT PRIMARY KEY,
	  name TEXT NOT NULL,
	  package TEXT NOT NULL,
	  mappings_json TEXT NOT NULL DEFAULT '[]'
	);
	CREATE TABLE IF NOT EXISTS sync_groups (
	  id TEXT PRIMARY KEY,
	  master_id TEXT NOT NULL,
	  slave_ids_json TEXT NOT NULL DEFAULT '[]',
	  active INTEGER NOT NULL DEFAULT 0,
	  delay_min_sec REAL,
	  delay_max_sec REAL,
	  created_at TEXT NOT NULL,
	  updated_at TEXT NOT NULL
	);
	";

fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// Additive migrations for databases created before a column existed. Each is
/// idempotent (only runs if the column is missing).
fn migrate(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS sync_groups (
          id TEXT PRIMARY KEY,
          master_id TEXT NOT NULL,
          slave_ids_json TEXT NOT NULL DEFAULT '[]',
          active INTEGER NOT NULL DEFAULT 0,
          delay_min_sec REAL,
          delay_max_sec REAL,
          created_at TEXT NOT NULL,
          updated_at TEXT NOT NULL
        );",
    )?;

    let has_col = |table: &str, col: &str| -> Result<bool> {
        let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
        let cols = stmt
            .query_map([], |r| r.get::<_, String>("name"))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(cols.iter().any(|c| c == col))
    };
    if !has_col("instances", "engine_type")? {
        conn.execute_batch(
            "ALTER TABLE instances ADD COLUMN engine_type TEXT NOT NULL DEFAULT 'qemu'",
        )?;
    }
    if !has_col("instances", "proxy_config")? {
        conn.execute_batch("ALTER TABLE instances ADD COLUMN proxy_config TEXT")?;
    }
    Ok(())
}

fn row_to_instance(row: &Row) -> rusqlite::Result<Instance> {
    Ok(Instance {
        id: row.get("id")?,
        name: row.get("name")?,
        avd_name: row.get("avd_name")?,
        engine_type: row.get("engine_type")?,
        android_version: row.get("android_version")?,
        api_level: row.get("api_level")?,
        system_image: row.get("system_image")?,
        resolution_width: row.get("resolution_width")?,
        resolution_height: row.get("resolution_height")?,
        dpi: row.get("dpi")?,
        ram_mb: row.get("ram_mb")?,
        cpu_cores: row.get("cpu_cores")?,
        adb_serial: row.get("adb_serial")?,
        emulator_pid: row.get("emulator_pid")?,
        status: row.get("status")?,
        proxy_config: row.get("proxy_config")?,
        created_at: row.get("created_at")?,
        updated_at: row.get("updated_at")?,
    })
}

fn row_to_sync_group(row: &Row) -> rusqlite::Result<SyncGroup> {
    let slave_ids_json: String = row.get("slave_ids_json")?;
    let slave_ids = serde_json::from_str(&slave_ids_json).unwrap_or_default();
    let delay_min_sec: Option<f64> = row.get("delay_min_sec")?;
    let delay_max_sec: Option<f64> = row.get("delay_max_sec")?;
    let delay_range = match (delay_min_sec, delay_max_sec) {
        (Some(lo), Some(hi)) if hi > 0.0 => Some((lo.max(0.0), hi.max(lo.max(0.0)))),
        _ => None,
    };
    Ok(SyncGroup {
        id: row.get("id")?,
        master_id: row.get("master_id")?,
        slave_ids,
        active: row.get::<_, i64>("active")? != 0,
        delay_range,
    })
}

fn list_sync_groups_locked(conn: &Connection) -> Result<Vec<SyncGroup>> {
    let mut stmt = conn.prepare(
        "SELECT id, master_id, slave_ids_json, active, delay_min_sec, delay_max_sec
         FROM sync_groups
         ORDER BY created_at, id",
    )?;
    let rows = stmt.query_map([], row_to_sync_group)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}

fn upsert_sync_group_locked(conn: &Connection, group: &SyncGroup) -> Result<()> {
    let slave_ids_json = serde_json::to_string(&group.slave_ids)
        .map_err(|e| Error::Other(format!("sync group serialize: {e}")))?;
    let (delay_min_sec, delay_max_sec) = group
        .delay_range
        .map(|(lo, hi)| (Some(lo.max(0.0)), Some(hi.max(lo.max(0.0)))))
        .unwrap_or((None, None));
    let ts = now();
    conn.execute(
        "INSERT INTO sync_groups
           (id, master_id, slave_ids_json, active, delay_min_sec, delay_max_sec, created_at, updated_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?7)
         ON CONFLICT(id) DO UPDATE SET
           master_id = excluded.master_id,
           slave_ids_json = excluded.slave_ids_json,
           active = excluded.active,
           delay_min_sec = excluded.delay_min_sec,
           delay_max_sec = excluded.delay_max_sec,
           updated_at = excluded.updated_at",
        params![
            group.id,
            group.master_id,
            slave_ids_json,
            if group.active { 1_i64 } else { 0_i64 },
            delay_min_sec,
            delay_max_sec,
            ts,
        ],
    )?;
    Ok(())
}

impl Db {
    pub fn open_default() -> Result<Self> {
        std::fs::create_dir_all(wandroid_dir())?;
        Self::open(super::paths::db_path())
    }

    pub fn open<P: AsRef<Path>>(path: P) -> Result<Self> {
        let conn = Connection::open(path)?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(SCHEMA)?;
        migrate(&conn)?;
        Ok(Self {
            conn: Mutex::new(conn),
        })
    }

    // ---- instances ----

    pub fn list_instances(&self) -> Result<Vec<Instance>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT * FROM instances ORDER BY created_at")?;
        let rows = stmt.query_map([], row_to_instance)?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    pub fn get_instance(&self, id: &str) -> Result<Instance> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT * FROM instances WHERE id = ?1",
            [id],
            row_to_instance,
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Error::InstanceNotFound { id: id.into() },
            other => Error::Db(other),
        })
    }

    pub fn create_instance(&self, new: &NewInstance) -> Result<Instance> {
        let id = uuid::Uuid::new_v4().to_string();
        let ts = now();
        {
            let conn = self.conn.lock().unwrap();
            conn.execute(
                "INSERT INTO instances (id, name, avd_name, engine_type, android_version,
                   api_level, system_image, resolution_width, resolution_height, dpi,
                   ram_mb, cpu_cores, status, created_at, updated_at)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,'stopped',?13,?13)",
                params![
                    id,
                    new.name,
                    new.avd_name,
                    new.engine_type,
                    new.android_version,
                    new.api_level,
                    new.system_image,
                    new.resolution_width,
                    new.resolution_height,
                    new.dpi,
                    new.ram_mb,
                    new.cpu_cores,
                    ts,
                ],
            )?;
        }
        self.get_instance(&id)
    }

    pub fn update_instance(&self, id: &str, update: &InstanceUpdate) -> Result<Instance> {
        // Ensure it exists first for a friendly error.
        self.get_instance(id)?;
        let conn = self.conn.lock().unwrap();

        macro_rules! set_field {
            ($col:literal, $value:expr) => {
                if let Some(v) = &$value {
                    conn.execute(
                        concat!("UPDATE instances SET ", $col, " = ?1 WHERE id = ?2"),
                        params![v, id],
                    )?;
                }
            };
        }

        set_field!("name", update.name);
        set_field!("status", update.status);
        set_field!("adb_serial", update.adb_serial);
        set_field!("emulator_pid", update.emulator_pid);
        set_field!("proxy_config", update.proxy_config);
        set_field!("ram_mb", update.ram_mb);
        set_field!("cpu_cores", update.cpu_cores);
        set_field!("resolution_width", update.resolution_width);
        set_field!("resolution_height", update.resolution_height);
        set_field!("dpi", update.dpi);
        conn.execute(
            "UPDATE instances SET updated_at = ?1 WHERE id = ?2",
            params![now(), id],
        )?;
        drop(conn);
        self.get_instance(id)
    }

    pub fn delete_instance(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute("DELETE FROM instances WHERE id = ?1", [id])?;
        if n == 0 {
            return Err(Error::InstanceNotFound { id: id.into() });
        }
        Ok(())
    }

    // ---- sync groups ----

    pub fn list_sync_groups(&self) -> Result<Vec<SyncGroup>> {
        let conn = self.conn.lock().unwrap();
        list_sync_groups_locked(&conn)
    }

    pub fn get_sync_group(&self, id: &str) -> Result<SyncGroup> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, master_id, slave_ids_json, active, delay_min_sec, delay_max_sec
             FROM sync_groups
             WHERE id = ?1",
            [id],
            row_to_sync_group,
        )
        .map_err(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Error::Other("sync group not found".into()),
            other => Error::Db(other),
        })
    }

    pub fn create_sync_group(&self, master_id: &str, slave_ids: Vec<String>) -> Result<SyncGroup> {
        let group = SyncGroup {
            id: uuid::Uuid::new_v4().to_string(),
            master_id: master_id.to_string(),
            slave_ids,
            active: false,
            delay_range: None,
        };
        self.save_sync_group(&group)
    }

    pub fn save_sync_group(&self, group: &SyncGroup) -> Result<SyncGroup> {
        let conn = self.conn.lock().unwrap();
        upsert_sync_group_locked(&conn, group)?;
        drop(conn);
        self.get_sync_group(&group.id)
    }

    pub fn delete_sync_group(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM sync_groups WHERE id = ?1", [id])?;
        Ok(())
    }

    pub fn forget_instance_from_sync_groups(&self, instance_id: &str) -> Result<Vec<SyncGroup>> {
        let conn = self.conn.lock().unwrap();
        let mut groups = list_sync_groups_locked(&conn)?;
        for group in &mut groups {
            if group.master_id == instance_id {
                conn.execute("DELETE FROM sync_groups WHERE id = ?1", [group.id.as_str()])?;
                continue;
            }
            let before = group.slave_ids.len();
            group.slave_ids.retain(|id| id != instance_id);
            if group.slave_ids.len() != before {
                if group.slave_ids.is_empty() {
                    conn.execute("DELETE FROM sync_groups WHERE id = ?1", [group.id.as_str()])?;
                } else {
                    upsert_sync_group_locked(&conn, group)?;
                }
            }
        }
        list_sync_groups_locked(&conn)
    }

    // ---- keymap profiles ----

    pub fn list_keymap_profiles(&self) -> Result<Vec<KeymapProfile>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT id, name, package, mappings_json FROM keymap_profiles")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut profiles = Vec::new();
        for row in rows {
            let (id, name, package, json) = row?;
            profiles.push(KeymapProfile {
                id,
                name,
                package,
                mappings: serde_json::from_str(&json).unwrap_or_default(),
            });
        }
        Ok(profiles)
    }

    pub fn save_keymap_profile(&self, profile: &KeymapProfile) -> Result<KeymapProfile> {
        let id = if profile.id.is_empty() {
            uuid::Uuid::new_v4().to_string()
        } else {
            profile.id.clone()
        };
        let json = serde_json::to_string(&profile.mappings)
            .map_err(|e| Error::Other(format!("mappings serialize: {e}")))?;
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO keymap_profiles (id, name, package, mappings_json)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               package = excluded.package,
               mappings_json = excluded.mappings_json",
            params![id, profile.name, profile.package, json],
        )?;
        Ok(KeymapProfile {
            id,
            ..profile.clone()
        })
    }

    pub fn delete_keymap_profile(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM keymap_profiles WHERE id = ?1", [id])?;
        Ok(())
    }

    // ---- settings ----

    pub fn get_settings(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT key, value FROM settings")?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        Ok(rows.collect::<rusqlite::Result<HashMap<_, _>>>()?)
    }

    pub fn update_setting(&self, key: &str, value: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> NewInstance {
        NewInstance {
            name: "My Device".into(),
            avd_name: "wandroid_my_device".into(),
            engine_type: "qemu".into(),
            android_version: Some("17".into()),
            api_level: Some(37),
            system_image: Some(
                "system-images;android-37.1;google_apis_playstore_ps16k;arm64-v8a".into(),
            ),
            resolution_width: 1080,
            resolution_height: 1920,
            dpi: 420,
            ram_mb: 4096,
            cpu_cores: 4,
        }
    }

    #[test]
    fn crud_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.list_instances().unwrap().is_empty());

        let inst = db.create_instance(&sample()).unwrap();
        assert_eq!(inst.name, "My Device");
        assert_eq!(inst.status, "stopped");
        assert_eq!(inst.engine_type, "qemu");
        assert_eq!(db.list_instances().unwrap().len(), 1);

        let updated = db
            .update_instance(
                &inst.id,
                &InstanceUpdate {
                    status: Some("running".into()),
                    adb_serial: Some(Some("emulator-5554".into())),
                    emulator_pid: Some(Some(12345)),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(updated.status, "running");
        assert_eq!(updated.adb_serial.as_deref(), Some("emulator-5554"));
        assert_eq!(updated.emulator_pid, Some(12345));

        // Clearing nullable fields via Some(None)
        let cleared = db
            .update_instance(
                &inst.id,
                &InstanceUpdate {
                    adb_serial: Some(None),
                    emulator_pid: Some(None),
                    status: Some("stopped".into()),
                    ..Default::default()
                },
            )
            .unwrap();
        assert_eq!(cleared.adb_serial, None);
        assert_eq!(cleared.emulator_pid, None);

        db.delete_instance(&inst.id).unwrap();
        assert!(db.list_instances().unwrap().is_empty());
        assert!(matches!(
            db.get_instance(&inst.id),
            Err(Error::InstanceNotFound { .. })
        ));
    }

    #[test]
    fn settings_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        assert!(db.get_settings().unwrap().is_empty());
        db.update_setting("theme", "dark").unwrap();
        db.update_setting("theme", "light").unwrap();
        db.update_setting("gpu_mode", "host").unwrap();
        let s = db.get_settings().unwrap();
        assert_eq!(s.get("theme").map(String::as_str), Some("light"));
        assert_eq!(s.len(), 2);
    }

    #[test]
    fn keymap_profile_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        let saved = db
            .save_keymap_profile(&KeymapProfile {
                id: String::new(),
                name: "WASD".into(),
                package: "com.example.game".into(),
                mappings: vec![KeyMapping {
                    id: "m1".into(),
                    key: "w".into(),
                    kind: "hold".into(),
                    x: 540,
                    y: 800,
                    x2: None,
                    y2: None,
                    duration_ms: Some(100),
                }],
            })
            .unwrap();
        assert!(!saved.id.is_empty());

        let listed = db.list_keymap_profiles().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].mappings.len(), 1);
        assert_eq!(listed[0].mappings[0].key, "w");

        // Upsert by id
        let mut updated = saved.clone();
        updated.name = "WASD v2".into();
        db.save_keymap_profile(&updated).unwrap();
        let listed = db.list_keymap_profiles().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].name, "WASD v2");

        db.delete_keymap_profile(&saved.id).unwrap();
        assert!(db.list_keymap_profiles().unwrap().is_empty());
    }

    #[test]
    fn sync_group_crud_roundtrip() {
        let db = Db::open_in_memory().unwrap();
        let group = db
            .create_sync_group("sync-master", vec!["sync-s1".into(), "sync-s2".into()])
            .unwrap();
        assert_eq!(group.master_id, "sync-master");
        assert_eq!(group.slave_ids, vec!["sync-s1", "sync-s2"]);
        assert!(!group.active);
        assert_eq!(group.delay_range, None);

        let mut updated = group.clone();
        updated.active = true;
        updated.delay_range = Some((0.2, 0.8));
        let saved = db.save_sync_group(&updated).unwrap();
        assert!(saved.active);
        assert_eq!(saved.delay_range, Some((0.2, 0.8)));

        let listed = db.list_sync_groups().unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, group.id);

        db.delete_sync_group(&group.id).unwrap();
        assert!(db.list_sync_groups().unwrap().is_empty());
    }

    #[test]
    fn sync_forget_instance_updates_persisted_groups() {
        let db = Db::open_in_memory().unwrap();
        let g1 = db
            .create_sync_group(
                "forget-master",
                vec!["forget-s1".into(), "forget-s2".into()],
            )
            .unwrap();
        let g2 = db
            .create_sync_group("forget-deleted-master", vec!["forget-s3".into()])
            .unwrap();

        let remaining = db.forget_instance_from_sync_groups("forget-s1").unwrap();
        let kept = remaining.iter().find(|g| g.id == g1.id).unwrap();
        assert_eq!(kept.slave_ids, vec!["forget-s2"]);

        let remaining = db.forget_instance_from_sync_groups("forget-s2").unwrap();
        assert!(remaining.iter().all(|g| g.id != g1.id));
        assert!(remaining.iter().any(|g| g.id == g2.id));

        let remaining = db
            .forget_instance_from_sync_groups("forget-deleted-master")
            .unwrap();
        assert!(remaining.iter().all(|g| g.id != g2.id));
    }

    #[test]
    fn microvm_instance_engine_type() {
        let db = Db::open_in_memory().unwrap();
        let mut spec = sample();
        spec.name = "Light".into();
        spec.engine_type = "microvm".into();
        spec.avd_name = "android-light".into();
        let inst = db.create_instance(&spec).unwrap();
        assert_eq!(inst.engine_type, "microvm");
        assert_eq!(inst.avd_name, "android-light");
        // Round-trips through list.
        let listed = db.list_instances().unwrap();
        assert_eq!(listed[0].engine_type, "microvm");
    }

    #[test]
    fn migration_adds_engine_type_to_old_db() {
        // Simulate a pre-engine_type DB: create the table without the column.
        let conn = rusqlite::Connection::open_in_memory().unwrap();
        conn.execute_batch(
            "CREATE TABLE instances (
               id TEXT PRIMARY KEY, name TEXT NOT NULL, avd_name TEXT NOT NULL,
               android_version TEXT, api_level INTEGER, system_image TEXT,
               resolution_width INTEGER NOT NULL DEFAULT 1080,
               resolution_height INTEGER NOT NULL DEFAULT 1920,
               dpi INTEGER NOT NULL DEFAULT 420, ram_mb INTEGER NOT NULL DEFAULT 4096,
               cpu_cores INTEGER NOT NULL DEFAULT 4, adb_serial TEXT, emulator_pid INTEGER,
               status TEXT NOT NULL DEFAULT 'stopped', created_at TEXT NOT NULL,
               updated_at TEXT NOT NULL);
             INSERT INTO instances (id,name,avd_name,created_at,updated_at)
               VALUES ('x','Old','wandroid_old','t','t');",
        )
        .unwrap();
        migrate(&conn).unwrap();
        let engine: String = conn
            .query_row("SELECT engine_type FROM instances WHERE id='x'", [], |r| {
                r.get(0)
            })
            .unwrap();
        assert_eq!(engine, "qemu");
        let sync_table_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='sync_groups'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(sync_table_count, 1);
        // Idempotent second run.
        migrate(&conn).unwrap();
    }

    #[test]
    fn unknown_instance_errors() {
        let db = Db::open_in_memory().unwrap();
        assert!(db
            .update_instance("nope", &InstanceUpdate::default())
            .is_err());
        assert!(db.delete_instance("nope").is_err());
    }
}
