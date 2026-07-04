use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkBinary {
    pub name: String,
    pub path: Option<String>,
    pub version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SdkStatus {
    pub sdk_root: Option<String>,
    /// Where the root came from: "config" | "env:ANDROID_HOME" | "env:ANDROID_SDK_ROOT" | "default"
    pub source: Option<String>,
    pub ready: bool,
    pub adb: SdkBinary,
    pub emulator: SdkBinary,
    pub avdmanager: SdkBinary,
    pub sdkmanager: SdkBinary,
    pub java_home: Option<String>,
    pub hypervisor_ok: bool,
    pub missing: Vec<String>,
}

/// Inputs for SDK detection, separated from the process environment so unit
/// tests can construct arbitrary scenarios.
pub struct DetectionEnv {
    pub config_sdk_path: Option<String>,
    pub android_home: Option<String>,
    pub android_sdk_root: Option<String>,
    /// Well-known install locations, tried in order (user default, Homebrew, …).
    pub default_paths: Vec<PathBuf>,
    /// An `adb` binary found on PATH; its SDK root is used as a candidate.
    pub path_adb: Option<PathBuf>,
    pub java_home: Option<String>,
}

impl DetectionEnv {
    pub fn from_process(config_sdk_path: Option<String>) -> Self {
        let home = dirs::home_dir();
        let mut default_paths = Vec::new();
        if let Some(h) = &home {
            default_paths.push(h.join("Library/Android/sdk"));
            default_paths.push(h.join("Android/sdk"));
        }
        // Homebrew: `brew install --cask android-commandlinetools` /
        // `android-platform-tools` install under share/.
        default_paths.push(PathBuf::from(
            "/opt/homebrew/share/android-commandlinetools",
        ));
        default_paths.push(PathBuf::from("/usr/local/share/android-commandlinetools"));
        default_paths.push(PathBuf::from("/opt/android-sdk"));

        Self {
            config_sdk_path,
            android_home: std::env::var("ANDROID_HOME").ok().filter(|v| !v.is_empty()),
            android_sdk_root: std::env::var("ANDROID_SDK_ROOT")
                .ok()
                .filter(|v| !v.is_empty()),
            default_paths,
            path_adb: which_adb(),
            java_home: std::env::var("JAVA_HOME").ok().filter(|v| !v.is_empty()),
        }
    }
}

/// Locate `adb` on PATH (resolving symlinks, e.g. /opt/homebrew/bin/adb →
/// ../share/android-commandlinetools/platform-tools/adb).
fn which_adb() -> Option<PathBuf> {
    let path_var = std::env::var("PATH").ok()?;
    for dir in path_var.split(':') {
        let candidate = Path::new(dir).join("adb");
        if candidate.is_file() {
            return std::fs::canonicalize(&candidate).ok().or(Some(candidate));
        }
    }
    None
}

/// SDK root implied by an adb path (`<root>/platform-tools/adb`).
fn sdk_root_from_adb(adb: &Path) -> Option<PathBuf> {
    let platform_tools = adb.parent()?;
    if platform_tools.file_name()? == "platform-tools" {
        platform_tools.parent().map(Path::to_path_buf)
    } else {
        None
    }
}

/// A directory counts as an SDK root when it contains at least one of the
/// standard component directories.
fn looks_like_sdk_root(path: &Path) -> bool {
    path.join("platform-tools").is_dir()
        || path.join("emulator").is_dir()
        || path.join("cmdline-tools").is_dir()
        || path.join("system-images").is_dir()
}

fn pick_sdk_root(env: &DetectionEnv) -> Option<(PathBuf, String)> {
    let mut candidates: Vec<(PathBuf, String)> = Vec::new();
    if let Some(p) = &env.config_sdk_path {
        candidates.push((PathBuf::from(p), "config".into()));
    }
    if let Some(p) = &env.android_home {
        candidates.push((PathBuf::from(p), "env:ANDROID_HOME".into()));
    }
    if let Some(p) = &env.android_sdk_root {
        candidates.push((PathBuf::from(p), "env:ANDROID_SDK_ROOT".into()));
    }
    for p in &env.default_paths {
        candidates.push((p.clone(), "default".into()));
    }
    if let Some(root) = env.path_adb.as_deref().and_then(sdk_root_from_adb) {
        candidates.push((root, "path:adb".into()));
    }
    candidates
        .into_iter()
        .find(|(path, _)| looks_like_sdk_root(path))
}

/// Read `Pkg.Revision` from a component's source.properties (fast, no spawn).
fn package_revision(component_dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(component_dir.join("source.properties")).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("Pkg.Revision="))
        .map(|v| v.trim().to_string())
}

