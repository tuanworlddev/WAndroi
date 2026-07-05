//! RFB (VNC) client for the microVM / Waydroid embedded display.
//!
//! Waydroid in the headless VZ VM has no working MediaCodec H.264 encoder (no
//! OMX HAL, and the software Codec2 AVC encoder won't instantiate), so scrcpy —
//! which depends on MediaCodec — cannot capture its screen. Instead the guest
//! runs a wlroots compositor with `wayvnc`, and this client connects over TCP,
//! reads RAW framebuffer updates, and re-encodes each frame to JPEG for the
//! frontend `<canvas>`. Input (pointer / key) is sent back as RFB events.
//!
//! Protocol: RFB 3.8, security type None (wayvnc started with auth disabled),
//! RAW encoding only (simplest to decode; wayvnc always supports it). We keep a
//! full RGBA framebuffer, apply incremental rects, then JPEG-encode the whole
//! frame — encoding 1024x600 takes a few ms, far cheaper than the guest lacking
//! an encoder at all.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::error::{Error, Result};

/// Events surfaced to the frontend (mirrors scrcpy_video::StreamEvent shape but
/// carries JPEG frames instead of H.264).
pub enum VncEvent {
    /// Framebuffer size (re)negotiated; touch coordinates use this size.
    Session { width: u32, height: u32 },
    /// A full JPEG-encoded frame.
    Frame { jpeg: Vec<u8> },
    /// Stream ended (socket closed or error).
    Closed { reason: String },
}

#[derive(Debug, Clone, Default, serde::Serialize)]
pub struct VncStats {
    pub running: bool,
    pub width: u32,
    pub height: u32,
    pub frames: u64,
    pub bytes: u64,
    pub fps: f64,
}

struct Shared {
    stop: AtomicBool,
    width: AtomicU64,
    height: AtomicU64,
    frames: AtomicU64,
    bytes: AtomicU64,
    started: Instant,
}

pub struct VncHandle {
    pub instance_id: String,
    /// The endpoint the stream actually connected through (vsock-forwarded
    /// localhost or `<vm_ip>:5900`).
    pub addr: String,
    /// Write half of the RFB socket for input events (a clone of the reader's).
    input: Mutex<TcpStream>,
    shared: Arc<Shared>,
}

impl VncHandle {
    pub fn stats(&self) -> VncStats {
        let frames = self.shared.frames.load(Ordering::Relaxed);
        let elapsed = self.shared.started.elapsed().as_secs_f64().max(0.001);
        VncStats {
            running: !self.shared.stop.load(Ordering::Relaxed),
            width: self.shared.width.load(Ordering::Relaxed) as u32,
            height: self.shared.height.load(Ordering::Relaxed) as u32,
            frames,
            bytes: self.shared.bytes.load(Ordering::Relaxed),
            fps: frames as f64 / elapsed,
        }
    }

    pub fn video_size(&self) -> (u16, u16) {
        (
            self.shared.width.load(Ordering::Relaxed) as u16,
            self.shared.height.load(Ordering::Relaxed) as u16,
        )
    }

    /// RFB PointerEvent (message type 5): button-mask, x, y (big-endian u16).
    pub fn send_pointer(&self, x: i32, y: i32, buttons: u8) -> Result<()> {
        let (w, h) = self.video_size();
        let x = x.clamp(0, w.saturating_sub(1) as i32) as u16;
        let y = y.clamp(0, h.saturating_sub(1) as i32) as u16;
        let mut msg = [0u8; 6];
        msg[0] = 5;
        msg[1] = buttons;
        msg[2..4].copy_from_slice(&x.to_be_bytes());
        msg[4..6].copy_from_slice(&y.to_be_bytes());
        self.write_input(&msg)
    }

