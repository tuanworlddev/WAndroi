//! D4 research prototype: adb transport over VSOCK instead of NAT TCP.
//!
//! Why: the TCP path is `adb ↔ vm_ip:5555 (NAT DHCP) ↔ guest socat ↔ Android
//! adbd`, which (a) depends on the NAT DHCP lease — the guest IP can CHANGE
//! across reboots/sleeps (observed live: an instance moved .135→.136, orphaning
//! every saved endpoint) — and (b) crosses the macOS bridge/NAT stack.
//! VSOCK is a direct host↔guest channel with no IP, no DHCP, no bridge.
//!
//! Plumbing (all verified live, see docs/research/breakthrough-performance.md):
//! - guest kernel: CONFIG_VSOCKETS + CONFIG_VIRTIO_VSOCKETS (built 6.12.95)
//! - guest side:   `socat VSOCK-LISTEN:5555,fork TCP:<container>:5555`
//!   (android-start.sh, guarded on /dev/vsock so old kernels skip it)
//! - host side:    the VZ helper's `vsock-listen <tcp> <vsock>` control command
//!   opens 127.0.0.1:<tcp> and bridges each accepted connection to guest
//!   vsock:<vsock>. The bridge MUST live in the helper: VZVirtioSocketDevice
//!   connections only exist inside the process that owns the VZVirtualMachine.
//! - this module:  asks the helper to start the bridge and hands back an
//!   endpoint `adb connect` understands.

use std::net::TcpStream;
use std::path::Path;
use std::time::{Duration, Instant};

use super::error::{Error, Result};
use super::fast_boot;

/// Ask the OS for a free localhost TCP port (bind :0, read, release).
pub fn pick_free_port() -> Result<u16> {
    let l = std::net::TcpListener::bind("127.0.0.1:0")?;
    Ok(l.local_addr()?.port())
}

/// Start a host TCP → guest VSOCK forward through the helper's control socket
/// and wait until the listener accepts. Returns the adb endpoint
/// (`127.0.0.1:<port>`).
pub fn start_forward(ctl_sock: &Path, tcp_port: u16, vsock_port: u32) -> Result<String> {
    fast_boot::ctl(ctl_sock, &format!("vsock-listen {tcp_port} {vsock_port}"))?;
    let ep = format!("127.0.0.1:{tcp_port}");
    // The listener thread comes up asynchronously — wait for it to accept.
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        match TcpStream::connect_timeout(&ep.parse().unwrap(), Duration::from_millis(300)) {
            Ok(_) => return Ok(ep),
            Err(_) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(50))
            }
            Err(e) => return Err(Error::Other(format!("vsock forward not up on {ep}: {e}"))),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn free_port_is_plausible() {
        let p = pick_free_port().unwrap();
        assert!(p >= 1024);
    }
}
