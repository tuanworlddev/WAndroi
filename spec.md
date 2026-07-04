You are the lead engineer for a desktop Android emulator manager project.

Project goal:
Build a production-quality desktop app that serves as an intelligent,
developer-friendly manager for official Android Emulator instances.
Think of it as the "control panel" of LDPlayer/BlueStacks, but using the
official Android Emulator as the backend instead of a custom hypervisor.
This means the emulator will run in its own window (like a real device),
while our app handles instance lifecycle, app management, file transfers,
and productivity features.

Product name: WAndroid

Target platform:
Phase 1 target is macOS Apple Silicon (ARM64).
Later support Windows and Linux, but do not implement them until the macOS
version is stable and all core tests pass.

Core product requirements:
* Manage official Android Emulator instances (AVDs).
* Support the most recent Android version that offers an **arm64-v8a**
  Google Play system image (expected API 31+, not API 29 x86).
* Allow users to open Google Play Store and log in manually.
* Allow installing APK files manually (drag & drop or file picker).
* Support copying files from host to Android and Android to host.
* Support launching installed apps and games.
* Support taking screenshots.
* Support multiple emulator instances with resource warnings.
* Offer a clean desktop UI similar to a lightweight manager dashboard.
* Include a "Game UX" module with key mapping, but clearly document
  that input is routed via ADB (higher latency than native bridges).

Important legal/technical constraint:
Do NOT bundle Google Play Services, Google Play Store, GMS, or any
unofficial Google apps. Use only the official Android SDK, official
Android Emulator, and official Google Play system image installed
through the user’s Android SDK. Do NOT implement Google account bypass,
Play Integrity bypass, SafetyNet bypass, or any evasion feature.

Preferred stack:
* Desktop: Tauri (latest stable)
* Frontend: React + TypeScript + TailwindCSS
* Backend/core: Rust
* Local database: SQLite (file located at ~/.wandroid/wandroid.db)
* Android control: adb, emulator CLI, avdmanager, sdkmanager
* Config: TOML (settings file at ~/.wandroid/config.toml)
* Logging: structured logs (JSON lines) written to ~/.wandroid/logs/
* Tests: Rust unit tests + frontend tests where useful + manual test checklist

Repository instructions:
If the repo is empty, initialize the project using `npm create tauri-app`.
If the repo already has code, inspect it first and continue safely.
Do NOT delete user files without explicit reason.
Commit logically after each completed phase if git is available.

Development mode:
Work as a complete engineering team inside one Claude Code session:
* planner
* architect
* Rust backend engineer
* frontend engineer
* QA engineer
* reviewer
* release engineer

Always follow this loop:
1. Inspect current repo.
2. Create/update an implementation plan (docs/IMPLEMENTATION_PLAN.md).
3. Implement the smallest complete slice.
4. Run formatting (cargo fmt, prettier), linting (cargo clippy, eslint),
   type checks (tsc), and tests (cargo test).
5. Fix all errors and warnings before proceeding.
6. Manually verify with real CLI commands wherever possible (adb, emulator).
7. Write a progress report in docs/PROGRESS_REPORT.md.
8. Continue to the next slice until the product is complete.

Do NOT stop after scaffolding. Continue implementing until all phases
below are completed or blocked by a real external limitation. If blocked,
document the exact blocker, the command that failed, the error output,
and the next action required.

==================================================
PHASE 0 — Research and validation (macOS Apple Silicon)
==================================================
Create docs/research/ folder with:
* android-emulator-apple-silicon.md
* android-google-play-arm64-images.md
* adb-commands-reference.md
* known-limitations.md

Validate and document (using actual local commands if SDK is available):
* How to detect Android SDK on macOS (ANDROID_HOME, ~/Library/Android/sdk).
* Locate adb, emulator, avdmanager, sdkmanager.
* List installed system images with `sdkmanager --list`.
* Filter for **arm64-v8a** Google Play system images.
* Determine the lowest API level that provides an arm64 Google Play image
  (likely API 31+). Document if API 29 arm64 Google Play is missing.
* If API 29 arm64 is missing, specify our default as the lowest available
  arm64 Google Play image (e.g., API 33).
* Test GPU modes: `-gpu host` (Metal) and `-gpu swiftshader_indirect`.
  Document which one works and yields better performance.
* List existing AVDs.
* Create an arm64 Google Play AVD via `avdmanager create avd`.
* Start the emulator and record boot time.
* Wait for boot completed (`adb wait-for-device`, `getprop sys.boot_completed`).
* Open Play Store via `adb shell am start`.
* Install an APK.
* Push/pull files to/from /sdcard/Download.
* Take a screenshot using `adb exec-out screencap`.

Save all findings with exact commands and outputs.
This phase must be completed before any code is written.