    /// RFB KeyEvent (message type 4): down-flag, padding, keysym (big-endian).
    pub fn send_key(&self, keysym: u32, down: bool) -> Result<()> {
        let mut msg = [0u8; 8];
        msg[0] = 4;
        msg[1] = u8::from(down);
        msg[4..8].copy_from_slice(&keysym.to_be_bytes());
        self.write_input(&msg)
    }

    fn write_input(&self, bytes: &[u8]) -> Result<()> {
        let mut sock = self.input.lock().unwrap();
        sock.write_all(bytes)
            .and_then(|_| sock.flush())
            .map_err(|e| Error::Other(format!("vnc input write failed: {e}")))
    }

    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Relaxed);
        if let Ok(sock) = self.input.lock() {
            let _ = sock.shutdown(std::net::Shutdown::Both);
        }
    }
}

static STREAMS: OnceLock<Mutex<HashMap<String, Arc<VncHandle>>>> = OnceLock::new();

fn registry() -> &'static Mutex<HashMap<String, Arc<VncHandle>>> {
    STREAMS.get_or_init(|| Mutex::new(HashMap::new()))
}

pub fn get_stream(instance_id: &str) -> Option<Arc<VncHandle>> {
    registry().lock().unwrap().get(instance_id).cloned()
}

pub fn stop_stream(instance_id: &str) {
    if let Some(h) = registry().lock().unwrap().remove(instance_id) {
        h.stop();
    }
}

// ---- RFB wire helpers ----

fn read_exact(sock: &mut TcpStream, n: usize) -> std::io::Result<Vec<u8>> {
    let mut buf = vec![0u8; n];
    sock.read_exact(&mut buf)?;
    Ok(buf)
}

fn be_u16(b: &[u8]) -> u16 {
    u16::from_be_bytes([b[0], b[1]])
}
fn be_u32(b: &[u8]) -> u32 {
    u32::from_be_bytes([b[0], b[1], b[2], b[3]])
}

