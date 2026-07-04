# WAndroid 0.1.0 — Release Notes

First release. macOS Apple Silicon (arm64) only.

## Highlights

- Manage official Android Emulator devices (arm64 Google Play images, API 28–37)
  from a clean dashboard: create, start/stop, clone, delete.
- Automatic workaround for the cmdline-tools `target=android-0` bug that
  silently breaks HVF and hangs boot for dot-versioned images on Apple Silicon.
- Google Play Store out of the box (official images; manual sign-in).
- APK install via drag & drop or file picker, with readable failure reasons.
- Two-way file transfer, remote file management.
- Screenshots (preview + copy to macOS clipboard) and screen recording.
- Multi-instance with RAM guardrails and deterministic adb serials.
- Game UX key mapping (tap / swipe / hold, WASD preset, on-screenshot
  coordinate picker) — ADB-routed, 100–300 ms latency.
- First-run setup wizard, dark mode, structured JSON logs with zip export,
  operation history.

## Known limitations

- Emulator screen is a separate window (embedded scrcpy view planned for v2).
- Recording: no audio, 3-minute cap (ADB screenrecord).
- No Windows/Linux support yet.
- Unsigned build: right-click → Open on first launch.

## Verification

- 23 Rust unit tests, zero clippy warnings.
- 18-check end-to-end smoke test against a real SDK/emulator (all passing):
  create → patch → boot (14 s) → Play Store → push/pull → screenshot →
  packages → input → graceful stop → clone → cleanup.
- Two simultaneous instances validated on a 24 GB M5 (7.9 GB combined RSS).
