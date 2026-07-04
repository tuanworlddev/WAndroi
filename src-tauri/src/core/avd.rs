//! Pure-Rust AVD management. avdmanager is just a .ini writer behind a JVM —
//! we write the same files directly (formats validated against real AVDs in
//! docs/research/), which removes the Java dependency entirely and avoids the
//! cmdline-tools `target=android-0` bug by construction.
//!
//! AVDs live in `<data>/avd` (not ~/.android) via ANDROID_AVD_HOME.

use serde::Serialize;
use std::collections::HashMap;
use std::path::PathBuf;

use super::error::{Error, Result};
use super::images;
use super::paths;

#[derive(Debug, Clone, Serialize)]
pub struct AvdInfo {
    pub name: String,
    pub target: Option<String>,
    pub system_image: Option<String>,
}

#[derive(Debug, Clone)]
pub struct AvdSpec {
    /// Catalog package id, e.g. "system-images;android-34;google_apis_playstore;arm64-v8a"
    pub system_image: String,
    pub display_name: String,
    pub resolution_width: u32,
    pub resolution_height: u32,
    pub dpi: u32,
    pub ram_mb: u32,
    pub cpu_cores: u32,
}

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

fn avd_dir(name: &str) -> PathBuf {
    paths::avd_home().join(format!("{name}.avd"))
}

fn avd_ini(name: &str) -> PathBuf {
    paths::avd_home().join(format!("{name}.ini"))
}

fn split_package(package: &str) -> Result<(String, String)> {
    let parts: Vec<&str> = package.split(';').collect();
    if parts.len() != 4 || parts[0] != "system-images" {
        return Err(Error::Other(format!("bad image package: {package}")));
    }
    Ok((parts[1].to_string(), parts[2].to_string())) // (api_target, tag)
}

/// Render config.ini for an AVD. The key set mirrors a known-good
/// avdmanager-created AVD (see docs/research/android-emulator-apple-silicon.md)
/// with WAndroid's hardware profile applied.
pub fn render_config_ini(name: &str, spec: &AvdSpec) -> Result<String> {
    let (api_target, tag) = split_package(&spec.system_image)?;
    let playstore = tag.starts_with("google_apis_playstore");
    Ok(format!(
        "AvdId = {name}\n\
         PlayStore.enabled = {playstore}\n\
         abi.type = arm64-v8a\n\
         avd.ini.displayname = {display}\n\
         avd.ini.encoding = UTF-8\n\
         disk.dataPartition.size = 8G\n\
         fastboot.forceColdBoot = no\n\
         fastboot.forceFastBoot = yes\n\
         hw.accelerometer = yes\n\
         hw.arc = false\n\
         hw.audioInput = yes\n\
         hw.audioOutput = yes\n\
         hw.battery = yes\n\
         hw.camera.back = emulated\n\
         hw.camera.front = emulated\n\
         hw.cpu.arch = arm64\n\
         hw.cpu.ncore = {cores}\n\
         hw.dPad = no\n\
         hw.gps = yes\n\
         hw.gpu.enabled = yes\n\
         hw.gpu.mode = auto\n\
         hw.initialOrientation = portrait\n\
         hw.keyboard = yes\n\
         hw.lcd.density = {dpi}\n\
         hw.lcd.height = {height}\n\
         hw.lcd.width = {width}\n\
         hw.mainKeys = no\n\
         hw.ramSize = {ram}\n\
         hw.sdCard = yes\n\
         hw.sensors.orientation = yes\n\
         hw.sensors.proximity = yes\n\
         hw.trackBall = no\n\
         image.sysdir.1 = system-images/{api_target}/{tag}/arm64-v8a/\n\
         runtime.network.latency = none\n\
         runtime.network.speed = full\n\
         sdcard.size = 512M\n\
         showDeviceFrame = no\n\
         tag.display = Google Play\n\
         tag.id = {tag}\n\
         vm.heapSize = 256M\n",
        playstore = if playstore { "yes" } else { "no" },
        display = spec.display_name,
        cores = spec.cpu_cores,
        dpi = spec.dpi,
        height = spec.resolution_height,
        width = spec.resolution_width,
        ram = spec.ram_mb,
    ))
}

