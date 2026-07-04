# Known limitations

## Lightweight (microVM / Waydroid) engine

The lightweight engine boots real Android 13 (LineageOS, API 33) in a
macOS Virtualization.framework Linux microVM. It trades features for
density (~1–2 GB host RAM per instance, capped at a 2 GB VM, vs ~2–4 GB for the standard
emulator). Current limitations:

- **No Google Play / GApps.** The image is deliberately GApps-free
  (VANILLA). Do not attempt to bundle Play Services — it's a licensing and
  integrity concern. Apps that hard-require Play Services (Play Integrity,
  FCM, Maps SDK) may not work.
- **Software GPU only.** Rendering goes through a headless compositor with
  a software GL path; there is no host GPU passthrough. Heavy 3D / games
  will be slow. Fine for most apps, automation, and testing.
- **First use provisions a shared base (~20–40 min).** debootstrap +
  Waydroid + the ~1 GB Android image download run once in a builder VM.
  Every instance after is an instant APFS copy-on-write clone. Requires a
  network connection and ~4 GB free disk for the base.
- **The binder kernel must be built.** The engine needs
  `resources/vz/guest-kernel-android` (an ARM64 6.12.x kernel with
  binder/binderfs/ext4/overlay/bridge/netfilter built in). Build it with
  `resources/vz/build-kernel-android.sh`. If it's absent, the lightweight
  option is disabled in the UI.
- **adb bridge robustness.** The host reaches Android via a `socat` TCP
  proxy in the VM (VM `:5555` → the Waydroid LXC netns). It doesn't hold up
  under concurrent load — streaming several microVMs' screens at once (or
  many rapid adb commands) can wedge it and hang `adb`. The app auto-
  reconnects (`adb disconnect`+`connect`) when a device reads offline. (A
  more robust bridge is a future improvement.)
- **Embedded Display is one-at-a-time for microVM.** Because of the bridge
  above, the Display grid does NOT live-stream lightweight devices — it
  shows a "tap to view live" placeholder and streams a single microVM on
  demand (solo). QEMU emulators still grid-stream all at once. Even solo,
  scrcpy screen capture on Waydroid (software GPU, no hardware video
  encoder) can be unreliable.
- **No audio.** A placeholder PulseAudio socket satisfies the container;
  audio is not wired through.

## Standard (QEMU emulator) engine

- macOS on Apple Silicon only (Intel is not supported).
- ADB-routed input has 100–300 ms latency — fine for casual games and
  automation, not competitive play.
- Screen recording uses the ADB path: no audio, max ~3 min.
- Google Play sign-in is manual (inside the emulator), like a real phone.

## Multi-instance sync

- Slaves are driven via the **ADB input path** (`input tap/swipe/keyevent/
  text`), not the raw scrcpy control socket — so a slave needn't be
  streaming, but replay is at the gesture level (a drag becomes a
  start→end swipe), not a pixel-perfect event stream.
- ADB input adds ~100–300 ms latency; the optional per-slave delay adds
  more on purpose. Fine for multi-account automation, not frame-perfect
  co-op.
- The master must be running for its input to originate; offline slaves are
  simply skipped.

## Per-instance proxy

- Sets Android's **global `http_proxy`** via adb. This has **no built-in
  authentication** — a proxy needing a username/password may not work
  without an in-guest proxy app; the UI warns when credentials are entered.
- The proxy (including any password) is stored **unencrypted** in the local
  SQLite DB. Don't use shared/production credentials.

## Both

- The app targets arm64 Google Play / arm64 Waydroid images; x86 images are
  not a goal on Apple Silicon.
