#!/bin/bash
# Runs as PID 1 with / = the Debian rootfs (after switch_root — NO chroot).
# Running Waydroid at the REAL root (not inside a chroot) is what lets LXC's
# pivot_root land the Android container root correctly, so Android's files are
# at /apex, /system (NOT /mnt/apex) and zygote's FD allowlist passes when
# forking system_server ("Not allowlisted core-oj.jar" was caused by the
# chroot nesting forcing Android's root to /mnt).
set +e
exec 2>&1
export PATH=/usr/sbin:/usr/bin:/sbin:/bin
mount -t proc none /proc 2>/dev/null
mount -t sysfs none /sys 2>/dev/null
mount -t devtmpfs none /dev 2>/dev/null
mount -t devpts none /dev/pts 2>/dev/null
mount -t tmpfs tmpfs /run 2>/dev/null
# cgroup2 unified + controllers (LXC/Android need writable cgroups)
mkdir -p /sys/fs/cgroup
mount -t cgroup2 none /sys/fs/cgroup 2>/dev/null && echo "CGROUP2_OK"
echo +cpu +memory +pids +cpuset +io > /sys/fs/cgroup/cgroup.subtree_control 2>/dev/null
# binderfs
mkdir -p /dev/binderfs
mount -t binder none /dev/binderfs 2>/dev/null && echo "BINDERFS_OK"

echo "PHASE net"
# Networking was brought up in the initramfs before switch_root (Debian has no
# udhcpc); the interface IP is kernel state and survives switch_root.
ip link set lo up 2>/dev/null
IF=$(ls /sys/class/net | grep -v lo | head -1)
IP=$(ip -4 addr show "$IF" 2>/dev/null | grep -o 'inet [0-9.]*' | awk '{print $2}' | head -1)
echo "GUEST_IP=$IP"

echo "PHASE waydroid-config"
[ -d /var/lib/waydroid/images ] || waydroid init -s VANILLA
[ -f /var/lib/waydroid/lxc/waydroid/config ] || waydroid upgrade -o 2>&1 | tail -2
sed -i 's/cgroup:ro/cgroup:rw:force/' /var/lib/waydroid/lxc/waydroid/config
grep -q dev/hw_random /var/lib/waydroid/lxc/waydroid/config || \
  echo 'lxc.mount.entry = /dev/hwrng dev/hw_random none bind,create=file,optional 0 0' >> /var/lib/waydroid/lxc/waydroid/config
echo "LXC_CONFIG=$([ -f /var/lib/waydroid/lxc/waydroid/config ] && echo OK || echo MISSING)"

echo "PHASE dbus"
rm -f /run/dbus/system_bus_socket
mkdir -p /run/dbus /var/lib/dbus
dbus-uuidgen > /var/lib/dbus/machine-id 2>/dev/null
dbus-daemon --system --fork 2>/tmp/dbus.log; sleep 1
dbus-send --system --dest=org.freedesktop.DBus --type=method_call --print-reply \
  /org/freedesktop/DBus org.freedesktop.DBus.ListNames >/dev/null 2>&1 && echo "DBUS_SYSTEM_OK" || echo "DBUS_SYSTEM_FAIL"

echo "PHASE container"
nohup waydroid container start >/tmp/wc.log 2>&1 &

echo "PHASE session"
export XDG_RUNTIME_DIR=/run/user/0; mkdir -p $XDG_RUNTIME_DIR/pulse; chmod 700 $XDG_RUNTIME_DIR
pulseaudio --start --exit-idle-time=-1 2>/dev/null; sleep 1
[ -e $XDG_RUNTIME_DIR/pulse/native ] || : > $XDG_RUNTIME_DIR/pulse/native
nohup seatd >/tmp/seatd.log 2>&1 & sleep 2
nohup weston --backend=headless-backend.so --socket=wayland-0 --idle-time=0 >/tmp/weston.log 2>&1 & sleep 4
[ -S $XDG_RUNTIME_DIR/wayland-0 ] && echo "WESTON_SOCKET_OK"
eval "$(dbus-launch --sh-syntax)"
export WAYLAND_DISPLAY=wayland-0
nohup waydroid session start >/tmp/ws.log 2>&1 &

