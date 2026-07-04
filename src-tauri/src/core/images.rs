use serde::{Deserialize, Serialize};
use std::path::PathBuf;

use super::downloader;
use super::paths;

const SYS_IMG_BASE: &str =
    "https://dl.google.com/android/repository/sys-img/google_apis_playstore/";
const SYS_IMG_XML: &str =
    "https://dl.google.com/android/repository/sys-img/google_apis_playstore/sys-img2-3.xml";

/// One installable arm64 Google Play system image.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CatalogImage {
    pub package: String, // "system-images;android-34;google_apis_playstore;arm64-v8a"
    pub api_target: String, // "android-34"
    pub api_level: i64,
    pub tag: String, // "google_apis_playstore" | "google_apis_playstore_ps16k"
    pub display_name: String,
    pub url: String,
    pub size_mb: u64,
    pub checksum: String,
    pub installed: bool,
}

pub fn android_version_name(api: i64) -> &'static str {
    match api {
        33 => "13",
        34 => "14",
        35 => "15",
        36 => "16",
        37 => "17",
        _ => "?",
    }
}

/// Static catalog snapshot (from Google's sys-img2-3.xml, 2026-07-04) so the
/// picker works offline; refreshed from the live XML when reachable.
/// Only plain-playstore or ps16k arm64 images, API 33+.
const STATIC_CATALOG: &[(&str, &str, u64, &str)] = &[
    (
        "system-images;android-37.1;google_apis_playstore_ps16k;arm64-v8a",
        "arm64-v8a-playstore-ps16k-37.1_r06.zip",
        2022,
        "f2d225e0b569dfd8",
    ),
    (
        "system-images;android-36.1;google_apis_playstore;arm64-v8a",
        "arm64-v8a-36.1_r04.zip",
        1867,
        "193d86bad80d9ff7",
    ),
    (
        "system-images;android-36;google_apis_playstore;arm64-v8a",
        "arm64-v8a-36_r07.zip",
        1799,
        "5b91ef80a5eb60d7",
    ),
    (
        "system-images;android-35;google_apis_playstore;arm64-v8a",
        "arm64-v8a-35_r09.zip",
        1706,
        "b01416bc0bca12a8",
    ),
    (
        "system-images;android-34;google_apis_playstore;arm64-v8a",
        "arm64-v8a-34_r14.zip",
        1477,
        "c307c3301dc52635",
    ),
    (
        "system-images;android-33;google_apis_playstore;arm64-v8a",
        "arm64-v8a-33_r09.zip",
        1634,
        "97b81c9eb787667e",
    ),
];

fn parse_package(package: &str) -> Option<(String, i64, String)> {
    let parts: Vec<&str> = package.split(';').collect();
    if parts.len() != 4 || parts[0] != "system-images" || parts[3] != "arm64-v8a" {
        return None;
    }
    let api_target = parts[1].to_string();
    let api_level: i64 = api_target
        .strip_prefix("android-")?
        .split('.')
        .next()?
        .parse()
        .ok()?;
    Some((api_target, api_level, parts[2].to_string()))
}

fn make_image(package: &str, url_file: &str, size_mb: u64, checksum: &str) -> Option<CatalogImage> {
    let (api_target, api_level, tag) = parse_package(package)?;
    if api_level < 33 || !tag.starts_with("google_apis_playstore") {
        return None;
    }
    let ver = api_target.strip_prefix("android-").unwrap_or("?");
    let flavor = if tag.ends_with("_ps16k") {
        " (16 KB pages)"
    } else {
        ""
    };
    Some(CatalogImage {
        package: package.to_string(),
        display_name: format!(
            "Android {} (API {}){}",
            android_version_name(api_level),
            ver,
            flavor
        ),
        api_target,
        api_level,
        tag,
        url: format!("{SYS_IMG_BASE}{url_file}"),
        size_mb,
        checksum: checksum.to_string(),
        installed: false,
    })
}

/// Where a package installs under the internal SDK:
/// system-images/<target>/<tag>/arm64-v8a/
pub fn install_dir(package: &str) -> Option<PathBuf> {
    let (api_target, _, tag) = parse_package(package)?;
    Some(
        paths::system_images_dir()
            .join(api_target)
            .join(tag)
            .join("arm64-v8a"),
    )
}

pub fn is_installed(package: &str) -> bool {
    install_dir(package)
        .map(|d| d.join("system.img").is_file())
        .unwrap_or(false)
}

