# WAndroid — Final Report

**Product:** WAndroid 0.1.0 — desktop manager for official Android Emulator instances
**Platform:** macOS Apple Silicon (ARM64)
**Stack:** Tauri 2 · Rust · React 19 + TypeScript + Tailwind 4 · SQLite (rusqlite) · TOML config · JSON-lines logs
**Built & verified on:** Apple M5, 24 GB RAM, macOS 26.5.1, Android SDK at `~/Library/Android/sdk`

## Completed features (Definition of Done)

- [x] macOS DMG builds successfully → `src-tauri/target/release/bundle/dmg/WAndroid_0.1.0_aarch64.dmg`
- [x] Android SDK detection (env vars → default path → manual picker, persisted to `~/.wandroid/config.toml`)
- [x] arm64 Google Play AVD creation end-to-end (image list → download w/ progress → create → metadata patch)
- [x] Emulator start/stop lifecycle (deterministic serials, boot watcher, health checks, adoption after app restart, force kill)
- [x] Play Store opens (`com.android.vending`); sign-in is manual inside the emulator, by design
- [x] APK install/uninstall (drag & drop + picker; friendly INSTALL_FAILED_* messages)
- [x] App/game launch (monkey launcher intent)
- [x] File push/pull + remote file management (rename/delete/mkdir/breadcrumbs)
- [x] Screenshot (preview, clipboard, Finder reveal) and screen recording (≤3 min, no audio — documented)
- [x] Multi-instance (2+ concurrent, RAM guardrail warnings, Stop All, clone, delete)
- [x] Key mapping profiles (tap/swipe/hold, WASD preset, screenshot coordinate picker; saved in SQLite)
- [x] Settings persist across restarts (theme incl. dark mode, GPU mode, defaults, folders, developer mode)
- [x] Comprehensive logs (JSON lines at `~/.wandroid/logs/wandroid.log`, per-AVD emulator logs, viewer with search/filter, zip export, 50-op command history)
- [x] README with setup, wizard walkthrough, and limitations
- [x] Known limitations documented (`docs/research/known-limitations.md`)
- [ ] Human QA pass of `docs/QA_CHECKLIST.md` (items needing a person at the GUI — see below)

## Verification performed

### Automated

| Check | Result |
|---|---|
| `cargo test --lib` | 23 passed / 0 failed |
| `cargo clippy --all-targets` | 0 warnings |
| `cargo fmt --check` | clean |
| `npx tsc --noEmit`, `eslint`, `prettier --check` | clean |
| `npm run tauri build` | exit 0, DMG + .app produced |
| `cargo run --example smoke` | **18/18 PASS** (real SDK + emulator) |

Smoke test transcript (final run): sdk-detect · installed-arm64-play-image ·
create-avd · ini-target-patched · config-hw-profile · **boot 14 s** ·
health-running · abi-arm64 · open-play-store · push-pull-roundtrip · list-dir ·
screenshot · package-list (258 pkgs, Play Store present) · input-tap ·
graceful-stop · clone-avd · clone-has-config · cleanup — all PASS.

### Live CLI validation (Phase 0 + multi-instance)

- Boot times measured: 36 s cold (first boot, `-gpu host`), 14–15 s warm.
- Both GPU modes validated: `host` (Metal/gfxstream) and `swiftshader_indirect`.
- Two instances ran side by side (`emulator-5554` + `emulator-5556`),
  serial↔AVD mapping via `adb emu avd name`, combined 7.9 GB RSS, both
  stopped cleanly.
- Production `.app` launched: created `~/.wandroid/{wandroid.db,logs/}`,
  ran real `adb devices` health polls (visible in the JSON log), quit cleanly.

## Key findings you should know about (docs/research/)

1. **`target=android-0` bug (load-bearing).** cmdline-tools avdmanager
   mis-writes the API level for dot-versioned images (android-36.1/37.0/37.1).
   The emulator then never enables HVF on Apple Silicon, TCG fallback dies on
   macOS 26 (`mprotect: Permission denied`), and boot hangs forever. WAndroid
   patches `~/.android/avd/<name>.ini` after every create. Root-caused against
   `android-qemu2-glue/main.cpp` (`-enable-hvf` requires `apiLevel >= 21`).
2. **Zombie PIDs.** Spawned emulators must be reaped (`child.wait()` in a
   thread) or liveness checks report stopped instances as running.
3. **toybox `ls` format change** on API 37: nanosecond timestamps + timezone
   column; the file-manager parser handles both formats.
4. **arm64 Play images reach back to API 28** (spec expected a 31+ floor);
   newest is android-37.1 (Android 17), published as 16 KB-page-size only.

## Manual QA — instructions for the human

Run `docs/QA_CHECKLIST.md` top to bottom against the DMG build. The items
that genuinely need human eyes/hands:

1. Setup wizard flow on a machine without a device (or after
   `sqlite3 ~/.wandroid/wandroid.db "delete from settings where key='wizard_done'; delete from instances;"`).
2. Google Play sign-in with a real account inside the emulator window.
3. Drag & drop of an .apk onto the Apps page.
4. Screenshot "Copy to clipboard" → paste in Preview.
5. Key mapping against a real game (verify tap positions and latency feel).
6. Dark mode visuals across all pages.

## Known limitations (summary)

Separate emulator window (no embedding in v1) · ADB input latency 100–300 ms ·
recording without audio, ≤3 min · Play Integrity-protected apps may refuse
emulators (no bypass, by policy) · one running instance per AVD (clone for
more) · unsigned build (right-click → Open) · macOS Apple Silicon only.

## Recommended next steps (v2)

1. **Embedded display via scrcpy protocol** — plan in
   `docs/research/embedded-display-macos.md`: vendor `scrcpy-server.jar`,
   Rust demuxer, WebCodecs (or Metal) rendering inside the WAndroid window;
   also replaces `adb shell input` for ~5–10× lower key-mapping latency.
2. Code signing + notarization for distribution.
3. APK metadata via `aapt2 dump badging` (icons + labels in the Apps list).
4. Transfer progress streaming for large `adb push/pull`.
5. Windows/Linux ports once macOS is field-stable.
6. Snapshot management (fast resume) — the emulator supports it; WAndroid
   currently runs `-no-snapshot` for determinism.

## Repository map

```
spec.md                      original brief
README.md                    user-facing docs
RELEASE_NOTES.md             0.1.0 notes
FINAL_REPORT.md              this file
docs/IMPLEMENTATION_PLAN.md  architecture + phase table
docs/PROGRESS_REPORT.md      per-phase status + test summary
docs/QA_CHECKLIST.md         manual test plan
docs/RELEASE_CHECKLIST.md    pre-release steps
docs/research/               Phase 0 + Phase 12 research (4 + 1 docs)
src/                         React frontend (7 pages, 10 components)
src-tauri/src/core/          Rust: sdk, avd, emulator, adb, db, exec, config, logging, error
src-tauri/src/commands/      40 Tauri commands
src-tauri/examples/smoke.rs  18-check end-to-end harness
```
