# ADB Command Reference — validated on emulator-5554 (API 37, arm64)

All commands below were executed successfully during Phase 0 (2026-07-04).
`adb` = `<sdk>/platform-tools/adb -s <serial>`.

## Device discovery / state

| Purpose         | Command                                      | Validated output                                        |
| --------------- | -------------------------------------------- | ------------------------------------------------------- |
| List devices    | `adb devices`                                | `emulator-5554\tdevice` (`offline` while adbd starting) |
| Wait for serial | `adb wait-for-device`                        | returns when serial registers (NOT when booted)         |
| Boot completed  | `adb shell getprop sys.boot_completed`       | `1`                                                     |
| Android version | `adb shell getprop ro.build.version.release` | `17`                                                    |
| API level       | `adb shell getprop ro.build.version.sdk`     | `37`                                                    |
| ABI             | `adb shell getprop ro.product.cpu.abi`       | `arm64-v8a`                                             |

## Apps

| Purpose                   | Command                                                           | Validated result                          |
| ------------------------- | ----------------------------------------------------------------- | ----------------------------------------- |
| Install APK               | `adb install <path.apk>`                                          | `Performing Streamed Install` / `Success` |
| Uninstall                 | `adb uninstall <package>`                                         | `Success`                                 |
| List packages             | `adb shell pm list packages`                                      | 258 lines `package:<name>`                |
| 3rd-party only            | `adb shell pm list packages -3`                                   | subset                                    |
| Package + version         | `adb shell dumpsys package <pkg> \| grep versionName`             |                                           |
| Launch (needs activity)   | `adb shell am start -n com.android.vending/.AssetBrowserActivity` | `Starting: Intent {…}`                    |
| Launch (package only)     | `adb shell monkey -p <pkg> -c android.intent.category.LAUNCHER 1` | launches default activity                 |
| Open Play Store           | `am start -n com.android.vending/.AssetBrowserActivity`           | opens Play Store UI                       |
| Resolve launcher activity | `adb shell cmd package resolve-activity --brief <pkg>`            | prints `<pkg>/<activity>`                 |

## Files

| Purpose     | Command                                   | Validated result                                         |
| ----------- | ----------------------------------------- | -------------------------------------------------------- |
| Push        | `adb push <host> /sdcard/Download/<name>` | `1 file pushed … 0.2 MB/s`                               |
| Pull        | `adb pull /sdcard/Download/<name> <host>` | `1 file pulled`, byte-identical (diff clean)             |
| List dir    | `adb shell ls -la /sdcard/Download`       | parseable `-rw-rw---- 1 u0_a123 media_rw size date name` |
| Delete      | `adb shell rm <path>`                     |                                                          |
| Rename/move | `adb shell mv <a> <b>`                    |                                                          |
| New folder  | `adb shell mkdir -p <path>`               |                                                          |

Note: quote remote paths; spaces in filenames require `adb shell "ls -la '/sdcard/My Dir'"`.

## Screen

| Purpose         | Command                                                                  | Validated result                              |
| --------------- | ------------------------------------------------------------------------ | --------------------------------------------- |
| Screenshot      | `adb exec-out screencap -p > out.png`                                    | PNG 1080×2400 RGBA (binary-safe via exec-out) |
| Record (≤180 s) | `adb shell screenrecord --time-limit 3 /sdcard/Download/r.mp4` then pull | ISO MP4 v2, no audio                          |
| Input text      | `adb shell input text "hello_world"`                                     | works; no spaces (use `%s`), ASCII only       |
| Tap             | `adb shell input tap <x> <y>`                                            | used by key mapping                           |
| Swipe           | `adb shell input swipe <x1> <y1> <x2> <y2> <ms>`                         | used by key mapping                           |
| Keyevent        | `adb shell input keyevent KEYCODE_BACK`                                  |                                               |

## Emulator console (via adb)

| Purpose            | Command                        | Validated result                                    |
| ------------------ | ------------------------------ | --------------------------------------------------- |
| Graceful stop      | `adb -s <serial> emu kill`     | `OK: killing emulator, bye bye` — QEMU gone in ~3 s |
| AVD name of serial | `adb -s <serial> emu avd name` | maps serial → AVD (multi-instance)                  |

## Gotchas found

- `adb wait-for-device` can hang forever if the guest never boots (the android-0/HVF
  bug) — always pair with a timeout and poll `sys.boot_completed` instead.
- `adb devices` may report `offline` during early boot; treat as "booting".
- `adb shell` exit codes are NOT propagated by default; append `; echo $?` or use
  `adb shell "cmd && echo OK"` and parse output.
- `input text` latency ≈ 100–300 ms round trip; document in Game UX.
- The adb server starts lazily (`* daemon not running; starting now…` on first call);
  WAndroid should run `adb start-server` at app startup.
