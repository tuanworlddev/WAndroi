# WAndroid — Release Checklist

## Before tagging

- [ ] `cargo fmt --check` clean (src-tauri)
- [ ] `cargo clippy --all-targets` — zero warnings
- [ ] `cargo test --lib` — all pass
- [ ] `cargo run --example smoke` — all 18 checks pass (needs SDK + installed image)
- [ ] `npx tsc --noEmit`, `npx eslint .`, `npx prettier --check src` clean
- [ ] Version bumped in `package.json`, `src-tauri/Cargo.toml`, `src-tauri/tauri.conf.json` (all three must match)
- [ ] RELEASE_NOTES.md updated
- [ ] docs/QA_CHECKLIST.md executed on the release build — all critical items pass

## Build

- [ ] `npm run tauri build` succeeds without errors
- [ ] DMG produced at `src-tauri/target/release/bundle/dmg/WAndroid_<version>_aarch64.dmg`
- [ ] `.app` launches from `bundle/macos/`

## Smoke test on the artifact

- [ ] Mount DMG, drag to /Applications, launch (Gatekeeper: unsigned build needs right-click → Open)
- [ ] SDK detected; create + start + stop a device; screenshot works
- [ ] `~/.wandroid/` created with db/config/logs

## Signing / notarization (when distribution starts)

- [ ] Set `bundle.macOS.signingIdentity` in tauri.conf.json (Developer ID)
- [ ] Notarize with `xcrun notarytool` and staple
- [ ] Verify `spctl -a -vv WAndroid.app`
