# scrcpy Integration — Research & Design (V1.1)

Pinned version: **scrcpy v4.0** (server binary `scrcpy-server-v4.0`, 732 KB,
Apache-2.0 — license-compatible, attribution kept in
`src-tauri/resources/scrcpy/`). All protocol facts below were extracted from
the v4.0 source (`ControlMessageReader.java`, `DeviceMessage*.java`,
`Streamer.java`, `DesktopConnection.java`, `server.c`) — not from memory.

## How scrcpy works

1. Client pushes `scrcpy-server` (a jar) to `/data/local/tmp/scrcpy-server.jar`.
2. Client runs it via the app_process trick:
   `adb shell CLASSPATH=/data/local/tmp/scrcpy-server.jar app_process / com.genymobile.scrcpy.Server 4.0 <key=value args>`
   The version argument **must equal** the server build version ("4.0").
3. With `tunnel_forward=true`, the server listens on the abstract socket
   `localabstract:scrcpy_<scid>` (scid = 8 hex chars we choose). The client
   runs `adb forward tcp:<port> localabstract:scrcpy_<scid>` and connects one
   TCP socket per enabled stream, in order: **video, (audio,) control**.
   We disable audio → exactly two connects.
4. Handshake (all big-endian):
   - First accepted socket receives a **dummy byte** `0x00` (send_dummy_byte).
   - First socket then receives **64 bytes of device name** (UTF-8, NUL-padded).
   - Video socket: **u32 codec id** (`"h264"` = 0x68323634).
   - Then 12-byte blocks:
     - **Session meta** (top bit of byte 0 set): `flags:u32` (bit31=1,
       bit0=client-resize), `width:u32`, `height:u32`. Sent at start and on
       every resolution change — this is where the display size comes from
       (v4.0 moved it out of the codec header).
     - **Frame meta** (top bit clear): `pts_flags:u64` (bit62=config packet,
       bit61=keyframe, else PTS µs), `size:u32`, followed by `size` bytes of
       H.264 **Annex B** NAL units. Config packets carry SPS/PPS.
5. Control socket: binary messages both directions (layouts below).

Works against emulators exactly like physical devices; no ADB auth issues —
the emulator's adbd already trusts the host key (our internal adb),
and `app_process` needs no root.

## What we bundle

`src-tauri/resources/scrcpy/scrcpy-server` (committed, 732 KB, Apache-2.0)

- `LICENSE-scrcpy`. Resolved at runtime like the SDK bundle
  (`paths::scrcpy_server_path()`), pushed to the device on stream start.

## Decoding & rendering decision

Options considered:

| Approach                                 | Pros                                                                                                                                                                                                        | Cons                                                                                                                              |
| ---------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| VideoToolbox from Rust (objc2/coremedia) | native control                                                                                                                                                                                              | large unsafe FFI surface, no maintained crate, must ship RGBA to webview (1080p60 RGBA ≈ 475 MB/s → needs mmap + custom protocol) |
| libmpv window overlay                    | battle-tested player                                                                                                                                                                                        | native window layering fights the webview, heavy dependency, input routing hacks                                                  |
| **WebCodecs in the WKWebView (chosen)**  | hardware decode (WebKit uses VideoToolbox internally), zero unsafe code, frames never leave the GPU (`VideoFrame` → canvas), only the **compressed** stream crosses IPC (~1 MB/s at 8 Mbps vs 475 MB/s raw) | requires Safari 16.4+ WebKit (macOS 13.3+; our target is Apple Silicon ≥ macOS 13)                                                |

Transport: **Tauri 2 `ipc::Channel`** with `InvokeResponseBody::Raw` — binary
frames as ArrayBuffers, no base64. Each message = our own 16-byte header
(type, flags, pts) + Annex B payload. Frontend feeds
`EncodedVideoChunk`s to a `VideoDecoder`
(`optimizeForLatency: true, hardwareAcceleration: "prefer-hardware"`),
prepending the cached SPS/PPS config bytes to the next keyframe (Annex B
without `description` is valid per the WebCodecs spec). Codec string
(`avc1.PPCCLL`) is derived from the SPS bytes.

Expected performance: H.264 1080p60 hardware decode on Apple Silicon is
single-digit ms; scrcpy encodes with low-latency flags; ADB localabstract
tunnel adds <1 ms on-device. Measured numbers are recorded by the
`smoke_stream` example and in known-limitations.

## Control protocol (client → server, big-endian)

| Type  | Name                                                                | Layout after the type byte                                                                                                      |
| ----- | ------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------- |
| 0     | INJECT_KEYCODE                                                      | action:u8, keycode:i32, repeat:i32, metastate:i32                                                                               |
| 1     | INJECT_TEXT                                                         | len:u32, utf8 (≤300)                                                                                                            |
| 2     | INJECT_TOUCH_EVENT                                                  | action:u8, pointer_id:u64, x:i32, y:i32, screen_w:u16, screen_h:u16, pressure:u16 (fixed-point), action_button:i32, buttons:i32 |
| 3     | INJECT_SCROLL_EVENT                                                 | x:i32, y:i32, screen_w:u16, screen_h:u16, hscroll:i16 (fp), vscroll:i16 (fp), buttons:i32                                       |
| 4     | BACK_OR_SCREEN_ON                                                   | action:u8                                                                                                                       |
| 5/6/7 | EXPAND_NOTIFICATION_PANEL / EXPAND_SETTINGS_PANEL / COLLAPSE_PANELS | (empty)                                                                                                                         |
| 8     | GET_CLIPBOARD                                                       | copy_key:u8                                                                                                                     |
| 9     | SET_CLIPBOARD                                                       | sequence:u64, paste:u8, len:u32, utf8                                                                                           |
| 10    | SET_DISPLAY_POWER                                                   | on:u8                                                                                                                           |
| 11    | ROTATE_DEVICE                                                       | (empty)                                                                                                                         |
| 16    | START_APP                                                           | len:u8, name                                                                                                                    |
| 21    | RESIZE_DISPLAY                                                      | width:u16, height:u16                                                                                                           |

Touch positions embed the **video size** (screen_w/h from the latest session
meta); the server rejects events whose size doesn't match the current
capture size, so we must track session metas.

Device → client messages: `0 CLIPBOARD` (len:u32 + utf8 — sent whenever the
Android clipboard changes; this is our Android→macOS sync), `1 ACK_CLIPBOARD`
(sequence:u64), `2 UHID_OUTPUT`.

Pointer id: we use `-2` (POINTER_ID_GENERIC_FINGER) so injected events are
plain touches; actions are AMOTION: DOWN=0, UP=1, MOVE=2.

## Server launch line used by WAndroid

```
adb -s <serial> shell CLASSPATH=/data/local/tmp/scrcpy-server.jar \
  app_process / com.genymobile.scrcpy.Server 4.0 \
  scid=<8hex> log_level=info audio=false \
  video_bit_rate=8000000 max_size=<0|1920> max_fps=60 tunnel_forward=true
```

(`video=true`, `control=true`, `send_device_meta/frame_meta/codec_meta/dummy_byte=true`
are server defaults.) Cleanup: the server exits when its sockets close; we
also `kill` the app_process pid as belt-and-braces on stop.

## Input-latency plan

`send_touch_event` / `send_key_event` / `send_text_input` Tauri commands route
to the control socket when a stream is active and **fall back to
`adb shell input`** otherwise, so key-mapping profiles keep working with the
emulator window even without the embedded display.
