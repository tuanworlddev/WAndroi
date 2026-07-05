# arm64-v8a Google Play System Images — Availability Survey

Source: `sdkmanager --list` (stable channel), 2026-07-04.

## Key answers

- **Lowest API level with an arm64-v8a `google_apis_playstore` image: API 28.**
  The spec expected API 31+ to be the floor; in reality Google publishes
  `system-images;android-28;google_apis_playstore;arm64-v8a` (and 29, 30, …).
  API 29 arm64 Google Play **does exist** (rev 9).
- **Most recent stable: `android-37.1` (Android 17, API 37)** — published only as
  `google_apis_playstore_ps16k` (16 KB page size) for arm64.
- **WAndroid default: the newest installed arm64 Play image, else `android-36`**
  (`google_apis_playstore`, integer target — avoids the `target=android-0`
  avdmanager bug described in android-emulator-apple-silicon.md; the bug is
  patchable, so dot-versioned images remain selectable).

## Full stable list (arm64-v8a, google_apis_playstore*)

| Package                                                       | API      | Notes                               |
| ------------------------------------------------------------- | -------- | ----------------------------------- |
| android-28;google_apis_playstore                              | 28       | oldest arm64 Play image             |
| android-29;google_apis_playstore                              | 29       | exists (spec doubted this)          |
| android-30;google_apis_playstore                              | 30       |                                     |
| android-31;google_apis_playstore                              | 31       |                                     |
| android-32;google_apis_playstore                              | 32       |                                     |
| android-33;google_apis_playstore (+ext4, ext5)                | 33       |                                     |
| android-34;google_apis_playstore (+ext8/10/11/12)             | 34       |                                     |
| android-35;google_apis_playstore (+ext14/15, _ps16k, _tablet) | 35       |                                     |
| android-36;google_apis_playstore (+ext18/19, _ps16k)          | 36       | newest integer target               |
| android-36.1;google_apis_playstore (+_ps16k)                  | 36 (QPR) | dot target — needs .ini patch       |
| android-37.0 / android-37.1;google_apis_playstore_ps16k       | 37       | Android 17; **ps16k only** on arm64 |

Filter used:

```
sdkmanager --list 2>/dev/null | grep -E "google_apis_playstore.*arm64" | sort -u
```

Image already installed on the test machine:
`system-images;android-37.1;google_apis_playstore_ps16k;arm64-v8a`
(validated end-to-end: boots in 36 s, Play Store present, `ro.build.version.sdk` = 37,
`ro.product.cpu.abi` = arm64-v8a).

## Notes

- `_ps16k` = 16 KB page size builds; they run natively on Apple Silicon (16 KB host
  pages) and are the only arm64 flavor for android-37.x.
- Install command (used by WAndroid with `--verbose` progress parsing):
  `sdkmanager "system-images;android-36;google_apis_playstore;arm64-v8a"`
  (~1.5–2.5 GB download; licenses must be accepted with `--licenses` or piped "y").
- Play Store sign-in is manual by design: the user logs into their own Google
  account inside the emulator window. No GMS bundling, no bypasses — the image is
  Google's official Play build delivered through the user's own SDK.
