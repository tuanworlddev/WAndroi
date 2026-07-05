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
# /dev/shm is required for wl_shm buffer sharing: the Wayland compositor (sway)
# and Waydroid's software hwcomposer both allocate shm files, and without it the
# hwcomposer's Wayland client is disconnected (error -1) in a crash loop, so
# nothing renders. The base rootfs doesn't mount it, so do it here.
mkdir -p /dev/shm; mount -t tmpfs -o size=512m tmpfs /dev/shm 2>/dev/null && echo "DEVSHM_OK"
# /dev/fuse (misc 10:229) — Android 11+ mounts external storage (/sdcard,
# MediaStore external_primary) via FUSE, and vold opens /dev/fuse to do it.
# devtmpfs doesn't auto-create it here, so make the node; it gets bind-mounted
# into the LXC container below. Without it: "Failed to open /dev/fuse", storage
# is 'unmountable', and apps crash writing downloads / Files can't list /sdcard.
[ -e /dev/fuse ] || mknod -m 666 /dev/fuse c 10 229 2>/dev/null && echo "DEVFUSE_OK"
# cgroup2 unified + controllers (LXC/Android need writable cgroups)
mkdir -p /sys/fs/cgroup
mount -t cgroup2 none /sys/fs/cgroup 2>/dev/null && echo "CGROUP2_OK"
echo +cpu +memory +pids +cpuset +io > /sys/fs/cgroup/cgroup.subtree_control 2>/dev/null
# binderfs
mkdir -p /dev/binderfs
mount -t binder none /dev/binderfs 2>/dev/null && echo "BINDERFS_OK"
# zram swap (research D3): compressed swap-in-RAM lets the VZ balloon deflate
# the guest harder — cold pages compress ~3-4x instead of pinning host RAM.
# Guarded: only on kernels built with CONFIG_ZRAM (/dev/zram0 exists).
if [ -b /dev/zram0 ]; then
  echo lzo-rle > /sys/block/zram0/comp_algorithm 2>/dev/null
  echo 1024M > /sys/block/zram0/disksize 2>/dev/null
  mkswap /dev/zram0 >/dev/null 2>&1 && swapon -p 100 /dev/zram0 2>/dev/null \
    && echo "ZRAM_ON=$(cat /sys/block/zram0/comp_algorithm 2>/dev/null | grep -o '\[.*\]')"
fi
# RAM-density tuning (research ram-density-50): make small allocations healthy.
# swappiness 180 = prefer zram over cache-thrash (kernel doc: >100 is sane for
# in-memory swap); page-cluster 0 = single-page swap-ins (zram has no seek);
# THP never = no khugepaged churn, no 2MB-page dirty amplification.
sysctl -w vm.swappiness=180 >/dev/null 2>&1
sysctl -w vm.page-cluster=0 >/dev/null 2>&1
echo never > /sys/kernel/mm/transparent_hugepage/enabled 2>/dev/null
echo "MEMTUNE_OK swappiness=$(cat /proc/sys/vm/swappiness) thp=$(grep -o '\[.*\]' /sys/kernel/mm/transparent_hugepage/enabled 2>/dev/null)"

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
# Self-adaptive low-RAM mode: small VMs get Android-Go-class props (lmkd low-ram
# kill profile + tight dalvik heaps). Waydroid merges waydroid_base.prop into
# Android's boot props. Idempotent; 1024+ MB VMs are untouched.
MEMKB=$(awk '/MemTotal/{print $2}' /proc/meminfo)
WBP=/var/lib/waydroid/waydroid_base.prop
if [ -f "$WBP" ] && [ "$MEMKB" -lt 950000 ] && ! grep -q ro.config.low_ram "$WBP"; then
  cat >> "$WBP" <<'PROPS'
ro.config.low_ram=true
dalvik.vm.heapstartsize=5m
dalvik.vm.heapgrowthlimit=64m
dalvik.vm.heapsize=128m
dalvik.vm.heapmaxfree=8m
dalvik.vm.heapminfree=512k
dalvik.vm.jit.codecachesize=0
PROPS
  echo "LOWRAM_PROPS_INJECTED memkb=$MEMKB"