/// Perform the RFB 3.8 handshake against `addr` (`host:port`) and return
/// (socket, width, height).
fn handshake(addr: &str) -> Result<(TcpStream, u16, u16)> {
    let mut sock = TcpStream::connect_timeout(
        &addr
            .parse()
            .map_err(|_| Error::Other(format!("bad vnc addr {addr}")))?,
        Duration::from_secs(8),
    )
    .map_err(|e| Error::Other(format!("connect wayvnc {addr}: {e}")))?;
    sock.set_nodelay(true).ok();
    // A vsock-forwarded localhost port accepts instantly even when the guest
    // side is dead (the bridge connects lazily) — bound the handshake reads so
    // a dead candidate fails fast instead of hanging the stream start.
    sock.set_read_timeout(Some(Duration::from_secs(8))).ok();

    // 1. ProtocolVersion.
    let ver = read_exact(&mut sock, 12).map_err(io_err)?;
    if !ver.starts_with(b"RFB 003.") {
        return Err(Error::Other(format!(
            "not an RFB server (got {:?})",
            String::from_utf8_lossy(&ver)
        )));
    }
    sock.write_all(b"RFB 003.008\n").map_err(io_err)?;

    // 2. Security types (3.8): count, then that many u8 types.
    let count = read_exact(&mut sock, 1).map_err(io_err)?[0];
    if count == 0 {
        let len = be_u32(&read_exact(&mut sock, 4).map_err(io_err)?) as usize;
        let reason = read_exact(&mut sock, len).map_err(io_err)?;
        return Err(Error::Other(format!(
            "vnc server refused: {}",
            String::from_utf8_lossy(&reason)
        )));
    }
    let types = read_exact(&mut sock, count as usize).map_err(io_err)?;
    if !types.contains(&1) {
        return Err(Error::Other(
            "wayvnc requires auth — start it with --disable-auth for the embedded display".into(),
        ));
    }
    sock.write_all(&[1]).map_err(io_err)?; // security type None

    // 3. SecurityResult (u32; 0 = OK). 3.8 always sends it.
    let result = be_u32(&read_exact(&mut sock, 4).map_err(io_err)?);
    if result != 0 {
        let len = be_u32(&read_exact(&mut sock, 4).map_err(io_err)?) as usize;
        let reason = read_exact(&mut sock, len).map_err(io_err)?;
        return Err(Error::Other(format!(
            "vnc auth failed: {}",
            String::from_utf8_lossy(&reason)
        )));
    }

    // 4. ClientInit (shared = 1 so we don't disconnect other viewers).
    sock.write_all(&[1]).map_err(io_err)?;

    // 5. ServerInit: width, height, 16-byte pixel format, name.
    let head = read_exact(&mut sock, 24).map_err(io_err)?;
    let width = be_u16(&head[0..2]);
    let height = be_u16(&head[2..4]);
    let name_len = be_u32(&head[20..24]) as usize;
    let _ = read_exact(&mut sock, name_len).map_err(io_err)?;

    // 6. SetPixelFormat → 32bpp true-colour, pixel = (R<<16)|(G<<8)|B stored
    //    little-endian → bytes [B,G,R,x] in the framebuffer.
    let mut spf = [0u8; 20];
    spf[0] = 0; // SetPixelFormat
                // [1..4] padding
    spf[4] = 32; // bits-per-pixel
    spf[5] = 24; // depth
    spf[6] = 0; // big-endian-flag (0 = little-endian)
    spf[7] = 1; // true-colour-flag
    spf[8..10].copy_from_slice(&255u16.to_be_bytes()); // red-max
    spf[10..12].copy_from_slice(&255u16.to_be_bytes()); // green-max
    spf[12..14].copy_from_slice(&255u16.to_be_bytes()); // blue-max
    spf[14] = 16; // red-shift
    spf[15] = 8; // green-shift
    spf[16] = 0; // blue-shift
                 // [17..20] padding
    sock.write_all(&spf).map_err(io_err)?;

    // 7. SetEncodings → RAW(0) + DesktopSize pseudo(-223) so we learn resizes.
    let mut se = vec![2u8, 0]; // SetEncodings, padding
    let encs: [i32; 2] = [0, -223];
    se.extend_from_slice(&(encs.len() as u16).to_be_bytes());
    for e in encs {
        se.extend_from_slice(&e.to_be_bytes());
    }
    sock.write_all(&se).map_err(io_err)?;

    // Streaming reads block until the next frame — remove the handshake bound.
    sock.set_read_timeout(None).ok();
    Ok((sock, width, height))
}

/// FramebufferUpdateRequest (type 3).
fn request_update(sock: &mut TcpStream, incremental: bool, w: u16, h: u16) -> std::io::Result<()> {
    let mut req = [0u8; 10];
    req[0] = 3;
    req[1] = u8::from(incremental);
    // x=0, y=0
    req[6..8].copy_from_slice(&w.to_be_bytes());
    req[8..10].copy_from_slice(&h.to_be_bytes());
    sock.write_all(&req)?;
    sock.flush()
}

