# WAndroid — Final Report

**Product:** WAndroid — self-contained Android emulator manager with embedded
low-latency display. Users install a DMG; no SDK, no Java, nothing else.
**Platform:** macOS Apple Silicon (ARM64)
**Stack:** Tauri 2 · Rust · React 19 + TypeScript + Tailwind 4 · SQLite · scrcpy v4.0 protocol · WebCodecs · VZ microVM
**Built & verified on:** Apple M5, 24 GB RAM, macOS 26.5.1

> **v0.4.0 — microVM-only.** WAndroid now ships a single engine (Lightweight
> microVM); the Standard QEMU emulator + Google Play system images were removed
> to cut the app from ~9.5 GB to ~130 MB. The sections below describe the
> now-removed v0.3.0 Standard-engine work and are kept for history — the live
> product is the microVM engine (`docs/microvm-engine.md`).
>
> **v0.4.0 — Instant Lightweight devices.** The microVM engine gained
> suspend/resume snapshots (stop→save, start→**~1 s restore**, 37-59×), adb +
> display over **VSOCK** (no NAT/DHCP dependency; 4.2× faster push; survives a
> lost macOS Local-Network grant), `--disk-sync none` (**15×** fsync I/O), and
> a **1.5 GB default + zram**. Live-verified at farm scale (10 instances,
> **0/10 failures**) and on the real GUI (3 devices streaming at once). Full
> architecture: **`docs/microvm-engine.md`**; measured research:
> `docs/research/breakthrough-performance.md`; details below and in
> `RELEASE_NOTES.md`.

---

## v0.3.0 deliverables (Embedded Display + Device Experience)

## Deliverables status

| #   | Deliverable                           | Status                                                                                           |
| --- | ------------------------------------- | ------------------------------------------------------------------------------------------------ |
| 1   | `docs/research/scrcpy-integration.md` | ✅ protocol extracted from pinned v4.0 sources                                                   |
| 2   | `core/scrcpy_video.rs`                | ✅ session mgmt, tunnel handshake, v4.0 demux, stats, registry                                   |
| 3   | `core/scrcpy_control.rs`              | ✅ binary encoders + device messages, 6 layout unit tests                                        |
| 4   | `core/notifications.rs`               | ✅ dumpsys poller + parser (unit-tested) + osascript notifier                                    |
| 5   | Command delegations                   | ✅ `commands/stream.rs`, `commands/device_extras.rs` (11 new commands, adb fallback everywhere)  |
| 6   | `EmbeddedDisplay.tsx`                 | ✅ WebCodecs hardware decode → canvas, pointer/keyboard capture, toolbar, fullscreen             |
| 7   | Instance page integration             | ✅ Display page + sidebar entry + per-instance 📺 button; "detach" = native window keeps running |
| 8   | Clipboard sync (bidirectional)        | ✅ pbpaste monitor → SetClipboard; device CLIPBOARD msg → pbcopy; settings toggle                |
| 9   | GPS spoofing UI                       | ✅ Sensors panel per running instance (`adb emu geo fix`)                                        |
| 10  | Settings/logs/smoke tests             | ✅ toggles + intervals; `smoke_stream` live harness; original smoke extended                     |
| 11  | Limitations + research docs           | ✅ items 16–22 added; `virtual-camera-macos.md` (webcam passthrough → V1.4)                      |

## Live verification (all against a real booted emulator)

`cargo run --example smoke_stream` — **10/10 PASS**:

- Video: session meta (1024×1820), valid Annex B SPS/PPS config (NAL 7),
  sustained frame flow (~10 fps static screen — scrcpy sends frames only on
  change; 1.4 Mb/s), keyframes present.
- **Input proof**: KEYCODE_HOME sent over the scrcpy control socket moved
  device focus from `com.android.settings` to `NexusLauncherActivity`
  (verified via `dumpsys activity`). Touch messages accepted at the
  session-negotiated size.
- **Clipboard proof**: `SetClipboard` over the control socket changed the
  device clipboard and the server echoed the change back as a device
  message (the same mechanism that powers device→Mac sync).
- Clean teardown (socket close, adb forward removed, emulator stopped).

Regression: `cargo run --example smoke` — **20/20 PASS** (one flaky
push-pull occurrence on the first run passed on rerun; unrelated to V1.1).

Static checks: 33 Rust unit tests · 0 clippy warnings · tsc/eslint/prettier
clean · vite build OK.

## Architecture decisions

- **Decode in the webview, not in Rust.** WebCodecs in WKWebView is
  VideoToolbox-backed hardware decode; only the compressed H.264 stream
  (~1 MB/s) crosses IPC as binary Tauri Channel packets, instead of 475 MB/s
  of RGBA that a Rust-side decoder would need to ship. Zero unsafe code.
- **adb-forward race fixed by handshake validation**: a TCP connect to the
  forwarded port succeeds before the server listens (adb closes it later),
  so connections only count once scrcpy's dummy byte arrives.
- **Input fallback chain**: every input command prefers the scrcpy control
  socket and silently falls back to `adb shell input` when no stream is
  active — key-mapping profiles work in both worlds with zero UI changes.

## Known limitations (docs/research/known-limitations.md #16–22)

WebCodecs needs macOS 13.3+ · frames sent only on screen change ·
notifications are poll-based (helper-APK push design documented for later) ·
camera button opens the virtual scene (Mac-webcam passthrough planned V1.4
via the emulator's native `hw.camera=webcam0` — see research doc) ·
GPS is emulator-only, no GPX yet · clipboard sync is text-only.

## Human QA remaining (docs/QA_CHECKLIST.md, new sections)

The one piece automation cannot see is pixels-on-screen: open Display for a
running device and confirm live video + click/typing feel (the protocol,
decode inputs, and input path are all machine-verified). Then the V1.3
checklist: clipboard both ways, a test notification, GPS in Google Maps.

## Recommended next steps

1. Mac-webcam camera passthrough (V1.4 plan in virtual-camera-macos.md).
2. Helper APK for push notifications + notification actions.
3. Audio streaming (scrcpy supports Opus; sockets already in place).
4. GPX route playback for GPS simulation.
5. Multi-touch gestures (pinch/zoom) on the embedded display.

## v2.0 microVM density engine (this cycle)

Implemented and verified the high-density engine from the Goal 2 research:

- Linux microVM via Virtualization.framework, ad-hoc entitlement (no Apple
  provisioning). Bundled VZ helper + reproducible Alpine guest (kernel +
  virtio-module initramfs with networking).
- `core/microvm.rs` full lifecycle + `core/container_android.rs` adb-over-TCP
  bridge + Density Lab UI + 6 Tauri commands.
- LIVE VERIFIED (incl. packaged .app): boots ~1.8 s, NAT IP with internet,
  ~177-253 MB host RAM vs ~2.6 GB/emulator = ~17x lighter.
- Android layer (Waydroid guest rootfs + image) is the documented remaining
  gap; the whole host side that consumes it is shipped.

See docs/research/containerized-android-microvm.md.