==================================================
PHASE 1 — Tauri app skeleton with realistic layout
==================================================
Create Tauri desktop app with React, TypeScript, TailwindCSS.
The UI must reflect the reality that the emulator runs in a **separate
window**. The main content area will NOT embed the Android screen in v1.
Instead, it shows instance status, controls, screenshots, and logs.

UI layout:
* Left sidebar with app logo/name.
* Sidebar section for emulator instances (list with status dots).
* Main content area (Dashboard / Instance details / Apps / Files / Settings).
* Top status bar showing Android SDK status (ready/missing).
* Bottom log drawer (collapsible).

Pages to implement:
* Dashboard (summary of instances, quick actions)
* Instances (list, create, delete, clone)
* Apps (install, list, launch, uninstall)
* Files (browse, upload, download)
* Settings (SDK path, defaults)
* Logs (view, export)

Use clean modern UI (neutral gray palette, subtle shadows, rounded corners).
Make it responsive but optimized for 1200px+ wide screens.
Smooth but fast transitions (150ms ease-out).
Do NOT expose overly technical details on main screens; keep them in Logs.

==================================================
PHASE 2 — Android SDK detector
==============================
Implement Rust module: src-tauri/src/core/android_sdk.rs
Must detect:
* ANDROID_HOME / ANDROID_SDK_ROOT env vars
* ~/Library/Android/sdk
* adb, emulator, avdmanager, sdkmanager paths
* SDK version (from platform-tools)
* Java/JDK if required (check JAVA_HOME)

Expose Tauri commands:
* get_android_sdk_status()
* refresh_android_sdk_status()
* set_android_sdk_path(path) -> persists to config file

Frontend:
* Show SDK status card on Dashboard.
* If SDK missing, show step-by-step setup guide (with links).
* If individual binaries missing, show exact missing components.
* Allow manual SDK path selection via folder picker.

Acceptance: App can detect and persist custom SDK location.
Green/red status indicator works correctly.

==================================================
PHASE 3 — Local database and instance model
===========================================
Implement SQLite (using rusqlite) with this schema:

instances:
  id TEXT PRIMARY KEY (UUID)
  name TEXT NOT NULL
  avd_name TEXT NOT NULL
  android_version TEXT
  api_level INTEGER
  system_image TEXT
  resolution_width INTEGER
  resolution_height INTEGER
  dpi INTEGER
  ram_mb INTEGER
  cpu_cores INTEGER
  adb_serial TEXT          -- e.g., "emulator-5554"
  emulator_pid INTEGER     -- process ID when running
  status TEXT              -- "stopped", "booting", "running", "error"
  created_at TEXT
  updated_at TEXT

settings:
  key TEXT PRIMARY KEY
  value TEXT

Expose Tauri commands:
* list_instances() -> Vec<Instance>
* create_instance_record(data) -> Instance
* update_instance(id, data)
* delete_instance_record(id)
* get_settings() -> HashMap
* update_setting(key, value)

Acceptance: CRUD works, data persists across restart.

==================================================
PHASE 4 — AVD manager (arm64 aware)
===================================
Implement Rust module: src-tauri/src/core/avd_manager.rs
Functions:
* list_system_images() -> only arm64 Google Play images by default
* list_avds()
* create_avd(name, config) -> uses avdmanager
* delete_avd(name)
* clone_avd(source, target)
* get_avd_config(name)

create_avd must:
* Default to the lowest arm64 Google Play API level (from Phase 0 research).
* Allow users to select API level if multiple exist.
* Install missing system image via `sdkmanager` with live progress parsing.

Frontend "Create Device" modal:
* Android version selector (populated from real images).
* Device name input.
* Resolution presets: Phone 1080x1920, Tablet 1600x2560, Custom.
* RAM selector (1-16 GB).
* CPU cores selector (1-8).
* DPI selector.
* Create button with progress bar (downloading image + creating AVD).
* Clear error messages with actionable fix instructions.

Acceptance: User can create an arm64 Google Play AVD fully from UI.

==================================================
PHASE 5 — Emulator lifecycle manager
====================================
Implement Rust module: src-tauri/src/core/emulator_manager.rs
Functions:
* start_instance(instance_id) -> spawns `emulator -avd <name> -gpu host`
  (or swiftshader if host fails) in separate process.
* stop_instance(instance_id) -> adb -s <serial> emu kill
* get_running_devices() -> parse `adb devices`
* wait_for_boot(serial, timeout_secs) -> polls sys.boot_completed
* health_check(instance_id) -> pings adb, returns status
* force_stop(instance_id) -> kill process if stuck

Start command config:
* Normal window (default, separate window).
* GPU mode from settings (host or swiftshader_indirect).
* RAM and CPU from instance config.
* Capture PID and ADB serial after launch, update DB.

