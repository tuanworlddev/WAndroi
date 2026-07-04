//! scrcpy v4.0 session management: push the server, tunnel over ADB, read the
//! H.264 video stream, and hold the control socket. See
//! docs/research/scrcpy-integration.md for the protocol details.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::error::{Error, Result};
use super::exec;
use super::paths;
use super::scrcpy_control::{read_device_message, ControlMessage, DeviceMessage};

const SERVER_VERSION: &str = "4.0";
const DEVICE_SERVER_PATH: &str = "/data/local/tmp/scrcpy-server.jar";

/// Events surfaced to the frontend / host integrations.
pub enum StreamEvent {
    /// Video size (re)negotiated. Touch coordinates must use this size.
    Session { width: u32, height: u32 },
    /// H.264 config packet (SPS/PPS, Annex B).
    Config { data: Vec<u8> },
    /// H.264 frame (Annex B).
    Frame {
        pts_us: u64,
        keyframe: bool,
        data: Vec<u8>,
    },
    /// Android clipboard changed (control socket device message).
    DeviceClipboard { text: String },
    /// Stream ended (socket closed or error).
    Closed { reason: String },
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct StreamStats {
    pub running: bool,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    pub bytes: u64,
    pub fps: f64,
    pub keyframes: u64,
}

pub struct StreamOptions {
    pub max_size: u32, // 0 = native
    pub bit_rate: u32,
    pub max_fps: u32,
}

impl Default for StreamOptions {
    fn default() -> Self {
        Self {
            max_size: 0,
            bit_rate: 8_000_000,
            max_fps: 60,
        }
    }
}

struct Shared {
    stop: AtomicBool,
    width: AtomicU64,
    height: AtomicU64,
    frames: AtomicU64,
    bytes: AtomicU64,
    keyframes: AtomicU64,
    started: Instant,
}

pub struct StreamHandle {
    pub serial: String,
    scid: String,
    local_port: u16,
    control: Mutex<TcpStream>,
    shared: Arc<Shared>,
    clipboard_sequence: AtomicU64,
}

impl StreamHandle {
    pub fn stats(&self) -> StreamStats {
        let frames = self.shared.frames.load(Ordering::Relaxed);
        let elapsed = self.shared.started.elapsed().as_secs_f64().max(0.001);
        StreamStats {
            running: !self.shared.stop.load(Ordering::Relaxed),
            width: self.shared.width.load(Ordering::Relaxed) as u32,
            height: self.shared.height.load(Ordering::Relaxed) as u32,
            frames,
            bytes: self.shared.bytes.load(Ordering::Relaxed),
            fps: frames as f64 / elapsed,
            keyframes: self.shared.keyframes.load(Ordering::Relaxed),
        }
    }

    /// Current video size — touch events must reference it.
    pub fn video_size(&self) -> (u16, u16) {
        (
            self.shared.width.load(Ordering::Relaxed) as u16,
            self.shared.height.load(Ordering::Relaxed) as u16,
        )
    }

    pub fn send_control(&self, message: &ControlMessage) -> Result<()> {
        let mut sock = self.control.lock().unwrap();
        sock.write_all(&message.encode())
            .and_then(|_| sock.flush())
            .map_err(|e| Error::Other(format!("control socket write failed: {e}")))
    }

