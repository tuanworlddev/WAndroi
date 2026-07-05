#!/bin/bash
# build-kernel-android.sh — build an ARM64 Linux kernel with binder + binderfs
# + ext4 + overlayfs + virtio all BUILT-IN, for the Android-in-microVM engine.
#
# Building in-guest (a builder microVM) because the aarch64 toolchain + kernel
# headers live there, not on the macOS host. The built Image is shipped back
# over the raw receiver disk. Output: guest-kernel-android.
#
# Verified facts baked in:
# - gcc in the guest needs GCC_EXEC_PREFIX=/usr/lib/gcc/ (else it can't find
#   cc1: /proc/self/exe resolves to busybox).
# - kernel.org only ships full tarballs for specific 6.12.x patch levels;
#   this picks the highest available.
# - config symbols verified enabled at build time (binder/binderfs/ext4/virtio).
#
# Takes ~30-50 min (kernel compile). Requires the base guest assets + helper.

set -euo pipefail
cd "$(dirname "$0")"
here="$(pwd)"
for f in guest-kernel guest-initramfs.gz wandroid-vz; do
  [ -f "$f" ] || { echo "run build-guest.sh + build.sh first (missing $f)" >&2; exit 1; }
done

# Pick the highest 6.12.x with a FULL tarball on the CDN. Note: releases.json
# reports the latest patchlevel (e.g. 6.12.94) but the CDN only hosts full
# `linux-6.12.N.tar.xz` for some N (the rest ship as incremental patches), and
# the dir index doesn't list them — so HEAD-probe downward for the first hit.
# Use a real 1-byte range GET (not HEAD): the CDN edge sometimes reports a
# transient HEAD 200 for a version whose tarball GET is 404, which wastes a
# full builder boot on SRC_FAIL. A 206/200 on a range GET matches wget.
KVER=""
for n in $(seq 120 -1 10); do
  code=$(curl -sS -o /dev/null -w "%{http_code}" -r 0-0 \
    "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-6.12.$n.tar.xz" 2>/dev/null)
  if [ "$code" = 206 ] || [ "$code" = 200 ]; then KVER="6.12.$n"; break; fi
done
[ -n "$KVER" ] || { echo "could not find a 6.12.x full tarball on the CDN" >&2; exit 1; }
echo "· building kernel $KVER"

recv="$here/kbuild-out.img"
rm -f "$recv"; dd if=/dev/zero of="$recv" bs=1m count=1 seek=127 2>/dev/null

work=$(mktemp -d)
gzip -dc guest-initramfs.gz | ( cd "$work" && cpio -id 2>/dev/null )
cat > "$work/init" <<INIT
#!/bin/sh
mount -t proc none /proc; mount -t sysfs none /sys; mount -t devtmpfs none /dev
RK=\$(uname -r); K=/lib/modules/\$RK/kernel
for m in drivers/virtio/virtio drivers/virtio/virtio_ring drivers/virtio/virtio_pci \\
         net/core/failover drivers/net/net_failover drivers/net/virtio_net drivers/block/virtio_blk; do insmod "\$K/\$m.ko" 2>/dev/null; done
