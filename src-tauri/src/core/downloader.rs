use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use super::error::{Error, Result};

/// Download `url` to `dest` with progress callbacks (0–100).
/// Uses the system curl (always present on macOS) so we add no TLS deps.
/// `expected_size` (bytes) drives the progress percentage when known.
pub fn download(
    url: &str,
    dest: &Path,
    expected_size: Option<u64>,
    mut on_progress: impl FnMut(u8),
) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let _ = std::fs::remove_file(dest);
    let part = dest.with_extension("part");
    let _ = std::fs::remove_file(&part);

    let total = match expected_size {
        Some(s) => Some(s),
        None => content_length(url),
    };

    log::info!(target: "download", "GET {url} -> {}", dest.display());
    let mut child = Command::new("/usr/bin/curl")
        .args([
            "-L",
            "--fail",
            "--silent",
            "--show-error",
            "--retry",
            "3",
            "-o",
        ])
        .arg(&part)
        .arg(url)
        .stderr(std::process::Stdio::piped())
        .spawn()
        .map_err(|e| Error::Other(format!("failed to start curl: {e}")))?;

    // Progress: poll the growing file against the expected size.
    let done = Arc::new(AtomicBool::new(false));
    let done2 = done.clone();
    let part2 = part.clone();
    let poller = std::thread::spawn(move || {
        let mut samples = Vec::new();
        while !done2.load(Ordering::Relaxed) {
            if let Ok(meta) = std::fs::metadata(&part2) {
                samples.push(meta.len());
            }
            std::thread::sleep(std::time::Duration::from_millis(300));
        }
        samples
    });

    // Report progress on this thread while waiting.
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => {
                if let (Some(total), Ok(meta)) = (total, std::fs::metadata(&part)) {
                    let pct = ((meta.len() as f64 / total as f64) * 100.0).min(99.0) as u8;
                    on_progress(pct);
                }
                std::thread::sleep(std::time::Duration::from_millis(400));
            }
            Err(e) => {
                done.store(true, Ordering::Relaxed);
                return Err(Error::Other(format!("curl wait failed: {e}")));
            }
        }
    };
    done.store(true, Ordering::Relaxed);
    let _ = poller.join();

    if !status.success() {
        let mut stderr = String::new();
        if let Some(mut pipe) = child.stderr.take() {
            use std::io::Read;
            let _ = pipe.read_to_string(&mut stderr);
        }
        let _ = std::fs::remove_file(&part);
        return Err(Error::CommandFailed {
            command: format!("curl {url}"),
            stdout: String::new(),
            stderr: super::exec::truncate(&stderr, 1000),
        });
    }
    std::fs::rename(&part, dest)?;
    on_progress(100);
    Ok(())
}

fn content_length(url: &str) -> Option<u64> {
    let out = Command::new("/usr/bin/curl")
        .args(["-sIL", url])
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);
    // Last Content-Length wins (after redirects).
    text.lines()
        .filter_map(|l| {
            let (k, v) = l.split_once(':')?;
            k.eq_ignore_ascii_case("content-length")
                .then(|| v.trim().parse().ok())?
        })
        .next_back()
}

/// Verify a file's SHA-1 or SHA-256 checksum (Google's repo XML uses both).
pub fn verify_checksum(file: &Path, expected_hex: &str) -> Result<bool> {
    let algo = match expected_hex.len() {
        40 => "1",
        64 => "256",
        _ => return Ok(true), // unknown format: skip verification
    };
    let out = Command::new("/usr/bin/shasum")
        .args(["-a", algo])
        .arg(file)
        .output()?;
    let actual = String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .to_string();
    Ok(actual.eq_ignore_ascii_case(expected_hex))
}

/// Extract a zip with ditto (preserves symlinks + permissions, strips the
/// quarantine xattr so Gatekeeper doesn't block the extracted binaries).
pub fn extract_zip(zip: &Path, dest: &Path) -> Result<()> {
    std::fs::create_dir_all(dest)?;
    let out = Command::new("/usr/bin/ditto")
        .args(["-x", "-k", "--noqtn"])
        .arg(zip)
        .arg(dest)
        .output()?;
    if !out.status.success() {
        return Err(Error::CommandFailed {
            command: format!("ditto -x -k {}", zip.display()),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    Ok(())
}

/// Copy a directory tree with ditto (fast, preserves everything, strips
/// quarantine). Used to install components from the app bundle.
pub fn copy_tree(src: &Path, dest: &Path) -> Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let out = Command::new("/usr/bin/ditto")
        .arg("--noqtn")
        .arg(src)
        .arg(dest)
        .output()?;
    if !out.status.success() {
        return Err(Error::CommandFailed {
            command: format!("ditto {} {}", src.display(), dest.display()),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    Ok(())
}

/// Fetch a small text resource (repository XML). Returns None on any failure —
/// callers fall back to the static catalog.
pub fn fetch_text(url: &str) -> Option<String> {
    let out = Command::new("/usr/bin/curl")
        .args(["-sL", "--fail", "--max-time", "30", url])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}
