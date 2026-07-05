use serde::Serialize;
use std::process::Command;

use super::error::{Error, Result};
use super::exec::{self, CmdOutput};

#[derive(Debug, Clone, Serialize)]
pub struct AdbDevice {
    pub serial: String,
    pub state: String, // "device" | "offline" | "unauthorized" | …
}

#[derive(Debug, Clone, Serialize)]
pub struct InstalledApp {
    pub package: String,
    pub version_name: Option<String>,
    pub system: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteFile {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: i64,
    pub modified: String,
}

pub struct Adb {
    pub adb_path: String,
}

impl Adb {
    pub fn new(adb_path: String) -> Self {
        Self { adb_path }
    }

    fn run(&self, args: &[&str]) -> Result<CmdOutput> {
        exec::run_ok(&self.adb_path, args, None)
    }

    fn run_serial(&self, serial: &str, args: &[&str]) -> Result<CmdOutput> {
        let mut full = vec!["-s", serial];
        full.extend_from_slice(args);
        exec::run_ok(&self.adb_path, &full, None)
    }

    pub fn start_server(&self) -> Result<()> {
        self.run(&["start-server"]).map(|_| ())
    }

    pub fn list_devices(&self) -> Result<Vec<AdbDevice>> {
        let out = self.run(&["devices"])?;
        Ok(parse_devices(&out.stdout))
    }

    pub fn shell(&self, serial: &str, cmd: &str) -> Result<String> {
        let out = self.run_serial(serial, &["shell", cmd])?;
        Ok(out.stdout)
    }

    pub fn get_prop(&self, serial: &str, prop: &str) -> Result<String> {
        let out = self.run_serial(serial, &["shell", "getprop", prop])?;
        Ok(out.stdout.trim().to_string())
    }

    pub fn install_apk(&self, serial: &str, apk_path: &str) -> Result<()> {
        let out = exec::run(
            &self.adb_path,
            &["-s", serial, "install", "-r", apk_path],
            None,
        )?;
        let combined = format!("{}\n{}", out.stdout, out.stderr);
        if out.success && combined.contains("Success") {
            return Ok(());
        }
        Err(Error::InstallFailed {
            reason: parse_install_failure(&combined),
        })
    }

    pub fn uninstall_package(&self, serial: &str, package: &str) -> Result<()> {
        let out = self.run_serial(serial, &["uninstall", package])?;
        if out.stdout.contains("Success") {
            Ok(())
        } else {
            Err(Error::Other(format!(
                "uninstall failed: {}",
                out.stdout.trim()
            )))
        }
    }

    pub fn push_file(&self, serial: &str, host: &str, remote: &str) -> Result<()> {
        self.run_serial(serial, &["push", host, remote]).map(|_| ())
    }

    pub fn pull_file(&self, serial: &str, remote: &str, host: &str) -> Result<()> {
        self.run_serial(serial, &["pull", remote, host]).map(|_| ())
    }

    /// Binary-safe screenshot via `exec-out screencap -p`.
    pub fn screenshot(&self, serial: &str, output_path: &str) -> Result<()> {
        let out = Command::new(&self.adb_path)
            .args(["-s", serial, "exec-out", "screencap", "-p"])
            .output()?;
        if !out.status.success() || out.stdout.len() < 8 {
            return Err(Error::CommandFailed {
                command: format!("adb -s {serial} exec-out screencap -p"),
                stdout: format!("{} bytes", out.stdout.len()),
                stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
            });
        }
        // PNG magic check protects against error text on stdout.
        if &out.stdout[..8] != b"\x89PNG\r\n\x1a\n" {
            return Err(Error::Other("screencap did not return a PNG".into()));
        }
        if let Some(parent) = std::path::Path::new(output_path).parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(output_path, &out.stdout)?;
        Ok(())
    }

