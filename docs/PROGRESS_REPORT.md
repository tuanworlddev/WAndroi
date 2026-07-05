# WAndroid — Progress Report

Date: 2026-07-04 · Machine: Apple M5, 24 GB RAM, macOS 26.5.1

## Status: all 16 phases complete

| Phase | Deliverable                               | Status | Verification                                                                                             |
| ----- | ----------------------------------------- | ------ | -------------------------------------------------------------------------------------------------------- |
| 0     | Research docs (4 files in docs/research/) | ✅     | every command executed live; findings incl. the `target=android-0`/HVF root-cause                        |
| 1     | Tauri skeleton, 7 pages, layout           | ✅     | tsc/eslint/prettier/vite build green                                                                     |
| 2     | SDK detector + status card + path picker  | ✅     | 5 unit tests (mocked envs); live detect on this machine                                                  |
| 3     | SQLite (instances/settings/keymaps)       | ✅     | in-memory CRUD tests                                                                                     |
| 4     | AVD manager (arm64-aware, patched create) | ✅     | smoke: create-avd, ini-target-patched, config-hw-profile                                                 |
| 5     | Emulator lifecycle                        | ✅     | smoke: boot 14 s, health, graceful stop; zombie-reap fix                                                 |
| 6     | ADB controller                            | ✅     | smoke: push/pull, ls (nanosecond format fix), screencap, packages, input                                 |
| 7     | Apps page                                 | ✅     | Play Store open verified via adb; drag-drop wired to native paths                                        |
| 8     | Files page                                | ✅     | list/upload/download/rename/mkdir/delete on live device                                                  |
| 9     | Screenshot/record/clipboard               | ✅     | screencap PNG, screenrecord MP4, osascript clipboard                                                     |
| 10    | Multi-instance                            | ✅     | 2 instances booted concurrently (5554/5556), serial↔AVD mapping, 7.9 GB RSS, stop all                    |
| 11    | Game UX key mapping                       | ✅     | profile CRUD tests; tap/swipe/hold routing; WASD preset                                                  |
| 12    | Embedded display research                 | ✅     | docs/research/embedded-display-macos.md (v2 scrcpy plan)                                                 |
| 13    | Settings + setup wizard                   | ✅     | theme/dark mode, GPU mode, dev-mode gate, 3-step wizard                                                  |
| 14    | Errors + logging                          | ✅     | thiserror payloads {message, detail}, JSON log file verified in prod build, viewer + export + op history |
| 15    | macOS packaging                           | ✅     | `WAndroid_0.1.0_aarch64.dmg` built; .app launches, inits ~/.wandroid, quits cleanly                      |
| 16    | Tests + QA docs                           | ✅     | 23 unit tests, 18-check smoke example, QA_CHECKLIST.md, RELEASE_CHECKLIST.md                             |

## Test summary

- `cargo test --lib`: **23 passed, 0 failed** (sdk detection, db CRUD, keymaps,
  parsers, port picking, name validation, base64, json escaping)
- `cargo clippy --all-targets`: **0 warnings**
- `cargo run --example smoke`: **18/18 PASS** against the real SDK + emulator
- `npx tsc --noEmit` / `eslint` / `prettier --check`: clean
- `npm run tauri build`: DMG produced, exit 0

## Notable engineering findings (full detail in docs/research/)

1. cmdline-tools avdmanager writes `target=android-0` for dot-versioned
   targets → emulator disables HVF → TCG fallback is broken on macOS 26.5
   (`mprotect: Permission denied`) → boot hangs forever with the serial stuck
   `offline`. WAndroid patches the .ini after create; this is load-bearing for
   the whole product.
2. Spawned emulator processes must be reaped (zombie PIDs otherwise defeat
   `kill(pid, 0)` liveness checks after stop).
3. API 37 toybox `ls -l` prints nanosecond timestamps + timezone column —
   different from every older Android.
4. arm64 Google Play images exist down to API 28 (spec expected 31+).

## Human QA remaining

docs/QA_CHECKLIST.md — items that need a human at the GUI (wizard walkthrough,
Play Store sign-in with a real account, drag-drop feel, dark-mode visuals).
