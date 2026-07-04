//! Notification mirroring: poll `dumpsys notification --noredact` on running
//! instances and forward new notifications to the macOS Notification Center
//! (via osascript — no extra dependencies).
//!
//! Polling is a deliberate MVP trade-off: a push implementation needs a
//! helper APK with a NotificationListenerService streaming over an ADB
//! socket (planned for a future version; see known-limitations).

use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use super::paths;

#[derive(Debug, Clone, PartialEq)]
pub struct AndroidNotification {
    pub key: String,
    pub package: String,
    pub title: String,
    pub text: String,
}

/// Packages whose notifications are noise (system UI chrome).
const IGNORED_PACKAGES: &[&str] = &[
    "android",
    "com.android.systemui",
    "com.android.shell",
    "com.google.android.as",
];

/// Parse `dumpsys notification --noredact` output into notifications.
/// Records look like `NotificationRecord(0x.. : pkg=com.foo ... key=0|com.foo|..)`
/// followed by extras lines `android.title=String (Hello)` etc.
pub fn parse_dumpsys(output: &str) -> Vec<AndroidNotification> {
    let mut result = Vec::new();
    let mut current: Option<AndroidNotification> = None;

    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("NotificationRecord(") {
            if let Some(n) = current.take() {
                if !n.title.is_empty() || !n.text.is_empty() {
                    result.push(n);
                }
            }
            let package = trimmed
                .split("pkg=")
                .nth(1)
                .and_then(|s| s.split_whitespace().next())
                .unwrap_or("")
                .to_string();
            // The key usually sits on the record line itself
            // ("… key=0|pkg|id|tag|uid: N)"); sometimes on its own line.
            let key = trimmed
                .split("key=")
                .nth(1)
                .and_then(|s| s.split_whitespace().next())
                .map(|s| s.trim_end_matches(')').trim_end_matches(':').to_string())
                .unwrap_or_default();
            current = Some(AndroidNotification {
                key,
                package,
                title: String::new(),
                text: String::new(),
            });
            continue;
        }
        let Some(n) = current.as_mut() else { continue };
        if let Some(rest) = trimmed.strip_prefix("key=") {
            if n.key.is_empty() {
                n.key = rest.trim().to_string();
            }
        } else if let Some(value) = extract_extra(trimmed, "android.title=String (") {
            n.title = value;
        } else if let Some(value) = extract_extra(trimmed, "android.text=String (") {
            n.text = value;
        }
    }
    if let Some(n) = current.take() {
        if !n.title.is_empty() || !n.text.is_empty() {
            result.push(n);
        }
    }
    result
        .into_iter()
        .filter(|n| !IGNORED_PACKAGES.contains(&n.package.as_str()))
        .map(|mut n| {
            if n.key.is_empty() {
                n.key = format!("{}#{}#{}", n.package, n.title, n.text);
            }
            n
        })
        .collect()
}

fn extract_extra(line: &str, prefix: &str) -> Option<String> {
    let rest = line.strip_prefix(prefix)?;
    Some(rest.strip_suffix(')').unwrap_or(rest).to_string())
}

/// Post to the macOS Notification Center.
pub fn post_macos_notification(title: &str, text: &str, subtitle: &str) -> bool {
    let esc = |s: &str| s.replace('\\', "\\\\").replace('"', "\\\"");
    let script = format!(
        r#"display notification "{}" with title "{}" subtitle "{}""#,
        esc(text),
        esc(title),
        esc(subtitle)
    );
    Command::new("/usr/bin/osascript")
        .args(["-e", &script])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

static MIRROR_RUNNING: AtomicBool = AtomicBool::new(false);
static MIRROR_ENABLED: AtomicBool = AtomicBool::new(false);
static POLL_INTERVAL_SECS: AtomicU64 = AtomicU64::new(5);

pub fn configure(enabled: bool, interval_secs: u64) {
    MIRROR_ENABLED.store(enabled, Ordering::Relaxed);
    POLL_INTERVAL_SECS.store(interval_secs.clamp(2, 60), Ordering::Relaxed);
}

/// Seen-notification keys per serial (baseline established on first poll so
/// pre-existing notifications aren't replayed).
fn seen() -> &'static Mutex<HashMap<String, HashSet<String>>> {
    static SEEN: OnceLock<Mutex<HashMap<String, HashSet<String>>>> = OnceLock::new();
    SEEN.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Start the global polling thread (idempotent). `serials` callback returns
/// the serials of currently running instances.
pub fn ensure_mirror(serials: impl Fn() -> Vec<String> + Send + 'static) {
    if MIRROR_RUNNING.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || loop {
        let interval = POLL_INTERVAL_SECS.load(Ordering::Relaxed);
        std::thread::sleep(Duration::from_secs(interval));
        if !MIRROR_ENABLED.load(Ordering::Relaxed) {
            continue;
        }
        let adb = paths::adb_bin();
        if !adb.is_file() {
            continue;
        }
        for serial in serials() {
            let out = Command::new(&adb)
                .args([
                    "-s",
                    &serial,
                    "shell",
                    "dumpsys",
                    "notification",
                    "--noredact",
                ])
                .output();
            let Ok(out) = out else { continue };
            if !out.status.success() {
                continue;
            }
            let notifications = parse_dumpsys(&String::from_utf8_lossy(&out.stdout));
            let mut seen_map = seen().lock().unwrap();
            let entry = seen_map.entry(serial.clone());
            match entry {
                std::collections::hash_map::Entry::Vacant(v) => {
                    // First poll: baseline only, no replay of old notifications.
                    v.insert(notifications.into_iter().map(|n| n.key).collect());
                }
                std::collections::hash_map::Entry::Occupied(mut o) => {
                    let known = o.get_mut();
                    for n in notifications {
                        if known.insert(n.key.clone()) {
                            log::info!(target: "notify", "{}: {} — {}", n.package, n.title, n.text);
                            post_macos_notification(
                                &n.title,
                                &n.text,
                                &format!("WAndroid · {}", n.package),
                            );
                        }
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
  NotificationRecord(0x1234 : pkg=org.fdroid.fdroid user=UserHandle{0} id=42 tag=null key=0|org.fdroid.fdroid|42|null|10199: N)
      uid=10199
      android.title=String (Update available)
      android.text=String (3 apps can be updated)
  NotificationRecord(0x9999 : pkg=com.android.systemui user=UserHandle{0} id=1 tag=chg key=0|com.android.systemui|1|chg|10001: N)
      android.title=String (USB debugging connected)
  NotificationRecord(0xabcd : pkg=com.example.app user=UserHandle{0} id=7 tag=x key=0|com.example.app|7|x|10200: N)
      android.title=String (Hello)
      android.text=String (World (nested) text)
"#;

    #[test]
    fn parses_and_filters_dumpsys() {
        let list = parse_dumpsys(SAMPLE);
        assert_eq!(list.len(), 2); // systemui filtered out
        assert_eq!(list[0].package, "org.fdroid.fdroid");
        assert_eq!(list[0].title, "Update available");
        assert_eq!(list[0].text, "3 apps can be updated");
        assert_eq!(list[0].key, "0|org.fdroid.fdroid|42|null|10199");
        assert_eq!(list[1].title, "Hello");
        assert_eq!(list[1].text, "World (nested) text");
    }
}