Frontend:
* Start/Stop/Restart buttons.
* Boot progress indicator (spinner + "Booting Android...").
* Live status badges (green=running, yellow=booting, gray=stopped, red=error).
* Device serial shown in Advanced section.
* "Stop All" button with confirmation.

Acceptance: Full start/stop/status cycle works. Health check catches
disconnected ADB and updates UI. Stuck processes can be force-killed.

==================================================
PHASE 6 — ADB controller
========================
Implement Rust module: src-tauri/src/core/adb.rs
All functions take serial and perform error handling.

Functions:
* list_devices()
* shell_command(serial, cmd)
* install_apk(serial, apk_path) -> parse install result
* uninstall_package(serial, package)
* push_file(serial, host, remote)
* pull_file(serial, remote, host)
* screenshot(serial, output_path)
* launch_package(serial, package)
* list_installed_packages(serial)
* get_prop(serial, prop)

Expose these as Tauri commands grouped under a single `adb` namespace.
Do NOT expose arbitrary shell execution; keep that behind developer_mode
setting.

Acceptance: APK install, file push/pull, screenshot, and app launch
all work reliably from the UI.

==================================================
PHASE 7 — Apps page
===================
Frontend Apps page:
* Dropdown to select running instance.
* "Open Play Store" button (launches com.android.vending).
* Install APK: file picker button + drag-and-drop zone.
* List installed apps (icon if extractable, package name, version).
* Launch / Uninstall buttons per app.
* Refresh button.

Backend:
* Extract basic APK info (package name) using aapt if available,
  or fall back to parsing after install via adb.

Acceptance: Full app lifecycle (install, list, launch, uninstall)
works end-to-end.

==================================================
PHASE 8 — File Manager page
===========================
Frontend Files page:
* Instance selector.
* Quick-access folders: Download, Pictures, DCIM, Documents.
* Breadcrumb navigation.
* File list with name, size, date.
* Upload button (host -> Android).
* Download button (Android -> host).
* Delete, Rename, New Folder buttons.
* Progress bar for large transfers.

Backend:
* Use `adb shell ls -la` for listing, parse output safely.
* Use `adb push/pull` for transfers.
* Show transfer speed if feasible.

Acceptance: Bidirectional file transfer works. Folder navigation
feels responsive.

==================================================
PHASE 9 — Screenshot, recording, and clipboard
==============================================
Implement:
* Take screenshot -> saves to ~/Pictures/WAndroid/ by default.
* Preview screenshot in UI (full-resolution dialog on click).
* "Copy to clipboard" button for screenshot (macOS clipboard).
* Screen recording: use `adb shell screenrecord` for short clips.
  Document limitation (no audio, max 3 minutes without workaround).
* Clipboard: implement "Send text to device" using `adb shell input text`
  or `adb shell cmd clipboard set`. Document latency limitation.

Acceptance: Screenshot pipeline works end-to-end. Recording is functional
but documented as limited. Clipboard push works for short text.

==================================================
PHASE 10 — Multi-instance manager
=================================
Implement:
* Create 2+ instances from UI.
* Start multiple instances simultaneously.
* Per-instance resource monitor (estimate RAM/CPU usage).
* Warning dialog if user tries to start more instances than
  recommended (e.g., > 2 on 16GB RAM).
* "Stop All" button.
* Clone instance (copy AVD files via avdmanager or manual .avd copy).
* Delete instance with confirmation and optional AVD deletion.

Acceptance: Two instances can run side-by-side. Resource warnings
appear appropriately. Clone works or documents a clear limitation.

==================================================
PHASE 11 — Game UX (key mapping)
================================
Implement first version:
* Per-package key mapping profiles stored in SQLite.
* UI to create a new profile: pick package, then add mappings.
* Mapping types:
  - Key press -> adb input tap x y
  - Key press -> adb input swipe x1 y1 x2 y2 duration
  - Key hold -> repeated tap (for directional pads)
* WASD preset for common mobile games.
* Save / Load / Delete profile.
* "Capture position" helper: overlay crosshair on a screenshot
  to pick coordinates visually.

Important note in UI and docs:
"Input is routed via ADB commands and may have 100-300ms latency.
This is suitable for casual games but not competitive real-time gaming."

Acceptance: User can map keys, save profiles, and trigger taps/swipes
via keyboard. UI is intuitive.

==================================================
PHASE 12 — Embedded display: research only
==========================================
Do NOT attempt to implement embedded rendering in this version.
Instead, research and produce:
* docs/research/embedded-display-macos.md

Investigate:
* Can we use scrcpy to stream the emulator's screen into a Tauri
  window? (scrcpy uses adb screen copy + H.264 encoding — viable.)
* Can we embed the emulator's native window? (Likely no on macOS
  without private APIs.)
* What is the latency of scrcpy-in-Tauri? (Test with scrcpy --no-window.)
* Is there a Rust library for scrcpy protocol? (androidscreencast, etc.)

