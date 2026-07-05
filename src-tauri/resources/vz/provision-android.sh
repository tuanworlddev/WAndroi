#!/bin/sh
# One-shot Android rootfs provisioning, run as the init of a builder microVM
# (binder kernel + Alpine live initramfs). Builds a Debian arm64 rootfs on
# /dev/vda with Waydroid + a downloaded Android image, then powers off — the
# disk persists and container_android boots it later via switch_root.
#
# macOS can't run debootstrap/Waydroid, so this runs INSIDE a VM. Emits
# `PROGRESS <pct> <message>` lines that provisioning.rs maps to a 0-100 bar,
# and `PROVISION_COMPLETE` / `PROVISION_FAIL <step>` terminal markers.
set +e
exec 2>&1
mount -t proc none /proc 2>/dev/null
mount -t sysfs none /sys 2>/dev/null
mount -t devtmpfs none /dev 2>/dev/null

fail() { echo "PROVISION_FAIL $1"; sync; poweroff -f; }

echo "PROGRESS 3 Bringing up network"
ip link set lo up
IF=$(ls /sys/class/net | grep -v lo | head -1)
ip link set "$IF" up
udhcpc -i "$IF" -q -n -t 12 2>/dev/null
ip -4 addr show "$IF" 2>/dev/null | grep -q 'inet ' || fail network
printf 'https://dl-cdn.alpinelinux.org/alpine/v3.21/main\nhttps://dl-cdn.alpinelinux.org/alpine/v3.21/community\n' > /etc/apk/repositories
apk update >/dev/null 2>&1
apk add --no-cache e2fsprogs debootstrap iptables >/dev/null 2>&1 || fail apk-tools

echo "PROGRESS 8 Formatting rootfs disk"
mkfs.ext4 -F -q /dev/vda 2>/dev/null || fail mkfs
mkdir -p /mnt
mount /dev/vda /mnt || fail mount

echo "PROGRESS 15 Bootstrapping Debian base (this takes a few minutes)"
debootstrap --arch=arm64 --no-check-gpg \
  --include=ca-certificates,curl,gnupg,python3,iproute2 \
  bookworm /mnt http://deb.debian.org/debian 2>&1 | tail -2
[ -x /mnt/bin/bash ] || fail debootstrap

# chroot mounts for the install phase
for d in proc sys dev dev/pts; do mkdir -p /mnt/$d; done
mount -t proc none /mnt/proc 2>/dev/null
mount -t sysfs none /mnt/sys 2>/dev/null
mount --bind /dev /mnt/dev 2>/dev/null
mount -t devpts none /mnt/dev/pts 2>/dev/null
mkdir -p /mnt/dev/binderfs
mount -t binder none /mnt/dev/binderfs 2>/dev/null
cp /etc/resolv.conf /mnt/etc/resolv.conf 2>/dev/null

echo "PROGRESS 45 Installing Waydroid, LXC and the headless compositor"
chroot /mnt /bin/bash -c '
  set -e
  export DEBIAN_FRONTEND=noninteractive
  curl -s https://repo.waydro.id | bash 2>&1 | tail -1
  apt-get update 2>&1 | tail -1
  # sway (+xwayland) is the wlroots compositor Waydroid renders into so wayvnc
  # can screen-copy it for the embedded display (Waydroid has no H.264 encoder
  # for scrcpy). weston/seatd stay for the seat manager + fallback.
  apt-get install -y --no-install-recommends \
    waydroid lxc python3 dbus dbus-x11 weston seatd iptables socat \
    sway wayvnc xwayland 2>&1 | tail -1
  command -v waydroid >/dev/null && command -v sway >/dev/null && command -v wayvnc >/dev/null
' || fail waydroid-install

echo "PROGRESS 65 Downloading the Android image (~1 GB, this takes a while)"
chroot /mnt /bin/bash -c '
  set -e
  waydroid init -s VANILLA 2>&1 | tail -3
  [ -f /var/lib/waydroid/images/system.img ]
' || fail android-image

echo "PROGRESS 92 Finalizing container config"
chroot /mnt /bin/bash -c '
  set +e
  # Pre-generate the base LXC config offline, then bake the two config tweaks
  # the Android container needs (cgroup writable + /dev/hw_random from hwrng).
  [ -f /var/lib/waydroid/lxc/waydroid/config ] || waydroid upgrade -o 2>&1 | tail -1
  sed -i "s/cgroup:ro/cgroup:rw:force/" /var/lib/waydroid/lxc/waydroid/config 2>/dev/null
  grep -q dev/hw_random /var/lib/waydroid/lxc/waydroid/config 2>/dev/null || \
    echo "lxc.mount.entry = /dev/hwrng dev/hw_random none bind,create=file,optional 0 0" >> /var/lib/waydroid/lxc/waydroid/config
'

sync
echo "PROGRESS 100 Provisioning complete"
echo "PROVISION_COMPLETE"
sync
poweroff -f
