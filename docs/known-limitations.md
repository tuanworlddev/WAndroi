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
- **adb transport.** The app prefers **adb over VSOCK** (a direct host↔guest
  channel: no NAT/DHCP dependency, ~4× faster `adb push`) and falls back to
  the `socat` TCP proxy (VM `:5555` → the Waydroid LXC netns) on kernels
  without vsock. Note macOS can deny a *long-lived* adb server's
  local-network sockets ("No route to host" while the guest pings fine) —
  the app restarts the adb server once automatically when attach stalls.
- **Suspend/resume snapshots trade disk for time.** With "Fast snapshots"
  on (default), stopping a Lightweight device saves its machine state
  (~0.5 GB per instance) so the next start resumes in about a second. The
  guest clock is resynced automatically after resume (needs internet); a
  changed kernel/boot stack or RAM setting invalidates the snapshot and the
  next start falls back to a full boot. Instance disks also run with relaxed
  host sync (`--disk-sync none`) — a **host** crash/power loss can lose
  recent writes in an instance (instances are recreatable clones; the shared
  base image is always provisioned with full sync).
- **Memory ballooning does not reclaim host RAM** on macOS 26.5 — the guest
  cooperates but VZ never returns the pages (verified by footprint A/B).
  Lower per-instance RAM (with the in-guest zram swap that's now enabled) is
  the supported way to raise density.
- **Embedded Display streams through VNC/JPEG for microVM.** Lightweight
  devices can live-stream in the Display grid, but they use in-guest VNC
  frames re-encoded as JPEG rather than scrcpy/H.264. Expect higher CPU use
  and lower throughput than QEMU grid streams, especially with several
  microVMs visible at once.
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