fi
sed -i 's/cgroup:ro/cgroup:rw:force/' /var/lib/waydroid/lxc/waydroid/config
grep -q dev/hw_random /var/lib/waydroid/lxc/waydroid/config || \
  echo 'lxc.mount.entry = /dev/hwrng dev/hw_random none bind,create=file,optional 0 0' >> /var/lib/waydroid/lxc/waydroid/config
# bind /dev/fuse into the container so vold can mount external storage (FUSE)
grep -q 'dev/fuse' /var/lib/waydroid/lxc/waydroid/config || \
  echo 'lxc.mount.entry = /dev/fuse dev/fuse none bind,create=file,optional 0 0' >> /var/lib/waydroid/lxc/waydroid/config
echo "LXC_CONFIG=$([ -f /var/lib/waydroid/lxc/waydroid/config ] && echo OK || echo MISSING)"

echo "PHASE vintf-omx-fix"
# scrcpy/MediaCodec screen capture needs an H.264 encoder. This VANILLA image
# ships a working software one (c2.android.avc.encoder via mediaswcodec/Codec2),
# but its vendor VINTF manifest ALSO declares android.hardware.media.omx
# (IOmxStore) while shipping NO omx service binary. So the first MediaCodecList
# build calls IOmxStore::getService(), which blocks with 10s retries forever
# ("android.hardware.media.omx@1.0::IOmxStore is not registered") — MediaCodecList
# never returns, and scrcpy (and even `screencap`) hang before a single frame.
# Fix: drop the omx <hal> block via Waydroid's vendor overlay (a lowerdir that
# shadows the image), so codec enumeration falls back to Codec2 and completes.
OVL=/var/lib/waydroid/overlay/vendor/etc/vintf
if ! grep -q '</manifest>' "$OVL/manifest.xml" 2>/dev/null; then
  VIMG=$(ls /var/lib/waydroid/images/vendor.img 2>/dev/null | head -1)
  SRC=""
  if [ -n "$VIMG" ]; then
    mkdir -p /tmp/vmnt
    mount -o ro,loop "$VIMG" /tmp/vmnt 2>/dev/null && [ -f /tmp/vmnt/etc/vintf/manifest.xml ] && SRC=/tmp/vmnt/etc/vintf/manifest.xml
  fi
  [ -f "$SRC" ] || SRC=/var/lib/waydroid/rootfs/vendor/etc/vintf/manifest.xml
  if [ -f "$SRC" ]; then
    mkdir -p "$OVL"
    awk '
      /<hal format="hidl">/ { blk=$0; inh=1; next }
      inh { blk=blk"\n"$0; if ($0 ~ /<\/hal>/) { if (blk !~ /android.hardware.media.omx/) print blk; inh=0 } next }
      { print }
    ' "$SRC" > "$OVL/manifest.xml"
    echo "VINTF_OMX_FIX omx_left=$(grep -c media.omx "$OVL/manifest.xml") bytes=$(wc -c < "$OVL/manifest.xml")"
  else
    echo "VINTF_OMX_FIX_NO_SRC"
  fi
  mountpoint -q /tmp/vmnt 2>/dev/null && umount /tmp/vmnt 2>/dev/null
else
  echo "VINTF_OMX_FIX_CACHED"
fi

echo "PHASE dbus"
rm -f /run/dbus/system_bus_socket
mkdir -p /run/dbus /var/lib/dbus
dbus-uuidgen > /var/lib/dbus/machine-id 2>/dev/null
dbus-daemon --system --fork 2>/tmp/dbus.log; sleep 1
dbus-send --system --dest=org.freedesktop.DBus --type=method_call --print-reply \
  /org/freedesktop/DBus org.freedesktop.DBus.ListNames >/dev/null 2>&1 && echo "DBUS_SYSTEM_OK" || echo "DBUS_SYSTEM_FAIL"

