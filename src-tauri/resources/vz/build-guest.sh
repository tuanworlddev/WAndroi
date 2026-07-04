#!/bin/bash
# Reproducibly build the WAndroid microVM guest assets (kernel + initramfs)
# from official Alpine artifacts. Output: guest-kernel, guest-initramfs.gz.
# Requires only curl, gzip, cpio, cc (Command Line Tools) — no root.
set -euo pipefail
cd "$(dirname "$0")"
ALPINE=v3.21; V=3.21.0; ARCH=aarch64
BASE="https://dl-cdn.alpinelinux.org/alpine/$ALPINE/releases/$ARCH"
work=$(mktemp -d)

echo "· fetching Alpine kernel + initramfs + minirootfs"
curl -sL -o "$work/vmlinuz"   "$BASE/netboot/vmlinuz-virt"
curl -sL -o "$work/initrd"    "$BASE/netboot/initramfs-virt"
curl -sL -o "$work/mini.tgz"  "$BASE/alpine-minirootfs-$V-$ARCH.tar.gz"

echo "· extracting raw ARM64 kernel Image from EFI-zboot vmlinuz"
python3 - "$work/vmlinuz" "$work/Image" <<'PY'
import sys,struct,gzip
d=open(sys.argv[1],'rb').read()
assert d[:2]==b'MZ' and d[4:8]==b'zimg', "not EFI-zboot"
off=struct.unpack('<I',d[8:12])[0]; size=struct.unpack('<I',d[12:16])[0]
raw=gzip.decompress(d[off:off+size]); assert raw[56:60]==b'ARM\x64'
open(sys.argv[2],'wb').write(raw)
PY

echo "· harvesting virtio modules from stock initramfs"
mkdir -p "$work/stock" && (cd "$work/stock" && gzip -dc "$work/initrd" | cpio -id 2>/dev/null)
KVER=$(ls "$work/stock/lib/modules")

echo "· assembling rootfs initramfs (minirootfs + virtio modules + init)"
mkdir -p "$work/rootfs" && (cd "$work/rootfs" && tar xzf "$work/mini.tgz" 2>/dev/null)
mkdir -p "$work/rootfs/lib/modules"
cp -R "$work/stock/lib/modules/$KVER" "$work/rootfs/lib/modules/"
sed "s/__KVER__/$KVER/g" guest-init.sh > "$work/rootfs/init"
chmod +x "$work/rootfs/init"
(cd "$work/rootfs" && find . | cpio -o -H newc 2>/dev/null | gzip -9 > "$OLDPWD/guest-initramfs.gz")
cp "$work/Image" guest-kernel
rm -rf "$work"
echo "done: $(du -h guest-kernel guest-initramfs.gz | tr '\n' ' ')"
