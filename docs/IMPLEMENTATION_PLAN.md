# WAndroid — Implementation Plan

SELF-CONTAINED desktop manager for official Android Emulator instances (macOS Apple Silicon).
Users install a DMG and run Android — no external SDK, no Java (v0.2 architecture).
Spec: `../spec.md`. Research: `research/`. Status legend: ✅ done · 🚧 in progress · ⬜ pending.

## Architecture

```
┌────────────────────────── Tauri (WAndroid.app) ──────────────────────────┐
│  React + TS + Tailwind (src/)          Rust core (src-tauri/src/)        │
│  ┌─────────────────────────┐  invoke   ┌──────────────────────────────┐  │
│  │ Dashboard / Instances / │ ────────► │ commands/  (Tauri commands)  │  │
│  │ Apps / Files / Settings │ ◄──────── │ core/sdk_internal.rs (setup) │  │
│  │ Logs · setup wizard     │  events   │ core/avd.rs  (pure-Rust AVD) │  │
│  └─────────────────────────┘           │ core/images.rs (catalog)     │  │
│  Resources/sdk (bundled runtime) ────► │ core/downloader.rs (curl)    │  │
│                                        │ core/emulator_manager.rs     │  │
│                                        │ core/adb.rs · db · paths     │  │
│                                        └──────────────┬───────────────┘  │
└───────────────────────────────────────────────────────┼──────────────────┘
                     spawns (ANDROID_*HOME pinned)      ▼
        internal emulator -avd <name> (separate window) · internal adb
   state: ~/Library/Application Support/WAndroid/{sdk,avd,logs,db,config}
```

Key design decisions (grounded in Phase 0 research):

- **AVD post-create patching.** After `avdmanager create avd`, patch
  `<name>.ini` (`target=android-X` — fixes the android-0/HVF-disable bug) and
  `config.ini` (`PlayStore.enabled=yes`, `hw.keyboard=yes`, RAM/cores/resolution/dpi).
- **Boot detection.** Never rely on `adb wait-for-device`; poll
  `getprop sys.boot_completed` with timeout (default 120 s; cold boot measured 36 s).
- **Instance⇄serial mapping.** Parse `adb devices`, resolve each serial with
  `adb -s <serial> emu avd name`.
- **All child processes via absolute SDK paths** — never rely on PATH.
- **One AVD per WAndroid instance** (an AVD cannot run twice).

## Phase status

| Phase | Scope                                                                   | Status              |
| ----- | ----------------------------------------------------------------------- | ------------------- |
| 0     | Research & validation on Apple Silicon                                  | ✅ (docs/research/) |
| 1     | Tauri skeleton: layout, 6 pages, status bar, log drawer                 | ✅                  |
| 2     | `android_sdk.rs` detector + Dashboard SDK card + path picker            | ✅                  |
| 3     | rusqlite DB (`instances`, `settings`) + CRUD commands                   | ✅                  |
| 4     | `avd_manager.rs` (list/create/delete/clone + image install w/ progress) | ✅                  |
| 5     | `emulator_manager.rs` (start/stop/health/force-kill) + status UI        | ✅                  |
| 6     | `adb.rs` controller (install/push/pull/screenshot/launch/…)             | ✅                  |
| 7     | Apps page (Play Store button, drag-drop APK, list/launch/uninstall)     | ✅                  |
| 8     | Files page (browse, transfer, mkdir/rename/delete)                      | ✅                  |
| 9     | Screenshot/recording/clipboard                                          | ✅                  |
| 10    | Multi-instance + resource warnings + clone                              | ✅                  |
| 11    | Game UX key mapping (tap/swipe/hold, WASD preset, capture helper)       | ✅                  |
| 12    | Embedded display research report (no code)                              | ✅                  |
| 13    | Setup wizard + Settings (incl. dark mode)                               | ✅                  |
| 14    | Error handling (thiserror) + JSON logging + log viewer/export           | ✅                  |
| 15    | macOS packaging: DMG, icon, README, release notes                       | ✅                  |
| 16    | Tests + QA checklist + FINAL_REPORT.md                                  | ✅                  |

## Loop per phase

1. implement smallest complete slice
2. `cargo fmt && cargo clippy -- -D warnings && cargo test` · `npx tsc --noEmit && npx eslint . && npx prettier --check`
3. manual CLI verification against the real emulator where possible
4. update `docs/PROGRESS_REPORT.md`, commit

## Environment facts (test machine)

- Apple M5 · 24 GB RAM · macOS 26.5.1
- SDK at `~/Library/Android/sdk` (no env vars set — good detector test case)
- Installed image: `android-37.1;google_apis_playstore_ps16k;arm64-v8a` (Android 17)
- Emulator 37.1.6 (canary; stable 36.6.11 backed up at `emulator.bak-36.6.11`)
- Test AVD `wandroid_test` boots in 36 s (HVF, gpu host)
