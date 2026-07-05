# Android Emulator on Apple Silicon (macOS ARM64) — Validation Report

Validated 2026-07-04 on: Apple M5, 24 GB RAM, macOS 26.5.1 (Darwin 25.5.0).

## SDK detection

Detection order (all verified on this machine):

1. `$ANDROID_HOME` env var — **unset** on the test machine
2. `$ANDROID_SDK_ROOT` env var — **unset**
3. Default path `~/Library/Android/sdk` — **present** (installed by Android Studio)

Binary locations inside the SDK root:

| Tool       | Path                                  | Version found                       |
| ---------- | ------------------------------------- | ----------------------------------- |
| adb        | `platform-tools/adb`                  | 1.0.41 (35.x platform-tools)        |
| emulator   | `emulator/emulator`                   | 36.6.11 stable → upgraded to 37.1.6 |
| avdmanager | `cmdline-tools/latest/bin/avdmanager` | cmdline-tools 19.0                  |
| sdkmanager | `cmdline-tools/latest/bin/sdkmanager` | cmdline-tools 19.0                  |

`cmdline-tools` was **missing** on the test machine (Android Studio manages the SDK
itself and does not require it). It installs cleanly by unzipping the official
package to `<sdk>/cmdline-tools/latest`:

```
curl -L -o cmdline-tools.zip https://dl.google.com/android/repository/commandlinetools-mac-13114758_latest.zip
unzip cmdline-tools.zip && mkdir -p $SDK/cmdline-tools && mv cmdline-tools $SDK/cmdline-tools/latest
```

Java: cmdline-tools need a JDK (17+). Found via `JAVA_HOME` (`openjdk 25.0.3` via
Homebrew on the test machine). `adb`/`emulator` do NOT need Java.

Hypervisor support check: `sysctl kern.hv_support` → `1`, and
`emulator -accel-check` → `Hypervisor.Framework OS X Version 26.5` (exit 0).

## CRITICAL FINDING: avdmanager writes `target=android-0` for dot-versioned targets

Symptom chain (fully reproduced):

1. `avdmanager create avd -n test -k "system-images;android-37.1;google_apis_playstore_ps16k;arm64-v8a" -d pixel_7`
   succeeds, but writes `target=android-0` into `~/.android/avd/test.ini`
   (cmdline-tools 19.0 "only understands SDK XML versions up to 3" and cannot
   parse the dot-versioned `android-37.1` repo metadata).
2. The emulator launcher enables HVF **only** when `apiLevel >= 21 && abi == arm64-v8a`
   (see `android-qemu2-glue/main.cpp`, the `-enable-hvf` branch). API level 0 fails
   the check → it logs `WARNING | hvf is not enabled on this aarch64 host.` and
   starts QEMU with `-cpu cortex-a53` and **no accelerator** (pure TCG).
3. On macOS 26.5 the TCG JIT fails (`qemu_mprotect__osdep: mprotect failed:
Permission denied` repeated) → the guest vCPU never executes: QEMU sits at
   ~0.1 % CPU forever, `adb devices` shows the serial stuck at `offline`.

**Workaround (must be automated by WAndroid after every AVD creation):**

```
# ~/.android/avd/<name>.ini — fix the API level
sed -i '' 's/^target=android-0$/target=android-37.1/' ~/.android/avd/<name>.ini
```

Also patch `<name>.avd/config.ini`, where avdmanager writes unwanted defaults:

| Key                 | avdmanager writes | should be                    |
| ------------------- | ----------------- | ---------------------------- |
| `PlayStore.enabled` | `no`              | `yes` (for playstore images) |
| `hw.keyboard`       | `no`              | `yes` (host keyboard input)  |

After the fix the same AVD boots with `-enable-hvf` in **36 s cold** / **15 s warm**.

Integer-API images (`android-34`, `android-35`, `android-36`, …) are not affected;
only dot-versioned targets (`android-36.1`, `android-37.0`, `android-37.1`) are.
Android Studio's own AVD creator writes the correct `target=` value.

## GPU modes

Both modes validated with the fixed AVD (headless `-no-window`, `-no-snapshot`):

| Mode                        | Result | Boot time                   | Notes                                                                                      |
| --------------------------- | ------ | --------------------------- | ------------------------------------------------------------------------------------------ |
| `-gpu host`                 | works  | 36 s (cold)                 | gfxstream over Metal ("Apple M5" adapter, OpenGL ES 3.0 / 4.1 Metal). Recommended default. |
| `-gpu swiftshader_indirect` | works  | 15 s (warm, dex caches hot) | CPU rasterizer; safe fallback, slower rendering under load.                                |

## Boot / lifecycle commands (all validated)

```
emulator -avd <name> -gpu host -no-snapshot -no-boot-anim   # windowed launch
adb wait-for-device                                          # blocks until serial registers
adb -s emulator-5554 shell getprop sys.boot_completed        # "1" when booted
adb -s emulator-5554 emu kill                                # graceful stop → "OK: killing emulator, bye bye"
```

- First serial is `emulator-5554`; each further instance takes the next even port (5556, 5558, …).
- A serial can appear as `offline` before the guest's adbd is up — poll `sys.boot_completed`.
- Measured cold boot (HVF + gpu host, 2 GB RAM, 4 cores AVD): **36 seconds** to `sys.boot_completed=1`.
- `adb emu kill` cleanly terminated QEMU within ~3 s in all tests (0 processes left).

## Emulator versions

- Stable `36.6.11` and canary `37.1.6` behave identically (incl. the android-0 bug).
  Canary was installed during research (`sdkmanager --channel=3 emulator`);
  the stable binary is backed up at `<sdk>/emulator.bak-36.6.11`.
- The launcher warning `Emulator now requires a signed jwt token for gRPC access`
  is informational; gRPC is not used by WAndroid (we use adb + console).
