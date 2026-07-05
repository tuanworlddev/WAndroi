use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Manager};

use super::sdk::AppState;
use crate::core::clipboard_sync;
use crate::core::error::{Error, Result};
use crate::core::scrcpy_control::{ControlMessage, ACTION_DOWN, ACTION_UP, POINTER_ID_FINGER};
use crate::core::scrcpy_video::{self, StreamEvent, StreamOptions, StreamStats};
use crate::core::sync_manager::{self, InputEvent};
use crate::core::vnc_video::{self, VncEvent};

/// Channel packet framing (little-endian for JS DataView):
/// [0] type: 0=session, 1=config, 2=frame (H.264), 3=closed, 4=jpeg frame
/// (microVM/VNC) · [1] flags: bit0=keyframe · [2..4] reserved · [4..12] pts µs
/// (session: width u32 + height u32 payload).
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

/// Global clipboard-sync switch, mirrored from settings.
fn clipboard_enabled() -> &'static Arc<AtomicBool> {
    static FLAG: OnceLock<Arc<AtomicBool>> = OnceLock::new();
    FLAG.get_or_init(|| Arc::new(AtomicBool::new(true)))
}

pub fn set_clipboard_sync_enabled(enabled: bool) {
    clipboard_enabled().store(enabled, Ordering::Relaxed);
}