echo "PHASE boot-wait"
BC=""
for i in $(seq 1 60); do
  st=$(waydroid status 2>/dev/null | tr '\n' ' ')
  BC=$(waydroid shell -- getprop sys.boot_completed 2>/dev/null | tr -d '\r')
  echo "  t=$((i*6))s [$st] boot_completed=[$BC]"
  [ "$BC" = "1" ] && { echo "ANDROID_BOOT_COMPLETED"; break; }
  sleep 6
done
if [ "$BC" != "1" ]; then
  echo "--- ws.log ---"; tail -8 /tmp/ws.log
  T=$(ls -t /root/.local/share/waydroid/data/tombstones/tombstone_[0-9]* //.local/share/waydroid/data/tombstones/tombstone_[0-9]* 2>/dev/null | grep -v '\.pb' | head -1)
  echo "--- newest tombstone: $T ---"; grep -aE "Cmdline|Abort message|core-oj|/apex|/mnt/apex" "$T" 2>/dev/null | head -4
fi
# Authorize the host adb key (Android ro.adb.secure=1 → adbd needs the host's
# public key in /data/misc/adb/adb_keys since there's no UI to tap "Allow").
if [ -f /adbkey.pub ]; then
  DATA=$(ls -d /.local/share/waydroid/data /root/.local/share/waydroid/data 2>/dev/null | head -1)
  mkdir -p "$DATA/misc/adb"
  cp /adbkey.pub "$DATA/misc/adb/adb_keys"; chmod 640 "$DATA/misc/adb/adb_keys"
  chown 1000:2000 "$DATA/misc/adb/adb_keys" 2>/dev/null
  echo "ADB_KEY_INSTALLED=$(wc -c < "$DATA/misc/adb/adb_keys")"
fi
# adb exposure over TCP inside Android
waydroid shell -- setprop persist.adb.tcp.port 5555 2>/dev/null
waydroid shell -- setprop service.adb.tcp.port 5555 2>/dev/null
waydroid shell -- stop adbd 2>/dev/null; sleep 1; waydroid shell -- start adbd 2>/dev/null; sleep 3
AIP=$(waydroid shell -- ip -4 addr 2>/dev/null | grep -o 'inet 192.168.240.[0-9]*' | awk '{print $2}' | head -1)
[ -z "$AIP" ] && AIP=192.168.240.112
echo "ANDROID_CONTAINER_IP=$AIP"
echo "ADBD_LISTEN=$(waydroid shell -- ss -ltn 2>/dev/null | grep -c ':5555')"
command -v socat >/dev/null || apt-get install -y socat >/dev/null 2>&1
# forward the VM's :5555 to Android's adbd in the LXC netns
sysctl -w net.ipv4.ip_forward=1 >/dev/null 2>&1
iptables -P FORWARD ACCEPT 2>/dev/null
iptables -t nat -A PREROUTING -p tcp --dport 5555 -j DNAT --to-destination "$AIP:5555" 2>&1 | head -1
iptables -t nat -A OUTPUT -o lo -p tcp --dport 5555 -j DNAT --to-destination "$AIP:5555" 2>/dev/null
iptables -t nat -A POSTROUTING -j MASQUERADE 2>/dev/null
echo "DNAT_5555_rc=$?"
# reliable fallback: userspace TCP proxy on 0.0.0.0:5555 -> Android adbd
if command -v socat >/dev/null; then
  nohup socat TCP-LISTEN:5555,fork,reuseaddr TCP:$AIP:5555 >/dev/null 2>&1 &
  echo "SOCAT_PROXY_UP"
fi
ss -ltn 2>/dev/null | grep -q ':5555' && echo "VM_5555_LISTENING"
echo "ANDROID_ADB=$IP:5555"
echo "=== START_DONE ==="

# Supervisor: the adb bridge (socat proxy + Android's adbd) can die under load
# (e.g. a burst of scrcpy connections), which strands the device "offline" with
# no recovery. Keep both alive so adb stays reachable.
while true; do
  if ! pgrep -f "socat TCP-LISTEN:5555" >/dev/null 2>&1; then
    nohup socat TCP-LISTEN:5555,fork,reuseaddr TCP:"$AIP":5555 >/dev/null 2>&1 &
  fi
  if ! waydroid shell -- ss -ltn 2>/dev/null | grep -q ':5555'; then
    waydroid shell -- setprop service.adb.tcp.port 5555 2>/dev/null
    waydroid shell -- start adbd 2>/dev/null
  fi
  sleep 10
done