/// Parse Google's sys-img XML for arm64 playstore packages (API 33+).
pub fn parse_sys_img_xml(xml: &str) -> Vec<CatalogImage> {
    let mut images = Vec::new();
    // Zero-dependency parse: split on remotePackage blocks.
    for block in xml.split("<remotePackage path=\"").skip(1) {
        let Some(end_quote) = block.find('"') else {
            continue;
        };
        let package = &block[..end_quote];
        let body_end = block.find("</remotePackage>").unwrap_or(block.len());
        let body = &block[..body_end];
        let url = extract_tag(body, "url");
        let size: u64 = extract_tag(body, "size")
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        let checksum = body
            .split("<checksum")
            .nth(1)
            .and_then(|c| c.split('>').nth(1))
            .and_then(|c| c.split('<').next())
            .unwrap_or("")
            .trim()
            .to_string();
        if let Some(url) = url {
            if let Some(img) = make_image(package, &url, size / (1024 * 1024), &checksum) {
                images.push(img);
            }
        }
    }
    images
}

fn extract_tag(body: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = body.find(&open)? + open.len();
    let end = body[start..].find(&close)? + start;
    Some(body[start..end].trim().to_string())
}

/// Full catalog: live XML when reachable, static snapshot otherwise.
/// Also includes locally installed images that aren't in either list.
pub fn catalog(refresh_online: bool) -> Vec<CatalogImage> {
    let mut images: Vec<CatalogImage> = if refresh_online {
        match downloader::fetch_text(SYS_IMG_XML) {
            Some(xml) => {
                let parsed = parse_sys_img_xml(&xml);
                if parsed.is_empty() {
                    static_catalog()
                } else {
                    parsed
                }
            }
            None => static_catalog(),
        }
    } else {
        static_catalog()
    };

    // Dedup by package (XML can repeat), newest API first, plain before ps16k.
    images.sort_by(|a, b| {
        b.api_level
            .cmp(&a.api_level)
            .then_with(|| a.tag.len().cmp(&b.tag.len()))
            .then_with(|| a.package.cmp(&b.package))
    });
    images.dedup_by(|a, b| a.package == b.package);

    for img in &mut images {
        img.installed = is_installed(&img.package);
    }

    // Surface installed images missing from the catalog (e.g. bundled dev image).
    if let Ok(entries) = std::fs::read_dir(paths::system_images_dir()) {
        for target_entry in entries.flatten() {
            let target = target_entry.file_name().to_string_lossy().into_owned();
            let Ok(tags) = std::fs::read_dir(target_entry.path()) else {
                continue;
            };
            for tag_entry in tags.flatten() {
                let tag = tag_entry.file_name().to_string_lossy().into_owned();
                let package = format!("system-images;{target};{tag};arm64-v8a");
                if !tag_entry.path().join("arm64-v8a/system.img").is_file() {
                    continue;
                }
                if images.iter().any(|i| i.package == package) {
                    continue;
                }
                if let Some(mut img) = make_image(&package, "", 0, "") {
                    img.installed = true;
                    images.push(img);
                }
            }
        }
    }
    images
}

fn static_catalog() -> Vec<CatalogImage> {
    STATIC_CATALOG
        .iter()
        .filter_map(|(pkg, file, size, sum)| make_image(pkg, file, *size, sum))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn static_catalog_is_well_formed() {
        let cat = static_catalog();
        assert!(cat.len() >= 5);
        assert!(cat.iter().all(|i| i.api_level >= 33));
        assert!(cat.iter().all(|i| i.url.starts_with(SYS_IMG_BASE)));
        assert!(cat.iter().all(|i| i.package.ends_with(";arm64-v8a")));
    }

    #[test]
    fn parses_google_sys_img_xml() {
        let xml = r#"
<remotePackage path="system-images;android-34;google_apis_playstore;arm64-v8a">
  <type-details><api-level>34</api-level></type-details>
  <archives><archive>
    <complete>
      <size>1548816801</size>
      <checksum type="sha1">c307c3301dc52635abcdef</checksum>
      <url>arm64-v8a-34_r14.zip</url>
    </complete>
  </archive></archives>
</remotePackage>
<remotePackage path="system-images;android-34;google_apis_playstore;x86_64">
  <archives><archive><complete>
    <size>99</size><checksum type="sha1">ff</checksum><url>x86_64-34_r14.zip</url>
  </complete></archive></archives>
</remotePackage>
<remotePackage path="system-images;android-30;google_apis_playstore;arm64-v8a">
  <archives><archive><complete>
    <size>99</size><checksum type="sha1">ff</checksum><url>arm64-v8a-30_r10.zip</url>
  </complete></archive></archives>
</remotePackage>"#;
        let images = parse_sys_img_xml(xml);
        // x86_64 excluded, API 30 < 33 excluded.
        assert_eq!(images.len(), 1);
        assert_eq!(images[0].api_level, 34);
        assert_eq!(images[0].url, format!("{SYS_IMG_BASE}arm64-v8a-34_r14.zip"));
        assert!(images[0].checksum.starts_with("c307c330"));
        assert_eq!(images[0].size_mb, 1477);
    }

    #[test]
    fn install_dir_layout() {
        let dir = install_dir("system-images;android-34;google_apis_playstore;arm64-v8a").unwrap();
        assert!(dir.ends_with("system-images/android-34/google_apis_playstore/arm64-v8a"));
    }
}
