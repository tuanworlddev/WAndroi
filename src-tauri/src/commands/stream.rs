use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Manager};

use super::sdk::AppState;
use crate::core::error::{Error, Result};
use crate::core::sync_manager::{self, InputEvent};
use crate::core::vnc_video::{self, VncEvent, VncStats};

/// Channel packet framing (little-endian for JS DataView):
/// [0] type: 0=session, 3=closed, 4=jpeg frame (microVM/VNC) · [1] flags ·
/// [2..4] reserved · [4..12] pts µs (session: width u32 + height u32 payload).
fn packet(kind: u8, flags: u8, pts: u64, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(12 + payload.len());
    out.push(kind);
    out.push(flags);
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&pts.to_le_bytes());
    out.extend_from_slice(payload);
    out
}

/// Live-touch state for a microVM instance. The guest wayvnc pointer is a MOUSE
/// (no touch scroll), so microVM touch is injected as REAL touchscreen
/// MotionEvents via adb `input motionevent` — streamed live (down → move… → up)
/// rather than buffered, so drags scroll in real time and taps register
/// immediately. `down` tracks whether a gesture is in flight so out-of-order or
/// dropped events self-heal (an orphan MOVE synthesises a DOWN; a stale DOWN is
/// closed first). Held for the whole event to serialise the per-instance adb
/// calls, since the frontend fires touch events without awaiting.
#[derive(Default)]
struct TouchState {
    down: bool,
}

fn touch_lock(instance_id: &str) -> Arc<Mutex<TouchState>> {
    static LOCKS: OnceLock<Mutex<HashMap<String, Arc<Mutex<TouchState>>>>> = OnceLock::new();
    LOCKS
        .get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap()
        .entry(instance_id.to_string())
        .or_default()
        .clone()
}

/// Fan-out hub: several webview windows (a grid tile plus a floating pop-out)
/// can watch the same instance at once. The VNC→JPEG capture runs once per
/// instance; every packet is broadcast to all subscriber channels. Late
/// joiners replay the cached session + latest JPEG frame so they draw
/// immediately (frames only flow on change).
#[derive(Default)]
struct Hub {
    subs: Mutex<HashMap<u64, Channel<InvokeResponseBody>>>,
    /// Generation of the current underlying capture. Callbacks from an older
    /// (intentionally replaced) capture are dropped instead of broadcast, so
    /// a restart never surfaces its Closed packet to live subscribers.
    generation: AtomicU64,
    session: Mutex<Option<Vec<u8>>>,
    last_jpeg: Mutex<Option<Vec<u8>>>,
}

impl Hub {
    /// Broadcast to all subscribers, pruning any whose channel is dead (its
    /// webview was destroyed without a React unmount — e.g. a floating
    /// pop-out window closed by the user). Returns the live subscriber count
    /// so the capture callback can tear itself down when nobody is watching.
    fn broadcast(&self, bytes: Vec<u8>) -> usize {
        let mut subs = self.subs.lock().unwrap();
        subs.retain(|_, ch| ch.send(InvokeResponseBody::Raw(bytes.clone())).is_ok());
        subs.len()
    }
}

fn hub_of(instance_id: &str) -> Arc<Hub> {
    static HUBS: OnceLock<Mutex<HashMap<String, Arc<Hub>>>> = OnceLock::new();
    HUBS.get_or_init(|| Mutex::new(HashMap::new()))
        .lock()
        .unwrap()
        .entry(instance_id.to_string())
        .or_default()
        .clone()
}

static NEXT_SUB_ID: AtomicU64 = AtomicU64::new(1);

