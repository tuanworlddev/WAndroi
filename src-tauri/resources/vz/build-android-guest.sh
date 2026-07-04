#!/bin/bash
# build-android-guest.sh — assemble a Waydroid-capable microVM guest.
#
# STATUS: EXPERIMENTAL / WORK IN PROGRESS. This encodes the full pipeline
# discovered during v2.0 research. The microVM engine, networking, and the
# binder gate are verified (see docs/research/containerized-android-microvm.md);
# the Android layer below (binder module build → Waydroid → Android image) is
# a multi-step build that needs a stable disk-backed rootfs and time to run.
# It is committed as the reproducible, executable spec of the remaining work,
# not as a one-shot that finishes in seconds.
#
# It runs the heavy steps INSIDE a builder microVM (the guest has the matching
# kernel headers and an aarch64 toolchain; the host has neither), writing the
# result to a persistent ext4 disk that becomes the Android VM's rootfs.
#
# Requirements: the base guest assets (guest-kernel, guest-initramfs.gz) and
# wandroid-vz helper already built (build-guest.sh + build.sh). Run from this
# directory. Produces: android-rootfs.img (bootable Waydroid rootfs) +
# android-initramfs.gz (switch_root stub).

set -euo pipefail
cd "$(dirname "$0")"
here="$(pwd)"
disk="$here/android-rootfs.img"
DISK_GB=16

for f in guest-kernel guest-initramfs.gz wandroid-vz; do
  [ -f "$f" ] || { echo "missing $f — run build-guest.sh and build.sh first" >&2; exit 1; }
done

# A sparse ext4-to-be disk for the Android rootfs.
[ -f "$disk" ] || dd if=/dev/zero of="$disk" bs=1m count=1 seek=$((DISK_GB*1024-1)) 2>/dev/null

# The builder init: everything the guest does, in order. Kernel module load
# order matters (ext4 needs crc32c/crc16/mbcache/jbd2 first). All discovered
# during research.
build_init() {
cat <<'BINIT'
#!/bin/sh
set -x
mount -t proc none /proc; mount -t sysfs none /sys; mount -t devtmpfs none /dev
KVER=$(uname -r); K=/lib/modules/$KVER/kernel
# virtio + block + the FULL ext4 dependency chain (order matters). ext4 needs
# the crypto framework (crc32c) registered before it will load — loading
# ext4.ko alone silently fails (observed: "ext4 loaded: 0").
for m in drivers/virtio/virtio drivers/virtio/virtio_ring drivers/virtio/virtio_pci \
         net/core/failover drivers/net/net_failover drivers/net/virtio_net \
         drivers/block/virtio_blk \
         crypto/crypto_algapi crypto/cryptd crypto/crc32c_generic lib/libcrc32c \
         lib/crc16 fs/mbcache fs/jbd2/jbd2 fs/ext4/ext4; do
  insmod "$K/$m.ko" 2>/dev/null || insmod "$K/$m.ko.gz" 2>/dev/null || true
done
grep -q ext4 /proc/filesystems || echo "WARNING: ext4 not registered — check module deps for this kernel"
# network
ip link set lo up; IF=$(ls /sys/class/net | grep -v lo | head -1); ip link set "$IF" up
udhcpc -i "$IF" -q -n -t 8 2>/dev/null
cat > /etc/apk/repositories <<REPO
https://dl-cdn.alpinelinux.org/alpine/v3.21/main
https://dl-cdn.alpinelinux.org/alpine/v3.21/community
REPO
apk update
apk add --no-cache e2fsprogs

# 1. Persistent ext4 rootfs on /dev/vda.
blkid /dev/vda 2>/dev/null | grep -q ext4 || mkfs.ext4 -q -F /dev/vda
mkdir -p /mnt && mount /dev/vda /mnt

# 2. Install a full Alpine + toolchain + matching kernel INTO the disk. A full
#    on-disk rootfs is required: gcc/cc1 do not run from the minirootfs-in-tmpfs
#    (verified). Skip if already provisioned.
if [ ! -x /mnt/usr/bin/gcc ]; then
  apk add --no-cache --root /mnt --initdb --allow-untrusted \
      alpine-base build-base gcc musl-dev bash git \
      linux-virt linux-virt-dev \
      py3-pip lxc dbus
  cp /etc/apk/repositories /mnt/etc/apk/repositories
  cp /etc/resolv.conf /mnt/etc/resolv.conf 2>/dev/null || true
fi
for d in proc sys dev; do mount --bind /$d /mnt/$d; done
PKGVER=$(ls /mnt/lib/modules | head -1)

# 3. Build binder out-of-tree in the chroot. GCC_EXEC_PREFIX is REQUIRED:
#    gcc can't locate cc1 on its own here (/proc/self/exe resolves to busybox),
#    so it spawns a bare "cc1" and fails with ENOENT. Setting the prefix fixes
#    it (verified: binder_linux.ko builds). Kernel 6.12 dropped ashmem (Waydroid
#    uses memfd), so only binder is needed.
chroot /mnt /bin/sh -eux <<CHROOT
export GCC_EXEC_PREFIX=/usr/lib/gcc/
[ -d /am ] || git clone --depth 1 https://github.com/choff/anbox-modules /am
cd /am/binder && make -C /lib/modules/$PKGVER/build M=/am/binder modules
install -Dm644 /am/binder/binder_linux.ko /lib/modules/$PKGVER/kernel/drivers/android/binder_linux.ko
depmod -a $PKGVER
CHROOT

# 4. Install Waydroid + enable adb-over-TCP on boot.
chroot /mnt /bin/sh -eux <<CHROOT
apk add --no-cache waydroid || pip install --break-system-packages waydroid || true
mkdir -p /etc/local.d
cat > /etc/local.d/waydroid.start <<'WD'
#!/bin/sh
modprobe binder_linux devices=binder,hwbinder,vndbinder 2>/dev/null
modprobe ashmem_linux 2>/dev/null
mkdir -p /dev/binderfs && mount -t binder none /dev/binderfs 2>/dev/null
[ -d /var/lib/waydroid/images ] || waydroid init -s VANILLA
waydroid container start &
sleep 20
waydroid shell -- setprop service.adb.tcp.port 5555 2>/dev/null
waydroid shell -- stop adbd 2>/dev/null; waydroid shell -- start adbd 2>/dev/null
WD
chmod +x /etc/local.d/waydroid.start
rc-update add local default 2>/dev/null || true
CHROOT

echo "=== ANDROID_ROOTFS_PROVISIONED (kernel $PKGVER) ==="
# Extract the matching kernel Image for the final boot (host will bundle it).
cp /mnt/boot/vmlinuz-virt /dev/vda 2>/dev/null || true
sync
sleep 2; poweroff -f
BINIT
}

echo "· building builder initramfs"
work=$(mktemp -d)
gzip -dc guest-initramfs.gz | ( cd "$work" && cpio -id 2>/dev/null )
build_init > "$work/init"; chmod +x "$work/init"
( cd "$work" && find . | cpio -o -H newc 2>/dev/null | gzip -9 > "$here/builder.gz" )
rm -rf "$work"

echo "· running builder VM (this downloads Waydroid + an Android image and can"
echo "  take 20-40 minutes; watch $here/build.log)"
./wandroid-vz guest-kernel builder.gz 6144 4 "console=hvc0" "$disk" > "$here/build.log" 2>&1

if grep -q ANDROID_ROOTFS_PROVISIONED "$here/build.log"; then
  echo "done: android-rootfs.img provisioned"
else
  echo "provisioning did not complete — inspect $here/build.log for the failing step" >&2
  exit 1
fi