fn find_binary(root: &Path, rel_candidates: &[&str], name: &str) -> SdkBinary {
    for rel in rel_candidates {
        let p = root.join(rel);
        if p.is_file() {
            let version = package_revision(p.parent().and_then(|d| d.parent()).unwrap_or(root))
                .or_else(|| package_revision(p.parent().unwrap_or(root)));
            return SdkBinary {
                name: name.into(),
                path: Some(p.to_string_lossy().into_owned()),
                version,
            };
        }
    }
    SdkBinary {
        name: name.into(),
        path: None,
        version: None,
    }
}

/// Compare dotted revision strings ("21.0" > "19.0" > "9").
fn revision_key(rev: &str) -> Vec<u32> {
    rev.split('.')
        .map(|part| part.trim().parse().unwrap_or(0))
        .collect()
}

/// Find a cmdline-tools binary, scanning every installed copy
/// (`cmdline-tools/latest`, `latest-2`, `21.0`, …) and picking the newest.
/// sdkmanager installs a fresh copy as `latest-2` when `latest` already
/// exists, so hardcoding `latest` misses user-installed upgrades.
fn find_cmdline_tool(root: &Path, name: &str) -> SdkBinary {
    let mut best: Option<(Vec<u32>, PathBuf, Option<String>)> = None;
    if let Ok(entries) = std::fs::read_dir(root.join("cmdline-tools")) {
        for entry in entries.flatten() {
            let dir = entry.path();
            let bin = dir.join("bin").join(name);
            if !bin.is_file() {
                continue;
            }
            let version = package_revision(&dir);
            let key = version.as_deref().map(revision_key).unwrap_or_default();
            if best.as_ref().map(|(k, _, _)| key > *k).unwrap_or(true) {
                best = Some((key, bin, version));
            }
        }
    }
    if let Some((_, path, version)) = best {
        return SdkBinary {
            name: name.into(),
            path: Some(path.to_string_lossy().into_owned()),
            version,
        };
    }
    // Legacy layout fallback.
    find_binary(root, &[&format!("tools/bin/{name}")], name)
}

fn detect_java(env: &DetectionEnv) -> Option<String> {
    if let Some(jh) = &env.java_home {
        if Path::new(jh).join("bin/java").is_file() {
            return Some(jh.clone());
        }
    }
    // macOS helper: prints the preferred JAVA_HOME, exits non-zero when none.
    let out = Command::new("/usr/libexec/java_home").output().ok()?;
    if out.status.success() {
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !path.is_empty() {
            return Some(path);
        }
    }
    None
}