    pub fn set_device_clipboard(&self, text: &str, paste: bool) -> Result<()> {
        let sequence = self.clipboard_sequence.fetch_add(1, Ordering::Relaxed) + 1;
        self.send_control(&ControlMessage::SetClipboard {
            sequence,
            text: text.into(),
            paste,
        })
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Ok(sock) = self.control.lock() {
            let _ = sock.shutdown(std::net::Shutdown::Both);
        }
        let adb = paths::adb_bin();
        let _ = exec::run(
            &adb.to_string_lossy(),
            &[
                "-s",
                &self.serial,
                "forward",
                "--remove",
                &format!("tcp:{}", self.local_port),
            ],
            None,
        );
        // The server exits when its sockets close; kill any leftover process.
        let _ = exec::run(
            &adb.to_string_lossy(),
            &[
                "-s",
                &self.serial,
                "shell",
                &format!("pkill -f 'scrcpy.*{}' || true", self.scid),
            ],
            None,
        );
    }
}

/// Global registry: instance id → active stream.
static STREAMS: OnceLock<Mutex<HashMap<String, Arc<StreamHandle>>>> = OnceLock::new();

pub fn registry() -> &'static Mutex<HashMap<String, Arc<StreamHandle>>> {
    STREAMS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn get_stream(instance_id: &str) -> Option<Arc<StreamHandle>> {
    registry().lock().unwrap().get(instance_id).cloned()
}

pub fn stop_stream(instance_id: &str) {
    if let Some(handle) = registry().lock().unwrap().remove(instance_id) {
        handle.stop();
    }
}

/// Stop only if the registered session still matches `scid` — lets a stale
/// UI teardown arrive after a replacement stream started without killing it.
pub fn stop_stream_if(instance_id: &str, scid: &str) {
    let mut reg = registry().lock().unwrap();
    if reg.get(instance_id).map(|h| h.scid.as_str()) == Some(scid) {
        if let Some(handle) = reg.remove(instance_id) {
            drop(reg);
            handle.stop();
        }
    }
}

impl StreamHandle {
    pub fn scid(&self) -> &str {
        &self.scid
    }
}

fn adb() -> Result<String> {
    let bin = paths::adb_bin();
    if !bin.is_file() {
        return Err(Error::Other("internal adb not installed".into()));
    }
    Ok(bin.to_string_lossy().into_owned())
}

fn scrcpy_server_path() -> Result<std::path::PathBuf> {
    paths::scrcpy_server_path().ok_or_else(|| {
        Error::Other("scrcpy-server is missing from the app bundle — reinstall WAndroid".into())
    })
}

/// Generate a unique 8-hex session id (no external RNG dependency).
fn new_scid() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let t = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos() as u64)
        .unwrap_or(0);
    // Must be a valid Java int for the server: keep it 31-bit.
    format!(
        "{:08x}",
        (t ^ (std::process::id() as u64) ^ (n << 20)) & 0x7FFF_FFFF
    )
}

/// Start a scrcpy session against `serial`. Events are delivered on internal
/// threads via `on_event` (video packets, clipboard, close).
pub fn start_stream(
    instance_id: &str,
    serial: &str,
    options: &StreamOptions,
    on_event: impl Fn(StreamEvent) + Send + Sync + 'static,
) -> Result<Arc<StreamHandle>> {
    stop_stream(instance_id); // replace any previous session

    let adb = adb()?;
    let server = scrcpy_server_path()?;
    let scid = new_scid();

    // 1. Push the server jar — for microVM devices (adb-over-TCP) the bridge can
    // drop under load, so make sure the device is online first and retry.
    ensure_device_online(&adb, serial);
    push_server_with_retry(&adb, serial, &server.to_string_lossy())?;

    // 2. Forward a local TCP port to the server's abstract socket.
    let forward = exec::run_ok(
        &adb,
        &[
            "-s",
            serial,
            "forward",
            "tcp:0",
            &format!("localabstract:scrcpy_{scid}"),
        ],
        None,
    )?;
    let local_port: u16 =
        forward.stdout.trim().parse().map_err(|_| {
            Error::Other(format!("adb forward returned '{}'", forward.stdout.trim()))
        })?;

    // 3. Launch the server (app_process); keep it attached to a reaper thread.
    let server_cmd = format!(
        "CLASSPATH={DEVICE_SERVER_PATH} app_process / com.genymobile.scrcpy.Server \
         {SERVER_VERSION} scid={scid} log_level=info audio=false \
         video_bit_rate={} max_fps={} tunnel_forward=true{}",
        options.bit_rate,
        options.max_fps,
        if options.max_size > 0 {
            format!(" max_size={}", options.max_size)
        } else {
            String::new()
        }
    );
    let mut child = std::process::Command::new(&adb)
        .args(["-s", serial, "shell", &server_cmd])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .stdin(std::process::Stdio::null())
        .spawn()
        .map_err(|e| Error::Other(format!("failed to start scrcpy server: {e}")))?;

    // 4. Connect the video socket. A TCP connect to the forwarded port
    // succeeds even before the server listens (adb accepts, then closes when
    // the abstract socket doesn't exist yet), so a connection only counts
    // once the handshake dummy byte arrives.
    let video_sock = match connect_video_with_retry(local_port, Duration::from_secs(10)) {
        Ok(s) => s,
        Err(e) => {
            let _ = child.kill();
            return Err(e);
        }
    };
    // Server is definitely listening now; the control socket is the second
    // connection.
    let control_sock = match connect_with_retry(local_port, Duration::from_secs(3)) {
        Ok(s) => s,
        Err(e) => {
            let _ = child.kill();
            return Err(e);
        }
    };
    std::thread::spawn(move || {
        // Reap the adb shell child; also captures server logs for debugging.
        let out = child.wait_with_output();
        if let Ok(out) = out {
            let text = String::from_utf8_lossy(&out.stdout);
            for line in text.lines().filter(|l| l.contains("ERROR")).take(5) {
                log::warn!(target: "scrcpy", "server: {line}");
            }
        }
    });

    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        width: AtomicU64::new(0),
        height: AtomicU64::new(0),
        frames: AtomicU64::new(0),
        bytes: AtomicU64::new(0),
        keyframes: AtomicU64::new(0),
        started: Instant::now(),
    });
    let handle = Arc::new(StreamHandle {
        serial: serial.to_string(),
        scid: scid.clone(),
        local_port,
        control: Mutex::new(control_sock.try_clone().map_err(io_err)?),
        shared: shared.clone(),
        clipboard_sequence: AtomicU64::new(0),
    });

    let on_event = Arc::new(on_event);

    // 5. Video reader thread.
    {
        let shared = shared.clone();
        let on_event = on_event.clone();
        let mut sock = video_sock;
        std::thread::spawn(move || {
            let reason = match read_video_stream(&mut sock, &shared, &on_event) {
                Ok(()) => "stream ended".to_string(),
                Err(e) => friendly_stream_error(&e),
            };
            shared.stop.store(true, Ordering::Relaxed);
            on_event(StreamEvent::Closed { reason });
        });
    }

    // 6. Control reader thread (device → client messages: clipboard).
    {
        let shared = shared.clone();
        let on_event = on_event.clone();
        let mut sock = control_sock;
        std::thread::spawn(move || loop {
            if shared.stop.load(Ordering::Relaxed) {
                break;
            }
            match read_device_message(&mut sock) {
                Ok(DeviceMessage::Clipboard { text }) => {
                    on_event(StreamEvent::DeviceClipboard { text });
                }
                Ok(_) => {}
                Err(_) => break,
            }
        });
    }

    registry()
        .lock()
        .unwrap()
        .insert(instance_id.to_string(), handle.clone());
    log::info!(target: "scrcpy", "stream started for {serial} (scid={scid}, port={local_port})");
    Ok(handle)
}