    /// Launch a package via monkey (resolves the default launcher activity).
    pub fn launch_package(&self, serial: &str, package: &str) -> Result<()> {
        let cmd = format!(
            "monkey -p {} -c android.intent.category.LAUNCHER 1",
            shell_quote(package)
        );
        let out = self.shell(serial, &cmd)?;
        if out.contains("No activities found") || out.contains("aborted") {
            return Err(Error::Other(format!(
                "no launchable activity for {package}"
            )));
        }
        Ok(())
    }

    pub fn open_play_store(&self, serial: &str) -> Result<()> {
        self.launch_package(serial, "com.android.vending")
    }

    pub fn list_installed_packages(
        &self,
        serial: &str,
        include_system: bool,
    ) -> Result<Vec<InstalledApp>> {
        let third_party = self.shell(serial, "pm list packages -3")?;
        let mut apps: Vec<InstalledApp> = parse_package_list(&third_party)
            .into_iter()
            .map(|package| InstalledApp {
                package,
                version_name: None,
                system: false,
            })
            .collect();
        if include_system {
            let all = self.shell(serial, "pm list packages")?;
            let third: std::collections::HashSet<String> =
                apps.iter().map(|a| a.package.clone()).collect();
            for package in parse_package_list(&all) {
                if !third.contains(&package) {
                    apps.push(InstalledApp {
                        package,
                        version_name: None,
                        system: true,
                    });
                }
            }
        }
        apps.sort_by(|a, b| a.package.cmp(&b.package));
        Ok(apps)
    }

    pub fn package_version(&self, serial: &str, package: &str) -> Option<String> {
        let cmd = format!(
            "dumpsys package {} | grep versionName",
            shell_quote(package)
        );
        let out = self.shell(serial, &cmd).ok()?;
        out.lines()
            .find_map(|l| l.trim().strip_prefix("versionName="))
            .map(|v| v.trim().to_string())
    }

    /// List a remote directory via `ls -lla` (numeric-ish, parse-friendly).
    pub fn list_dir(&self, serial: &str, path: &str) -> Result<Vec<RemoteFile>> {
        let cmd = format!("ls -lla {}", shell_quote(path));
        let out = self.shell(serial, &cmd)?;
        Ok(parse_ls_output(&out, path))
    }

    pub fn mkdir(&self, serial: &str, path: &str) -> Result<()> {
        self.shell(serial, &format!("mkdir -p {}", shell_quote(path)))
            .map(|_| ())
    }

    pub fn rm(&self, serial: &str, path: &str, recursive: bool) -> Result<()> {
        let flag = if recursive { "-rf" } else { "-f" };
        self.shell(serial, &format!("rm {} {}", flag, shell_quote(path)))
            .map(|_| ())
    }

    pub fn mv(&self, serial: &str, from: &str, to: &str) -> Result<()> {
        self.shell(
            serial,
            &format!("mv {} {}", shell_quote(from), shell_quote(to)),
        )
        .map(|_| ())
    }

    /// Graceful emulator stop through the emu console.
    pub fn emu_kill(&self, serial: &str) -> Result<()> {
        self.run_serial(serial, &["emu", "kill"]).map(|_| ())
    }

    /// AVD name behind an emulator serial (multi-instance mapping).
    pub fn emu_avd_name(&self, serial: &str) -> Result<String> {
        let out = self.run_serial(serial, &["emu", "avd", "name"])?;
        // Output: "<name>\nOK"
        Ok(out
            .stdout
            .lines()
            .next()
            .unwrap_or_default()
            .trim()
            .to_string())
    }

    pub fn input_text(&self, serial: &str, text: &str) -> Result<()> {
        // `input text` cannot handle spaces or shell metacharacters; encode.
        let encoded: String = text
            .chars()
            .map(|c| {
                if c == ' ' {
                    "%s".to_string()
                } else {
                    c.to_string()
                }
            })
            .collect();
        self.shell(serial, &format!("input text {}", shell_quote(&encoded)))
            .map(|_| ())
    }

    pub fn input_tap(&self, serial: &str, x: i32, y: i32) -> Result<()> {
        self.shell(serial, &format!("input tap {x} {y}"))
            .map(|_| ())
    }