fn render_root_ini(name: &str, api_target: &str) -> String {
    format!(
        "avd.ini.encoding=UTF-8\n\
         path={}\n\
         path.rel=avd/{name}.avd\n\
         target={api_target}\n",
        avd_dir(name).display(),
    )
}

/// Create an AVD by writing its metadata directly. The emulator creates the
/// writable disk images (userdata, cache, sdcard) on first boot; we seed
/// userdata.img from the system image when present, exactly like avdmanager.
pub fn create_avd(name: &str, spec: &AvdSpec) -> Result<()> {
    validate_avd_name(name)?;
    let (api_target, _) = split_package(&spec.system_image)?;

    let image_dir = images::install_dir(&spec.system_image)
        .ok_or_else(|| Error::Other(format!("bad image package: {}", spec.system_image)))?;
    if !image_dir.join("system.img").is_file() {
        return Err(Error::Other(format!(
            "system image {} is not installed",
            spec.system_image
        )));
    }

    let dir = avd_dir(name);
    if dir.exists() || avd_ini(name).exists() {
        return Err(Error::Other(format!("AVD {name} already exists")));
    }
    std::fs::create_dir_all(&dir)?;

    std::fs::write(dir.join("config.ini"), render_config_ini(name, spec)?)?;
    std::fs::write(avd_ini(name), render_root_ini(name, &api_target))?;

    let seed_userdata = image_dir.join("userdata.img");
    if seed_userdata.is_file() {
        std::fs::copy(&seed_userdata, dir.join("userdata.img"))?;
    }
    log::info!(target: "avd", "created AVD {name} ({api_target})");
    Ok(())
}

pub fn list_avds() -> Result<Vec<AvdInfo>> {
    let mut avds = Vec::new();
    let home = paths::avd_home();
    let Ok(entries) = std::fs::read_dir(&home) else {
        return Ok(avds);
    };
    for entry in entries.flatten() {
        let file = entry.file_name().to_string_lossy().into_owned();
        let Some(name) = file.strip_suffix(".ini") else {
            continue;
        };
        let ini = std::fs::read_to_string(entry.path()).unwrap_or_default();
        let target = ini
            .lines()
            .find_map(|l| l.strip_prefix("target=").map(|v| v.trim().to_string()));
        let config = get_avd_config(name).unwrap_or_default();
        avds.push(AvdInfo {
            name: name.to_string(),
            target,
            system_image: config.get("image.sysdir.1").cloned(),
        });
    }
    avds.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(avds)
}

pub fn get_avd_config(name: &str) -> Result<HashMap<String, String>> {
    let text = std::fs::read_to_string(avd_dir(name).join("config.ini"))?;
    Ok(text
        .lines()
        .filter_map(|l| {
            l.split_once('=')
                .map(|(k, v)| (k.trim().to_string(), v.trim().to_string()))
        })
        .collect())
}

pub fn delete_avd(name: &str) -> Result<()> {
    validate_avd_name(name)?;
    let dir = avd_dir(name);
    let ini = avd_ini(name);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    if ini.exists() {
        std::fs::remove_file(&ini)?;
    }
    // Reclaim any COW base this AVD was the last user of.
    if let Ok((n, freed)) = super::qcow2_manager::gc_bases(&paths::avd_home()) {
        if n > 0 {
            log::info!(target: "avd", "delete {name}: reclaimed {n} base(s), {} MB", freed / (1024 * 1024));
        }
    }
    Ok(())
}

