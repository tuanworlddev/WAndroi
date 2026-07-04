use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

use super::error::{Error, Result};
use super::exec;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemImage {
    pub package: String,
    pub api_level: i64,
    pub api_target: String,
    pub tag: String,
    pub installed: bool,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AvdInfo {
    pub name: String,
    pub target: Option<String>,
    pub system_image: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct AvdConfig {
    pub system_image: String, // full sdkmanager package id
    pub resolution_width: u32,
    pub resolution_height: u32,
    pub dpi: u32,
    pub ram_mb: u32,
    pub cpu_cores: u32,
}

/// Android version name per API level (for display).
pub fn android_version_name(api: i64) -> &'static str {
    match api {
        28 => "9",
        29 => "10",
        30 => "11",
        31 => "12",
        32 => "12L",
        33 => "13",
        34 => "14",
        35 => "15",
        36 => "16",
        37 => "17",
        _ => "?",
    }
}

/// AVD names must be safe for avdmanager and file paths.
pub fn validate_avd_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(Error::InvalidName {
            reason: "name is empty".into(),
        });
    }
    if name.len() > 60 {
        return Err(Error::InvalidName {
            reason: "name is longer than 60 characters".into(),
        });
    }
    let ok = name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'));
    if !ok {
        return Err(Error::InvalidName {
            reason: "only letters, digits, '_', '-' and '.' are allowed".into(),
        });
    }
    if !name.chars().next().unwrap().is_ascii_alphanumeric() {
        return Err(Error::InvalidName {
            reason: "name must start with a letter or digit".into(),
        });
    }
    Ok(())
}

/// Turn a display name ("My Device") into a unique AVD name ("wandroid_my_device").
pub fn avd_name_from_display(display: &str, existing: &[String]) -> String {
    let base: String = display
        .to_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect::<String>()
        .split('_')
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("_");
    let base = if base.is_empty() {
        "device".to_string()
    } else {
        base
    };
    let candidate = format!("wandroid_{base}");
    if !existing.contains(&candidate) {
        return candidate;
    }
    for i in 2.. {
        let c = format!("wandroid_{base}_{i}");
        if !existing.contains(&c) {
            return c;
        }
    }
    unreachable!()
}

/// Parse one sdkmanager --list line into a SystemImage (arm64 playstore only).
/// Line shape: `  system-images;android-36;google_apis_playstore;arm64-v8a | 7 | Google Play ARM 64 v8a System Image [| path]`
fn parse_image_line(line: &str, installed: bool) -> Option<SystemImage> {
    let first = line.split('|').next()?.trim();
    if !first.starts_with("system-images;") || !first.ends_with(";arm64-v8a") {
        return None;
    }
    let parts: Vec<&str> = first.split(';').collect();
    if parts.len() != 4 {
        return None;
    }
    let api_target = parts[1].to_string(); // "android-36" | "android-37.1"
    let tag = parts[2].to_string();
    if !tag.starts_with("google_apis_playstore") {
        return None;
    }
    // Skip preview/codename targets (android-CANARY etc.)
    let ver = api_target.strip_prefix("android-")?;
    let api_level: i64 = ver.split('.').next()?.parse().ok()?;

    let flavor = match tag.as_str() {
        "google_apis_playstore" => "",
        "google_apis_playstore_ps16k" => " (16 KB pages)",
        "google_apis_playstore_tablet" => " (tablet)",
        _ => " (variant)",
    };
    Some(SystemImage {
        package: first.to_string(),
        api_level,
        display_name: format!(
            "Android {} (API {}){}",
            android_version_name(api_level),
            ver,
            flavor
        ),
        api_target,
        tag,
        installed,
    })
}

