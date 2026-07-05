# Embedded Display on macOS — Research (Phase 12, no code)

Question: can WAndroid v2 show the Android screen _inside_ the WAndroid window
instead of the emulator's own window?

## Option A — Re-parent the emulator's native window: NOT VIABLE

macOS has no public API to adopt another process's window. `CGWindow` APIs can
_capture_ pixels but not embed live windows; accessibility APIs can move/resize
another app's windows but not re-parent them. The private `CGSWindow` API family
is unstable and App-Store-hostile. Verdict: dead end (matches spec expectation).

## Option B — scrcpy-style streaming: VIABLE, recommended for v2

scrcpy (Genymobile) streams a device/emulator screen with a server component
pushed via adb (`scrcpy-server.jar`) that captures the display, H.264/H.265-encodes
it with MediaCodec, and streams over an adb-forwarded localsocket. Input events
are sent back over the same socket (low latency because they use the Android
`InputManager` directly, not `adb shell input`).

- Works against the official emulator (`scrcpy -s emulator-5554`).
- Latency: commonly reported 35–70 ms end-to-end for local devices/emulators
  (verify locally in v2 with `scrcpy --no-window --record` benchmarks; not
  measured in this phase because scrcpy is not installed on the test machine).
- Input via scrcpy protocol is far better than the `adb shell input` path used
  by the v1 Game UX module (~100–300 ms).

### Integration paths into Tauri

1. **Sidecar scrcpy window (minimal work).** Bundle scrcpy as a Tauri sidecar
   binary; keep its own window. Not embedded, but instant win: hardware-decoded
   view + fast input. Downsides: extra window, bundling ~40 MB of deps (ffmpeg/SDL).
2. **Decode in Rust, render in WAndroid (recommended).** Speak the scrcpy server
   protocol from Rust: push `scrcpy-server.jar` (`adb push` + `app_process`
   invocation), read the H.264 stream, decode with VideoToolbox
   (`objc2`-based bindings or ffmpeg), paint into the Tauri window via wgpu/Metal
   layer, or feed frames to a `<canvas>` via shared memory. Rust crates that
   already speak the protocol/decode: `scrcpy-client` (crates.io, protocol
   client), `adb_client` (pure-Rust adb incl. framebuffer), ffmpeg-the-third /
   VideoToolbox for decode. All need vetting for scrcpy protocol-version drift
   (the server jar must match the protocol the client speaks — pin one scrcpy
   release).
3. **WebCodecs in the WebView.** Forward the H.264 elementary stream to the
   frontend (Tauri custom protocol/WebSocket) and decode with WebCodecs
   `VideoDecoder` (hardware-accelerated in WKWebView on macOS 26). No native
   render surface needed; simplest embedded path with acceptable latency
   (+1 frame for the copy into JS).

### v2 implementation plan (proposal)

1. Pin scrcpy release (e.g. v3.x), vendor `scrcpy-server.jar`, verify license (Apache-2.0) attribution.
2. Rust `core/scrcpy.rs`: push server, `adb forward localabstract:scrcpy`, handshake, demux video/control sockets.
3. Ship frames to the frontend via WebSocket + WebCodecs (path 3) as MVP; measure latency.
4. If latency/copy overhead disappoints, switch to native Metal layer (path 2).
5. Route Game UX key mapping through the scrcpy control socket (inject touch
   events) — replaces `adb shell input`, cutting latency by ~5-10×.
6. Multi-instance: one scrcpy session per serial; grid view becomes possible.

## Sources / references

- scrcpy: https://github.com/Genymobile/scrcpy (server protocol documented in `app/src/server.c`, `doc/develop.md`)
- scrcpy-client crate: https://crates.io/crates/scrcpy-client
- adb_client crate: https://crates.io/crates/adb_client
- WebCodecs in WKWebView: available since Safari 16.4 / macOS 13.3+