pub fn clone_avd(source: &str, target: &str) -> Result<()> {
    validate_avd_name(source)?;
    validate_avd_name(target)?;
    let src_dir = avd_dir(source);
    if !src_dir.is_dir() || !avd_ini(source).is_file() {
        return Err(Error::Other(format!("source AVD {source} not found")));
    }
    let dst_dir = avd_dir(target);
    if dst_dir.exists() || avd_ini(target).exists() {
        return Err(Error::Other(format!("target AVD {target} already exists")));
    }

    // Copy-on-write clone: the multi-GB userdata overlay is NOT copied.
    // The source's live overlay is frozen into a shared base
    // (~/…/WAndroid/base-images/) and both source and clone continue as
    // cheap deltas on top of it (see qcow2_manager).
    let src_userdata = src_dir.join("userdata-qemu.img.qcow2");
    let cow_base = if src_userdata.is_file() {
        let base_name = format!("{source}-userdata");
        let bases = super::qcow2_manager::base_images_dir();
        let base_path = bases.join(format!("{base_name}.qcow2"));
        let base = if base_path.is_file() {
            base_path // source was frozen by an earlier clone; reuse
        } else {
            super::qcow2_manager::freeze_userdata_as_base(&src_dir, &base_name)?
        };
        Some(base)
    } else {
        None
    };

    copy_dir_recursive(&src_dir, &dst_dir)?;

    if let Some(base) = &cow_base {
        // Replace the copied (now tiny, freshly forked) overlay with the
        // clone's own delta on the shared base.
        let dst_userdata = dst_dir.join("userdata-qemu.img.qcow2");
        let _ = std::fs::remove_file(&dst_userdata);
        super::qcow2_manager::create_overlay(base, &dst_userdata)?;
        log::info!(
            target: "avd",
            "clone {target}: COW overlay on {}",
            base.display()
        );
    }

    // Root ini: same target, new paths.
    let api_target = std::fs::read_to_string(avd_ini(source))?
        .lines()
        .find_map(|l| l.strip_prefix("target=").map(str::to_string))
        .unwrap_or_default();
    std::fs::write(avd_ini(target), render_root_ini(target, &api_target))?;

    // config.ini: new identity.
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

    // Drop stale locks from the copy.
    for stale in [
        "hardware-qemu.ini.lock",
        "multiinstance.lock",
        "snapshot.lock",
    ] {
        let p = dst_dir.join(stale);
        let _ = if p.is_dir() {
            std::fs::remove_dir_all(&p)
        } else {
            std::fs::remove_file(&p)
        };
    }
    Ok(())
}

fn copy_dir_recursive(src: &std::path::Path, dst: &std::path::Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dst)?;
    for entry in std::fs::read_dir(src)? {
        let entry = entry?;
        let to = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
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

    fn spec() -> AvdSpec {
        AvdSpec {
            system_image: "system-images;android-34;google_apis_playstore;arm64-v8a".into(),
            display_name: "My Device".into(),
            resolution_width: 1080,
            resolution_height: 1920,
            dpi: 420,
            ram_mb: 4096,
            cpu_cores: 4,
        }
    }

    #[test]
    fn config_ini_has_critical_keys() {
        let ini = render_config_ini("wandroid_test", &spec()).unwrap();
        // Keys the emulator's HVF/Play/boot paths depend on:
        assert!(ini.contains("abi.type = arm64-v8a"));
        assert!(ini.contains("hw.cpu.arch = arm64"));
        assert!(ini.contains("PlayStore.enabled = yes"));
        assert!(ini.contains("hw.keyboard = yes"));
        assert!(ini.contains(
            "image.sysdir.1 = system-images/android-34/google_apis_playstore/arm64-v8a/"
        ));
        assert!(ini.contains("tag.id = google_apis_playstore"));
        assert!(ini.contains("hw.ramSize = 4096"));
        assert!(ini.contains("hw.lcd.width = 1080"));
    }

    #[test]
    fn root_ini_has_real_target() {
        let ini = render_root_ini("wandroid_x", "android-34");
        assert!(ini.contains("target=android-34"));
        assert!(!ini.contains("target=android-0"));
        assert!(ini.contains("path.rel=avd/wandroid_x.avd"));
    }

    #[test]
    fn rejects_bad_packages_and_names() {
        assert!(render_config_ini(
            "x",
            &AvdSpec {
                system_image: "not-a-package".into(),
                ..spec()
            }
        )
        .is_err());
        assert!(validate_avd_name("has space").is_err());
        assert!(validate_avd_name("ok_name-1.0").is_ok());
    }

    #[test]
    fn display_name_uniquing() {
        let existing = vec!["wandroid_my_device".to_string()];
        assert_eq!(
            avd_name_from_display("My Device", &[]),
            "wandroid_my_device"
        );
        assert_eq!(
            avd_name_from_display("My Device", &existing),
            "wandroid_my_device_2"
        );
    }
}