/// Returns a subscription id; pass it to `stop_screen_stream` so a stale
/// unmount can never detach a newer subscriber, and the capture itself is
/// only torn down when the last subscriber leaves.
#[tauri::command]
pub async fn start_screen_stream(
    app: AppHandle,
    instance_id: String,
    channel: Channel<InvokeResponseBody>,
    // Accepted for frontend compatibility; the VNC path has no low-power mode.
    #[allow(unused_variables)] low_power: Option<bool>,
) -> Result<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let hub = hub_of(&instance_id);
        let sub_id = NEXT_SUB_ID.fetch_add(1, Ordering::Relaxed);
        let scid = format!("sub-{sub_id}");

        // microVM (Waydroid) devices have no working H.264 encoder, so scrcpy
        // can't capture them. They stream via the in-guest wayvnc (RFB) instead,
        // re-encoded to JPEG frames (packet kind 4) for the frontend canvas.
        if state.engine_of(&instance_id)? == "microvm" {
            // Capture already live → replay the cached session + latest frame
            // (VNC frames only flow on change, so without the replay a joiner
            // would stare at a black canvas until the screen next changes).
            let live = vnc_video::get_stream(&instance_id)
                .map(|v| v.stats().running)
                .unwrap_or(false);
            if live {
                if let Some(s) = hub.session.lock().unwrap().clone() {
                    let _ = channel.send(InvokeResponseBody::Raw(s));
                }
                if let Some(j) = hub.last_jpeg.lock().unwrap().clone() {
                    let _ = channel.send(InvokeResponseBody::Raw(j));
                }
                hub.subs.lock().unwrap().insert(sub_id, channel);
                return Ok(scid);
            }

            let vm_ip = state.microvm_ip_of(&instance_id)?;
            // Prefer a vsock-forwarded localhost endpoint: connecting to the
            // guest IP needs the macOS Local-Network permission, which an
            // (ad-hoc re-signed) app bundle can silently lose — EHOSTUNREACH
            // "No route to host" while the guest is fine. vsock doesn't touch
            // the IP stack at all; the guest bridges vsock:5900 → wayvnc.
            let mut candidates = Vec::new();
            if let Ok(inst) = state.db.get_instance(&instance_id) {
                let ctl = crate::core::microvm::ctl_sock_path(&inst.avd_name);
                if ctl.exists() {
                    if let Ok(port) = crate::core::vsock_adb_proxy::pick_free_port() {
                        if let Ok(ep) =
                            crate::core::vsock_adb_proxy::start_forward(&ctl, port, 5900)
                        {
                            candidates.push(ep);
                        }
                    }
                }
            }
            candidates.push(format!("{vm_ip}:5900"));

            hub.subs.lock().unwrap().insert(sub_id, channel);
            let gen = hub.generation.fetch_add(1, Ordering::SeqCst) + 1;
            let hub_cb = hub.clone();
            let id_cb = instance_id.clone();
            let res = vnc_video::start_stream(&instance_id, &candidates, move |event| {
                if hub_cb.generation.load(Ordering::SeqCst) != gen {
                    return;
                }
                let mut closed = false;
                let message = match event {
                    VncEvent::Session { width, height } => {
                        let mut payload = Vec::with_capacity(8);
                        payload.extend_from_slice(&width.to_le_bytes());
                        payload.extend_from_slice(&height.to_le_bytes());
                        let bytes = packet(0, 0, 0, &payload);
                        *hub_cb.session.lock().unwrap() = Some(bytes.clone());
                        Some(bytes)
                    }
                    VncEvent::Frame { jpeg } => {
                        let bytes = packet(4, 0, 0, &jpeg);
                        *hub_cb.last_jpeg.lock().unwrap() = Some(bytes.clone());
                        Some(bytes)
                    }
                    VncEvent::Closed { reason } => {
                        log::info!(target: "vnc", "stream closed: {reason}");
                        closed = true;
                        Some(packet(3, 0, 0, reason.as_bytes()))
                    }
                };
                if let Some(bytes) = message {
                    // Every watcher gone (windows closed) → stop capturing.
                    if hub_cb.broadcast(bytes) == 0 && !closed {
                        vnc_video::stop_stream(&id_cb);
                    }
                }
            });
            if let Err(e) = res {
                hub.subs.lock().unwrap().remove(&sub_id);
                return Err(e);
            }
            return Ok(scid);
        }

        // WAndroid is microVM-only; there is no other capture path.
        Err(Error::Other(
            "only Lightweight (microVM) devices can be streamed".into(),
        ))
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub fn stop_screen_stream(instance_id: String, scid: Option<String>) {
    let hub = hub_of(&instance_id);
    let empty = {
        let mut subs = hub.subs.lock().unwrap();
        match scid
            .as_deref()
            .and_then(|s| s.strip_prefix("sub-"))
            .and_then(|n| n.parse::<u64>().ok())
        {
            Some(id) => {
                subs.remove(&id);
            }
            // No (or legacy) subscription id → detach everyone.
            None => subs.clear(),
        }
        subs.is_empty()
    };
    if !empty {
        return; // other windows still watching — keep the capture running
    }
    vnc_video::stop_stream(&instance_id);
}

