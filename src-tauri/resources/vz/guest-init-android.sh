#!/bin/sh
# Android-VM guest init (for the binder-enabled kernel built by build-guest
# with CONFIG_ANDROID_BINDER_IPC/BINDERFS/EXT4/OVERLAY/VIRTIO all built-in).
#
# Because binder, ext4, overlayfs and virtio are BUILT INTO the kernel, this
# init needs no module loading and no out-of-tree build — the two things that
# blocked the module path. It: brings up networking, mounts the persistent
# rootfs, mounts binderfs, and (on first boot) provisions Waydroid + the
# Android image, then starts the session and exposes adb over TCP on :5555.
#
# The host reaches Android at <guest-ip>:5555 (printed on the console as
# ANDROID_ADB=<ip>:5555) and connects with `adb connect`, after which every
# WAndroid feature targets it like any device.
set -x
mount -t proc none /proc
mount -t sysfs none /sys
mount -t devtmpfs none /dev

# Network (virtio-net built-in).
ip link set lo up
IF=$(ls /sys/class/net | grep -v lo | head -1)
ip link set "$IF" up
udhcpc -i "$IF" -q -n -t 8 2>/dev/null
IP=$(ip -4 addr show "$IF" 2>/dev/null | grep -o 'inet [0-9.]*' | awk '{print $2}' | head -1)
echo "GUEST_IP=$IP"

# Persistent rootfs on /dev/vda (ext4 built-in — mounts directly).
mkdir -p /mnt
if mount /dev/vda /mnt 2>/dev/null; then
    echo "ROOTFS_MOUNTED"
else
    echo "ROOTFS_UNFORMATTED"  # first boot: caller formats + provisions
fi

# binderfs (built-in).
mkdir -p /dev/binderfs
mount -t binder none /dev/binderfs 2>/dev/null && echo "BINDERFS_OK $(ls /dev/binderfs)"
grep -q binder /proc/filesystems && echo "BINDER_KERNEL_OK"

# Waydroid (only if the rootfs is provisioned). The sequence below was proven
# live: Waydroid's container manager needs the D-Bus SYSTEM bus, and the
# session needs a headless Wayland compositor — see container_android.rs
# provision_script() for the gate-by-gate rationale. Requires the binder kernel
# with BRIDGE + netfilter/iptables built-in (waydroid-net.sh makes waydroid0).
if [ -x /mnt/usr/bin/waydroid ] || [ -x /mnt/usr/local/bin/waydroid ]; then
    for d in proc sys dev dev/pts dev/binderfs run sys/fs/cgroup; do mkdir -p /mnt/$d; done
    mount -t proc none /mnt/proc 2>/dev/null
    mount -t sysfs none /mnt/sys 2>/dev/null
    mount --bind /dev /mnt/dev 2>/dev/null
    mount -t devpts none /mnt/dev/pts 2>/dev/null
    mount -t binder none /mnt/dev/binderfs 2>/dev/null
    # /run: FRESH tmpfs (a stale dbus socket on the persistent disk blocks
    # dbus-daemon → container manager "Connection refused").
    mount -t tmpfs tmpfs /mnt/run 2>/dev/null
    # cgroup2 unified hierarchy + controllers, or LXC aborts the Android
    # container with "Failed to initialize cgroups".
    mount -t cgroup2 none /mnt/sys/fs/cgroup 2>/dev/null
    echo +cpu +memory +pids +cpuset +io > /mnt/sys/fs/cgroup/cgroup.subtree_control 2>/dev/null
    cp /etc/resolv.conf /mnt/etc/resolv.conf 2>/dev/null
    chroot /mnt /bin/bash -c '
        set +e; export PATH=/usr/sbin:/usr/bin:/sbin:/bin
        [ -d /var/lib/waydroid/images ] || waydroid init -s VANILLA
        # Regenerate the base LXC config offline (init downloads images but not
        # /var/lib/waydroid/lxc/waydroid/config, which the manager needs).
        [ -f /var/lib/waydroid/lxc/waydroid/config ] || waydroid upgrade -o
        # LXC must mount cgroup read-WRITE (Android libprocessgroup creates
        # /sys/fs/cgroup/uid_*; the default cgroup:ro crash-loops zygote) and
        # provide /dev/hw_random (modern kernels name virtio-rng /dev/hwrng).
        sed -i "s/cgroup:ro/cgroup:rw:force/" /var/lib/waydroid/lxc/waydroid/config
        grep -q dev/hw_random /var/lib/waydroid/lxc/waydroid/config || \
          echo "lxc.mount.entry = /dev/hwrng dev/hw_random none bind,create=file,optional 0 0" >> /var/lib/waydroid/lxc/waydroid/config
        rm -f /run/dbus/system_bus_socket
        mkdir -p /run/dbus /var/lib/dbus; dbus-uuidgen > /var/lib/dbus/machine-id
        dbus-daemon --system --fork
        waydroid container start &
        export XDG_RUNTIME_DIR=/run/user/0; mkdir -p $XDG_RUNTIME_DIR/pulse; chmod 700 $XDG_RUNTIME_DIR
        # Waydroid session LXC-binds the PulseAudio socket; without a source the
        # container fails to start ("Failed to mount .../pulse/native").
        pulseaudio --start --exit-idle-time=-1 2>/dev/null; sleep 1
        [ -e $XDG_RUNTIME_DIR/pulse/native ] || : > $XDG_RUNTIME_DIR/pulse/native
        seatd & sleep 2
        weston --backend=headless-backend.so --socket=wayland-0 --idle-time=0 & sleep 4
        eval "$(dbus-launch --sh-syntax)"
        WAYLAND_DISPLAY=wayland-0 waydroid session start &
        for i in $(seq 1 50); do
            [ "$(waydroid shell -- getprop sys.boot_completed 2>/dev/null | tr -d "\r")" = 1 ] && break
            sleep 6
        done
        waydroid shell -- setprop service.adb.tcp.port 5555 2>/dev/null
        waydroid shell -- stop adbd 2>/dev/null; waydroid shell -- start adbd 2>/dev/null
    '
    # DNAT the VM :5555 to Android adbd in the LXC netns (192.168.240.x).
    AIP=$(chroot /mnt /bin/bash -c "waydroid shell -- ip -4 addr 2>/dev/null | grep -o 'inet 192.168.240.[0-9]*' | cut -d' ' -f2 | head -1")
    [ -n "$AIP" ] && { sysctl -w net.ipv4.ip_forward=1 >/dev/null 2>&1; iptables -t nat -A PREROUTING -p tcp --dport 5555 -j DNAT --to-destination "$AIP:5555"; iptables -t nat -A POSTROUTING -d "$AIP" -j MASQUERADE; }
    echo "ANDROID_ADB=$IP:5555"
    echo "ANDROID_STARTED"
fi

echo "=== READY ==="
# Stay up (this is a long-running VM, not a one-shot).
while true; do sleep 3600; done
