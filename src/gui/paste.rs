//! Ctrl+V into the chat: pasted images and copied files become attachments.
//!
//! egui turns Ctrl+V into `Event::PasteImage` when the clipboard holds an image
//! (a screenshot, "Copy image" in a browser) and `Event::Paste` for text. A file
//! copied in a file manager arrives as text made of `file://` URIs.

use std::path::PathBuf;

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
        let decoded = match decoded.as_bytes() {
            [b'/', drive, b':', b'/', ..] if drive.is_ascii_alphabetic() => decoded[1..].to_owned(),
            _ => decoded,
        };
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

    #[cfg(windows)]
    #[test]
    fn windows_drive_uris_keep_their_absolute_paths() {
        assert_eq!(
            parse_file_uris("file:///C:/Users/Test/a%20b.png"),
            Some(vec![PathBuf::from("C:/Users/Test/a b.png")]),
        );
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
}