    pub fn input_swipe(
        &self,
        serial: &str,
        x1: i32,
        y1: i32,
        x2: i32,
        y2: i32,
        duration_ms: u32,
    ) -> Result<()> {
        self.shell(
            serial,
            &format!("input swipe {x1} {y1} {x2} {y2} {duration_ms}"),
        )
        .map(|_| ())
    }

    /// Inject a single touchscreen MotionEvent. Successive DOWN → MOVE… → UP
    /// invocations chain into one continuous live gesture (verified on Android 13
    /// / Waydroid: a DOWN+MOVEs+UP scrolls a list and even keeps fling momentum),
    /// so this is how the microVM streams real-time touch — see stream.rs.
    /// `action` is one of DOWN | MOVE | UP | CANCEL.
    pub fn input_motionevent(&self, serial: &str, action: &str, x: i32, y: i32) -> Result<()> {
        self.shell(serial, &format!("input motionevent {action} {x} {y}"))
            .map(|_| ())
    }
}

/// Single-quote a string for `adb shell` (which concatenates args into a
/// remote /bin/sh command line).
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

pub fn parse_devices(output: &str) -> Vec<AdbDevice> {
    output
        .lines()
        .skip(1) // "List of devices attached"
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let serial = parts.next()?;
            let state = parts.next()?;
            Some(AdbDevice {
                serial: serial.to_string(),
                state: state.to_string(),
            })
        })
        .collect()
}

fn parse_package_list(output: &str) -> Vec<String> {
    output
        .lines()
        .filter_map(|l| l.trim().strip_prefix("package:"))
        .map(str::to_string)
        .collect()
}

fn parse_install_failure(combined: &str) -> String {
    // e.g. "adb: failed to install x.apk: Failure [INSTALL_FAILED_NO_MATCHING_ABIS: ...]"
    for marker in ["INSTALL_FAILED_", "INSTALL_PARSE_FAILED_"] {
        if let Some(pos) = combined.find(marker) {
            let tail = &combined[pos..];
            let end = tail.find(']').unwrap_or_else(|| tail.len().min(120));
            let code = &tail[..end];
            let friendly = match code.split(':').next().unwrap_or(code) {
                "INSTALL_FAILED_NO_MATCHING_ABIS" => {
                    "the APK has no arm64 native code (x86-only build)"
                }
                "INSTALL_FAILED_INSUFFICIENT_STORAGE" => "not enough storage on the device",
                "INSTALL_FAILED_VERSION_DOWNGRADE" => {
                    "an newer version is already installed (downgrade blocked)"
                }
                "INSTALL_FAILED_UPDATE_INCOMPATIBLE" => {
                    "an incompatible version is installed — uninstall it first"
                }
                "INSTALL_PARSE_FAILED_NOT_APK" => "the file is not a valid APK",
                _ => code,
            };
            return friendly.to_string();
        }
    }
    exec::truncate(combined.trim(), 300)
}