/// Parse full `sdkmanager --list` output. The output has an "Installed packages:"
/// section followed by "Available Packages:"; both may contain system images.
pub fn parse_sdkmanager_list(output: &str) -> Vec<SystemImage> {
    let mut images: HashMap<String, SystemImage> = HashMap::new();
    let mut in_installed = false;
    for line in output.lines() {
        let lower = line.to_lowercase();
        if lower.contains("installed packages:") {
            in_installed = true;
            continue;
        }
        if lower.contains("available packages:") {
            in_installed = false;
            continue;
        }
        if let Some(img) = parse_image_line(line, in_installed) {
            // Installed entries win over available duplicates.
            images
                .entry(img.package.clone())
                .and_modify(|existing| existing.installed |= img.installed)
                .or_insert(img);
        }
    }
    let mut list: Vec<SystemImage> = images.into_values().collect();
    // Newest first; plain playstore flavor before variants at same level.
    list.sort_by(|a, b| {
        b.api_level
            .cmp(&a.api_level)
            .then_with(|| a.tag.len().cmp(&b.tag.len()))
            .then_with(|| a.package.cmp(&b.package))
    });
    list
}

pub struct AvdManager {
    pub avdmanager_path: String,
    pub sdkmanager_path: String,
    pub emulator_path: String,
}

fn avd_home() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".android/avd")
}

impl AvdManager {
    /// arm64 Google Play images, installed + available. Requires network for
    /// the "available" half; falls back to installed-only on failure.
    pub fn list_system_images(&self) -> Result<Vec<SystemImage>> {
        let out = exec::run(&self.sdkmanager_path, &["--list"], None)?;
        if !out.success && out.stdout.is_empty() {
            return Err(Error::CommandFailed {
                command: "sdkmanager --list".into(),
                stdout: exec::truncate(&out.stdout, 2000),
                stderr: exec::truncate(&out.stderr, 2000),
            });
        }
        Ok(parse_sdkmanager_list(&out.stdout))
    }

    pub fn list_avds(&self) -> Result<Vec<AvdInfo>> {
        let out = exec::run_ok(&self.emulator_path, &["-list-avds"], None)?;
        let mut avds = Vec::new();
        for name in out.stdout.lines().map(str::trim).filter(|l| {
            // emulator -list-avds may print INFO lines; AVD names have no spaces.
            !l.is_empty() && !l.contains(' ') && !l.starts_with("INFO")
        }) {
            let ini = avd_home().join(format!("{name}.ini"));
            let target = std::fs::read_to_string(&ini).ok().and_then(|text| {
                text.lines()
                    .find_map(|l| l.strip_prefix("target=").map(|v| v.trim().to_string()))
            });
            let config = avd_home().join(format!("{name}.avd/config.ini"));
            let system_image = std::fs::read_to_string(&config).ok().and_then(|text| {
                text.lines().find_map(|l| {
                    l.split_once('=').and_then(|(k, v)| {
                        (k.trim() == "image.sysdir.1").then(|| v.trim().to_string())
                    })
                })
            });
            avds.push(AvdInfo {
                name: name.to_string(),
                target,
                system_image,
            });
        }
        Ok(avds)
    }