echo "PHASE compositor"
# The Android hwcomposer connects to the Wayland compositor when the container
# starts, so sway must be up BEFORE waydroid — Android renders into sway (a
# wlroots compositor) so wayvnc can screen-copy it for the app's embedded
# display (Waydroid has no working H.264 encoder for scrcpy). sway/cage refuse
# to run as root, so it runs as an unprivileged 'wl' user; the guest kernel's
# vkms virtual DRM device gives wlroots a GPU-less pixman output. Everything
# Waydroid touches shares XDG_RUNTIME_DIR=/run/user/1000 so the compositor,
# pulse, and dbus sockets line up when bind-mounted into the LXC container.
if ! command -v sway >/dev/null || ! command -v wayvnc >/dev/null; then
  apt-get update >/dev/null 2>&1
  DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
    sway wayvnc xwayland >/tmp/disp-apt.log 2>&1
fi
id wl >/dev/null 2>&1 || useradd -m -u 1000 -s /bin/bash wl
usermod -aG video,render,input wl 2>/dev/null
install -d -o wl -g wl -m 711 /run/user/1000
mkdir -p /run/user/1000/pulse; : > /run/user/1000/pulse/native; chown -R wl:wl /run/user/1000
[ -e /dev/dri/card0 ] && chmod 0666 /dev/dri/card0
nohup seatd >/tmp/seatd.log 2>&1 & sleep 2
chmod 0666 /run/seatd.sock 2>/dev/null
mkdir -p /home/wl/.config/sway
# transform 90 rotates the (landscape-only vkms) output to PORTRAIT so Waydroid
# configures Android as a phone (tall) display, not an iPad-style landscape one.
printf 'output Virtual-1 transform 90\ndefault_border none\nxwayland disable\nfocus_follows_mouse no\n' > /home/wl/.config/sway/config
chown -R wl:wl /home/wl/.config
pulseaudio --start --exit-idle-time=-1 2>/dev/null || true
SWENV="HOME=/home/wl XDG_RUNTIME_DIR=/run/user/1000 WLR_RENDERER=pixman WLR_LIBINPUT_NO_DEVICES=1 XDG_SEAT=seat0"
# shellcheck disable=SC2086
nohup setpriv --reuid=1000 --regid=1000 --init-groups env -i $SWENV sway >/tmp/sway.log 2>&1 &
for i in $(seq 1 15); do [ -S /run/user/1000/wayland-1 ] && break; sleep 1; done
chmod 0777 /run/user/1000/wayland-1 2>/dev/null
echo "SWAY=$([ -S /run/user/1000/wayland-1 ] && echo OK || echo MISSING)"

echo "PHASE session"
# Run the container + session under the SAME runtime dir + display as sway.
export XDG_RUNTIME_DIR=/run/user/1000
export WAYLAND_DISPLAY=wayland-1
eval "$(dbus-launch --sh-syntax)"
echo "$DBUS_SESSION_BUS_ADDRESS" > /tmp/wd.dbus
nohup waydroid container start >/tmp/wc.log 2>&1 &
sleep 2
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
# Mark the device provisioned + setup-complete. VANILLA has no setup wizard, so
# on a fresh /data these flags start 0 and Android shows com.android.settings
# FallbackHome — an EMPTY BLACK screen — instead of the launcher until the
# handoff completes. Under multi-instance boot contention the handoff can race
# and one clone gets stuck on FallbackHome (observed live: 1 of 3 black). Setting
# these makes HOME resolve to the real launcher deterministically. Idempotent.
if [ "$BC" = "1" ]; then
  waydroid shell -- settings put global device_provisioned 1 2>/dev/null
  waydroid shell -- settings put secure user_setup_complete 1 2>/dev/null
  echo "PROVISIONED_FLAGS_SET dp=$(waydroid shell -- settings get global device_provisioned 2>/dev/null | tr -d '\r')"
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
# adb over VSOCK (research D4): bridge guest vsock:5555 → Android adbd. Immune
# to NAT DHCP IP churn (no IP involved); the host side is the VZ helper's
# `vsock-listen` TCP forwarder. Guarded: needs the vsock-enabled kernel
# (/dev/vsock) and a vsock-capable socat — silently skipped otherwise.
if [ -e /dev/vsock ] && socat -V 2>/dev/null | grep -qi vsock; then
  nohup socat VSOCK-LISTEN:5555,fork TCP:$AIP:5555 >/dev/null 2>&1 &
  echo "VSOCK_ADB_UP"
  # same for the display: vsock:5900 → wayvnc, so the embedded display also
  # works without the macOS Local-Network permission (host connects localhost)
  nohup socat VSOCK-LISTEN:5900,fork TCP:127.0.0.1:5900 >/dev/null 2>&1 &
  echo "VSOCK_VNC_UP"
  # Root exec channel for the host (drop_caches, cgroup memory.reclaim, clock
  # resync, quiesce control). A programmatic pipe (NO pty) straight to sh:
  # the host writes a command line, reads stdout+stderr back. vsock is host-only
  # by construction; still a dev/research feature — gate behind a helper flag
  # before any public build.
  nohup socat VSOCK-LISTEN:5959,fork EXEC:'/bin/sh',stderr >/dev/null 2>&1 &
  echo "VSOCK_EXEC_UP"
