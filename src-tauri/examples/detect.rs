//! Print the SDK detection result for this machine as JSON.
//! Run: cargo run --example detect

use wandroid_lib::core_api::android_sdk::{detect, DetectionEnv};

fn main() {
    let status = detect(&DetectionEnv::from_process(None));
    println!("{}", serde_json::to_string_pretty(&status).unwrap());
}
