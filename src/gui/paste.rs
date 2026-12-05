//! Ctrl+V into the chat: pasted images and copied files become attachments.
//!
//! egui turns Ctrl+V into `Event::PasteImage` when the clipboard holds an image
//! (a screenshot, "Copy image" in a browser) and `Event::Paste` for text. A file
//! copied in a file manager arrives as text made of `file://` URIs.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};
use eframe::egui::ColorImage;
use image::{ImageFormat, RgbaImage};

/// Pasted images older than this are removed the next time something is pasted.
const KEEP_FOR: Duration = Duration::from_secs(24 * 60 * 60);

/// Where pasted images are written before they're uploaded.
fn paste_dir() -> PathBuf {
    std::env::temp_dir().join("mimicord-paste")
}

/// Writes a pasted image to a PNG file in the temp folder and returns its path.
pub fn save_image(image: &ColorImage) -> Result<PathBuf> {
    let [w, h] = image.resolution();
    let bytes: Vec<u8> = image.pixels().iter().flat_map(|c| c.to_srgba_unmultiplied()).collect();
    let rgba = RgbaImage::from_raw(w as u32, h as u32, bytes).context("pasted image has the wrong size")?;

    let dir = paste_dir();
    std::fs::create_dir_all(&dir).context("couldn't create the paste folder")?;
    remove_stale(&dir);

    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
    let mut path = dir.join(format!("pasted-{stamp}.png"));
    let mut n = 2;
    while path.exists() {
        path = dir.join(format!("pasted-{stamp}-{n}.png"));
        n += 1;
    }
    rgba.save_with_format(&path, ImageFormat::Png).context("couldn't save the pasted image")?;
    Ok(path)
}

fn remove_stale(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let now = SystemTime::now();
    for entry in entries.flatten() {
        let old = entry
            .metadata()
            .and_then(|m| m.modified())
            .is_ok_and(|t| now.duration_since(t).is_ok_and(|age| age > KEEP_FOR));
        if old {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// If pasted text is only a list of copied files (`file://` URIs, as KDE and
/// GNOME file managers put on the clipboard), returns their paths.
/// Ordinary text returns `None` and is pasted as text.
pub fn copied_files(text: &str) -> Option<Vec<PathBuf>> {
    let paths = parse_file_uris(text)?;
    paths.iter().all(|p| p.is_file()).then_some(paths)
}

fn parse_file_uris(text: &str) -> Option<Vec<PathBuf>> {
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty()).peekable();
    // Nautilus prefixes the list with "x-special/nautilus-clipboard" and "copy"/"cut".
    if lines.peek() == Some(&"x-special/nautilus-clipboard") {
        lines.next();
        if matches!(lines.peek(), Some(&"copy" | &"cut")) {
            lines.next();
        }
    }
    let mut paths = Vec::new();
    for line in lines {
        let rest = line.strip_prefix("file://")?;
        // Only local files: "file:///path" or "file://localhost/path".
        let rest = rest.strip_prefix("localhost").unwrap_or(rest);
        if !rest.starts_with('/') {
            return None;
        }
        let decoded = percent_decode(rest)?;
        // Windows URIs look like file:///C:/dir/file.png.
        #[cfg(windows)]
        let decoded = decoded.strip_prefix('/').map(str::to_owned).unwrap_or(decoded);
        paths.push(PathBuf::from(decoded));
    }
    (!paths.is_empty()).then_some(paths)
}

fn percent_decode(s: &str) -> Option<String> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::Color32;

    #[test]
    fn parses_kde_and_gnome_file_lists() {
        let kde = "file:///home/me/Pictures/a%20b.png\nfile:///tmp/c.jpg\n";
        assert_eq!(
            parse_file_uris(kde),
            Some(vec![PathBuf::from("/home/me/Pictures/a b.png"), PathBuf::from("/tmp/c.jpg")])
        );
        let gnome = "x-special/nautilus-clipboard\ncopy\nfile:///tmp/%C3%A9t%C3%A9.png";
        assert_eq!(parse_file_uris(gnome), Some(vec![PathBuf::from("/tmp/été.png")]));
        assert_eq!(parse_file_uris("file://localhost/tmp/x"), Some(vec![PathBuf::from("/tmp/x")]));
    }

    #[test]
    fn leaves_ordinary_text_alone() {
        assert_eq!(parse_file_uris("hello"), None);
        assert_eq!(parse_file_uris("see file:///tmp/x.png"), None);
        assert_eq!(parse_file_uris("file:///tmp/x.png\nand some words"), None);
        assert_eq!(parse_file_uris("file://server/share/x.png"), None);
        assert_eq!(parse_file_uris("file:///tmp/bad%zz"), None);
        assert_eq!(parse_file_uris(""), None);
        assert_eq!(copied_files("file:///definitely/not/here.png"), None);
    }

    #[test]
    fn saves_a_pasted_image_as_png() {
        let image = ColorImage::new([3, 2], vec![Color32::from_rgba_unmultiplied(255, 0, 0, 128); 6]);
        let path = save_image(&image).unwrap();
        let back = image::open(&path).unwrap().to_rgba8();
        assert_eq!(back.dimensions(), (3, 2));
        let [r, g, _, a] = back.get_pixel(0, 0).0;
        assert!(r >= 253 && g == 0, "colour survives premultiplied alpha: {r} {g}");
        assert_eq!(a, 128);
        std::fs::remove_file(path).unwrap();
    }
}
