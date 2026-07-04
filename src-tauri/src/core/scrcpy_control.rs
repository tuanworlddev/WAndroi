//! scrcpy v4.0 control protocol — binary encoders (client → server) and
//! device-message parsing (server → client). Layouts verified against the
//! v4.0 sources (see docs/research/scrcpy-integration.md). All big-endian.

use serde::Deserialize;

/// Android MotionEvent actions.
pub const ACTION_DOWN: u8 = 0;
pub const ACTION_UP: u8 = 1;
pub const ACTION_MOVE: u8 = 2;

/// scrcpy's POINTER_ID_GENERIC_FINGER: injected events are plain touches.
pub const POINTER_ID_FINGER: u64 = u64::MAX - 1; // -2 as two's complement

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "snake_case", tag = "kind")]
pub enum ControlMessage {
    InjectKeycode {
        action: u8, // 0 down, 1 up
        keycode: i32,
        repeat: i32,
        metastate: i32,
    },
    InjectText {
        text: String,
    },
    InjectTouch {
        action: u8,
        pointer_id: u64,
        x: i32,
        y: i32,
        screen_width: u16,
        screen_height: u16,
        /// 0.0..=1.0
        pressure: f32,
    },
    InjectScroll {
        x: i32,
        y: i32,
        screen_width: u16,
        screen_height: u16,
        /// -16.0..=16.0 (scrcpy fixed-point range)
        hscroll: f32,
        vscroll: f32,
    },
    BackOrScreenOn,
    ExpandNotificationPanel,
    CollapsePanels,
    GetClipboard,
    SetClipboard {
        sequence: u64,
        text: String,
        paste: bool,
    },
    SetDisplayPower {
        on: bool,
    },
    RotateDevice,
    StartApp {
        name: String,
    },
}

const TYPE_INJECT_KEYCODE: u8 = 0;
const TYPE_INJECT_TEXT: u8 = 1;
const TYPE_INJECT_TOUCH_EVENT: u8 = 2;
const TYPE_INJECT_SCROLL_EVENT: u8 = 3;
const TYPE_BACK_OR_SCREEN_ON: u8 = 4;
const TYPE_EXPAND_NOTIFICATION_PANEL: u8 = 5;
const TYPE_COLLAPSE_PANELS: u8 = 7;
const TYPE_GET_CLIPBOARD: u8 = 8;
const TYPE_SET_CLIPBOARD: u8 = 9;
const TYPE_SET_DISPLAY_POWER: u8 = 10;
const TYPE_ROTATE_DEVICE: u8 = 11;
const TYPE_START_APP: u8 = 16;

/// f32 0..1 → u16 fixed-point (scrcpy Binary.floatToU16FixedPoint).
fn f32_to_u16_fp(value: f32) -> u16 {
    let v = value.clamp(0.0, 1.0);
    if v == 1.0 {
        0xFFFF
    } else {
        (v * 65536.0) as u16
    }
}

/// f32 -1..1 → i16 fixed-point (scrcpy Binary.floatToI16FixedPoint).
fn f32_to_i16_fp(value: f32) -> i16 {
    let v = value.clamp(-1.0, 1.0);
    if v == 1.0 {
        0x7FFF
    } else {
        (v * 32768.0) as i16
    }
}

