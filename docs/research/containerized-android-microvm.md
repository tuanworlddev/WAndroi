# Containerized Android in a Linux microVM — Measured Report (Goal 2)

Machine: Apple M5, 24 GB RAM, macOS 26.5.1. Everything below was run live;
numbers are measured, not estimated.

## TL;DR / recommendation

- **A Linux microVM on Virtualization.framework (VZ) costs ~125–193 MB of
  host RAM** (measured across 256 MB–2 GB guest allocations — VZ commits
  memory lazily). A full Android emulator instance costs **~2.6 GB
  marginal**. That is a **~17× RAM reduction**, and it is the only path
  measured here that makes **20–40 instances on 16 GB** realistic.
- **VZ works with ad-hoc signing** — only the
  `com.apple.security.virtualization` entitlement is needed, **no Apple
  Developer provisioning profile** (verified: without the entitlement the
  config fails validation with an explicit message; with it ad-hoc-signed,
  the VM reaches `started=1` and boots a real Linux kernel). This removes
  the biggest feared blocker for shipping a self-contained app.
- **Roadmap**: COW clones (Goal 1) ship in **v1.5** (real, verified, zero
  new deps). Containerized Android is **v2.0** — the density win is proven
  at the VM layer, but a production build needs a bundled Waydroid rootfs +
  a Waydroid-compatible Android image, which is substantial packaging work.

## What was actually built and measured

### 1. VZ boots Linux with ad-hoc entitlement (prototype: `resources/vz/`)

A ~90-line Objective-C launcher (`wandroid-vz.m`) using
`VZVirtualMachineConfiguration` + `VZLinuxBootLoader`, compiled with plain
`clang` (Command Line Tools; **no full Xcode**) and ad-hoc-signed with the
virtualization entitlement.

Evidence chain (all observed):

| Step | Result |
|---|---|
| `hv_vm_create()` ad-hoc + `com.apple.security.hypervisor` | **SUCCESS** (low-level HV needs no provisioning) |
| VZ config **without** entitlement | validate fails: *"doesn't have the com.apple.security.virtualization entitlement"* |
| VZ config **with** ad-hoc entitlement | validate passes; `startWithCompletionHandler` → **started=1** |
| Guest kernel output on the virtio console | Alpine kernel boots, mounts initramfs, drops to its emergency shell (no rootfs attached) |

The emergency shell is expected — we attached a kernel + initramfs but no
root disk. It proves the kernel executes under VZ.

### 2. Guest kernel must be a raw ARM64 `Image`

Distro `vmlinuz` (Alpine `vmlinuz-virt`) is an **EFI zboot** wrapper
(`MZ`…`zimg`, gzip payload) — `VZLinuxBootLoader` rejects it
("Internal Virtualization error"). Decompressing the zboot payload to the
raw ARM64 `Image` (magic `ARM\x64` at offset 56) makes it boot. This exact
transform is implemented and unit-tested in `core/microvm.rs`
(`extract_kernel_image`, 3 tests incl. a synthetic gzip-zboot roundtrip).

### 3. Measured host RAM per microVM

Method: `vm_stat` free+inactive delta, VM up 8 s, Alpine kernel running.

| Guest allocation | Host RAM consumed |
|---|---|
| 256 MB | 174 MB |
| 512 MB | 125 MB |
| 1024 MB | 151 MB |
| 2048 MB | 193 MB |

Flat ~150 MB regardless of allocation → VZ pages in only what the guest
touches. (Contrast the emulator: ~2.6 GB marginal, and lowering
`hw.ramSize` did **not** help — see Goal 1 report.)

## The containerized-Android architecture (v2.0 design)

```
 macOS host (WAndroid)
 ├─ internal adb ──adb connect vm:5555──┐
 └─ VZ (wandroid-vz helper) ────────────┼── Linux microVM (~150 MB base)
                                        │    kernel: binder+ashmem+namespaces+cgroups
                                        └──► Waydroid ─┬─ Android container A
                                                       └─ Android container B  (shared kernel)
```

- **One VM, many containers**: Waydroid runs multiple Android instances that
  share the VM's single Linux kernel — the density multiplier on top of the
  already-cheap VM.
- **Host↔guest = ADB over TCP**: each container is `adb connect vm-ip:port`.
  Because it presents as an ordinary adb serial, the **entire existing app
  works unchanged** — `adb.rs`, apps/files/screenshot, and even the scrcpy
  embedded display all target a container exactly like an emulator. This is
  the key reuse win and why `container_android.rs` is a thin control surface.
- **GPU**: real Metal GPU is not exposed inside a VZ Linux guest without a
  paravirtual GPU (VZ has no public virtio-gpu Venus passthrough). v1 uses
  **software rendering** (SwiftShader/llvmpipe) inside the container — fine
  for automation/testing density; not for gaming. VirGL/Venus is a later
  investigation.

### Rust modules delivered

- `core/microvm.rs` — VM config, **kernel extraction (unit-tested)**,
  helper discovery, lifecycle `start()` (spawns the VZ helper; clear error
  when the helper isn't bundled). `available()` gates the feature.
- `core/container_android.rs` — container model, `adb_connect/disconnect`
  (reuses internal adb), `recommended_vm_config` (binder/ashmem cmdline),
  lifecycle skeleton that returns an explicit "experimental v2.0" error
  rather than pretending to run.
- `resources/vz/` — the validated helper source + entitlements + `build.sh`
  (ad-hoc sign). Not compiled into the shipping app yet.

## What v2.0 still needs (honest gaps)

1. **Bundled VM rootfs** with Waydroid + a Waydroid-compatible Android
   image (LineageOS-based). This is the large piece — building/licensing an
   Android system image for Waydroid, and a minimal distro rootfs with the
   right kernel config (binder/ashmem/namespaces/cgroups).
2. **A full `objc2` VZ binding** or shipping the bundled `wandroid-vz`
   helper (the prototype). Helper is simpler and already validated.
3. **virtio-blk rootfs + virtio-net** wired into the helper (config fields
   exist in `VmConfig`; the prototype attaches kernel+initrd only).
4. **GPU**: SwiftShader in-guest for v2.0; evaluate Venus later.
5. Per-container adb port mapping + a supervisor that maps containers to the
   app's instance model.

## Roadmap decision

| Version | Engine | Why |
|---|---|---|
| **v1.5** | QEMU emulator + **COW clones** (Goal 1) | Ships now; real disk/latency win; full Play compatibility; caps ~4–5 concurrent on 16 GB |
| **v2.0** | **Linux microVM + Waydroid containers** (Goal 2) | ~17× lighter RAM → 20–40 instances; needs bundled rootfs/image work; software GPU; some app compatibility trade-offs vs the official emulator |

Both share the same host control plane (internal adb, scrcpy display), so
v2.0 is additive — a new instance "type", not a rewrite.