fn io_err(e: std::io::Error) -> Error {
    Error::Other(format!("socket error: {e}"))
}

/// For a TCP (microVM) serial, reconnect adb if the device isn't `device`
/// state — recovers from a wedged adb-over-TCP bridge. No-op for emulators.
fn ensure_device_online(adb: &str, serial: &str) {
    if !serial.contains(':') {
        return;
    }
    let state = exec::run(adb, &["-s", serial, "get-state"], None)
        .map(|o| o.stdout.trim().to_string())
        .unwrap_or_default();
    if state != "device" {
        let _ = exec::run(adb, &["disconnect", serial], None);
        let _ = exec::run(adb, &["connect", serial], None);
        std::thread::sleep(Duration::from_millis(600));
    }
}

/// Push the scrcpy server, retrying (and reconnecting a TCP bridge) a few times.
fn push_server_with_retry(adb: &str, serial: &str, server: &str) -> Result<()> {
    let mut last: Option<Error> = None;
    for attempt in 0..3 {
        match exec::run_ok(
            adb,
            &["-s", serial, "push", server, DEVICE_SERVER_PATH],
            None,
        ) {
            Ok(_) => return Ok(()),
            Err(e) => {
                last = Some(e);
                ensure_device_online(adb, serial);
                std::thread::sleep(Duration::from_millis(400 * (attempt + 1)));
            }
        }
    }
    Err(Error::Other(format!(
        "couldn't reach the device to start its screen stream — it may have \
         disconnected (try Stop then Start). {}",
        last.map(|e| e.to_string()).unwrap_or_default()
    )))
}

/// Turn a low-level read error into something a user can act on. `read_exact`
/// on a dropped connection is `UnexpectedEof` ("failed to fill whole buffer"),
/// which is opaque; explain it.
fn friendly_stream_error(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::UnexpectedEof {
        "device disconnected — the stream ended (try Stop then Start)".to_string()
    } else {
        e.to_string()
    }
}

