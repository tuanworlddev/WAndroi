use std::path::PathBuf;
use std::sync::OnceLock;

/// All WAndroid state lives under one directory:
/// `~/Library/Application Support/WAndroid/`
///   sdk/            internal Android SDK (emulator, platform-tools, system-images)
///   avd/            AVDs (isolated from ~/.android via ANDROID_AVD_HOME)
///   logs/           JSON app log + per-AVD emulator logs
///   wandroid.db     SQLite
///   config.toml     app config
///
/// `WANDROID_DATA_DIR` overrides the root (used by tests).
pub fn data_dir() -> PathBuf {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        if let Ok(dir) = std::env::var("WANDROID_DATA_DIR") {
            if !dir.is_empty() {
                return PathBuf::from(dir);
            }
        }
        dirs::home_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Library/Application Support/WAndroid")
    })
    .clone()
}

pub fn sdk_dir() -> PathBuf {
    data_dir().join("sdk")
}

pub fn avd_home() -> PathBuf {
    data_dir().join("avd")
}

pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}

pub fn db_path() -> PathBuf {
    data_dir().join("wandroid.db")
}

pub fn config_path() -> PathBuf {
    data_dir().join("config.toml")
}

// ---- internal SDK component paths ----

pub fn emulator_bin() -> PathBuf {
    sdk_dir().join("emulator/emulator")
}

pub fn adb_bin() -> PathBuf {
    sdk_dir().join("platform-tools/adb")
}

pub fn system_images_dir() -> PathBuf {
    sdk_dir().join("system-images")
}

/// The SDK shipped inside the .app bundle (if any):
/// `WAndroid.app/Contents/Resources/resources/sdk`.
/// Dev builds fall back to `src-tauri/resources/sdk`.
/// `WANDROID_BUNDLE_SDK` overrides (tests / power users).
pub fn bundled_sdk_dir() -> Option<PathBuf> {
    if let Ok(dir) = std::env::var("WANDROID_BUNDLE_SDK") {
        if !dir.is_empty() {
            let p = PathBuf::from(dir);
            return p.is_dir().then_some(p);
        }
    }
    // Packaged app: <exe>/../../Resources/resources/sdk
    if let Ok(exe) = std::env::current_exe() {
        if let Some(macos_dir) = exe.parent() {
            let resources = macos_dir.join("../Resources/resources/sdk");
            if resources.is_dir() {
                return std::fs::canonicalize(&resources).ok();
            }
            // Tauri may also flatten to Resources/sdk depending on config.
            let flat = macos_dir.join("../Resources/sdk");
            if flat.is_dir() {
                return std::fs::canonicalize(&flat).ok();
            }
        }
    }
    // Dev build: src-tauri/resources/sdk
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/sdk");
    dev.is_dir().then_some(dev)
}

/// Bundled scrcpy server (committed to the repo, shipped in Resources).
pub fn scrcpy_server_path() -> Option<PathBuf> {
    if let Ok(exe) = std::env::current_exe() {
        if let Some(macos_dir) = exe.parent() {
            for rel in [
                "../Resources/resources/scrcpy/scrcpy-server",
                "../Resources/scrcpy/scrcpy-server",
            ] {
                let p = macos_dir.join(rel);
                if p.is_file() {
                    return std::fs::canonicalize(&p).ok();
                }
            }
        }
    }
    let dev = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("resources/scrcpy/scrcpy-server");
    dev.is_file().then_some(dev)
}

/// One-time migration from the pre-0.2 layout (`~/.wandroid/`).
pub fn migrate_legacy_data() {
    let new_root = data_dir();
    if new_root.join("wandroid.db").exists() {
        return; // already migrated or fresh install using new layout
    }
    let old_root = match dirs::home_dir() {
        Some(h) => h.join(".wandroid"),
        None => return,
    };
    if !old_root.is_dir() {
        return;
    }
    let _ = std::fs::create_dir_all(&new_root);
    for file in ["wandroid.db", "config.toml"] {
        let (old, new) = (old_root.join(file), new_root.join(file));
        if old.is_file() && !new.exists() {
            let _ = std::fs::copy(&old, &new);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_dir_is_under_application_support_or_override() {
        let dir = data_dir();
        let s = dir.to_string_lossy();
        assert!(
            s.contains("Application Support/WAndroid")
                || std::env::var("WANDROID_DATA_DIR").is_ok(),
            "unexpected data dir: {s}"
        );
    }

    #[test]
    fn component_paths_are_inside_sdk_dir() {
        assert!(emulator_bin().starts_with(sdk_dir()));
        assert!(adb_bin().starts_with(sdk_dir()));
        assert!(system_images_dir().starts_with(sdk_dir()));
    }
}
