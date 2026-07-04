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
