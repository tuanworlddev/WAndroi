//! Print the internal SDK status for this machine as JSON.
//! Run: cargo run --example detect

use wandroid_lib::core_api::sdk_internal;

fn main() {
    let status = sdk_internal::status();
    println!("{}", serde_json::to_string_pretty(&status).unwrap());
}
