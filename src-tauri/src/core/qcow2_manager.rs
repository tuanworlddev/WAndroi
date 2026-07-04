//! qcow2 overlay management on top of the bundled `qemu-img` (ships inside
//! the emulator package — no new dependencies).
//!
//! Why this exists (measured, see docs/research/lightweight-emulator-optimizations.md):
//! the emulator already shares system.img read-only between instances, but a
//! booted instance accumulates ~2.5 GB of first-boot writes in
//! `userdata-qemu.img.qcow2`. Cloning used to copy that file wholesale.
//! With overlays, a clone is a copy-on-write child of a frozen base — a few
//! hundred KB up front instead of 2.5 GB.
//!
//! Chain rules implemented here:
//! - A base that has children must be FROZEN (never written again).
//!   `freeze_and_fork` converts a live top overlay into a frozen base and
//!   gives the original owner a fresh empty overlay on top of it, so both
//!   the source and its clones write only to their own deltas.
//! - `verify_chain` walks backing files and checks magic + existence.
//! - `flatten` (qemu-img commit/convert) detaches an overlay from its chain.

use serde::Serialize;
use std::path::{Path, PathBuf};

use super::error::{Error, Result};
use super::exec;
use super::paths;

const QCOW2_MAGIC: &[u8; 4] = b"QFI\xfb";

fn qemu_img() -> Result<PathBuf> {
    let p = paths::sdk_dir().join("emulator/qemu-img");
    if !p.is_file() {
        return Err(Error::Other(
            "qemu-img is missing from the bundled emulator".into(),
        ));
    }
    Ok(p)
}

#[derive(Debug, Clone, Serialize)]
pub struct Qcow2Info {
    pub path: String,
    pub virtual_size_bytes: u64,
    pub disk_size_bytes: u64,
    pub backing_file: Option<String>,
}

/// Fast structural check: qcow2 magic in the first 4 bytes.
pub fn is_qcow2(path: &Path) -> bool {
    std::fs::File::open(path)
        .and_then(|mut f| {
            use std::io::Read;
            let mut magic = [0u8; 4];
            f.read_exact(&mut magic)?;
            Ok(&magic == QCOW2_MAGIC)
        })
        .unwrap_or(false)
}

/// `qemu-img info` parsed (human output; the bundled 2.12 lacks --output=json
/// for all fields we need across versions, so parse the stable lines).
pub fn info(path: &Path) -> Result<Qcow2Info> {
    let qi = qemu_img()?;
    let out = exec::run_ok(
        &qi.to_string_lossy(),
        &["info", "--force-share", &path.to_string_lossy()],
        None,
    )?;
    let mut virtual_size = 0u64;
    let mut disk_size = 0u64;
    let mut backing = None;
    for line in out.stdout.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("virtual size:") {
            virtual_size = parse_paren_bytes(rest).unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("disk size:") {
            disk_size = parse_size_token(rest.trim()).unwrap_or(0);
        } else if let Some(rest) = line.strip_prefix("backing file:") {
            // "name (actual path: /abs/path)" or just a path
            let text = rest.trim();
            let path = text
                .split("(actual path: ")
                .nth(1)
                .map(|s| s.trim_end_matches(')').to_string())
                .unwrap_or_else(|| text.to_string());
            backing = Some(path);
        }
    }
    Ok(Qcow2Info {
        path: path.to_string_lossy().into_owned(),
        virtual_size_bytes: virtual_size,
        disk_size_bytes: disk_size,
        backing_file: backing,
    })
}

fn parse_paren_bytes(s: &str) -> Option<u64> {
    // "8.0G (8589934592 bytes)"
    s.split('(').nth(1)?.split_whitespace().next()?.parse().ok()
}

fn parse_size_token(s: &str) -> Option<u64> {
    // "2.5G" | "196K" | "8.1M" — approximate is fine for reporting.
    let num: String = s
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let value: f64 = num.parse().ok()?;
    let mult = match s.chars().last()? {
        'K' => 1024.0,
        'M' => 1024.0 * 1024.0,
        'G' => 1024.0 * 1024.0 * 1024.0,
        'T' => 1024.0_f64.powi(4),
        _ => 1.0,
    };
    Some((value * mult) as u64)
}

/// Create an empty qcow2 of `virtual_size` bytes.
pub fn create_blank(path: &Path, virtual_size: u64) -> Result<()> {
    let qi = qemu_img()?;
    exec::run_ok(
        &qi.to_string_lossy(),
        &[
            "create",
            "-f",
            "qcow2",
            &path.to_string_lossy(),
            &virtual_size.to_string(),
        ],
        None,
    )?;
    Ok(())
}

