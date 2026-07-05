//! Live test of the Rust RFB/VNC client against a running wayvnc in a microVM.
//! Usage: cargo run --example vnc_test -- <vm_ip>
//! Saves the first few JPEG frames to the scratchpad for visual verification.

use std::sync::mpsc;
use std::time::Duration;
use wandroid_lib::core_api::vnc_video::{self, VncEvent};

fn main() {
    let ip = std::env::args().nth(1).expect("usage: vnc_test <vm_ip>");
    let outdir = std::env::args()
        .nth(2)
        .unwrap_or_else(|| "/tmp".to_string());
    let (tx, rx) = mpsc::channel();
    let _handle =
        vnc_video::start_stream("vnc-test", &[format!("{ip}:5900")], move |ev| match ev {
            VncEvent::Session { width, height } => println!("session {width}x{height}"),
            VncEvent::Frame { jpeg } => {
                let _ = tx.send(jpeg);
            }
            VncEvent::Closed { reason } => println!("closed: {reason}"),
        })
        .expect("start_stream");

    for i in 0..3 {
        match rx.recv_timeout(Duration::from_secs(12)) {
            Ok(jpeg) => {
                let path = format!("{outdir}/vnc_frame_{i}.jpg");
                std::fs::write(&path, &jpeg).unwrap();
                println!("frame {i}: {} bytes -> {path}", jpeg.len());
            }
            Err(e) => {
                println!("no frame {i}: {e}");
                break;
            }
        }
    }
}