/// Parse `ls -lla` output from Android toybox.
/// Older format: `-rw-rw---- 1 u0_a123 media_rw 1024 2026-07-04 10:44 name`
/// Newer format: `-rw-rw---- 1 u0_a123 media_rw 1024 2026-07-04 10:44:24.000000041 +0700 name`
pub fn parse_ls_output(output: &str, base_path: &str) -> Vec<RemoteFile> {
    let base = base_path.trim_end_matches('/');
    output
        .lines()
        .filter_map(|line| {
            let line = line.trim_end_matches('\r');
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() < 8 || line.starts_with("total") {
                return None;
            }
            let perms = cols[0];
            let kind = perms.chars().next()?;
            if kind != '-' && kind != 'd' && kind != 'l' {
                return None;
            }
            let size: i64 = cols[4].parse().unwrap_or(0);
            let date = cols[5];
            let time = cols[6];
            // Optional timezone column (e.g. "+0700") between time and name.
            let tz = cols.get(7).filter(|c| {
                c.len() == 5
                    && (c.starts_with('+') || c.starts_with('-'))
                    && c[1..].chars().all(|ch| ch.is_ascii_digit())
            });

            // Name = everything after the last timestamp column (handles spaces).
            let stamp = match tz {
                Some(tz) => format!("{date} {time} {tz}"),
                None => format!("{date} {time}"),
            };
            let pos = line.find(&stamp)?;
            let mut name = line[pos + stamp.len()..].trim();
            // Symlinks: "name -> target"
            if kind == 'l' {
                if let Some(arrow) = name.find(" -> ") {
                    name = &name[..arrow];
                }
            }
            if name == "." || name == ".." || name.is_empty() {
                return None;
            }
            // Display time without sub-second precision.
            let short_time = time.split('.').next().unwrap_or(time);
            Some(RemoteFile {
                name: name.to_string(),
                path: format!("{base}/{name}"),
                is_dir: kind == 'd',
                size,
                modified: format!("{date} {short_time}"),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_adb_devices() {
        let out = "List of devices attached\nemulator-5554\tdevice\nemulator-5556\toffline\n\n";
        let devices = parse_devices(out);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].serial, "emulator-5554");
        assert_eq!(devices[0].state, "device");
        assert_eq!(devices[1].state, "offline");
    }

    #[test]
    fn parses_ls_output_with_nanoseconds_and_timezone() {
        let out = "\
total 104
-rw-rw---- 1 u0_a215 media_rw 79732 2026-07-04 10:44:24.000000041 +0700 rec_test.mp4
-rw-rw---- 1 u0_a215 media_rw    19 2026-07-04 10:43:57.000000000 +0700 my test file.txt
drwxrwx--- 2 media_rw media_rw  4096 2026-07-02 12:00:00.000000000 +0700 Sub Dir
";
        let files = parse_ls_output(out, "/sdcard/Download");
        assert_eq!(files.len(), 3);
        assert_eq!(files[0].name, "rec_test.mp4");
        assert_eq!(files[0].size, 79732);
        assert_eq!(files[0].modified, "2026-07-04 10:44:24");
        assert_eq!(files[1].name, "my test file.txt");
        assert!(files[2].is_dir);
        assert_eq!(files[2].name, "Sub Dir");
    }

    #[test]
    fn parses_ls_output_with_spaces_and_symlinks() {
        let out = "\
total 24
drwxrwx--- 2 media_rw media_rw 4096 2026-07-04 10:44 .
drwxrwx--- 9 media_rw media_rw 4096 2026-07-01 09:00 ..
-rw-rw---- 1 u0_a123 media_rw 12426276 2026-07-04 10:44 F-Droid.apk
-rw-rw---- 1 u0_a123 media_rw 19 2026-07-04 10:43 my test file.txt
drwxrwx--- 2 media_rw media_rw 4096 2026-07-02 12:00 Sub Dir
lrw-r--r-- 1 root root 21 2026-07-01 08:00 sdcard -> /storage/self/primary
";
        let files = parse_ls_output(out, "/sdcard/Download/");
        assert_eq!(files.len(), 4);
        assert_eq!(files[0].name, "F-Droid.apk");
        assert_eq!(files[0].size, 12426276);
        assert!(!files[0].is_dir);
        assert_eq!(files[1].name, "my test file.txt");
        assert_eq!(files[1].path, "/sdcard/Download/my test file.txt");
        assert!(files[2].is_dir);
        assert_eq!(files[3].name, "sdcard");
    }

    #[test]
    fn shell_quoting() {
        assert_eq!(shell_quote("simple"), "'simple'");
        assert_eq!(shell_quote("has space"), "'has space'");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
    }

    #[test]
    fn install_failure_messages() {
        assert!(parse_install_failure(
            "adb: failed to install a.apk: Failure [INSTALL_FAILED_NO_MATCHING_ABIS: Failed to extract]"
        )
        .contains("arm64"));
        assert_eq!(
            parse_install_failure("Failure [INSTALL_FAILED_SOMETHING_ODD]"),
            "INSTALL_FAILED_SOMETHING_ODD"
        );
    }
}