fi
ss -ltn 2>/dev/null | grep -q ':5555' && echo "VM_5555_LISTENING"
echo "ANDROID_ADB=$IP:5555"

echo "PHASE net-fix"
# Waydroid's dnsmasq hands the container a full DHCP lease (IP + gateway
# 192.168.240.1 + DNS), but Android's ConnectivityService often fails to program
# the default route into netd during boot ("networkAddRouteParcel: No such
# device" — eth0 isn't ready yet), so the device has an IP but NO internet and
# apps like the browser fail with ERR_ADDRESS_UNREACHABLE. Re-assert the default
# route + DNS in the container (main table for validation + netd's per-network
# table for apps) until it reaches the internet.
WGW=192.168.240.1
for i in $(seq 1 8); do
  waydroid shell -- ip route replace default via "$WGW" dev eth0 2>/dev/null
  NETID=$(waydroid shell -- dumpsys connectivity 2>/dev/null | grep -oE 'network\{[0-9]+\}' | head -1 | tr -dc '0-9')
  [ -n "$NETID" ] && waydroid shell -- ndc network route add "$NETID" eth0 0.0.0.0/0 "$WGW" 2>/dev/null
  waydroid shell -- setprop net.dns1 "$WGW" 2>/dev/null
  waydroid shell -- setprop net.dns2 8.8.8.8 2>/dev/null
  if waydroid shell -- ping -c1 -W2 8.8.8.8 >/dev/null 2>&1; then
    echo "ANDROID_NET_OK after ${i} tries (netid=$NETID)"; break
  fi
  sleep 3
done

# NOTE: UI perf tuning (halving animation scales — snappier + fewer frames for
# the software compositor to push over VNC) is applied from the host via `adb
# shell settings put` after boot (container_android::apply_perf_settings),
# because `waydroid shell -- settings put` has no caller package and throws in
# AppOpsService.checkPackage.

echo "PHASE display"
# Show the whole Android screen as a single sway window, then expose sway over
# VNC (RFB) on the VM's :5900 for the host app's embedded display. show-full-ui
# talks to the session's platform service on the session dbus, so reuse it.
nohup env XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 \
  DBUS_SESSION_BUS_ADDRESS="$(cat /tmp/wd.dbus 2>/dev/null)" \
  waydroid show-full-ui >/tmp/fullui.log 2>&1 &
sleep 2
# shellcheck disable=SC2086
nohup setpriv --reuid=1000 --regid=1000 --init-groups \
  env -i HOME=/home/wl XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 \
  wayvnc --max-fps 60 0.0.0.0 5900 >/tmp/wayvnc.log 2>&1 &
sleep 3
echo "WAYVNC=$(ss -ltn 2>/dev/null | grep -q ':5900' && echo UP || echo DOWN)"
echo "=== START_DONE ==="

