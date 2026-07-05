# Virtual Camera on macOS — Research (V1.3, Phase 8)

Goal: use the Mac's webcam as the Android camera inside the emulator.

## What ships today (MVP)

The Instances page has a **📷 Camera** button that opens the Android camera
app (`am start -a android.media.action.STILL_IMAGE_CAMERA`). The emulator
renders its built-in **virtualscene** camera (a 3D room with posters), which
is enough for testing camera capture flows, QR-scanner UIs, etc.

## Feeding the Mac webcam into Android — options investigated

1. **Emulator webcam passthrough (`hw.camera.back = webcam0`)** — the
   emulator natively supports mapping host webcams (`emulator -webcam-list`).
   This IS the real feature: set `hw.camera.back=webcam0` /
   `hw.camera.front=webcam0` in the AVD config. On macOS the emulator uses
   AVFoundation; the app process needs the Camera TCC permission (the first
   use prompts for camera access for WAndroid, since the emulator is our
   child process). **Feasible and cheap — the plan for V1.4:** a per-device
   "Camera source: virtual scene / Mac webcam" setting that rewrites
   config.ini before boot. Not shipped now because it needs the TCC
   permission flow + Info.plist NSCameraUsageDescription and testing across
   macOS privacy states.
2. **Custom frames into the camera HAL** (`virtualscene` poster replacement)
   — the emulator can load custom images into the virtual scene
   (`sceneCamera` console commands / `Toren1BD.posters`). Good for injecting
   static test images; not a live webcam.
3. **v4l2loopback-style virtual camera device** — Linux-only; macOS has no
   supported equivalent (CoreMediaIO DAL plugins were deprecated/hardened;
   Camera Extensions require a signed system extension shipped by the host
   app — heavyweight, out of scope).
4. **scrcpy `--camera-facing`** — mirrors the _device's_ camera to the host
   (wrong direction for this feature); noted for completeness.

## Recommendation

V1.4: implement option 1 (native webcam passthrough) — add
`NSCameraUsageDescription` to Info.plist, a camera-source picker per device,
and `emulator -webcam-list` parsing. Document that Play Integrity-sensitive
apps may still detect the emulated camera pipeline.
