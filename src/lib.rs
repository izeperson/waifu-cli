use crossterm::event::{KeyCode, KeyModifiers};
use std::fs::OpenOptions;
use std::io::{self, Write};
use std::path::Path;

pub fn get_image_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        if bytes.len() < 24 {
            return None;
        }
        let width = u32::from_be_bytes(bytes[16..20].try_into().ok()?);
        let height = u32::from_be_bytes(bytes[20..24].try_into().ok()?);
        return Some((width, height));
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        if bytes.len() < 10 {
            return None;
        }
        let width = u16::from_le_bytes(bytes[6..8].try_into().ok()?) as u32;
        let height = u16::from_le_bytes(bytes[8..10].try_into().ok()?) as u32;
        return Some((width, height));
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12).is_some_and(|kind| kind == b"WEBP") {
        return match bytes.get(12..16)? {
            b"VP8X" if bytes.len() >= 30 => {
                let width = 1 + u32::from_le_bytes([bytes[24], bytes[25], bytes[26], 0]);
                let height = 1 + u32::from_le_bytes([bytes[27], bytes[28], bytes[29], 0]);
                Some((width, height))
            }
            b"VP8 " if bytes.len() >= 30 && bytes[23..26] == [0x9d, 0x01, 0x2a] => {
                let width = u16::from_le_bytes(bytes[26..28].try_into().ok()?) & 0x3fff;
                let height = u16::from_le_bytes(bytes[28..30].try_into().ok()?) & 0x3fff;
                Some((width as u32, height as u32))
            }
            b"VP8L" if bytes.len() >= 25 && bytes[20] == 0x2f => {
                let width = 1 + (((bytes[22] as u32 & 0x3f) << 8) | bytes[21] as u32);
                let height = 1
                    + (((bytes[24] as u32 & 0x0f) << 10)
                        | ((bytes[23] as u32) << 2)
                        | ((bytes[22] as u32 & 0xc0) >> 6));
                Some((width, height))
            }
            _ => None,
        };
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        let mut index = 2usize;
        while index.saturating_add(9) <= bytes.len() {
            if bytes[index] != 0xff {
                index += 1;
                continue;
            }
            let marker = bytes[index + 1];
            if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
                let height = u16::from_be_bytes(bytes[index + 5..index + 7].try_into().ok()?) as u32;
                let width = u16::from_be_bytes(bytes[index + 7..index + 9].try_into().ok()?) as u32;
                return Some((width, height));
            }
            if matches!(marker, 0xd8 | 0xd9 | 0x01 | 0xd0..=0xd7) {
                index += 2;
                continue;
            }
            if index + 4 > bytes.len() {
                return None;
            }
            index += 2 + u16::from_be_bytes(bytes[index + 2..index + 4].try_into().ok()?) as usize;
        }
    }
    None
}

pub fn looks_like_image(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n")
        || bytes.starts_with(&[0xff, 0xd8, 0xff])
        || bytes.starts_with(b"GIF87a")
        || bytes.starts_with(b"GIF89a")
        || (bytes.starts_with(b"RIFF") && bytes.get(8..12).is_some_and(|kind| kind == b"WEBP"))
        || bytes.starts_with(b"BM")
}

pub fn save_bytes_unique(url: &str, bytes: &[u8]) -> io::Result<String> {
    save_bytes_unique_in(Path::new("."), url, bytes)
}

pub fn save_bytes_unique_in(directory: &Path, url: &str, bytes: &[u8]) -> io::Result<String> {
    let path_part = url.split(['?', '#']).next().unwrap_or_default();
    let basename = path_part.rsplit('/').next().unwrap_or_default();
    let basename = if basename.is_empty() || basename == "." || basename == ".." {
        "waifu.png"
    } else {
        basename
    };
    let path = Path::new(basename);
    let stem = path.file_stem().and_then(|name| name.to_str()).unwrap_or("waifu");
    let extension = path.extension().and_then(|name| name.to_str());

    for suffix in 0u64.. {
        let filename = if suffix == 0 {
            basename.to_owned()
        } else if let Some(extension) = extension {
            format!("{}-{}.{}", stem, suffix, extension)
        } else {
            format!("{}-{}", stem, suffix)
        };
        let path = directory.join(&filename);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(bytes) {
                    drop(file);
                    let _ = std::fs::remove_file(&path);
                    return Err(error);
                }
                return Ok(filename);
            }
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    }
    unreachable!("infinite filename suffix range")
}

pub fn format_download_progress(downloaded: u64, total: Option<u64>) -> String {
    match total.filter(|total| *total > 0) {
        Some(total) => format!(
            "Downloading image {}% (q to cancel)",
            downloaded.saturating_mul(100).checked_div(total).unwrap_or(0).min(100)
        ),
        None => format!(
            "Downloading image ({:.1} MiB, q to cancel)",
            downloaded as f64 / (1024.0 * 1024.0)
        ),
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct TuiLayout {
    pub image_top: u16,
    pub image_height: u16,
    pub prompt_row: u16,
}

pub fn tui_layout(rows: u16) -> TuiLayout {
    TuiLayout {
        image_top: 1,
        image_height: rows.saturating_sub(3),
        prompt_row: rows.saturating_sub(1),
    }
}

pub fn is_ctrl_c(code: KeyCode, modifiers: KeyModifiers) -> bool {
    modifiers.contains(KeyModifiers::CONTROL) && matches!(code, KeyCode::Char('c' | 'C'))
}

pub fn is_loading_cancel_key(code: KeyCode, modifiers: KeyModifiers) -> bool {
    is_ctrl_c(code, modifiers) || matches!(code, KeyCode::Char('q') | KeyCode::Esc)
}