fn hypervisor_ok() -> bool {
    Command::new("sysctl")
        .args(["-n", "kern.hv_support"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
        .unwrap_or(false)
}

pub fn detect(env: &DetectionEnv) -> SdkStatus {
    let root = pick_sdk_root(env);

    let (root_path, source) = match &root {
        Some((p, s)) => (Some(p.clone()), Some(s.clone())),
        None => (None, None),
    };

    let empty = |name: &str| SdkBinary {
        name: name.into(),
        path: None,
        version: None,
    };

    let (adb, emulator, avdmanager, sdkmanager) = match &root_path {
        Some(root) => (
            find_binary(root, &["platform-tools/adb"], "adb"),
            find_binary(root, &["emulator/emulator"], "emulator"),
            find_cmdline_tool(root, "avdmanager"),
            find_cmdline_tool(root, "sdkmanager"),
        ),
        None => (
            empty("adb"),
            empty("emulator"),
            empty("avdmanager"),
            empty("sdkmanager"),
        ),
    };

    let java_home = detect_java(env);

    let mut missing = Vec::new();
    if root_path.is_none() {
        missing.push("sdk".to_string());
    }
    for bin in [&adb, &emulator, &avdmanager, &sdkmanager] {
        if bin.path.is_none() {
            missing.push(bin.name.clone());
        }
    }
    // avdmanager/sdkmanager are JVM launchers; they are unusable without Java.
    if java_home.is_none() && (avdmanager.path.is_some() || sdkmanager.path.is_some()) {
        missing.push("java".to_string());
    }

    let ready = root_path.is_some()
        && adb.path.is_some()
        && emulator.path.is_some()
        && avdmanager.path.is_some()
        && sdkmanager.path.is_some()
        && java_home.is_some();

    SdkStatus {
        sdk_root: root_path.map(|p| p.to_string_lossy().into_owned()),
        source,
        ready,
        adb,
        emulator,
        avdmanager,
        sdkmanager,
        java_home,
        hypervisor_ok: hypervisor_ok(),
        missing,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env_with(default_path: Option<PathBuf>) -> DetectionEnv {
        DetectionEnv {
            config_sdk_path: None,
            android_home: None,
            android_sdk_root: None,
            default_paths: default_path.into_iter().collect(),
            path_adb: None,
            java_home: None,
        }
    }

    fn make_fake_sdk(dir: &Path, with_cmdline_tools: bool) {
        std::fs::create_dir_all(dir.join("platform-tools")).unwrap();
        std::fs::write(dir.join("platform-tools/adb"), "").unwrap();
        std::fs::write(
            dir.join("platform-tools/source.properties"),
            "Pkg.Revision=35.0.2\n",
        )
        .unwrap();
        std::fs::create_dir_all(dir.join("emulator")).unwrap();
        std::fs::write(dir.join("emulator/emulator"), "").unwrap();
        if with_cmdline_tools {
            add_cmdline_tools(dir, "latest", "19.0");
        }
    }

    fn add_cmdline_tools(dir: &Path, subdir: &str, revision: &str) {
        let base = dir.join("cmdline-tools").join(subdir);
        std::fs::create_dir_all(base.join("bin")).unwrap();
        std::fs::write(base.join("bin/avdmanager"), "").unwrap();
        std::fs::write(base.join("bin/sdkmanager"), "").unwrap();
        std::fs::write(
            base.join("source.properties"),
            format!("Pkg.Revision={revision}\n"),
        )
        .unwrap();
    }

    #[test]
    fn no_sdk_anywhere() {
        let status = detect(&env_with(None));
        assert!(!status.ready);
        assert!(status.sdk_root.is_none());
        assert!(status.missing.contains(&"sdk".to_string()));
        assert!(status.missing.contains(&"adb".to_string()));
    }

    #[test]
    fn env_var_takes_priority_over_default() {
        let tmp = std::env::temp_dir().join(format!("wandroid-test-{}", std::process::id()));
        let env_sdk = tmp.join("env-sdk");
        let default_sdk = tmp.join("default-sdk");
        make_fake_sdk(&env_sdk, true);
        make_fake_sdk(&default_sdk, true);

        let mut env = env_with(Some(default_sdk.clone()));
        env.android_home = Some(env_sdk.to_string_lossy().into_owned());
        let status = detect(&env);
        assert_eq!(status.source.as_deref(), Some("env:ANDROID_HOME"));
        assert_eq!(
            status.sdk_root.as_deref(),
            Some(env_sdk.to_string_lossy().as_ref())
        );
        assert_eq!(status.adb.version.as_deref(), Some("35.0.2"));
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn missing_cmdline_tools_reported() {
        let tmp = std::env::temp_dir().join(format!("wandroid-test2-{}", std::process::id()));
        let sdk = tmp.join("sdk");
        make_fake_sdk(&sdk, false);

        let status = detect(&env_with(Some(sdk)));
        assert!(!status.ready);
        assert!(status.missing.contains(&"avdmanager".to_string()));
        assert!(status.missing.contains(&"sdkmanager".to_string()));
        assert!(status.adb.path.is_some());
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn newest_cmdline_tools_copy_wins() {
        // sdkmanager installs upgrades as latest-2 next to a stale latest.
        let tmp = std::env::temp_dir().join(format!("wandroid-test-ct-{}", std::process::id()));
        let sdk = tmp.join("sdk");
        make_fake_sdk(&sdk, false);
        add_cmdline_tools(&sdk, "latest", "19.0");
        add_cmdline_tools(&sdk, "latest-2", "21.0");

        let status = detect(&env_with(Some(sdk.clone())));
        assert_eq!(status.avdmanager.version.as_deref(), Some("21.0"));
        assert!(status
            .avdmanager
            .path
            .as_deref()
            .unwrap()
            .contains("latest-2"));
        assert_eq!(status.sdkmanager.version.as_deref(), Some("21.0"));
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn sdk_root_derived_from_path_adb() {
        let tmp = std::env::temp_dir().join(format!("wandroid-test-pa-{}", std::process::id()));
        let sdk = tmp.join("brew-sdk");
        make_fake_sdk(&sdk, true);

        let mut env = env_with(None);
        env.path_adb = Some(sdk.join("platform-tools/adb"));
        let status = detect(&env);
        assert_eq!(status.source.as_deref(), Some("path:adb"));
        assert_eq!(
            status.sdk_root.as_deref(),
            Some(sdk.to_string_lossy().as_ref())
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn later_default_path_is_tried() {
        let tmp = std::env::temp_dir().join(format!("wandroid-test-dp-{}", std::process::id()));
        let brew_sdk = tmp.join("homebrew/share/android-commandlinetools");
        make_fake_sdk(&brew_sdk, true);

        let mut env = env_with(None);
        env.default_paths = vec![tmp.join("missing/sdk"), brew_sdk.clone()];
        let status = detect(&env);
        assert_eq!(
            status.sdk_root.as_deref(),
            Some(brew_sdk.to_string_lossy().as_ref())
        );
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn revision_ordering() {
        assert!(revision_key("21.0") > revision_key("19.0"));
        assert!(revision_key("9") < revision_key("19.0"));
        assert!(revision_key("12.0.1") > revision_key("12.0"));
    }

    #[test]
    fn config_override_wins() {
        let tmp = std::env::temp_dir().join(format!("wandroid-test3-{}", std::process::id()));
        let config_sdk = tmp.join("config-sdk");
        let env_sdk = tmp.join("env-sdk");
        make_fake_sdk(&config_sdk, true);
        make_fake_sdk(&env_sdk, true);

        let mut env = env_with(None);
        env.config_sdk_path = Some(config_sdk.to_string_lossy().into_owned());
        env.android_home = Some(env_sdk.to_string_lossy().into_owned());
        let status = detect(&env);
        assert_eq!(status.source.as_deref(), Some("config"));
        std::fs::remove_dir_all(&tmp).ok();
    }

    #[test]
    fn invalid_config_path_falls_through() {
        let tmp = std::env::temp_dir().join(format!("wandroid-test4-{}", std::process::id()));
        let real_sdk = tmp.join("real-sdk");
        make_fake_sdk(&real_sdk, true);

        let mut env = env_with(Some(real_sdk));
        env.config_sdk_path = Some("/nonexistent/definitely/not/sdk".into());
        let status = detect(&env);
        assert_eq!(status.source.as_deref(), Some("default"));
        std::fs::remove_dir_all(&tmp).ok();
    }
}
