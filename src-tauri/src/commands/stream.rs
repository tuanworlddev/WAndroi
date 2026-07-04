use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::{AppHandle, Manager};

use super::sdk::AppState;
use crate::core::clipboard_sync;
use crate::core::error::{Error, Result};
use crate::core::scrcpy_control::{ControlMessage, ACTION_DOWN, ACTION_UP, POINTER_ID_FINGER};
use crate::core::scrcpy_video::{self, StreamEvent, StreamOptions, StreamStats};
use crate::core::sync_manager::{self, InputEvent};

/// Channel packet framing (little-endian for JS DataView):
/// [0] type: 0=session, 1=config, 2=frame · [1] flags: bit0=keyframe ·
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
    match scid {
        Some(scid) => scrcpy_video::stop_stream_if(&instance_id, &scid),
        None => scrcpy_video::stop_stream(&instance_id),
    }
}

#[tauri::command]
pub fn get_stream_status(instance_id: String) -> Option<StreamStats> {
    scrcpy_video::get_stream(&instance_id).map(|s| s.stats())
}

// ---- Input: scrcpy control when streaming, adb fallback otherwise ----

/// Mirror a master's input onto its sync-group slaves (no-op unless the
/// instance is an active master). Slave instance ids → adb serials via the DB.
fn route_sync(app: &AppHandle, instance_id: &str, event: &InputEvent) {
    if !sync_manager::is_active_master(instance_id) {
        return;
    }
    let state = app.state::<AppState>();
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
