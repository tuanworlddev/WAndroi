use std::collections::HashSet;
use std::net::TcpListener;
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::adb::Adb;
use super::error::{Error, Result};

/// Ports handed out by `pick_free_port` but whose emulator hasn't bound them
/// yet. Without this, two near-simultaneous starts both see 5554 free (the
/// TcpListener probe releases immediately, and the emulator takes seconds to
/// bind) and collide on the same port — only one boots, the rest FATAL.
fn reserved_ports() -> &'static Mutex<HashSet<u16>> {
    static R: OnceLock<Mutex<HashSet<u16>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashSet::new()))
}

/// Release a port reservation once the emulator has bound it (or failed) —
/// called from the boot watcher.
pub fn release_port(port: u16) {
    reserved_ports().lock().unwrap().remove(&port);
}

/// Console ports of currently-running emulator processes (from their `-port`
/// arg) — survives an app restart where the in-process reservation set is empty
/// but emulators are still running.
fn running_emulator_ports() -> HashSet<u16> {
    let out = Command::new("/bin/ps").args(["-Ao", "args"]).output();
    let mut ports = HashSet::new();
    if let Ok(out) = out {
        let text = String::from_utf8_lossy(&out.stdout);
        for line in text.lines().filter(|l| l.contains("qemu-system")) {
            let mut it = line.split_whitespace();
            while let Some(tok) = it.next() {
                if tok == "-port" {
                    if let Some(p) = it.next().and_then(|v| v.parse().ok()) {
                        ports.insert(p);
                    }
                }
            }
        }
    }
    ports
}

/// Emulator console ports are even numbers starting at 5554; the adb serial is
/// `emulator-<port>`. We pass -port explicitly so the serial is deterministic.
/// Concurrency-safe: reserves the chosen port so parallel starts don't collide.
pub fn pick_free_port(used_serials: &[String]) -> Result<u16> {
    let used: Vec<u16> = used_serials
        .iter()
        .filter_map(|s| s.strip_prefix("emulator-"))
        .filter_map(|p| p.parse().ok())
        .collect();
    let running = running_emulator_ports();
    // Hold the reservation lock across the whole scan so two callers can't pick
    // the same port.
    let mut reserved = reserved_ports().lock().unwrap();
    for port in (5554..5586).step_by(2) {
        if used.contains(&port) || reserved.contains(&port) || running.contains(&port) {
            continue;
        }
        // The emulator needs both <port> (console) and <port>+1 (adb).
        let both_free = TcpListener::bind(("127.0.0.1", port)).is_ok()
            && TcpListener::bind(("127.0.0.1", port + 1)).is_ok();
        if both_free {
            reserved.insert(port);
            return Ok(port);
        }
    }
    Err(Error::Other(
        "no free emulator port between 5554 and 5584".into(),
    ))
}

pub struct StartOptions {
    pub avd_name: String,
    pub gpu_mode: String, // "host" | "swiftshader_indirect" | "auto"
    pub port: u16,
    /// Headless by default — the embedded Display view is the screen.
    /// A native window can be re-enabled in Settings (debugging, fallback).
    pub show_window: bool,
}

/// Spawn the emulator detached, in its own window. Returns the child PID.
/// stdout/stderr go to a per-AVD log file in the app's logs directory.
///
/// The environment pins everything to WAndroid's internal SDK and AVD home,
/// fully isolated from any Android Studio installation on the machine.
pub fn spawn_emulator(emulator_path: &str, opts: &StartOptions) -> Result<u32> {
    let log_dir = super::paths::logs_dir();
    std::fs::create_dir_all(&log_dir)?;
    std::fs::create_dir_all(super::paths::avd_home())?;
    let log_file = std::fs::File::create(log_dir.join(format!("emulator-{}.log", opts.avd_name)))?;
    let log_err = log_file.try_clone()?;

    let sdk = super::paths::sdk_dir();
    let port_str = opts.port.to_string();
    let mut args = vec![
        "-avd",
        &opts.avd_name,
        "-port",
        &port_str,
        "-gpu",
        &opts.gpu_mode,
        "-no-snapshot",
        "-no-boot-anim",
    ];
    if !opts.show_window {
        args.push("-no-window");
    }
    let mut child = Command::new(emulator_path)
        .env("ANDROID_HOME", &sdk)
        .env("ANDROID_SDK_ROOT", &sdk)
        .env("ANDROID_AVD_HOME", super::paths::avd_home())
        .args(&args)
        .stdout(Stdio::from(log_file))
        .stderr(Stdio::from(log_err))
        .stdin(Stdio::null())
        .spawn()
        .map_err(|e| Error::Other(format!("failed to start emulator: {e}")))?;
    let pid = child.id();
    // Reap the child when it exits. Without this it lingers as a zombie and
    // `kill(pid, 0)` keeps reporting it alive, breaking status detection.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(pid)
}

/// Poll `sys.boot_completed` until the guest is fully booted.
/// Detects early process death via the PID so a broken AVD fails fast.
pub fn wait_for_boot(adb: &Adb, serial: &str, pid: u32, timeout_secs: u64) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(timeout_secs);
    loop {
        if !process_alive(pid) {
            return Err(Error::Other(
                "the emulator process exited during boot — check the instance log".into(),
            ));
        }
        // get_prop fails while the device is offline; treat as "still booting".
        if let Ok(v) = adb.get_prop(serial, "sys.boot_completed") {
            if v == "1" {
                return Ok(());
            }
        }
        if Instant::now() >= deadline {
            return Err(Error::BootTimeout { timeout_secs });
        }
        std::thread::sleep(Duration::from_millis(1500));
    }
}

pub fn process_alive(pid: u32) -> bool {
    // kill -0: no signal, existence check only.
    unsafe { libc_kill(pid as i32, 0) == 0 }
}

pub fn force_kill(pid: u32) -> Result<()> {
    let ok = unsafe { libc_kill(pid as i32, 9) } == 0;
    if ok {
        Ok(())
    } else {
        Err(Error::Other(format!("could not kill pid {pid}")))
    }
}

extern "C" {
    #[link_name = "kill"]
    fn libc_kill(pid: i32, sig: i32) -> i32;
}

/// Health states derived from `adb devices` + the process table.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub enum Health {
    Running,
    Booting,
    Stopped,
    /// Process is alive but adb lost the device.
    AdbDisconnected,
}

pub fn health_check(adb: &Adb, serial: Option<&str>, pid: Option<u32>) -> Health {
    let proc_alive = pid.map(process_alive).unwrap_or(false);
    let adb_state = serial.and_then(|s| {
        adb.list_devices()
            .ok()?
            .into_iter()
            .find(|d| d.serial == s)
            .map(|d| d.state)
    });

    match (proc_alive, adb_state.as_deref()) {
        (true, Some("device")) => Health::Running,
        (true, Some(_)) => Health::Booting, // offline/unauthorized while booting
        (true, None) => Health::AdbDisconnected,
        (false, _) => Health::Stopped,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_next_even_port() {
        let port = pick_free_port(&[]).unwrap();
        assert!(port >= 5554 && port.is_multiple_of(2));

        let used = vec![format!("emulator-{port}")];
        let next = pick_free_port(&used).unwrap();
        assert_eq!(next, port + 2);
    }

    #[test]
    fn process_alive_works() {
        assert!(process_alive(std::process::id()));
        assert!(!process_alive(4_000_000)); // far beyond pid_max
    }
}
