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
    pub default_path: Option<PathBuf>,
    pub java_home: Option<String>,
}

impl DetectionEnv {
    pub fn from_process(config_sdk_path: Option<String>) -> Self {
        Self {
            config_sdk_path,
            android_home: std::env::var("ANDROID_HOME").ok().filter(|v| !v.is_empty()),
            android_sdk_root: std::env::var("ANDROID_SDK_ROOT")
                .ok()
                .filter(|v| !v.is_empty()),
            default_path: dirs::home_dir().map(|h| h.join("Library/Android/sdk")),
            java_home: std::env::var("JAVA_HOME").ok().filter(|v| !v.is_empty()),
        }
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
    if let Some(p) = &env.default_path {
        candidates.push((p.clone(), "default".into()));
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
            find_binary(
                root,
                &[
                    "cmdline-tools/latest/bin/avdmanager",
                    "tools/bin/avdmanager",
                ],
                "avdmanager",
            ),
            find_binary(
                root,
                &[
                    "cmdline-tools/latest/bin/sdkmanager",
                    "tools/bin/sdkmanager",
                ],
                "sdkmanager",
            ),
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
            default_path,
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
            std::fs::create_dir_all(dir.join("cmdline-tools/latest/bin")).unwrap();
            std::fs::write(dir.join("cmdline-tools/latest/bin/avdmanager"), "").unwrap();
            std::fs::write(dir.join("cmdline-tools/latest/bin/sdkmanager"), "").unwrap();
        }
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