Document findings and provide a clear v2 implementation plan.
This phase produces a report, not code.

==================================================
PHASE 13 — Settings and setup wizard
====================================
First-run wizard (launches if no SDK detected):
* Welcome screen.
* Detect or select Android SDK path.
* Verify adb, emulator, avdmanager, sdkmanager exist.
* Check for arm64 Google Play system image; if missing, offer to install.
* Show download progress for system image.
* Create first device (with suggested name "My Device").

Settings page (accessible anytime):
* SDK path (with "Detect" button).
* Default RAM, CPU cores, resolution, DPI.
* Screenshot save folder.
* Download folder for file transfers.
* "Developer mode" toggle (enables advanced logs and raw shell).
* Theme preference (light/dark/system) — implement dark mode using
  Tailwind's dark: variants.

Acceptance: New user can go from zero to a working emulator without
reading external documentation.

==================================================
PHASE 14 — Error handling and logging
=====================================
Implement:
* Centralized error types in Rust (thiserror).
* User-friendly error messages for common failures:
  - "Android SDK not found. Please install it or set the path."
  - "ADB connection lost. Try restarting the emulator."
  - "APK install failed: [reason]"
* Technical details in expandable "Details" section (collapsible).
* Structured JSON logging to ~/.wandroid/logs/wandroid.log.
* Log viewer page with search and filter.
* "Export Logs" button (zips log folder).
* Operation history sidebar (last 50 adb/emulator commands with status).

Acceptance: Every error provides actionable guidance. Logs are
comprehensive and exportable for support.

==================================================
PHASE 15 — Packaging for macOS
==============================
* Tauri production build via `tauri build`.
* Generate DMG installer.
* App icon (create a simple but professional icon, or placeholder).
* Set bundle identifier (com.wandroid.app).
* Version number in Cargo.toml, tauri.conf.json, and package.json.
* Generate RELEASE_NOTES.md.
* README.md with:
  - Project description
  - Prerequisites (Android SDK)
  - Installation steps
  - Setup wizard walkthrough
  - Known limitations
  - Screenshots (use actual app screenshots)

Acceptance: `tauri build` succeeds without errors. DMG installs and
launches on a clean Mac (minus SDK dependency). Core features work
in production build.

==================================================
PHASE 16 — Tests and manual QA
==============================
Create:
* docs/QA_CHECKLIST.md (detailed step-by-step manual test plan)
* docs/RELEASE_CHECKLIST.md (pre-release verification steps)

Automated tests:
* Rust unit tests for android_sdk detection (mock env vars).
* Rust unit tests for adb command builder (no device needed).
* Rust unit tests for AVD name validation.
* Database CRUD integration tests (in-memory SQLite).
* Frontend component render tests (if vitest/jest is configured).

Manual QA checklist (must be executed by the human):
- [ ] Launch app, detect SDK
- [ ] Create arm64 Google Play AVD via UI
- [ ] Download system image (if needed)
- [ ] Start emulator, observe boot
- [ ] Open Play Store from app
- [ ] Install APK via drag & drop
- [ ] Launch installed app
- [ ] Push file to /sdcard/Download
- [ ] Pull file from /sdcard/Download
- [ ] Take screenshot
- [ ] Stop emulator
- [ ] Create second instance
- [ ] Clone instance
- [ ] Delete instance
- [ ] Export logs
- [ ] Production build launches and core features work

==================================================
Definition of done
==================
The project is complete when:
- [ ] macOS DMG builds successfully.
- [ ] Android SDK detection works (auto + manual).
- [ ] Arm64 Google Play AVD creation works end-to-end.
- [ ] Emulator start/stop lifecycle is stable.
- [ ] Play Store can be opened.
- [ ] User can log in to Google manually inside emulator.
- [ ] APK install/uninstall works.
- [ ] App/game launch works.
- [ ] File push/pull works.
- [ ] Screenshot and basic screen recording work.
- [ ] Multi-instance management works (2+ instances).
- [ ] Key mapping profiles can be created, saved, and used.
- [ ] Settings persist across restarts.
- [ ] Logs are comprehensive and exportable.
- [ ] README explains setup and limitations clearly.
- [ ] QA checklist is complete and all critical items pass.
- [ ] Known limitations are documented in docs/research/known-limitations.md.

Final report required:
At the end, produce FINAL_REPORT.md with:
* Completed features
* Commands used for verification
* Tests run and their results
* Manual QA results (or instructions for the human to fill them)
* Known limitations
* Screenshots (if rendering context allows)
* Recommended next steps for v2 (embedded display, native input bridge)

Start now by inspecting the repository and creating an implementation
plan. Then begin Phase 0 and continue phase by phase. Do not skip
research — it is the foundation of the entire project.