/// Create a copy-on-write overlay backed by `base` (absolute path stored).
pub fn create_overlay(base: &Path, overlay: &Path) -> Result<()> {
    if !base.is_file() {
        return Err(Error::Other(format!(
            "backing file missing: {}",
            base.display()
        )));
    }
    let qi = qemu_img()?;
    exec::run_ok(
        &qi.to_string_lossy(),
        &[
            "create",
            "-f",
            "qcow2",
            "-F",
            "qcow2",
            "-b",
            &base.to_string_lossy(),
            &overlay.to_string_lossy(),
        ],
        None,
    )?;
    Ok(())
}

/// Walk the backing chain, verifying every link exists and is qcow2.
/// Returns the chain from top to bottom.
pub fn verify_chain(top: &Path) -> Result<Vec<Qcow2Info>> {
    let mut chain = Vec::new();
    let mut current = top.to_path_buf();
    for _ in 0..16 {
        if !current.is_file() {
            return Err(Error::Other(format!(
                "chain link missing: {}",
                current.display()
            )));
        }
        if !is_qcow2(&current) {
            return Err(Error::Other(format!(
                "not a qcow2 file: {}",
                current.display()
            )));
        }
        let entry = info(&current)?;
        let backing = entry.backing_file.clone();
        chain.push(entry);
        match backing {
            Some(b) => {
                // Relative backing paths resolve against the child's directory.
                let b = PathBuf::from(&b);
                current = if b.is_absolute() {
                    b
                } else {
                    current.parent().unwrap_or(Path::new(".")).join(b)
                };
            }
            None => return Ok(chain),
        }
    }
    Err(Error::Other("backing chain too deep (>16)".into()))
}

/// Merge an overlay into a standalone image (removes chain dependency).
/// Output is written to `dest` (qcow2, full copy of the merged state).
pub fn flatten(top: &Path, dest: &Path) -> Result<()> {
    let qi = qemu_img()?;
    exec::run_ok(
        &qi.to_string_lossy(),
        &[
            "convert",
            "-f",
            "qcow2",
            "-O",
            "qcow2",
            &top.to_string_lossy(),
            &dest.to_string_lossy(),
        ],
        None,
    )?;
    Ok(())
}

/// Turn a live overlay into a frozen shared base:
/// 1. `live` is renamed to `base` (frozen — nobody writes it again).
/// 2. A fresh empty overlay named like `live` is created on top of `base`,
///    so the original owner keeps its filename and continues via COW.
///
/// Returns the base path. Callers then create additional overlays on the
/// same base for clones via `create_overlay`.
pub fn freeze_and_fork(live: &Path, base: &Path) -> Result<PathBuf> {
    if !is_qcow2(live) {
        return Err(Error::Other(format!(
            "expected a qcow2 file at {}",
            live.display()
        )));
    }
    if base.exists() {
        return Err(Error::Other(format!(
            "base already exists: {}",
            base.display()
        )));
    }
    if let Some(parent) = base.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::rename(live, base)?;
    match create_overlay(base, live) {
        Ok(()) => Ok(base.to_path_buf()),
        Err(e) => {
            // Roll back the rename so the instance stays usable.
            let _ = std::fs::rename(base, live);
            Err(e)
        }
    }
}

/// Point an existing qcow2's backing reference at a new path without data
/// movement (`qemu-img rebase -u`; caller guarantees identical content).
pub fn rebase_unsafe(image: &Path, new_backing: &Path) -> Result<()> {
    let qi = qemu_img()?;
    exec::run_ok(
        &qi.to_string_lossy(),
        &[
            "rebase",
            "-u",
            "-f",
            "qcow2",
            "-F",
            "qcow2",
            "-b",
            &new_backing.to_string_lossy(),
            &image.to_string_lossy(),
        ],
        None,
    )?;
    Ok(())
}

/// Shared directory for frozen bases.
pub fn base_images_dir() -> PathBuf {
    paths::data_dir().join("base-images")
}

