# Known Limitations

Living document — updated per phase. Last update: Phase 0 (2026-07-04).

## Platform / emulator

1. **Separate emulator window.** The Android screen renders in the official
   emulator's own window. WAndroid v1 does not embed it (macOS offers no public
   API to re-parent another app's window). See
   `embedded-display-macos.md` for the v2 scrcpy-based plan.
2. **avdmanager `target=android-0` bug.** cmdline-tools (≤19.0) writes a broken
   API level for dot-versioned images (android-36.1/37.0/37.1), which silently
   disables HVF and hangs boot on Apple Silicon. WAndroid patches the AVD .ini
   after creation (see android-emulator-apple-silicon.md).
3. **macOS 26.x cannot run the emulator without HVF.** QEMU's TCG fallback dies
   with `mprotect: Permission denied`. If HVF is unavailable (`sysctl
   kern.hv_support` ≠ 1), the emulator will not work at all.
4. **One AVD = one running instance.** The same AVD cannot be started twice
   (writable disk lock). Multi-instance = multiple AVDs (WAndroid creates/clones
   distinct AVDs per instance).
5. **RAM pressure.** Each instance reserves its configured RAM (default 2 GB) plus
   ~1 GB QEMU/gfxstream overhead. On the 24 GB test machine, >4 concurrent
   instances is not recommended; WAndroid warns based on host RAM.

## Google Play

6. **Manual sign-in only.** The user logs into Google Play inside the emulator
   window. WAndroid never automates, stores, or bypasses Google authentication.
   No GMS/Play files are bundled or sideloaded; the Play image comes from the
   user's own SDK via sdkmanager.
7. **Play Integrity.** Apps enforcing strong integrity may refuse to run on any
   emulator. This is by design; WAndroid does not (and will not) bypass it.

## Input / Game UX

8. **ADB input latency.** Key mapping is routed via `adb shell input tap/swipe`,
   measured ≈100–300 ms per event. Suitable for casual games, NOT for
   competitive real-time games. Stated in the UI wherever mapping is offered.
9. **`input text` constraints.** ASCII only, no literal spaces (`%s` escape),
   one event per call. Long text is chunked; non-Latin text requires the
   clipboard route instead.

## Recording / media

10. **screenrecord limits.** No audio; hard 3-minute cap per file; the emulator's
    virtual display occasionally rejects very high resolutions — WAndroid uses
    the default display size.

## Tooling

11. **cmdline-tools requires a JDK (17+).** adb/emulator do not. The setup wizard
    checks `JAVA_HOME` and common JDK locations, and explains the Homebrew
    `brew install openjdk` route when missing.
12. **sdkmanager XML version warning.** cmdline-tools 19.0 prints
    `Warning: … SDK XML versions up to 3 …` when Android Studio (newer) manages
    the same SDK. Harmless for listing/installing, but the avdmanager bug in
    (2) stems from the same version skew.

## Self-contained edition (0.2.0)

13. **Bundled-build licensing.** A DMG built with `scripts/prepare-bundle-sdk.sh`
    contains Google's emulator and a Google Play system image. Distributing
    that DMG publicly is subject to the Android SDK and Google Play licensing
    terms — the slim build (download-on-first-run with in-app license
    acceptance) is the compliant default for public distribution.
14. **Bundled DMG size.** The Play system image is ~8 GB unpacked; the
    compressed DMG lands at several GB, and first-run setup needs the same
    amount free in `~/Library/Application Support/WAndroid/`.
15. **Runtime updates.** The bundled emulator/platform-tools versions are
    frozen at build time. The Repair action reinstalls from the bundle; a
    future updater could pull newer stable builds from Google's repository.

## V1.1 / V1.3 (embedded display & device experience)

16. **Embedded display requires WebCodecs** (WKWebView on macOS 13.3+). The
    stream is H.264-only (matches the emulator encoder); decode is
    hardware-backed via VideoToolbox inside WebKit.
17. **scrcpy sends frames only when the screen changes** — a static screen
    shows a low FPS number by design; interaction immediately raises it.
18. **Input latency**: embedded display + scrcpy control ≈ 5–15 ms;
    key-mapping profiles use the same path when a stream is active and fall
    back to `adb shell input` (100–300 ms) otherwise.
19. **Notification mirroring is poll-based** (`dumpsys notification`) with a
    2–60 s interval; notifications arriving and clearing between polls are
    missed, and clicking the macOS notification does not open the Android
    app. A push implementation needs a helper APK with a
    NotificationListenerService streaming over an ADB socket (planned).
20. **Virtual camera**: the camera button opens the emulator's virtual-scene
    camera; the Mac webcam is not injected yet (plan:
    docs/research/virtual-camera-macos.md).
21. **GPS spoofing is emulator-only** (`adb emu geo fix`); GPX route
    simulation is not implemented yet.
22. **Clipboard sync** is text-only (scrcpy protocol limitation) and active
    only while at least one stream is running.

## v2.0 microVM density engine

23. **Density Lab launches Linux microVMs, not Android yet.** The microVM
    engine (VZ + bundled Alpine guest) runs and networks today (~180-260 MB
    RAM, ~2 s boot, 17x lighter than the emulator). Android-in-VM needs a
    Waydroid guest rootfs + Android image (documented, host bridge ready).
24. **VZ needs the virtualization entitlement.** The bundled `wandroid-vz`
    helper carries an ad-hoc `com.apple.security.virtualization` entitlement
    and keeps it through packaging — no Apple Developer provisioning needed
    (verified). If a future signing step strips it, re-sign the helper with
    resources/vz/build.sh's codesign line.
25. **microVM GPU is software-rendered.** VZ exposes no virtio-gpu Venus
    passthrough; Android-in-VM will use SwiftShader/llvmpipe (fine for
    automation/density, not gaming).
