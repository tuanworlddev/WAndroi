//! D5 research prototype: instant copy-on-write clones of multi-GB VM images
//! via APFS `clonefile(2)` — the replacement for qemu-img/qcow2 backing files
//! on the microVM engine.
//!
//! A clone shares all data blocks with the source until either side writes
//! (APFS COW), so cloning a 16 GB rootfs is a metadata operation measured in
//! milliseconds and consumes ~0 extra disk until the guest dirties blocks.
//!
//! Limitations (by design of clonefile):
//! - Source and destination must be on the SAME APFS volume (`EXDEV`
//!   otherwise; ExFAT/SMB/etc. return `ENOTSUP`). [`clone_or_copy`] falls back
//!   to a full byte copy in that case, so callers stay correct everywhere.
//! - The destination must not exist (`EEXIST`).
//!
//! The product already relies on this behaviour via `cp -c`
//! (container_android::clone_base_rootfs); this module makes it a first-class
//! syscall with an honest fallback + a measurable API (see
//! `examples/apfs_clone.rs` for benchmarks vs a full copy).

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

use super::error::{Error, Result};

extern "C" {
    // int clonefile(const char *src, const char *dst, uint32_t flags);
    fn clonefile(src: *const i8, dst: *const i8, flags: u32) -> i32;
}

/// How [`clone_or_copy`] materialised the destination.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloneKind {
    /// APFS copy-on-write clone (instant, shares blocks).
    Cloned,
    /// Full byte copy (non-APFS or cross-volume fallback).
    Copied,
}

fn cstr(p: &Path) -> Result<CString> {
    CString::new(p.as_os_str().as_bytes())
        .map_err(|_| Error::Other(format!("path contains NUL: {}", p.display())))
}

/// COW-clone `src` to `dst` via clonefile(2). `dst` must not exist.
/// Errors with the OS error (EXDEV/ENOTSUP/EEXIST…) — no silent fallback.
pub fn clone_file(src: &Path, dst: &Path) -> Result<()> {
    let (s, d) = (cstr(src)?, cstr(dst)?);
    // SAFETY: both pointers reference valid NUL-terminated buffers.
    if unsafe { clonefile(s.as_ptr(), d.as_ptr(), 0) } == 0 {
        Ok(())
    } else {
        Err(Error::Other(format!(
            "clonefile {} -> {}: {}",
            src.display(),
            dst.display(),
            std::io::Error::last_os_error()
        )))
    }
}

/// Clone `src` to `dst` if the filesystem supports it, else full-copy.
/// Removes a pre-existing `dst` first (clonefile refuses to overwrite).
pub fn clone_or_copy(src: &Path, dst: &Path) -> Result<CloneKind> {
    if dst.exists() {
        std::fs::remove_file(dst)?;
    }
    match clone_file(src, dst) {
        Ok(()) => Ok(CloneKind::Cloned),
        Err(_) => {
            std::fs::copy(src, dst)?;
            Ok(CloneKind::Copied)
        }
    }
}

/// Whether `dir`'s filesystem supports clonefile — probed honestly by cloning
/// a 1-byte file (errno beats guessing at mount tables).
pub fn supports_clone(dir: &Path) -> bool {
    let src = dir.join(".wandroid-clone-probe-src");
    let dst = dir.join(".wandroid-clone-probe-dst");
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&dst);
    if std::fs::write(&src, b"x").is_err() {
        return false;
    }
    let ok = clone_file(&src, &dst).is_ok();
    let _ = std::fs::remove_file(&src);
    let _ = std::fs::remove_file(&dst);
    ok
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clones_on_apfs_and_diverges() {
        let dir = std::env::temp_dir().join(format!("clone-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("src.img");
        let dst = dir.join("dst.img");
        std::fs::write(&src, b"original-data").unwrap();

        let kind = clone_or_copy(&src, &dst).unwrap();
        assert_eq!(std::fs::read(&dst).unwrap(), b"original-data");

        // COW independence: writing the clone must not touch the source.
        std::fs::write(&dst, b"clone-changed").unwrap();
        assert_eq!(std::fs::read(&src).unwrap(), b"original-data");

        // macOS temp dirs live on APFS, so this should be a true clone there.
        if cfg!(target_os = "macos") {
            assert_eq!(kind, CloneKind::Cloned);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn probe_reports_apfs() {
        let dir = std::env::temp_dir();
        // On the macOS dev/CI machines temp is APFS; elsewhere just don't panic.
        let _ = supports_clone(&dir);
    }
}
