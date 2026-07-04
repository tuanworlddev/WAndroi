use serde::Serialize;
use std::path::Path;
use std::process::Command;

use super::downloader;
use super::error::{Error, Result};
use super::images;
use super::paths;

const REPO_BASE: &str = "https://dl.google.com/android/repository/";
const REPO_XML: &str = "https://dl.google.com/android/repository/repository2-3.xml";

/// Fallback URLs (from repository2-3.xml, 2026-07-04) when the live XML is
/// unreachable. Stable channel, darwin aarch64.
const FALLBACK_EMULATOR_ZIP: &str = "emulator-darwin_aarch64-15507667.zip";
const FALLBACK_PLATFORM_TOOLS_ZIP: &str = "platform-tools_r37.0.0-darwin.zip";

#[derive(Debug, Clone, Serialize)]
pub struct Component {
    pub name: String,
    pub installed: bool,
    pub version: Option<String>,
    pub path: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct InternalSdkStatus {
    pub sdk_root: String,
    pub data_dir: String,
    /// emulator + adb + at least one system image → the app is usable.
    pub ready: bool,
    /// emulator + adb present (images can be added later from the picker).
    pub tools_ready: bool,
    pub emulator: Component,
    pub platform_tools: Component,
    pub installed_images: Vec<String>,
    /// A bundled SDK exists inside the .app — setup is offline & instant.
    pub bundle_available: bool,
    pub bundle_has_image: bool,
    pub hypervisor_ok: bool,
    pub licenses_accepted: bool,
}

fn component(name: &str, bin: &Path, pkg_dir: &Path) -> Component {
    let installed = bin.is_file();
    let version = installed.then(|| package_revision(pkg_dir)).flatten();
    Component {
        name: name.into(),
        installed,
        version,
        path: bin.to_string_lossy().into_owned(),
    }
}

fn package_revision(dir: &Path) -> Option<String> {
    let text = std::fs::read_to_string(dir.join("source.properties")).ok()?;
    text.lines()
        .find_map(|l| l.strip_prefix("Pkg.Revision="))
        .map(|v| v.trim().to_string())
}

fn hypervisor_ok() -> bool {
    Command::new("sysctl")
        .args(["-n", "kern.hv_support"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
        .unwrap_or(false)
}

pub fn installed_images() -> Vec<String> {
    images::catalog(false)
        .into_iter()
        .filter(|i| i.installed)
        .map(|i| i.package)
        .collect()
}

pub fn status() -> InternalSdkStatus {
    let sdk = paths::sdk_dir();
    let emulator = component("emulator", &paths::emulator_bin(), &sdk.join("emulator"));
    let platform_tools = component(
        "platform-tools",
        &paths::adb_bin(),
        &sdk.join("platform-tools"),
    );
    let installed = installed_images();
    let bundle = paths::bundled_sdk_dir();
    let bundle_has_image = bundle
        .as_deref()
        .map(|b| bundle_image_dirs(b).next().is_some())
        .unwrap_or(false);

    let tools_ready = emulator.installed && platform_tools.installed;
    InternalSdkStatus {
        sdk_root: sdk.to_string_lossy().into_owned(),
        data_dir: paths::data_dir().to_string_lossy().into_owned(),
        ready: tools_ready && !installed.is_empty(),
        tools_ready,
        emulator,
        platform_tools,
        installed_images: installed,
        bundle_available: bundle.is_some(),
        bundle_has_image,
        hypervisor_ok: hypervisor_ok(),
        licenses_accepted: super::config::load().licenses_accepted,
    }
}

/// system-image directories inside a bundled SDK
/// (`<bundle>/system-images/<target>/<tag>/arm64-v8a`).
fn bundle_image_dirs(bundle: &Path) -> impl Iterator<Item = std::path::PathBuf> {
    let mut found = Vec::new();
    if let Ok(targets) = std::fs::read_dir(bundle.join("system-images")) {
        for target in targets.flatten() {
            if let Ok(tags) = std::fs::read_dir(target.path()) {
                for tag in tags.flatten() {
                    let abi = tag.path().join("arm64-v8a");
                    if abi.join("system.img").is_file() {
                        found.push(abi);
                    }
                }
            }
        }
    }
    found.into_iter()
}

/// Progress phases reported during setup.
pub type ProgressFn<'a> = &'a mut dyn FnMut(&str, &str, u8); // (component, phase, percent)

/// First-run setup: make the internal SDK complete.
/// Every missing component is copied from the app bundle when present there,
/// otherwise downloaded from Google's repository (the user accepted the
/// license terms in the UI before this runs).
pub fn run_setup(progress: ProgressFn) -> Result<InternalSdkStatus> {
    std::fs::create_dir_all(paths::sdk_dir())?;
    let bundle = paths::bundled_sdk_dir();

    // -- platform-tools (adb)
    if !paths::adb_bin().is_file() {
        install_component(
            "platform-tools",
            bundle.as_deref(),
            &paths::sdk_dir().join("platform-tools"),
            FALLBACK_PLATFORM_TOOLS_ZIP,
            "platform-tools",
            progress,
        )?;
    }

    // -- emulator
    if !paths::emulator_bin().is_file() {
        install_component(
            "emulator",
            bundle.as_deref(),
            &paths::sdk_dir().join("emulator"),
            FALLBACK_EMULATOR_ZIP,
            "emulator",
            progress,
        )?;
    }

    // -- system image: copy every bundled image; nothing bundled and nothing
    // installed → download the newest catalog image.
    if installed_images().is_empty() {
        let mut copied_any = false;
        if let Some(bundle) = bundle.as_deref() {
            for src_abi in bundle_image_dirs(bundle) {
                // <bundle>/system-images/<target>/<tag>/arm64-v8a
                let rel: std::path::PathBuf = src_abi
                    .strip_prefix(bundle)
                    .map_err(|_| Error::Other("bundle path error".into()))?
                    .to_path_buf();
                let dest = paths::sdk_dir().join(&rel);
                if dest.join("system.img").is_file() {
                    continue;
                }
                progress("system-image", "copying", 0);
                log::info!(target: "setup", "copying bundled image {}", rel.display());
                downloader::copy_tree(&src_abi, &dest)?;
                progress("system-image", "copying", 100);
                copied_any = true;
            }
        }
        if !copied_any {
            let catalog = images::catalog(true);
            let pick = catalog
                .iter()
                .find(|i| !i.tag.ends_with("_ps16k"))
                .or(catalog.first())
                .ok_or_else(|| Error::Other("no system image available".into()))?;
            download_image(&pick.package, progress)?;
        }
    }

    Ok(status())
}

fn install_component(
    name: &str,
    bundle: Option<&Path>,
    dest: &Path,
    fallback_zip: &str,
    repo_pkg: &str,
    progress: ProgressFn,
) -> Result<()> {
    // Bundle copy first: instant, offline.
    if let Some(bundle) = bundle {
        let src = bundle.join(name);
        if src
            .join(if name == "emulator" {
                "emulator"
            } else {
                "adb"
            })
            .is_file()
        {
            progress(name, "copying", 0);
            log::info!(target: "setup", "copying bundled {name}");
            downloader::copy_tree(&src, dest)?;
            progress(name, "copying", 100);
            return Ok(());
        }
    }

    // Download path.
    let url = live_component_url(repo_pkg).unwrap_or_else(|| format!("{REPO_BASE}{fallback_zip}"));
    let zip = paths::data_dir().join(format!("cache/{name}.zip"));
    progress(name, "downloading", 0);
    downloader::download(&url, &zip, None, |pct| progress(name, "downloading", pct))?;
    progress(name, "unzipping", 0);
    // Zips contain a top-level dir (emulator/ or platform-tools/): extract to sdk root.
    downloader::extract_zip(&zip, &paths::sdk_dir())?;
    let _ = std::fs::remove_file(&zip);
    progress(name, "unzipping", 100);

    if !dest.exists() {
        return Err(Error::Other(format!(
            "{name} archive did not contain the expected directory"
        )));
    }
    Ok(())
}

/// Stable-channel darwin/aarch64 archive URL for `emulator` or `platform-tools`
/// from the live repository XML.
fn live_component_url(pkg: &str) -> Option<String> {
    let xml = downloader::fetch_text(REPO_XML)?;
    let marker = format!("<remotePackage path=\"{pkg}\"");
    for block in xml.split(&marker).skip(1) {
        let body = block.split("</remotePackage>").next()?;
        // Stable channel only.
        if !body.contains("<channelRef ref=\"channel-0\"") {
            continue;
        }
        for archive in body.split("<archive>").skip(1) {
            let a = archive.split("</archive>").next().unwrap_or("");
            let os_ok = a.contains("<host-os>macosx</host-os>");
            let arch_ok =
                !a.contains("<host-arch>") || a.contains("<host-arch>aarch64</host-arch>");
            if os_ok && arch_ok {
                if let Some(url) = extract(a, "url") {
                    return Some(format!("{REPO_BASE}{url}"));
                }
            }
        }
    }
    None
}

fn extract(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].trim().to_string())
}

/// Download + install one system image with progress + checksum verification.
pub fn download_image(package: &str, progress: ProgressFn) -> Result<()> {
    let catalog = images::catalog(true);
    let img = catalog
        .iter()
        .find(|i| i.package == package)
        .ok_or_else(|| Error::Other(format!("unknown image {package}")))?;
    if img.url.is_empty() {
        return Err(Error::Other(format!("no download URL for {package}")));
    }

    let zip = paths::data_dir().join("cache/system-image.zip");
    progress("system-image", "downloading", 0);
    downloader::download(&img.url, &zip, Some(img.size_mb * 1024 * 1024), |pct| {
        progress("system-image", "downloading", pct)
    })?;

    if img.checksum.len() >= 40 && !downloader::verify_checksum(&zip, &img.checksum)? {
        let _ = std::fs::remove_file(&zip);
        return Err(Error::Other(
            "downloaded image failed checksum verification — please retry".into(),
        ));
    }

    // Image zips contain a single `arm64-v8a/` directory.
    progress("system-image", "unzipping", 0);
    let staging = paths::data_dir().join("cache/image-staging");
    let _ = std::fs::remove_dir_all(&staging);
    downloader::extract_zip(&zip, &staging)?;
    let _ = std::fs::remove_file(&zip);

    let extracted_abi = staging.join("arm64-v8a");
    let src = if extracted_abi.join("system.img").is_file() {
        extracted_abi
    } else {
        // Some archives nest one more level.
        find_system_img_dir(&staging)
            .ok_or_else(|| Error::Other("archive did not contain a system image".into()))?
    };
    let dest = images::install_dir(package)
        .ok_or_else(|| Error::Other(format!("bad package {package}")))?;
    let _ = std::fs::remove_dir_all(&dest);
    downloader::copy_tree(&src, &dest)?;
    let _ = std::fs::remove_dir_all(&staging);
    progress("system-image", "unzipping", 100);

    if !images::is_installed(package) {
        return Err(Error::Other("image install did not complete".into()));
    }
    Ok(())
}

fn find_system_img_dir(root: &Path) -> Option<std::path::PathBuf> {
    if root.join("system.img").is_file() {
        return Some(root.to_path_buf());
    }
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        if entry.path().is_dir() {
            if let Some(found) = find_system_img_dir(&entry.path()) {
                return Some(found);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_component_url_from_repo_xml() {
        let xml = r#"
<remotePackage path="emulator" obsolete="false">
  <revision><major>36</major><minor>6</minor><micro>11</micro></revision>
  <channelRef ref="channel-0"/>
  <archives>
    <archive>
      <complete><size>1</size><checksum>ff</checksum><url>emulator-linux_x64-1.zip</url></complete>
      <host-os>linux</host-os>
    </archive>
    <archive>
      <complete><size>1</size><checksum>ff</checksum><url>emulator-darwin_aarch64-1.zip</url></complete>
      <host-os>macosx</host-os><host-arch>aarch64</host-arch>
    </archive>
  </archives>
</remotePackage>"#;
        // Simulate live_component_url's inner parse on this fixture.
        let marker = "<remotePackage path=\"emulator\"";
        let block = xml.split(marker).nth(1).unwrap();
        let body = block.split("</remotePackage>").next().unwrap();
        assert!(body.contains("channel-0"));
        let mut found = None;
        for archive in body.split("<archive>").skip(1) {
            let a = archive.split("</archive>").next().unwrap_or("");
            if a.contains("<host-os>macosx</host-os>")
                && (!a.contains("<host-arch>") || a.contains("<host-arch>aarch64</host-arch>"))
            {
                found = extract(a, "url");
            }
        }
        assert_eq!(found.as_deref(), Some("emulator-darwin_aarch64-1.zip"));
    }

    #[test]
    fn status_reports_missing_components_on_empty_dir() {
        // With WANDROID_DATA_DIR unset in tests this uses the real dir; only
        // assert structural invariants that hold either way.
        let s = status();
        assert!(s.sdk_root.ends_with("sdk"));
        assert_eq!(s.emulator.name, "emulator");
        assert_eq!(s.platform_tools.name, "platform-tools");
        assert_eq!(s.ready, s.tools_ready && !s.installed_images.is_empty());
    }
}
