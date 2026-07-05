//! Verify the embedded display's vsock path: guest bridges vsock:5900 →
//! wayvnc, host forwards 127.0.0.1:<port> → vsock:5900, and an RFB banner
//! comes back over pure localhost (no macOS Local-Network permission).
//!
//! Run: cargo run --example vnc_vsock_check

use std::io::Read;
use std::net::TcpStream;
use std::time::Duration;

use wandroid_lib::core_api::{container_android, microvm, vsock_adb_proxy};

const ID: &str = "vncvsock-lab";

fn main() {
    let _ = container_android::clone_base_rootfs(ID).expect("clone rootfs");
    println!("booting via product path…");
    let vm = container_android::start(ID, 1536).expect("start");
    println!("adb endpoint: {:?} (vsock = 127.0.0.1)", vm.adb_endpoint);

    let console = std::fs::read_to_string(
        microvm::microvm_dir().join(ID).join("console.log"),
    )
    .unwrap_or_default();
    println!(
        "guest markers: VSOCK_ADB_UP={} VSOCK_VNC_UP={} ZRAM_ON={}",
        console.contains("VSOCK_ADB_UP"),
        console.contains("VSOCK_VNC_UP"),
        console.contains("ZRAM_ON"),
    );
    assert!(console.contains("VSOCK_VNC_UP"), "guest VNC bridge missing");

    // Host side: forward a localhost port to guest vsock:5900 and expect RFB.
    let port = vsock_adb_proxy::pick_free_port().expect("port");
    let ctl = microvm::ctl_sock_path(ID);
    let ep = vsock_adb_proxy::start_forward(&ctl, port, 5900).expect("forward");
    let mut sock = TcpStream::connect(&ep).expect("connect localhost forward");
    sock.set_read_timeout(Some(Duration::from_secs(8))).unwrap();
    let mut banner = [0u8; 12];
    sock.read_exact(&mut banner).expect("read RFB banner");
    println!(
        "RFB banner via {ep}: {:?}",
        String::from_utf8_lossy(&banner)
    );
    assert!(banner.starts_with(b"RFB 003."), "not an RFB server");
    println!("✅ VNC-over-vsock VERIFIED (display works with Local Network denied)");

    container_android::stop(ID);
    let _ = std::fs::remove_dir_all(microvm::microvm_dir().join(ID));
    println!("cleaned up");
}
