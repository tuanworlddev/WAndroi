# WAndroid — Manual QA Checklist

Run on macOS Apple Silicon with the production build (or `npm run tauri dev`).
No prerequisites — WAndroid is self-contained.

## First-run setup (self-contained)

- [ ] Fresh machine simulation: `rm -rf ~/Library/Application\ Support/WAndroid`, mount the DMG, drag to Applications, launch
- [ ] Bundled build: runtime installs automatically (~30-60 s), toast "Android runtime installed", top bar turns green — with Wi-Fi OFF
- [ ] Slim build: setup card asks for license acceptance, downloads ~2 GB with live progress, then ready
- [ ] Settings → Android runtime card lists Emulator / adb / system image(s) with versions
- [ ] Setup wizard appears on first run (no devices); Skip works; does not reappear
- [ ] `~/Library/Application Support/WAndroid/{sdk,avd,logs,wandroid.db,config.toml}` exist; nothing written to `~/.android` or `~/Library/Android`

## Device creation

- [ ] Instances → Create device: image dropdown lists arm64 Google Play images, installed ones marked
- [ ] Create with an **installed** image → done in <30 s, device appears in list and sidebar
- [ ] Create with a **non-installed** image → progress bar shows download percent, then creates (needs network; ~1.5–2.5 GB)
- [ ] `~/Library/Application Support/WAndroid/avd/<avd>.ini` contains real `target=android-XX`
- [ ] `config.ini` has `PlayStore.enabled = yes`, `hw.keyboard = yes`, chosen RAM/cores/resolution
- [ ] Device name with spaces/emoji → sanitized AVD name, no error

## Lifecycle

- [ ] Start → status dot amber "Booting Android…", emulator window opens
- [ ] Status flips to green "running" when Android is fully booted (~15–60 s)
- [ ] Stop → emulator window closes, status gray within ~30 s
- [ ] Restart works
- [ ] Start, then quit & relaunch WAndroid → instance shown as running again (adoption)
- [ ] Kill the qemu process manually (`pkill qemu-system`) → status returns to stopped/error within ~10 s
- [ ] Force stop available while booting

## Play Store (manual account)

- [ ] Apps → Open Play Store → Play Store opens in emulator window
- [ ] Sign in with a real Google account inside the emulator (manual) → works
- [ ] Install a small app from Play Store → appears in Apps list after Refresh

## APK install

- [ ] Apps → Choose APK… with a valid arm64 APK → installs, appears in list
- [ ] Drag & drop an .apk file onto the app → installs
- [ ] Install an x86-only APK → clear error ("no arm64 native code")
- [ ] Launch / Uninstall buttons work per app

## Files

- [ ] Files → Download/Pictures/DCIM/Documents quick folders navigate
- [ ] Upload a file → appears in list with size/date
- [ ] Download it back → byte-identical (verify with `diff`)
- [ ] New folder / Rename / Delete work; file names with spaces OK
- [ ] Breadcrumbs navigate up correctly

## Screenshot / recording / clipboard

- [ ] 📷 Screenshot → preview dialog opens, file in ~/Pictures/WAndroid/
- [ ] "Copy to clipboard" → paste into Preview/Notes shows the image
- [ ] "Show in Finder" reveals the file
- [ ] ⏺ Record 30 s → MP4 saved (no audio — expected), revealed in Finder
- [ ] Send text field → text appears in a focused input on the device

## Multi-instance

- [ ] Create a second device; start both → both run side by side (distinct serials 5554/5556 in Advanced)
- [ ] Resource warning appears when projected RAM > 70 % of host RAM
- [ ] Stop all (with confirmation) stops both
- [ ] Clone a stopped instance → clone boots and works
- [ ] Delete instance (confirmation) removes it and its AVD files

## Game UX

- [ ] Create profile, add WASD preset, Save; profile persists after app restart
- [ ] Capture position ⌖ shows screenshot; clicking sets coordinates
- [ ] Enable mapping + press W with a running game/app → tap fires (watch pointer location in emulator with "Show taps" enabled)
- [ ] Latency disclaimer visible on the page

## Settings & logs

- [ ] Theme dark/light/system switches immediately and persists
- [ ] GPU mode change takes effect on next instance start (check `~/Library/Application Support/WAndroid/logs/emulator-<avd>.log` command line)
- [ ] Developer mode off → raw shell command rejected; on → works
- [ ] Logs page shows entries; search and level filter work
- [ ] Export logs → zip saved and revealed; contains wandroid.log + emulator logs
- [ ] Recent operations panel lists adb/emulator commands with ok/error dots

## Persistence

- [ ] Quit and relaunch → devices, settings, keymap profiles all intact
- [ ] `~/Library/Application Support/WAndroid/` holds db, config, logs

## Embedded display (V1.1)

- [ ] Start a device → Instances row shows "📺 Display"; click → live Android screen appears in-app within ~2 s
- [ ] Clicking/dragging on the canvas taps/swipes Android instantly (compare with the 100-300 ms adb feel)
- [ ] Typing on the keyboard enters text; Enter/Backspace/arrows/Escape(=Back) work
- [ ] Toolbar Back / Home / Recents / Notifications buttons work
- [ ] Fullscreen toggle fills the screen; Esc exits
- [ ] FPS counter rises while interacting (static screen legitimately shows low fps)
- [ ] Navigating away stops the stream (backend log "stream closed"); the native emulator window is unaffected
- [ ] Key-mapping profile with mapping active + stream running → taps land with low latency

## Device experience (V1.3)

- [ ] Copy text on Mac → paste inside Android (stream running, clipboard sync on)
- [ ] Copy text inside Android → paste on Mac
- [ ] Settings → disable clipboard sync → copying no longer crosses
- [ ] Enable notification mirroring → post a test notification (`adb shell cmd notification post -S bigtext -t 'Hi' tag 'Body'`) → macOS notification appears within the polling interval
- [ ] Set GPS coordinates → Google Maps in the emulator shows the location
- [ ] 📷 Camera button opens the camera app (virtual scene)
