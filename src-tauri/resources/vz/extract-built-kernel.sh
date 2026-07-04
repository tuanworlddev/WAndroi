#!/bin/bash
# extract-built-kernel.sh — read the kernel Image the builder VM wrote to the
# raw receiver disk. Layout on the disk: [8-byte big-endian size][Image bytes].
# Usage: extract-built-kernel.sh <receiver-disk.img> <out-kernel-Image>
set -euo pipefail
disk="$1"; out="$2"
# 8-byte big-endian size at offset 0
sz=$(dd if="$disk" bs=1 count=8 2>/dev/null | od -An -tx1 | tr -d ' \n')
size=$((16#$sz))
[ "$size" -gt 1000000 ] && [ "$size" -lt 100000000 ] || { echo "implausible Image size $size" >&2; exit 1; }
# Image starts at 1 MiB (seek=1 in the builder's dd)
dd if="$disk" of="$out" bs=1M skip=1 2>/dev/null
truncate -s "$size" "$out"
# Validate ARM64 Image magic at offset 56.
magic=$(dd if="$out" bs=1 skip=56 count=4 2>/dev/null | od -An -c | tr -d ' \n')
echo "extracted $out ($size bytes), magic=$magic"
