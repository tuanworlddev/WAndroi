use crate::core::error::{Error, Result};
use crate::core::exec;

/// Copy a PNG file to the macOS clipboard (as an image, not a path).
#[tauri::command]
pub async fn copy_image_to_clipboard(path: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        if !std::path::Path::new(&path).is_file() {
            return Err(Error::Other(format!("file not found: {path}")));
        }
        let script = format!(
            r#"set the clipboard to (read (POSIX file "{}") as «class PNGf»)"#,
            path.replace('"', "\\\"")
        );
        exec::run_ok("/usr/bin/osascript", &["-e", &script], None)?;
        Ok(())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Reveal a file in Finder.
#[tauri::command]
pub async fn reveal_in_finder(path: String) -> Result<()> {
    tauri::async_runtime::spawn_blocking(move || {
        exec::run_ok("/usr/bin/open", &["-R", &path], None)?;
        Ok(())
    })
    .await
    .map_err(|e| Error::Other(e.to_string()))?
}

/// Read a host image file as base64 (for in-app screenshot preview).
#[tauri::command]
pub fn read_image_base64(path: String) -> Result<String> {
    let bytes = std::fs::read(&path)?;
    if bytes.len() > 30 * 1024 * 1024 {
        return Err(Error::Other("image too large to preview".into()));
    }
    Ok(base64_encode(&bytes))
}

/// Open (or focus) a floating always-on-top window that streams one device —
/// independent of the main window, both can view and control simultaneously
/// (the stream hub fans packets out to every subscriber).
#[tauri::command]
pub async fn open_display_window(
    app: tauri::AppHandle,
    instance_id: String,
    name: String,
) -> Result<()> {
    use tauri::Manager;
    // Opening a display is a foreground interaction — keep the instance Active
    // so auto farm management never parks a device the user is looking at.
    crate::core::background_loop::mark_interaction(&instance_id);
    // Window labels only allow [a-zA-Z0-9-/:_]; instance ids are UUID-ish but
    // sanitize anyway so a odd id can't make the label invalid.
    let safe: String = instance_id
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    let label = format!("float-{safe}");
    if let Some(w) = app.get_webview_window(&label) {
        let _ = w.set_focus();
        return Ok(());
    }
    let url = format!(
        "index.html?float={}&name={}",
        urlencode(&instance_id),
        urlencode(&name)
    );
    tauri::WebviewWindowBuilder::new(&app, &label, tauri::WebviewUrl::App(url.into()))
        .title(format!("{name} — WAndroid"))
        .inner_size(400.0, 780.0)
        .min_inner_size(240.0, 420.0)
        .always_on_top(true)
        .build()
        .map_err(|e| Error::Other(format!("failed to open display window: {e}")))?;
    Ok(())
}

fn urlencode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = u32::from_be_bytes([0, b[0], b[1], b[2]]);
        out.push(TABLE[(n >> 18 & 63) as usize] as char);
        out.push(TABLE[(n >> 12 & 63) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(n >> 6 & 63) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(n & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip_known_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }
}