impl ControlMessage {
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(32);
        match self {
            ControlMessage::InjectKeycode {
                action,
                keycode,
                repeat,
                metastate,
            } => {
                out.push(TYPE_INJECT_KEYCODE);
                out.push(*action);
                out.extend_from_slice(&keycode.to_be_bytes());
                out.extend_from_slice(&repeat.to_be_bytes());
                out.extend_from_slice(&metastate.to_be_bytes());
            }
            ControlMessage::InjectText { text } => {
                out.push(TYPE_INJECT_TEXT);
                let bytes = truncate_utf8(text, 300);
                out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                out.extend_from_slice(bytes);
            }
            ControlMessage::InjectTouch {
                action,
                pointer_id,
                x,
                y,
                screen_width,
                screen_height,
                pressure,
            } => {
                out.push(TYPE_INJECT_TOUCH_EVENT);
                out.push(*action);
                out.extend_from_slice(&pointer_id.to_be_bytes());
                out.extend_from_slice(&x.to_be_bytes());
                out.extend_from_slice(&y.to_be_bytes());
                out.extend_from_slice(&screen_width.to_be_bytes());
                out.extend_from_slice(&screen_height.to_be_bytes());
                out.extend_from_slice(&f32_to_u16_fp(*pressure).to_be_bytes());
                // action_button + buttons: 0 for finger touches
                out.extend_from_slice(&0i32.to_be_bytes());
                out.extend_from_slice(&0i32.to_be_bytes());
            }
            ControlMessage::InjectScroll {
                x,
                y,
                screen_width,
                screen_height,
                hscroll,
                vscroll,
            } => {
                out.push(TYPE_INJECT_SCROLL_EVENT);
                out.extend_from_slice(&x.to_be_bytes());
                out.extend_from_slice(&y.to_be_bytes());
                out.extend_from_slice(&screen_width.to_be_bytes());
                out.extend_from_slice(&screen_height.to_be_bytes());
                // Server multiplies by 16: encode value/16 as fixed-point.
                out.extend_from_slice(&f32_to_i16_fp(hscroll / 16.0).to_be_bytes());
                out.extend_from_slice(&f32_to_i16_fp(vscroll / 16.0).to_be_bytes());
                out.extend_from_slice(&0i32.to_be_bytes());
            }
            ControlMessage::BackOrScreenOn => {
                out.push(TYPE_BACK_OR_SCREEN_ON);
                out.push(ACTION_DOWN); // press (server injects down+up for BACK)
            }
            ControlMessage::ExpandNotificationPanel => out.push(TYPE_EXPAND_NOTIFICATION_PANEL),
            ControlMessage::CollapsePanels => out.push(TYPE_COLLAPSE_PANELS),
            ControlMessage::GetClipboard => {
                out.push(TYPE_GET_CLIPBOARD);
                out.push(0); // COPY_KEY_NONE
            }
            ControlMessage::SetClipboard {
                sequence,
                text,
                paste,
            } => {
                out.push(TYPE_SET_CLIPBOARD);
                out.extend_from_slice(&sequence.to_be_bytes());
                out.push(u8::from(*paste));
                let bytes = truncate_utf8(text, (1 << 18) - 14);
                out.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
                out.extend_from_slice(bytes);
            }
            ControlMessage::SetDisplayPower { on } => {
                out.push(TYPE_SET_DISPLAY_POWER);
                out.push(u8::from(*on));
            }
            ControlMessage::RotateDevice => out.push(TYPE_ROTATE_DEVICE),
            ControlMessage::StartApp { name } => {
                out.push(TYPE_START_APP);
                let bytes = truncate_utf8(name, 255);
                out.push(bytes.len() as u8);
                out.extend_from_slice(bytes);
            }
        }
        out
    }
}

/// Truncate at a UTF-8 boundary (mirrors scrcpy's StringUtils behaviour).
fn truncate_utf8(s: &str, max: usize) -> &[u8] {
    let bytes = s.as_bytes();
    if bytes.len() <= max {
        return bytes;
    }
    let mut end = max;
    while end > 0 && (bytes[end] & 0xC0) == 0x80 {
        end -= 1;
    }
    &bytes[..end]
}

/// Messages sent by the device on the control socket.
#[derive(Debug, Clone, PartialEq)]
pub enum DeviceMessage {
    Clipboard { text: String },
    AckClipboard { sequence: u64 },
    UhidOutput,
}

