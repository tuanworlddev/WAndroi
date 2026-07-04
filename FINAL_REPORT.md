# WAndroid — Final Report (v0.2.0, self-contained edition)

**Product:** WAndroid — self-contained Android emulator manager. Users install
a DMG and run Android; no Android SDK, no Java, no external dependencies.
**Platform:** macOS Apple Silicon (ARM64)
**Stack:** Tauri 2 · Rust · React 19 + TypeScript + Tailwind 4 · SQLite · TOML · JSON-lines logs
**Built & verified on:** Apple M5, 24 GB RAM, macOS 26.5.1

## Objective status

- [x] **Self-contained DMG** → `src-tauri/target/release/bundle/dmg/WAndroid_0.2.0_aarch64.dmg` (2.47 GB; ships emulator 37.1.6 + platform-tools 37.0.0 + Android 17 Google Play arm64 image)
- [x] **No external SDK detection** — `android_sdk.rs` replaced by `sdk_internal.rs`; the app only ever uses its private runtime
- [x] **Internal Setup on first run** — bundled components auto-install into `~/Library/Application Support/WAndroid/` with zero clicks (verified: 39 s for the 9.4 GB payload); missing components download from `dl.google.com` after in-app license acceptance
- [x] **All paths internal** — emulator/adb resolved from the app data dir; bundle payload located inside `WAndroid.app/Contents/Resources/`; spawns pinned via `ANDROID_HOME`/`ANDROID_SDK_ROOT`/`ANDROID_AVD_HOME`
- [x] **API 33+ arm64 Google Play images** — live catalog parsed from Google's `sys-img2-3.xml` with an offline static fallback; checksum-verified downloads
- [x] **"SDK not found" is impossible** — and so is the `target=android-0` HVF boot bug: AVDs are generated in pure Rust with correct metadata by construction (avdmanager, sdkmanager and the JVM are gone)
- [x] Google Play manual login, APK install, app management, file transfer, screenshots, limited recording, key macros, multi-instance with resource alerts, dark mode — all carried over from v0.1 on the internal runtime
- [x] **First-run experience** — full-screen "Setting up WAndroid" progress screen during the automatic install, then straight to a Dashboard that already contains a ready-to-start sample device "My Device" (4 GB RAM · 4 cores · 1080×1920, created exactly once)

## Verification performed

| Check | Result |
|---|---|
| `cargo test --lib` | 24 passed / 0 failed |
| `cargo clippy --all-targets` | 0 warnings |
| `tsc` / `eslint` / `prettier` / `vite build` | clean |
| `cargo run --example smoke` (self-contained) | **20/20 PASS** (incl. sample-device create/idempotency) |
| `npm run tauri build` (9.4 GB payload) | exit 0 → 2.47 GB DMG |
| Packaged .app first-run (clean data dir) | auto-setup in ~39 s, adb live |

Smoke test flow (all PASS): fresh data dir → status reports bundle →
internal setup 6 s → pure-Rust AVD (`target=android-37.1`, PlayStore=yes)
→ boot 29 s → ABI arm64 / API 37 → Play Store opens → push/pull roundtrip
→ screenshot → 258 packages → graceful stop → clone → cleanup.

Packaged-app test: launched `WAndroid.app` with `WANDROID_DATA_DIR` pointed
at an empty folder — the frontend auto-triggered setup, logs show
`copying bundled emulator` / `copying bundled image android-37.1`, and the
internal adb answered within 39 s. The DMG mounts and the .app carries the
full runtime in Resources.

## Architecture highlights

- **`core/paths.rs`** — single source of truth for the data layout
  (`~/Library/Application Support/WAndroid/{sdk,avd,logs,wandroid.db,config.toml}`),
  bundle resolution inside the .app, `WANDROID_DATA_DIR`/`WANDROID_BUNDLE_SDK`
  overrides for tests, automatic migration from the old `~/.wandroid`.
- **`core/sdk_internal.rs`** — component status + first-run setup engine
  (bundle copy via `ditto --noqtn`, else download via system curl with
  progress + checksum verify). No new Rust dependencies.
- **`core/avd.rs`** — AVD create/list/clone/delete in pure Rust. The
  config.ini template mirrors a validated real AVD; the root .ini always
  carries the correct `target=`, so the Apple-Silicon HVF bug documented in
  v0.1 research cannot occur.
- **`core/images.rs`** — arm64 Google Play catalog (API 33+): live
  repository-XML parse, offline fallback, installed detection, and
  discovery of bundled images not in the catalog.
- **Two build flavors** — `scripts/prepare-bundle-sdk.sh` + `tauri build`
  → fully offline 2.47 GB DMG; skip the script → ~5 MB slim DMG that
  downloads on first run behind license acceptance (the compliant default
  for public distribution; see licensing note below).

## Licensing note (important before public distribution)

The bundled DMG redistributes Google's emulator and a Google Play system
image. That is fine for personal/internal builds, but public distribution
is governed by the Android SDK Terms and Google Play licensing — review
them first. The slim build sidesteps this entirely: each user downloads
Google's components from Google and accepts the terms in-app.

## Manual QA remaining (docs/QA_CHECKLIST.md)

1. DMG install on a truly clean Mac (or fresh user account), Wi-Fi off →
   auto-setup → create device → boot.
2. Slim-build path: license checkbox → 2 GB download with progress.
3. Google Play sign-in with a real account.
4. Drag-drop APK feel, key-mapping latency feel, dark-mode visuals.

## Recommended next steps

1. Code-sign + notarize (required for painless distribution of either flavor).
2. Delta runtime updater (pull newer stable emulator from Google's repo).
3. Embedded display via scrcpy protocol (plan: docs/research/embedded-display-macos.md).
4. Trim the bundled image (omit ps16k variant in favor of the smaller plain
   API 34 image ≈ 1.5 GB compressed) if DMG size matters more than latest OS.
5. Windows/Linux ports of `paths.rs`/`downloader.rs` (the rest is portable).