/// Returns the session id (scid); pass it to `stop_screen_stream` so a stale
/// stop cannot kill a newer session for the same instance.
#[tauri::command]
pub async fn start_screen_stream(
    app: AppHandle,
    instance_id: String,
    channel: Channel<InvokeResponseBody>,
    low_power: Option<bool>,
) -> Result<String> {
    tauri::async_runtime::spawn_blocking(move || {
        let state = app.state::<AppState>();

        // microVM (Waydroid) devices have no working H.264 encoder, so scrcpy
        // can't capture them. They stream via the in-guest wayvnc (RFB) instead,
        // re-encoded to JPEG frames (packet kind 4) for the frontend canvas.
        if state.engine_of(&instance_id)? == "microvm" {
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
            let handle = vnc_video::start_stream(&instance_id, &candidates, move |event| {
                let message = match event {
                    VncEvent::Session { width, height } => {
                        let mut payload = Vec::with_capacity(8);
                        payload.extend_from_slice(&width.to_le_bytes());
                        payload.extend_from_slice(&height.to_le_bytes());
                        Some(packet(0, 0, 0, &payload))
                    }
                    VncEvent::Frame { jpeg } => Some(packet(4, 0, 0, &jpeg)),
                    VncEvent::Closed { reason } => {
                        log::info!(target: "vnc", "stream closed: {reason}");
                        Some(packet(3, 0, 0, reason.as_bytes()))
                    }
                };
                if let Some(bytes) = message {
                    let _ = channel.send(InvokeResponseBody::Raw(bytes));
                }
            })?;
            return Ok(format!("vnc:{}", handle.instance_id));
        }

        let serial = state.serial_of(&instance_id)?;

        // Mirror the settings toggle into the sync flag + start the monitor.
        let enabled = state
            .db
            .get_settings()?
            .get("clipboard_sync")
            .map(|v| v != "false")
            .unwrap_or(true);
        set_clipboard_sync_enabled(enabled);
        clipboard_sync::ensure_monitor(clipboard_enabled().clone());

        // Grid tiles are small and many; a lighter encode (720p/30 fps/4 Mbps)
        // cuts the per-emulator H.264 encode load, which is a major cause of
        // guest ANRs ("Launcher isn't responding") when several instances
        // stream at once. Solo view uses full quality.
        let options = if low_power.unwrap_or(false) {
            StreamOptions {
                max_size: 720,
                bit_rate: 4_000_000,
                max_fps: 30,
            }
        } else {
            StreamOptions::default()
        };

        let handle = scrcpy_video::start_stream(&instance_id, &serial, &options, move |event| {
            let message = match event {
                StreamEvent::Session { width, height } => {
                    let mut payload = Vec::with_capacity(8);
                    payload.extend_from_slice(&width.to_le_bytes());
                    payload.extend_from_slice(&height.to_le_bytes());
                    Some(packet(0, 0, 0, &payload))
                }
                StreamEvent::Config { data } => Some(packet(1, 0, 0, &data)),
                StreamEvent::Frame {
                    pts_us,
                    keyframe,
                    data,
                } => Some(packet(2, u8::from(keyframe), pts_us, &data)),
                StreamEvent::DeviceClipboard { text } => {
                    if clipboard_enabled().load(Ordering::Relaxed) {
                        clipboard_sync::on_device_clipboard(&text);
                    }
                    None
                }
                StreamEvent::Closed { reason } => {
                    log::info!(target: "scrcpy", "stream closed: {reason}");
                    Some(packet(3, 0, 0, reason.as_bytes()))
                }
            };
            if let Some(bytes) = message {
                let _ = channel.send(InvokeResponseBody::Raw(bytes));
            }
        })?;
        Ok(handle.scid().to_string())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

#[tauri::command]
pub fn stop_screen_stream(instance_id: String, scid: Option<String>) {
    // microVM streams are VNC-backed; a scid of "vnc:<id>" (or any active VNC
    // stream for this instance) routes to the VNC registry.
    if vnc_video::get_stream(&instance_id).is_some() {
        vnc_video::stop_stream(&instance_id);
        return;
    }
    match scid {
        Some(scid) => scrcpy_video::stop_stream_if(&instance_id, &scid),
        None => scrcpy_video::stop_stream(&instance_id),
    }
}

#[tauri::command]
pub fn get_stream_status(instance_id: String) -> Option<StreamStats> {
    if let Some(v) = vnc_video::get_stream(&instance_id) {
        let s = v.stats();
        return Some(StreamStats {
            running: s.running,
            width: s.width,
            height: s.height,
            frames: s.frames,
            bytes: s.bytes,
            fps: s.fps,
            keyframes: 0,
        });
    }
    scrcpy_video::get_stream(&instance_id).map(|s| s.stats())
}

// ---- Input: scrcpy control when streaming, adb fallback otherwise ----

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
        // Mirror onto sync-group slaves (before the local send).
        match action.as_str() {
            "down" => route_sync(
                &app,
                &instance_id,
                &InputEvent::TouchDown {
                    x: x as f64,
                    y: y as f64,
                    pressure: 1.0,
                },
            ),
            "move" => route_sync(
                &app,
                &instance_id,
                &InputEvent::TouchMove {
                    x: x as f64,
                    y: y as f64,
                    pressure: 1.0,
                },
            ),
            "up" => route_sync(&app, &instance_id, &InputEvent::TouchUp { pointer_id: 0 }),
            _ => {
                // "tap": a down + up at the same spot.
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
        if let Some(stream) = scrcpy_video::get_stream(&instance_id) {
            let (w, h) = stream.video_size();
            if w > 0 {
                let touch = |act: u8, pressure: f32| {
                    stream.send_control(&ControlMessage::InjectTouch {
                        action: act,
                        pointer_id: POINTER_ID_FINGER,
                        x,
                        y,
                        screen_width: w,
                        screen_height: h,
                        pressure,
                    })
                };
                return match action.as_str() {
                    "down" => touch(ACTION_DOWN, 1.0),
                    "up" => touch(ACTION_UP, 0.0),
                    "move" => touch(2, 1.0),
                    _ => touch(ACTION_DOWN, 1.0).and_then(|_| touch(ACTION_UP, 0.0)),
                };
            }
        }
        // Fallback: adb input (no stream running).
        let state = app.state::<AppState>();
        let serial = state.serial_of(&instance_id)?;
        state.adb()?.input_tap(&serial, x, y)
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
        if let Some(stream) = scrcpy_video::get_stream(&instance_id) {
            let (w, h) = stream.video_size();
            if w > 0 {
                // Emulate a swipe as down + interpolated moves + up.
                let steps = (duration_ms / 15).clamp(3, 40);
                let send = |action: u8, x: i32, y: i32, p: f32| {
                    stream.send_control(&ControlMessage::InjectTouch {
                        action,
                        pointer_id: POINTER_ID_FINGER,
                        x,
                        y,
                        screen_width: w,
                        screen_height: h,
                        pressure: p,
                    })
                };
                send(ACTION_DOWN, x1, y1, 1.0)?;
                for i in 1..=steps {
                    let t = i as f32 / steps as f32;
                    let x = x1 + ((x2 - x1) as f32 * t) as i32;
                    let y = y1 + ((y2 - y1) as f32 * t) as i32;
                    send(2, x, y, 1.0)?;
                    std::thread::sleep(std::time::Duration::from_millis(
                        (duration_ms / steps).max(1) as u64,
                    ));
                }
                return send(ACTION_UP, x2, y2, 0.0);
            }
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
        if let Some(stream) = scrcpy_video::get_stream(&instance_id) {
            return stream.send_control(&ControlMessage::InjectKeycode {
                action: if down { 0 } else { 1 },
                keycode,
                repeat: 0,
                metastate: 0,
            });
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
        if let Some(stream) = scrcpy_video::get_stream(&instance_id) {
            return stream.send_control(&ControlMessage::InjectText { text });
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
pub async fn send_device_control(instance_id: String, action: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        // microVM: map toolbar actions to keysyms where sensible; Waydroid's
        // full-ui also shows the on-screen nav bar for the rest.
        if let Some(v) = vnc_video::get_stream(&instance_id) {
            let ks = match action.as_str() {
                "back" => Some(0xff1b), // Escape → Android BACK (Waydroid maps it)
                "home" => Some(0xffeb), // Super_L → HOME (best effort)
                "app_switch" => None,   // use on-screen recents
                _ => None,
            };
            if let Some(ks) = ks {
                v.send_key(ks, true)?;
                v.send_key(ks, false)?;
            }
            return Ok(());
        }
        let stream = scrcpy_video::get_stream(&instance_id)
            .ok_or_else(|| Error::Other("no active stream".into()))?;
        let msg = match action.as_str() {
            "back" => ControlMessage::BackOrScreenOn,
            "home" => ControlMessage::InjectKeycode {
                action: 0,
                keycode: 3, // KEYCODE_HOME
                repeat: 0,
                metastate: 0,
            },
            "app_switch" => ControlMessage::InjectKeycode {
                action: 0,
                keycode: 187,
                repeat: 0,
                metastate: 0,
            },
            "notifications" => ControlMessage::ExpandNotificationPanel,
            "collapse" => ControlMessage::CollapsePanels,
            "rotate" => ControlMessage::RotateDevice,
            "screen_off" => ControlMessage::SetDisplayPower { on: false },
            "screen_on" => ControlMessage::SetDisplayPower { on: true },
            other => return Err(Error::Other(format!("unknown control action {other}"))),
        };
        stream.send_control(&msg)?;
        // Key down needs a matching up for HOME / APP_SWITCH.
        if matches!(action.as_str(), "home" | "app_switch") {
            let keycode = if action == "home" { 3 } else { 187 };
            stream.send_control(&ControlMessage::InjectKeycode {
                action: 1,
                keycode,
                repeat: 0,
                metastate: 0,
            })?;
        }
        Ok(())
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