/// Blocking read of one device message from the control socket.
pub fn read_device_message(reader: &mut impl std::io::Read) -> std::io::Result<DeviceMessage> {
    let mut type_buf = [0u8; 1];
    reader.read_exact(&mut type_buf)?;
    match type_buf[0] {
        0 => {
            let mut len_buf = [0u8; 4];
            reader.read_exact(&mut len_buf)?;
            let len = u32::from_be_bytes(len_buf) as usize;
            if len > (1 << 18) {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "clipboard message too large",
                ));
            }
            let mut data = vec![0u8; len];
            reader.read_exact(&mut data)?;
            Ok(DeviceMessage::Clipboard {
                text: String::from_utf8_lossy(&data).into_owned(),
            })
        }
        1 => {
            let mut seq_buf = [0u8; 8];
            reader.read_exact(&mut seq_buf)?;
            Ok(DeviceMessage::AckClipboard {
                sequence: u64::from_be_bytes(seq_buf),
            })
        }
        2 => {
            // UHID output: id u16 + len u16 + data — read and discard.
            let mut hdr = [0u8; 4];
            reader.read_exact(&mut hdr)?;
            let len = u16::from_be_bytes([hdr[2], hdr[3]]) as usize;
            let mut data = vec![0u8; len];
            reader.read_exact(&mut data)?;
            Ok(DeviceMessage::UhidOutput)
        }
        other => Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!("unknown device message type {other}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keycode_layout() {
        let msg = ControlMessage::InjectKeycode {
            action: 0,
            keycode: 66, // KEYCODE_ENTER
            repeat: 0,
            metastate: 0,
        };
        let b = msg.encode();
        assert_eq!(b.len(), 14);
        assert_eq!(b[0], 0); // type
        assert_eq!(b[1], 0); // action down
        assert_eq!(&b[2..6], &66i32.to_be_bytes());
    }

    #[test]
    fn touch_layout_is_32_bytes() {
        let msg = ControlMessage::InjectTouch {
            action: ACTION_DOWN,
            pointer_id: POINTER_ID_FINGER,
            x: 540,
            y: 960,
            screen_width: 1080,
            screen_height: 1920,
            pressure: 1.0,
        };
        let b = msg.encode();
        assert_eq!(b.len(), 32);
        assert_eq!(b[0], 2);
        assert_eq!(b[1], 0);
        assert_eq!(&b[2..10], &(u64::MAX - 1).to_be_bytes());
        assert_eq!(&b[10..14], &540i32.to_be_bytes());
        assert_eq!(&b[14..18], &960i32.to_be_bytes());
        assert_eq!(&b[18..20], &1080u16.to_be_bytes());
        assert_eq!(&b[20..22], &1920u16.to_be_bytes());
        assert_eq!(&b[22..24], &0xFFFFu16.to_be_bytes()); // pressure 1.0
        assert_eq!(&b[24..32], &[0; 8]); // action_button + buttons
    }

    #[test]
    fn set_clipboard_layout() {
        let msg = ControlMessage::SetClipboard {
            sequence: 42,
            text: "hi".into(),
            paste: false,
        };
        let b = msg.encode();
        assert_eq!(b[0], 9);
        assert_eq!(&b[1..9], &42u64.to_be_bytes());
        assert_eq!(b[9], 0);
        assert_eq!(&b[10..14], &2u32.to_be_bytes());
        assert_eq!(&b[14..], b"hi");
    }

    #[test]
    fn text_truncates_at_utf8_boundary() {
        let text = "é".repeat(200); // 400 bytes
        let msg = ControlMessage::InjectText { text };
        let b = msg.encode();
        let len = u32::from_be_bytes([b[1], b[2], b[3], b[4]]) as usize;
        assert!(len <= 300);
        assert!(std::str::from_utf8(&b[5..5 + len]).is_ok());
    }

    #[test]
    fn parses_device_clipboard_message() {
        let mut data: Vec<u8> = vec![0]; // TYPE_CLIPBOARD
        data.extend_from_slice(&5u32.to_be_bytes());
        data.extend_from_slice(b"hello");
        let msg = read_device_message(&mut data.as_slice()).unwrap();
        assert_eq!(
            msg,
            DeviceMessage::Clipboard {
                text: "hello".into()
            }
        );

        let mut ack: Vec<u8> = vec![1];
        ack.extend_from_slice(&7u64.to_be_bytes());
        assert_eq!(
            read_device_message(&mut ack.as_slice()).unwrap(),
            DeviceMessage::AckClipboard { sequence: 7 }
        );
    }

    #[test]
    fn scroll_fixed_point() {
        let msg = ControlMessage::InjectScroll {
            x: 0,
            y: 0,
            screen_width: 1080,
            screen_height: 1920,
            hscroll: 0.0,
            vscroll: -16.0,
        };
        let b = msg.encode();
        assert_eq!(b.len(), 21);
        // vscroll -16 → encoded as -1.0 fixed point = i16::MIN
        assert_eq!(&b[15..17], &i16::MIN.to_be_bytes());
    }
}