/// Make a live AVD's userdata overlay a shared frozen base under
/// base-images/, self-contained (its small backing file is copied next to
/// it), and return the base path. The AVD keeps writing through a fresh
/// overlay at its original filename.
pub fn freeze_userdata_as_base(avd_dir: &Path, base_name: &str) -> Result<PathBuf> {
    let live = avd_dir.join("userdata-qemu.img.qcow2");
    let bases = base_images_dir();
    std::fs::create_dir_all(&bases)?;
    let base = bases.join(format!("{base_name}.qcow2"));
    let base_backing = bases.join(format!("{base_name}-init.qcow2"));

    // 1. Copy the small init backing (userdata-qemu.img, ~8 MB) so the base
    //    chain never points into a deletable AVD directory.
    let init = avd_dir.join("userdata-qemu.img");
    if init.is_file() && !base_backing.exists() {
        std::fs::copy(&init, &base_backing)?;
    }

    // 2. Freeze: rename the live overlay to the base location. Its stored
    //    backing path is RELATIVE ("userdata-qemu.img"), which no longer
    //    resolves from base-images/ — so rebase (header-only, -u) BEFORE
    //    anything opens the file.
    if base.exists() {
        return Err(Error::Other(format!(
            "base already exists: {}",
            base.display()
        )));
    }
    std::fs::rename(&live, &base)?;
    if base_backing.is_file() {
        if let Err(e) = rebase_unsafe(&base, &base_backing) {
            let _ = std::fs::rename(&base, &live); // roll back, AVD stays usable
            return Err(e);
        }
    }

    // 3. Give the owner a fresh empty overlay at its original filename.
    if let Err(e) = create_overlay(&base, &live) {
        // Roll back completely: restore original file and its backing ref.
        let _ = std::fs::remove_file(&live);
        let _ = rebase_unsafe(&base, &avd_dir.join("userdata-qemu.img"));
        let _ = std::fs::rename(&base, &live);
        return Err(e);
    }
    Ok(base)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn have_qemu_img() -> bool {
        qemu_img().is_ok()
    }

    fn tmp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("wandroid-qcow2-{}-{}", std::process::id(), name))
    }

    #[test]
    fn overlay_chain_roundtrip() {
        if !have_qemu_img() {
            eprintln!("skipping: bundled qemu-img not installed");
            return;
        }
        let base = tmp("base.qcow2");
        let child = tmp("child.qcow2");
        let grandchild = tmp("grandchild.qcow2");
        let flat = tmp("flat.qcow2");
        for p in [&base, &child, &grandchild, &flat] {
            let _ = std::fs::remove_file(p);
        }

        create_blank(&base, 64 * 1024 * 1024).unwrap();
        assert!(is_qcow2(&base));
        create_overlay(&base, &child).unwrap();
        create_overlay(&child, &grandchild).unwrap();

        let chain = verify_chain(&grandchild).unwrap();
        assert_eq!(chain.len(), 3);
        assert!(chain[0].backing_file.is_some());
        assert_eq!(chain[2].backing_file, None);
        assert_eq!(chain[2].virtual_size_bytes, 64 * 1024 * 1024);

        // Overlays are tiny compared to their virtual size.
        let overlay_bytes = std::fs::metadata(&grandchild).unwrap().len();
        assert!(overlay_bytes < 1024 * 1024, "overlay is {overlay_bytes}B");

        flatten(&grandchild, &flat).unwrap();
        let flat_info = info(&flat).unwrap();
        assert_eq!(flat_info.backing_file, None);

        for p in [&base, &child, &grandchild, &flat] {
            let _ = std::fs::remove_file(p);
        }
    }

    #[test]
    fn freeze_and_fork_preserves_owner_path() {
        if !have_qemu_img() {
            eprintln!("skipping: bundled qemu-img not installed");
            return;
        }
        let live = tmp("live.qcow2");
        let base = tmp("frozen-base.qcow2");
        let _ = std::fs::remove_file(&live);
        let _ = std::fs::remove_file(&base);

        create_blank(&live, 32 * 1024 * 1024).unwrap();
        freeze_and_fork(&live, &base).unwrap();

        // The owner's filename still exists, now as an overlay on the base.
        assert!(live.is_file() && base.is_file());
        let chain = verify_chain(&live).unwrap();
        assert_eq!(chain.len(), 2);
        assert!(chain[0]
            .backing_file
            .as_deref()
            .unwrap()
            .contains("frozen-base"));

        let _ = std::fs::remove_file(&live);
        let _ = std::fs::remove_file(&base);
    }

    #[test]
    fn rejects_missing_base() {
        if !have_qemu_img() {
            return;
        }
        let missing = tmp("missing.qcow2");
        let overlay = tmp("orphan.qcow2");
        assert!(create_overlay(&missing, &overlay).is_err());
    }

    #[test]
    fn size_parsing() {
        assert_eq!(parse_size_token("2.5G"), Some(2684354560));
        assert_eq!(parse_size_token("196K"), Some(200704));
        assert_eq!(
            parse_paren_bytes("8.0G (8589934592 bytes)"),
            Some(8589934592)
        );
    }
}