/// Start a VNC stream against the guest's wayvnc, trying `candidates`
/// (`host:port`) in order — the vsock-forwarded localhost endpoint first (no
/// macOS Local-Network permission involved), then the guest IP over TCP.
/// Spawns a reader thread that emits `VncEvent`s; returns a handle registered
/// under `instance_id`.
pub fn start_stream(
    instance_id: &str,
    candidates: &[String],
    on_event: impl Fn(VncEvent) + Send + Sync + 'static,
) -> Result<Arc<VncHandle>> {
    stop_stream(instance_id); // replace any previous session

    let mut attempt: Option<(TcpStream, u16, u16, &str)> = None;
    let mut last_err: Option<Error> = None;
    for addr in candidates {
        match handshake(addr) {
            Ok((s, w, h)) => {
                log::info!(target: "vnc", "{instance_id}: streaming via {addr}");
                attempt = Some((s, w, h, addr));
                break;
            }
            Err(e) => {
                log::warn!(target: "vnc", "{instance_id}: candidate {addr} failed: {e}");
                last_err = Some(e);
            }
        }
    }
    let (mut sock, mut width, mut height, addr) = attempt.ok_or_else(|| {
        last_err.unwrap_or_else(|| Error::Other("no VNC endpoint available".into()))
    })?;
    let input_clone = sock.try_clone().map_err(io_err)?;

    let shared = Arc::new(Shared {
        stop: AtomicBool::new(false),
        width: AtomicU64::new(width as u64),
        height: AtomicU64::new(height as u64),
        frames: AtomicU64::new(0),
        bytes: AtomicU64::new(0),
        started: Instant::now(),
    });
    let handle = Arc::new(VncHandle {
        instance_id: instance_id.to_string(),
        addr: addr.to_string(),
        input: Mutex::new(input_clone),
        shared: shared.clone(),
    });
    registry()
        .lock()
        .unwrap()
        .insert(instance_id.to_string(), handle.clone());

    let on_event = Arc::new(on_event);
    on_event(VncEvent::Session {
        width: width as u32,
        height: height as u32,
    });

    {
        let shared = shared.clone();
        let on_event = on_event.clone();
        std::thread::spawn(move || {
            // Full RGBA framebuffer (server pixels are BGRx; we convert on read).
            let mut fb: Vec<u8> = vec![0u8; width as usize * height as usize * 4];
            // Kick off with a full (non-incremental) request.
            if request_update(&mut sock, false, width, height).is_err() {
                finish(&shared, &on_event, "failed to request framebuffer");
                return;
            }
            let reason = loop {
                if shared.stop.load(Ordering::Relaxed) {
                    break "stopped".to_string();
                }
                match read_message(
                    &mut sock,
                    &mut fb,
                    &mut width,
                    &mut height,
                    &shared,
                    &on_event,
                ) {
                    Ok(true) => {
                        // A full frame was produced; request the next update.
                        if request_update(&mut sock, true, width, height).is_err() {
                            break "connection lost".to_string();
                        }
                    }
                    Ok(false) => {}
                    Err(e) => break friendly(&e),
                }
            };
            finish(&shared, &on_event, &reason);
        });
    }

    Ok(handle)
}

fn finish(shared: &Arc<Shared>, on_event: &Arc<impl Fn(VncEvent)>, reason: &str) {
    shared.stop.store(true, Ordering::Relaxed);
    on_event(VncEvent::Closed {
        reason: reason.to_string(),
    });
}