#[tauri::command]
pub fn get_stream_status(instance_id: String) -> Option<VncStats> {
    vnc_video::get_stream(&instance_id).map(|v| v.stats())
}

// ---- Input: RFB (VNC) when streaming, adb otherwise ----

/// Mirror a master's input onto its sync-group slaves (no-op unless the
/// instance is an active master). Slave instance ids → adb serials via the DB.
fn route_sync(app: &AppHandle, instance_id: &str, event: &InputEvent) {
    let state = app.state::<AppState>();
    if let Err(e) = state.ensure_sync_groups_loaded() {
        log::warn!(target: "sync", "failed to load sync groups: {e}");
        return;
    }
    if !sync_manager::is_active_master(instance_id) {
        return;
    }
    sync_manager::route_input(instance_id, event, |sid| state.serial_of(sid).ok());
}

/// Send a touch/tap through the lowest-latency available path.
#[tauri::command]
pub async fn send_touch_event(
    app: AppHandle,
    instance_id: String,
    x: i32,
    y: i32,
    action: String, // "down" | "up" | "move" | "tap"
) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        // Mirror TAPS onto sync-group slaves (the GamePad key-mapping path — a
        // tap is one self-contained call, so no ordering hazard). Display
        // gestures are NOT mirrored per-event here: down/move/up land on this
        // thread pool in no guaranteed order, and an UP overtaking its DOWN
        // silently dropped the whole gesture (examples/sync_race_test.rs). The
        // display mirrors each finished gesture via send_sync_gesture instead.
        if action == "tap" {
            route_sync(
                &app,
                &instance_id,
                &InputEvent::TouchDown {
                    x: x as f64,
                    y: y as f64,
                    pressure: 1.0,
                },
            );
            route_sync(&app, &instance_id, &InputEvent::TouchUp { pointer_id: 0 });
        }
        // microVM: the guest wayvnc pointer is a MOUSE, and Waydroid does NOT
        // scroll on a mouse drag — it selects text or pulls the notification
        // shade. So inject REAL touchscreen MotionEvents via adb, streamed LIVE
        // (down → move… → up) so drags scroll/fling in real time and taps
        // register at the press point without being misread as swipes. The
        // per-instance lock serialises the adb calls and keeps down/move/up
        // ordered even though the frontend fires them without awaiting.
        if vnc_video::get_stream(&instance_id).is_some() {
            let state = app.state::<AppState>();
            let serial = state.serial_of(&instance_id)?;
            let adb = state.adb()?;
            let lock = touch_lock(&instance_id);
            let mut g = lock.lock().unwrap();
            return match action.as_str() {
                "down" => {
                    // Close any stale gesture first so a dropped "up" can't leave
                    // the touch stuck down.
                    if g.down {
                        let _ = adb.input_motionevent(&serial, "UP", x, y);
                    }
                    let r = adb.input_motionevent(&serial, "DOWN", x, y);
                    g.down = r.is_ok();
                    r
                }
                "move" => {
                    // Self-heal an orphan MOVE (e.g. a reordered/lost DOWN).
                    if !g.down && adb.input_motionevent(&serial, "DOWN", x, y).is_ok() {
                        g.down = true;
                    }
                    adb.input_motionevent(&serial, "MOVE", x, y)
                }
                "up" => {
                    if g.down {
                        g.down = false;
                        adb.input_motionevent(&serial, "UP", x, y)
                    } else {
                        Ok(())
                    }
                }
                _ => {
                    // "tap": a clean down + up at the same point.
                    if g.down {
                        let _ = adb.input_motionevent(&serial, "UP", x, y);
                        g.down = false;
                    }
                    adb.input_motionevent(&serial, "DOWN", x, y)
                        .and_then(|_| adb.input_motionevent(&serial, "UP", x, y))
                }
            };
        }
        // Fallback: adb input (no stream running).
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        state.adb()?.input_tap(&serial, x, y)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Mirror one COMPLETED display gesture (press point → release point +
/// duration) onto the master's sync slaves in a single call. The embedded
/// display calls this on pointer release; it replaces the per-event
/// down/move/up mirroring, whose thread-pool arrival order was not guaranteed
/// and intermittently dropped whole gestures.
#[tauri::command]
pub async fn send_sync_gesture(
    app: AppHandle,
    instance_id: String,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    duration_ms: u32,
) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        state.ensure_sync_groups_loaded()?;
        sync_manager::replay_gesture(&instance_id, x1, y1, x2, y2, duration_ms, |sid| {
            state.serial_of(sid).ok()
        });
        Ok(())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn send_swipe_event(
    app: AppHandle,
    instance_id: String,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    duration_ms: u32,
) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        if sync_manager::is_active_master(&instance_id) {
            let state = app.state::<AppState>();
            sync_manager::replay_swipe(&instance_id, x1, y1, x2, y2, duration_ms, |sid| {
                state.serial_of(sid).ok()
            });
        }
        // microVM: inject a REAL touch swipe via adb (the wayvnc mouse pointer
        // doesn't scroll). This is what makes web pages / lists scroll.
        if vnc_video::get_stream(&instance_id).is_some() {
            let state = app.state::<AppState>();
            let serial = state.serial_of(&instance_id)?;
            return state
                .adb()?
                .input_swipe(&serial, x1, y1, x2, y2, duration_ms.clamp(50, 1000));
        }
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        state
            .adb()?
            .input_swipe(&serial, x1, y1, x2, y2, duration_ms)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn send_key_event(
    app: AppHandle,
    instance_id: String,
    keycode: i32,
    down: bool,
) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        route_sync(
            &app,
            &instance_id,
            &InputEvent::KeyEvent {
                keycode: keycode.max(0) as u32,
                down,
            },
        );
        // microVM: map the Android keycode to an X keysym for wayvnc.
        if let Some(v) = vnc_video::get_stream(&instance_id) {
            return match android_keycode_to_keysym(keycode) {
                Some(ks) => v.send_key(ks, down),
                None => Ok(()),
            };
        }
        if down {
            return Ok(()); // adb has no down/up separation; act on release
        }
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        state
            .adb()?
            .shell(&serial, &format!("input keyevent {keycode}"))
            .map(|_| ())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub async fn send_text_input(app: AppHandle, instance_id: String, text: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        route_sync(
            &app,
            &instance_id,
            &InputEvent::TextInput { text: text.clone() },
        );
        // microVM: type each character as a keysym (Latin-1 maps 1:1).
        if let Some(v) = vnc_video::get_stream(&instance_id) {
            for ch in text.chars() {
                let ks = char_to_keysym(ch);
                v.send_key(ks, true)?;
                v.send_key(ks, false)?;
            }
            return Ok(());
        }
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        state.adb()?.input_text(&serial, &text)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Misc control actions for the embedded display toolbar.
#[tauri::command]
pub async fn send_device_control(
    app: AppHandle,
    instance_id: String,
    action: String,
) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        // microVM: BACK works as a VNC keysym (Waydroid maps Escape), but HOME
        // (Super_L) and recents have no reliable keysym mapping in Waydroid —
        // inject real Android keyevents over adb instead.
        if let Some(v) = vnc_video::get_stream(&instance_id) {
            if action == "back" {
                v.send_key(0xff1b, true)?; // Escape → Android BACK
                v.send_key(0xff1b, false)?;
                return Ok(());
            }
            let state = app.state::<AppState>();
            let serial = state.serial_of(&instance_id)?;
            let adb = state.adb()?;
            let cmd = match action.as_str() {
                "home" => "input keyevent 3",
                "app_switch" => "input keyevent 187",
                "notifications" => "cmd statusbar expand-notifications",
                "collapse" => "cmd statusbar collapse",
                _ => return Ok(()),
            };
            return adb.shell(&serial, cmd).map(|_| ());
        }
        // No active display stream: drive the toolbar action over adb directly.
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        let cmd = match action.as_str() {
            "back" => "input keyevent 4",
            "home" => "input keyevent 3",
            "app_switch" => "input keyevent 187",
            "notifications" => "cmd statusbar expand-notifications",
            "collapse" => "cmd statusbar collapse",
            other => return Err(Error::Other(format!("unknown control action {other}"))),
        };
        state.adb()?.shell(&serial, cmd).map(|_| ())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Current display rotation (0–3, i.e. 0°/90°/180°/270°) of a running device.
/// microVM (Waydroid) devices keep a fixed portrait framebuffer, so when a
/// game forces landscape the frontend needs the logical rotation to counter-
/// rotate the canvas; polled by the embedded display (~2 s).
#[tauri::command]
pub async fn get_device_rotation(app: AppHandle, instance_id: String) -> Result<u8> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        let adb = state.adb()?;
        // Preferred source is DisplayManager's mCurrentOrientation (verified
        // live on Waydroid/Android 13: 0→1→0 tracks user_rotation); the
        // fallbacks cover other Android releases. `|| true` keeps the exit
        // code 0 when nothing matches so adb.shell doesn't error.
        let out = adb.shell(
            &serial,
            "dumpsys display 2>/dev/null | grep -m1 -oE 'mCurrentOrientation=[0-3]' || \
             dumpsys window 2>/dev/null | grep -m1 -oE 'mDisplayRotation=ROTATION_(0|90|180|270)' || \
             dumpsys input 2>/dev/null | grep -m1 -oE 'SurfaceOrientation: [0-3]' || true",
        )?;
        let rot = match out
            .trim()
            .rsplit(['=', ' ', '_'])
            .next()
            .unwrap_or("0")
            .trim()
        {
            "1" | "90" => 1,
            "2" | "180" => 2,
            "3" | "270" => 3,
            _ => 0,
        };
        Ok(rot)
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

// ---- microVM (VNC) input mapping ----

/// Map a printable character to an X11 keysym. Latin-1 (0x20..0xff) maps 1:1;
/// other Unicode uses the `0x01000000 | codepoint` X keysym convention.
fn char_to_keysym(ch: char) -> u32 {
    match ch {
        '\n' | '\r' => 0xff0d, // Return
        '\t' => 0xff09,        // Tab
        c if (c as u32) <= 0xff => c as u32,
        c => 0x0100_0000 | (c as u32),
    }
}

/// Map the Android keycodes the frontend sends to X keysyms for wayvnc.
fn android_keycode_to_keysym(keycode: i32) -> Option<u32> {
    Some(match keycode {
        66 => 0xff0d,  // ENTER → Return
        67 => 0xff08,  // DEL → BackSpace
        112 => 0xffff, // FORWARD_DEL → Delete
        4 => 0xff1b,   // BACK → Escape
        61 => 0xff09,  // TAB
        62 => 0x0020,  // SPACE
        19 => 0xff52,  // DPAD_UP
        20 => 0xff54,  // DPAD_DOWN
        21 => 0xff51,  // DPAD_LEFT
        22 => 0xff53,  // DPAD_RIGHT
        _ => return None,
    })
}