# Supervisor: the adb bridge (socat proxy + Android's adbd) and the display
# server (wayvnc) + full-UI window can die under load, stranding the device with
# no recovery. Keep them all alive.
WD_DBUS="$(cat /tmp/wd.dbus 2>/dev/null)"
CLK_LAST=$(date +%s)
while true; do
  # Clock guard: a VZ snapshot restore resumes this loop with the clock frozen
  # at save time (Android shares the kernel clock, so its time is wrong by the
  # whole suspend). A jump in the loop cadence (>60 s for a 10 s loop) means we
  # were suspended — resync from an HTTP Date header (no ntp tooling needed).
  CLK_NOW=$(date +%s)
  if [ $((CLK_NOW - CLK_LAST)) -gt 60 ]; then
    HDR=$(curl -fsI -m 5 http://connectivitycheck.gstatic.com/generate_204 2>/dev/null \
      | sed -n 's/^[Dd]ate: //p' | tr -d '\r')
    [ -z "$HDR" ] && HDR=$(wget -qS -T 5 -O /dev/null http://connectivitycheck.gstatic.com/generate_204 2>&1 \
      | sed -n 's/^ *[Dd]ate: //p' | head -1 | tr -d '\r')
    if [ -n "$HDR" ] && date -us "$HDR" >/dev/null 2>&1; then
      echo "CLOCK_RESYNC to: $HDR"
    fi
  fi
  CLK_LAST=$(date +%s)
  # Adaptive quiesce (ram-density-50): with no ESTABLISHED client on adb/VNC
  # (vsock bridges create local TCP conns to $AIP:5555 / 127.0.0.1:5900, so ss
  # sees both transports), stretch the loop to 60 s and skip the `waydroid
  # shell` probes — each probe spawns lxc-attach (CPU × N instances) and
  # re-touches guest pages, keeping them too warm for the host compressor.
  ACT=$(ss -tn state established 2>/dev/null | grep -cE ':5555|:5900')
  if [ "$ACT" -eq 0 ]; then SLEEP=60; else SLEEP=10; fi
  if ! pgrep -f "socat TCP-LISTEN:5555" >/dev/null 2>&1; then
    nohup socat TCP-LISTEN:5555,fork,reuseaddr TCP:"$AIP":5555 >/dev/null 2>&1 &
  fi
  if [ "$ACT" -gt 0 ] && ! waydroid shell -- ss -ltn 2>/dev/null | grep -q ':5555'; then
    waydroid shell -- setprop service.adb.tcp.port 5555 2>/dev/null
    waydroid shell -- start adbd 2>/dev/null
  fi
  # revive the vsock adb bridge alongside the TCP one (same guard as at boot)
  if [ -e /dev/vsock ] && ! pgrep -f "socat VSOCK-LISTEN:5555" >/dev/null 2>&1; then
    socat -V 2>/dev/null | grep -qi vsock &&
      nohup socat VSOCK-LISTEN:5555,fork TCP:"$AIP":5555 >/dev/null 2>&1 &
  fi
  if [ -e /dev/vsock ] && ! pgrep -f "socat VSOCK-LISTEN:5900" >/dev/null 2>&1; then
    socat -V 2>/dev/null | grep -qi vsock &&
      nohup socat VSOCK-LISTEN:5900,fork TCP:127.0.0.1:5900 >/dev/null 2>&1 &
  fi
  # NOTE: do NOT re-run `waydroid show-full-ui` here. It's a one-shot command
  # that returns after asking Waydroid to show the full UI (the window then stays
  # mapped in sway on its own). Re-running it every loop churned SystemUI's
  # disable state ~every 10s, which popped the notification/QS shade open then
  # closed by itself — the "top menu slides down on its own" bug.
  # keep the VNC display server alive (revive if it crashes under load)
  if ! pgrep -f "wayvnc --max-fps 60 0.0.0.0 5900" >/dev/null 2>&1; then
    nohup setpriv --reuid=1000 --regid=1000 --init-groups \
      env -i HOME=/home/wl XDG_RUNTIME_DIR=/run/user/1000 WAYLAND_DISPLAY=wayland-1 \
      wayvnc --max-fps 60 0.0.0.0 5900 >/tmp/wayvnc.log 2>&1 &
  fi
  sleep "$SLEEP"
done