/// Read one server→client message. Returns Ok(true) when a full frame was
/// emitted (so the caller should request the next update).
fn read_message(
    sock: &mut TcpStream,
    fb: &mut Vec<u8>,
    width: &mut u16,
    height: &mut u16,
    shared: &Arc<Shared>,
    on_event: &Arc<impl Fn(VncEvent)>,
) -> std::io::Result<bool> {
    let msg_type = read_exact(sock, 1)?[0];
    match msg_type {
        0 => {
            // FramebufferUpdate: padding(1), num-rects(2).
            let head = read_exact(sock, 3)?;
            let num_rects = be_u16(&head[1..3]);
            let mut resized = false;
            for _ in 0..num_rects {
                let r = read_exact(sock, 12)?;
                let rx = be_u16(&r[0..2]);
                let ry = be_u16(&r[2..4]);
                let rw = be_u16(&r[4..6]);
                let rh = be_u16(&r[6..8]);
                let enc = be_u32(&r[8..12]) as i32;
                match enc {
                    0 => {
                        // RAW: rw*rh pixels, 4 bytes each (BGRx).
                        let data = read_exact(sock, rw as usize * rh as usize * 4)?;
                        apply_raw_rect(fb, *width, *height, rx, ry, rw, rh, &data);
                    }
                    -223 => {
                        // DesktopSize pseudo-encoding: the rect w/h is the new
                        // framebuffer size; no pixel data follows.
                        *width = rw;
                        *height = rh;
                        *fb = vec![0u8; rw as usize * rh as usize * 4];
                        shared.width.store(rw as u64, Ordering::Relaxed);
                        shared.height.store(rh as u64, Ordering::Relaxed);
                        resized = true;
                        on_event(VncEvent::Session {
                            width: rw as u32,
                            height: rh as u32,
                        });
                    }
                    other => {
                        // We only asked for RAW + DesktopSize; anything else
                        // means a desync we can't recover mid-stream.
                        return Err(std::io::Error::new(
                            std::io::ErrorKind::InvalidData,
                            format!("unexpected VNC encoding {other}"),
                        ));
                    }
                }
            }
            if resized {
                // Re-request a full frame at the new size before emitting.
                return Ok(true);
            }
            // Encode the whole framebuffer to JPEG and emit.
            if let Ok(jpeg) = encode_jpeg(fb, *width, *height) {
                shared.frames.fetch_add(1, Ordering::Relaxed);
                shared.bytes.fetch_add(jpeg.len() as u64, Ordering::Relaxed);
                on_event(VncEvent::Frame { jpeg });
            }
            Ok(true)
        }
        1 => {
            // SetColourMapEntries: first-colour(2), num-colours(2), 6*n bytes.
            let head = read_exact(sock, 5)?;
            let n = be_u16(&head[3..5]) as usize;
            let _ = read_exact(sock, n * 6)?;
            Ok(false)
        }
        2 => Ok(false), // Bell
        3 => {
            // ServerCutText: padding(3), length(4), text.
            let head = read_exact(sock, 7)?;
            let len = be_u32(&head[3..7]) as usize;
            let _ = read_exact(sock, len)?;
            Ok(false)
        }
        other => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("unknown VNC server message {other}"),
        )),
    }
}

/// Blit a RAW BGRx rect into the RGBA framebuffer at (rx,ry).
#[allow(clippy::too_many_arguments)]
fn apply_raw_rect(
    fb: &mut [u8],
    fb_w: u16,
    fb_h: u16,
    rx: u16,
    ry: u16,
    rw: u16,
    rh: u16,
    data: &[u8],
) {
    let fb_w = fb_w as usize;
    let fb_h = fb_h as usize;
    let (rx, ry, rw, rh) = (rx as usize, ry as usize, rw as usize, rh as usize);
    for row in 0..rh {
        let dy = ry + row;
        if dy >= fb_h {
            break;
        }
        for col in 0..rw {
            let dx = rx + col;
            if dx >= fb_w {
                continue;
            }
            let si = (row * rw + col) * 4;
            let di = (dy * fb_w + dx) * 4;
            // server BGRx → framebuffer RGBA
            fb[di] = data[si + 2]; // R
            fb[di + 1] = data[si + 1]; // G
            fb[di + 2] = data[si]; // B
            fb[di + 3] = 255; // A
        }
    }
}

/// Encode the RGBA framebuffer as a JPEG (drops alpha; UI is opaque).
fn encode_jpeg(fb: &[u8], width: u16, height: u16) -> Result<Vec<u8>> {
    use jpeg_encoder::{ColorType, Encoder};
    let mut out = Vec::new();
    let encoder = Encoder::new(&mut out, 80);
    encoder
        .encode(fb, width, height, ColorType::Rgba)
        .map_err(|e| Error::Other(format!("jpeg encode: {e}")))?;
    Ok(out)
}

fn friendly(e: &std::io::Error) -> String {
    if e.kind() == std::io::ErrorKind::UnexpectedEof {
        "the display stream ended (device disconnected)".into()
    } else {
        format!("vnc stream error: {e}")
    }
}

fn io_err(e: std::io::Error) -> Error {
    Error::Other(format!("vnc io error: {e}"))
}