fn connect_with_retry(port: u16, timeout: Duration) -> Result<TcpStream> {
    let deadline = Instant::now() + timeout;
    loop {
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(sock) => {
                sock.set_nodelay(true).ok();
                return Ok(sock);
            }
            Err(e) if Instant::now() < deadline => {
                let _ = e;
                std::thread::sleep(Duration::from_millis(100));
            }
            Err(e) => {
                return Err(Error::Other(format!(
                    "could not connect to scrcpy tunnel on port {port}: {e}"
                )))
            }
        }
    }
}

/// Connect the first (video) socket: the connection is only valid once the
/// server's dummy byte is readable — adb closes premature connections.
fn connect_video_with_retry(port: u16, timeout: Duration) -> Result<TcpStream> {
    let deadline = Instant::now() + timeout;
    loop {
        let mut sock =
            connect_with_retry(port, deadline.saturating_duration_since(Instant::now()))?;
        sock.set_read_timeout(Some(Duration::from_millis(1000)))
            .ok();
        let mut dummy = [0u8; 1];
        match sock.read_exact(&mut dummy) {
            Ok(()) => {
                sock.set_read_timeout(None).ok();
                return Ok(sock);
            }
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => {
                return Err(Error::Other(format!(
                    "scrcpy server did not come up on port {port}: {e}"
                )))
            }
        }
    }
}

/// Read the scrcpy v4.0 video socket until it closes.
/// The dummy byte was already consumed during connection validation.
/// Layout: 64-byte device name, u32 codec id, then 12-byte blocks that are
/// either session metas (top bit set) or frame headers + payload.
fn read_video_stream(
    sock: &mut TcpStream,
    shared: &Shared,
    on_event: &Arc<impl Fn(StreamEvent) + Send + Sync + 'static>,
) -> std::io::Result<()> {
    let mut name = [0u8; 64];
    sock.read_exact(&mut name)?;
    let mut codec = [0u8; 4];
    sock.read_exact(&mut codec)?;
    let codec_str = String::from_utf8_lossy(&codec).into_owned();
    log::info!(target: "scrcpy", "video codec: {codec_str}");

    let mut header = [0u8; 12];
    loop {
        if shared.stop.load(Ordering::Relaxed) {
            return Ok(());
        }
        sock.read_exact(&mut header)?;
        if header[0] & 0x80 != 0 {
            // Session meta: flags u32 (bit0 = client resize), width u32, height u32.
            let width = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
            let height = u32::from_be_bytes([header[8], header[9], header[10], header[11]]);
            shared.width.store(width as u64, Ordering::Relaxed);
            shared.height.store(height as u64, Ordering::Relaxed);
            on_event(StreamEvent::Session { width, height });
            continue;
        }
        let pts_flags = u64::from_be_bytes(header[..8].try_into().unwrap());
        let size = u32::from_be_bytes(header[8..12].try_into().unwrap()) as usize;
        if size > 8 * 1024 * 1024 {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("unreasonable packet size {size}"),
            ));
        }
        let mut data = vec![0u8; size];
        sock.read_exact(&mut data)?;
        shared.bytes.fetch_add(size as u64, Ordering::Relaxed);

        const FLAG_CONFIG: u64 = 1 << 62;
        const FLAG_KEYFRAME: u64 = 1 << 61;
        if pts_flags & FLAG_CONFIG != 0 {
            on_event(StreamEvent::Config { data });
        } else {
            shared.frames.fetch_add(1, Ordering::Relaxed);
            let keyframe = pts_flags & FLAG_KEYFRAME != 0;
            if keyframe {
                shared.keyframes.fetch_add(1, Ordering::Relaxed);
            }
            on_event(StreamEvent::Frame {
                pts_us: pts_flags & !(FLAG_CONFIG | FLAG_KEYFRAME),
                keyframe,
                data,
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scid_is_valid_31bit_hex() {
        for _ in 0..10 {
            let scid = new_scid();
            assert_eq!(scid.len(), 8);
            let value = u64::from_str_radix(&scid, 16).unwrap();
            assert!(value <= 0x7FFF_FFFF);
        }
    }

    #[test]
    fn default_options_target_1080p60() {
        let opts = StreamOptions::default();
        assert_eq!(opts.max_fps, 60);
        assert_eq!(opts.bit_rate, 8_000_000);
    }
}