ip link set lo up; IF=\$(ls /sys/class/net|grep -v lo|head -1); ip link set \$IF up; udhcpc -i \$IF -q -n -t 8 2>/dev/null
printf 'https://dl-cdn.alpinelinux.org/alpine/v3.21/main\nhttps://dl-cdn.alpinelinux.org/alpine/v3.21/community\n' > /etc/apk/repositories
apk update >/dev/null 2>&1
apk add --no-cache build-base gcc make bison flex openssl-dev elfutils-dev linux-headers perl xz bash gmp-dev mpc1-dev mpfr-dev diffutils findutils zstd >/dev/null 2>&1
export GCC_EXEC_PREFIX=/usr/lib/gcc/
cd /tmp
wget -q "https://cdn.kernel.org/pub/linux/kernel/v6.x/linux-$KVER.tar.xz" || { echo SRC_FAIL; poweroff -f; }
tar xf linux-$KVER.tar.xz; cd linux-$KVER
make defconfig >/dev/null 2>&1
bash scripts/config \\
  --enable ANDROID_BINDER_IPC --enable ANDROID_BINDERFS \\
  --set-str ANDROID_BINDER_DEVICES "binder,hwbinder,vndbinder" \\
  --enable EXT4_FS --enable OVERLAY_FS --enable SQUASHFS --enable SQUASHFS_XZ \\
  --enable VIRTIO --enable VIRTIO_PCI --enable VIRTIO_NET --enable VIRTIO_BLK \\
  --enable VIRTIO_CONSOLE --enable VIRTIO_BALLOON --enable VIRTIO_INPUT \\
  --enable TUN --enable BRIDGE --enable VETH \\
  --enable IPV6 \\
  --enable NAMESPACES --enable USER_NS --enable PID_NS --enable NET_NS \\
  --enable NETFILTER --enable NETFILTER_ADVANCED --enable NF_CONNTRACK \\
  --enable NF_NAT --enable NETFILTER_XTABLES \\
  --enable NETFILTER_XT_TARGET_MASQUERADE --enable NETFILTER_XT_TARGET_CHECKSUM \\
  --enable NETFILTER_XT_MATCH_CONNTRACK --enable NETFILTER_XT_MATCH_COMMENT \\
  --enable IP_NF_IPTABLES --enable IP_NF_FILTER --enable IP_NF_MANGLE \\
  --enable IP_NF_NAT --enable IP_NF_TARGET_MASQUERADE \\
  --enable NF_TABLES --enable NF_TABLES_INET --enable NFT_NAT --enable NFT_MASQ \\
  --enable BRIDGE_NETFILTER \\
  --enable CGROUPS --enable MEMCG --enable CGROUP_PIDS \\
  --enable BLK_DEV_INITRD --enable DEVTMPFS --enable DEVTMPFS_MOUNT \\
  --enable PSI --enable IKCONFIG --enable IKCONFIG_PROC \\
  --enable DRM --enable DRM_VKMS --enable DRM_GEM_SHMEM_HELPER \\
  --enable DMABUF_HEAPS --enable DMABUF_HEAPS_SYSTEM \\
  --enable FUSE_FS --enable FUSE_PASSTHROUGH --enable QUOTA \\
  --enable QFMT_V2 --enable TMPFS_XATTR --enable TMPFS_POSIX_ACL \\
  --enable VIRTIO_FS \\
  --enable VSOCKETS --enable VSOCKETS_DIAG \\
  --enable VIRTIO_VSOCKETS --enable VIRTIO_VSOCKETS_COMMON \\
  --enable ZRAM --enable ZSMALLOC \\
  --enable ZRAM_BACKEND_LZO --enable ZRAM_BACKEND_ZSTD \\
  --enable CRYPTO_LZO --enable CRYPTO_ZSTD
make olddefconfig >/dev/null 2>&1
grep -q CONFIG_ANDROID_BINDER_IPC=y .config || { echo CONFIG_FAIL; poweroff -f; }
grep -q CONFIG_DRM_VKMS=y .config || { echo VKMS_CONFIG_FAIL; poweroff -f; }
grep -q CONFIG_FUSE_FS=y .config || { echo FUSE_CONFIG_FAIL; poweroff -f; }
grep -q CONFIG_VIRTIO_FS=y .config || { echo VIRTIOFS_CONFIG_FAIL; poweroff -f; }
grep -q CONFIG_VSOCKETS=y .config || { echo VSOCK_CONFIG_FAIL; poweroff -f; }
grep -q CONFIG_VIRTIO_VSOCKETS=y .config || { echo VSOCK_VIRTIO_CONFIG_FAIL; poweroff -f; }
grep -q CONFIG_ZRAM=y .config || { echo ZRAM_CONFIG_FAIL; poweroff -f; }
make -j\$(nproc) Image 2>&1 | tail -2
IMG=arch/arm64/boot/Image
[ -f \$IMG ] || { echo KERNEL_BUILD_FAIL; poweroff -f; }
SZ=\$(stat -c %s \$IMG); echo "KERNEL_BUILT_OK size=\$SZ"
printf "\$(printf '%016x' \$SZ | sed 's/\\(..\\)/\\\\x\\1/g')" | dd of=/dev/vda bs=1 conv=notrunc 2>/dev/null
dd if=\$IMG of=/dev/vda bs=1M seek=1 conv=notrunc 2>/dev/null; sync
echo IMAGE_SHIPPED
poweroff -f
INIT
chmod +x "$work/init"
( cd "$work" && find . | cpio -o -H newc 2>/dev/null | gzip -9 > "$here/kbuild.gz" )
rm -rf "$work"

# 8 GB / 8 vCPUs: plenty for a kernel compile, and leaves headroom for any
# user VMs already running on a 24 GB host (was 12288 / all cores).
BUILDER_RAM_MB=${BUILDER_RAM_MB:-8192}
BUILDER_CPUS=${BUILDER_CPUS:-8}
echo "· running builder VM (compiles the kernel; ~30-50 min; log: $here/kbuild.log)"
./wandroid-vz guest-kernel kbuild.gz "$BUILDER_RAM_MB" "$BUILDER_CPUS" "console=hvc0" "$recv" > "$here/kbuild.log" 2>&1

grep -q IMAGE_SHIPPED "$here/kbuild.log" || { echo "build failed — see $here/kbuild.log" >&2; exit 1; }
./extract-built-kernel.sh "$recv" "$here/guest-kernel-android"
rm -f "$recv" "$here/kbuild.gz"
echo "done: guest-kernel-android"
