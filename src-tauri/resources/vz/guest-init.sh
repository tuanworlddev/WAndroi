#!/bin/sh
mount -t proc none /proc 2>/dev/null
mount -t sysfs none /sys 2>/dev/null
mount -t devtmpfs none /dev 2>/dev/null
echo "=== WAndroid microVM (Alpine 3.21, kernel __KVER__) booted ==="
KMOD=/lib/modules/__KVER__/kernel
for m in drivers/virtio/virtio.ko drivers/virtio/virtio_ring.ko drivers/virtio/virtio_pci.ko \
         net/core/failover.ko drivers/net/net_failover.ko drivers/net/virtio_net.ko \
         drivers/block/virtio_blk.ko; do
  [ -f "$KMOD/$m" ] && insmod "$KMOD/$m" 2>/dev/null
  [ -f "$KMOD/$m.gz" ] && { gunzip -c "$KMOD/$m.gz" > /tmp/m.ko; insmod /tmp/m.ko 2>/dev/null; }
done
ip link set lo up 2>/dev/null
sleep 1
IF=$(ls /sys/class/net | grep -v lo | head -1)
echo "--- net interface: ${IF:-none} ---"
if [ -n "$IF" ]; then
  ip link set $IF up 2>/dev/null
  udhcpc -i $IF -q -n -t 5 2>/dev/null
fi
echo "--- ip ---"; ip -4 addr show 2>/dev/null | grep inet
ping -c1 -W3 8.8.8.8 >/dev/null 2>&1 && echo "NETWORK_OK" || echo "NETWORK_FAIL"
echo "--- block devices ---"; ls /dev/vd* 2>/dev/null || echo "no virtio-blk"
grep MemTotal /proc/meminfo
echo "=== READY ==="
sleep 25
poweroff -f 2>/dev/null