    /// Install a system image via sdkmanager (accepts licenses). Long-running;
    /// call from a background thread. sdkmanager prints `[====   ] 42% …`
    /// progress even when piped; each parsed percent is fed to `on_progress`.
    pub fn install_system_image(
        &self,
        package: &str,
        mut on_progress: impl FnMut(u8, &str),
    ) -> Result<()> {
        use std::io::{BufReader, Write};
        use std::process::{Command, Stdio};

        let yes = "y\n".repeat(20);
        exec::run(&self.sdkmanager_path, &["--licenses"], Some(&yes))?;

        let mut child = Command::new(&self.sdkmanager_path)
            .arg(package)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| Error::Other(format!("failed to start sdkmanager: {e}")))?;
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(yes.as_bytes());
        }

        // sdkmanager redraws one line with \r; split on both \r and \n.
        let stdout = child.stdout.take().expect("piped stdout");
        let mut reader = BufReader::new(stdout);
        let mut buf = Vec::new();
        let mut last_pct = 0u8;
        loop {
            buf.clear();
            let n = read_until_any(&mut reader, &mut buf, b"\r\n")?;
            if n == 0 {
                break;
            }
            let line = String::from_utf8_lossy(&buf);
            if let Some(pct) = parse_progress_percent(&line) {
                if pct != last_pct {
                    last_pct = pct;
                    let phase = if line.contains("Downloading") {
                        "downloading"
                    } else if line.contains("Unzipping") {
                        "unzipping"
                    } else {
                        "installing"
                    };
                    on_progress(pct, phase);
                }
            }
        }
        let status = child.wait()?;
        if !status.success() {
            return Err(Error::CommandFailed {
                command: format!("sdkmanager {package}"),
                stdout: String::new(),
                stderr: format!("exit code {}", status.code().unwrap_or(-1)),
            });
        }
        Ok(())
    }

    pub fn is_image_installed(&self, package: &str) -> bool {
        // Fast local check: system-images;android-36;tag;abi → <sdk>/system-images/android-36/tag/abi
        if let Some(sdk_root) = std::path::Path::new(&self.sdkmanager_path)
            .ancestors()
            .nth(3)
        {
            let rel: PathBuf = package.split(';').collect();
            return sdk_root.join(rel).is_dir();
        }
        false
    }

    /// Create an AVD and apply the WAndroid hardware profile.
    ///
    /// CRITICAL: cmdline-tools avdmanager writes `target=android-0` into the
    /// AVD .ini for dot-versioned targets (android-37.1 …). API level 0 makes
    /// the emulator silently disable HVF on Apple Silicon and the guest never
    /// boots (see docs/research/android-emulator-apple-silicon.md). We patch
    /// the .ini with the real target and fix config.ini defaults after create.
    pub fn create_avd(&self, name: &str, config: &AvdConfig) -> Result<()> {
        validate_avd_name(name)?;
        let api_target =
            config.system_image.split(';').nth(1).ok_or_else(|| {
                Error::Other(format!("bad image package: {}", config.system_image))
            })?;

        exec::run_ok(
            &self.avdmanager_path,
            &[
                "create",
                "avd",
                "--name",
                name,
                "--package",
                &config.system_image,
                "--device",
                "pixel_7",
                "--force",
            ],
            Some("no\n"), // "Do you wish to create a custom hardware profile?"
        )?;

        // -- patch <name>.ini: fix target=android-0
        let ini_path = avd_home().join(format!("{name}.ini"));
        let ini = std::fs::read_to_string(&ini_path)?;
        let patched: String = ini
            .lines()
            .map(|l| {
                if l.starts_with("target=") {
                    format!("target={api_target}")
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&ini_path, patched)?;

        // -- patch config.ini with hardware profile + sane defaults
        self.patch_config_ini(name, config)?;
        Ok(())
    }

    fn patch_config_ini(&self, name: &str, config: &AvdConfig) -> Result<()> {
        let path = avd_home().join(format!("{name}.avd/config.ini"));
        let text = std::fs::read_to_string(&path)?;
        let mut map: Vec<(String, String)> = text
            .lines()
            .filter_map(|l| {
                l.split_once('=')
                    .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            })
            .collect();

        let playstore = config.system_image.contains("playstore");
        let overrides: Vec<(&str, String)> = vec![
            (
                "PlayStore.enabled",
                if playstore { "yes" } else { "no" }.into(),
            ),
            ("hw.keyboard", "yes".into()),
            ("hw.ramSize", config.ram_mb.to_string()),
            ("hw.cpu.ncore", config.cpu_cores.to_string()),
            ("hw.lcd.width", config.resolution_width.to_string()),
            ("hw.lcd.height", config.resolution_height.to_string()),
            ("hw.lcd.density", config.dpi.to_string()),
            ("hw.gpu.enabled", "yes".into()),
            ("hw.gpu.mode", "auto".into()),
            ("disk.dataPartition.size", "8G".into()),
        ];
        for (key, value) in overrides {
            match map.iter_mut().find(|(k, _)| k == key) {
                Some(entry) => entry.1 = value,
                None => map.push((key.to_string(), value)),
            }
        }

        let out: String = map
            .into_iter()
            .map(|(k, v)| format!("{k} = {v}"))
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&path, out)?;
        Ok(())
    }

    pub fn delete_avd(&self, name: &str) -> Result<()> {
        validate_avd_name(name)?;
        // avdmanager delete may fail for AVDs it can't parse; fall back to rm.
        let out = exec::run(
            &self.avdmanager_path,
            &["delete", "avd", "--name", name],
            None,
        )?;
        let avd_dir = avd_home().join(format!("{name}.avd"));
        let ini = avd_home().join(format!("{name}.ini"));
        if avd_dir.exists() {
            std::fs::remove_dir_all(&avd_dir)?;
        }
        if ini.exists() {
            std::fs::remove_file(&ini)?;
        }
        if !out.success && (avd_dir.exists() || ini.exists()) {
            return Err(Error::Other(format!("could not delete AVD {name}")));
        }
        Ok(())
    }

    /// Clone by copying the .avd directory and rewriting identity keys.
    /// avdmanager has no clone command; this mirrors what Android Studio does.
    pub fn clone_avd(&self, source: &str, target: &str) -> Result<()> {
        validate_avd_name(source)?;
        validate_avd_name(target)?;
        let src_dir = avd_home().join(format!("{source}.avd"));
        let src_ini = avd_home().join(format!("{source}.ini"));
        let dst_dir = avd_home().join(format!("{target}.avd"));
        let dst_ini = avd_home().join(format!("{target}.ini"));
        if !src_dir.is_dir() || !src_ini.is_file() {
            return Err(Error::Other(format!("source AVD {source} not found")));
        }
        if dst_dir.exists() || dst_ini.exists() {
            return Err(Error::Other(format!("target AVD {target} already exists")));
        }

        copy_dir_recursive(&src_dir, &dst_dir)?;

        // <target>.ini: point at the new directory
        let ini = std::fs::read_to_string(&src_ini)?;
        let new_ini: String = ini
            .lines()
            .map(|l| {
                if l.starts_with("path=") {
                    format!("path={}", dst_dir.display())
                } else if l.starts_with("path.rel=") {
                    format!("path.rel=avd/{target}.avd")
                } else {
                    l.to_string()
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&dst_ini, new_ini)?;

        // config.ini inside the clone: rewrite AvdId / display name
        let cfg_path = dst_dir.join("config.ini");
        if let Ok(cfg) = std::fs::read_to_string(&cfg_path) {
            let new_cfg: String = cfg
                .lines()
                .map(|l| {
                    let key = l.split('=').next().unwrap_or("").trim();
                    match key {
                        "AvdId" => format!("AvdId = {target}"),
                        "avd.ini.displayname" => format!("avd.ini.displayname = {target}"),
                        _ => l.to_string(),
                    }
                })
                .collect::<Vec<_>>()
                .join("\n")
                + "\n";
            std::fs::write(&cfg_path, new_cfg)?;
        }

        // Remove stale lock files and hardware-qemu caches from the copy.
        for stale in [
            "hardware-qemu.ini.lock",
            "multiinstance.lock",
            "snapshot.lock",
        ] {
            let p = dst_dir.join(stale);
            if p.exists() {
                let _ = if p.is_dir() {
                    std::fs::remove_dir_all(&p)
                } else {
                    std::fs::remove_file(&p)
                };
            }
        }
        Ok(())
    }

    pub fn get_avd_config(&self, name: &str) -> Result<HashMap<String, String>> {
        let path = avd_home().join(format!("{name}.avd/config.ini"));
        let text = std::fs::read_to_string(&path)?;
        Ok(text
            .lines()
            .filter_map(|l| {
                l.split_once('=')
                    .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
            })
            .collect())
    }
}

/// Read bytes until any delimiter in `delims` (or EOF). Returns bytes read.
fn read_until_any(
    reader: &mut impl std::io::BufRead,
    buf: &mut Vec<u8>,
    delims: &[u8],
) -> std::io::Result<usize> {
    let mut total = 0;
    loop {
        let available = reader.fill_buf()?;
        if available.is_empty() {
            return Ok(total);
        }
        if let Some(pos) = available.iter().position(|b| delims.contains(b)) {
            buf.extend_from_slice(&available[..pos]);
            reader.consume(pos + 1);
            return Ok(total + pos + 1);
        }
        let len = available.len();
        buf.extend_from_slice(available);
        reader.consume(len);
        total += len;
    }
}

/// Extract "42" from `[====   ] 42% Downloading …`.
fn parse_progress_percent(line: &str) -> Option<u8> {
    let pct_pos = line.find('%')?;
    let head = &line[..pct_pos];
    let digits: String = head
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    digits.parse().ok()
}

fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_recursive(&entry.path(), &to)?;
        } else {
            std::fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avd_name_validation() {
        assert!(validate_avd_name("wandroid_my_device").is_ok());
        assert!(validate_avd_name("Device-2.0").is_ok());
        assert!(validate_avd_name("").is_err());
        assert!(validate_avd_name("has space").is_err());
        assert!(validate_avd_name("emoji😀").is_err());
        assert!(validate_avd_name("_leading").is_err());
        assert!(validate_avd_name(&"x".repeat(61)).is_err());
    }

    #[test]
    fn display_to_avd_name() {
        let existing = vec!["wandroid_my_device".to_string()];
        assert_eq!(
            avd_name_from_display("My Device", &[]),
            "wandroid_my_device"
        );
        assert_eq!(
            avd_name_from_display("My Device", &existing),
            "wandroid_my_device_2"
        );
        assert_eq!(avd_name_from_display("!!!", &[]), "wandroid_device");
        assert_eq!(
            avd_name_from_display("Pixel  7  Pro", &[]),
            "wandroid_pixel_7_pro"
        );
    }

    #[test]
    fn parses_sdkmanager_list_sections() {
        let output = "\
Installed packages:
  Path                                                              | Version | Description
  -------                                                           | ------- | -------
  system-images;android-37.1;google_apis_playstore_ps16k;arm64-v8a | 6       | 16 KB Page Size Google Play ARM 64 v8a System Image | system-images/android-37.1/google_apis_playstore_ps16k/arm64-v8a

Available Packages:
  system-images;android-28;google_apis_playstore;arm64-v8a          | 2       | Google ARM64-V8a Play ARM 64 v8a System Image
  system-images;android-36;google_apis_playstore;arm64-v8a          | 7       | Google Play ARM 64 v8a System Image
  system-images;android-36;google_apis;x86_64                       | 7       | Google APIs x86_64 System Image
  system-images;android-37.1;google_apis_playstore_ps16k;arm64-v8a  | 6       | 16 KB Page Size Google Play ARM 64 v8a System Image
  system-images;android-CANARY;google_apis_playstore_ps16k;arm64-v8a | 13     | 16 KB Page Size Google Play ARM 64 v8a System Image
";
        let images = parse_sdkmanager_list(output);
        // x86_64 and CANARY excluded; 37.1 dedup'd as installed; 28 + 36 available.
        assert_eq!(images.len(), 3);
        assert!(images[0].package.contains("android-37.1"));
        assert!(images[0].installed);
        assert_eq!(images[0].api_level, 37);
        assert!(images.iter().all(|i| i.package.ends_with("arm64-v8a")));
        assert!(!images[1].installed);
    }

    #[test]
    fn progress_percent_parsing() {
        assert_eq!(
            parse_progress_percent("[====   ] 42% Downloading x86_64 emulator"),
            Some(42)
        );
        assert_eq!(parse_progress_percent("[=] 5% Unzipping... path"), Some(5));
        assert_eq!(parse_progress_percent("no percent here"), None);
        assert_eq!(parse_progress_percent("100% Unzipping"), Some(100));
    }

    #[test]
    fn image_line_rejects_non_playstore() {
        assert!(parse_image_line(
            "  system-images;android-36;google_apis;arm64-v8a | 7 | Google APIs",
            false
        )
        .is_none());
        assert!(parse_image_line(
            "  system-images;android-36;google_apis_playstore;x86_64 | 7 | GP",
            false
        )
        .is_none());
    }
}
