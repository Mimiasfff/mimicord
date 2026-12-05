//! Turns `assets/icon.jpg` into the app icon at build time:
//! - a multi-size .ico embedded in the .exe files (Explorer, taskbar, Start)
//! - a 256 px RGBA image for the window icon and the in-app logo
//!
//! The picture is center-cropped to a square and given rounded corners.

use std::env;
use std::fs::{self, File};
use std::path::PathBuf;

use image::codecs::ico::{IcoEncoder, IcoFrame};
use image::imageops::FilterType;
use image::{DynamicImage, ExtendedColorType, RgbaImage};

const SOURCE: &str = "assets/icon.jpg";

/// Square crop + resize + rounded-corner alpha mask (anti-aliased).
fn rounded(src: &DynamicImage, size: u32) -> RgbaImage {
    let mut img = src.resize_exact(size, size, FilterType::Lanczos3).to_rgba8();
    let n = size as f32;
    let r = n * 0.22;
    for (x, y, px) in img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let dx = (r - fx).max(fx - (n - r)).max(0.0);
        let dy = (r - fy).max(fy - (n - r)).max(0.0);
        let coverage = (r - (dx * dx + dy * dy).sqrt() + 0.5).clamp(0.0, 1.0);
        px[3] = (px[3] as f32 * coverage).round() as u8;
    }
    img
}

fn main() {
    println!("cargo:rerun-if-changed={SOURCE}");
    println!("cargo:rerun-if-changed=build.rs");
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));

    let original = image::open(SOURCE).expect("couldn't read assets/icon.jpg");
    let (w, h) = (original.width(), original.height());
    let side = w.min(h);
    // Crop to a square, then shrink once so the per-size resizes are cheap.
    let square = original
        .crop_imm((w - side) / 2, (h - side) / 2, side, side)
        .resize_exact(512, 512, FilterType::Triangle);

    let big = rounded(&square, 256);
    fs::write(out.join("icon_256.rgba"), big.as_raw()).expect("write rgba icon");
    big.save(out.join("icon_256.png")).expect("write png icon");

    let images: Vec<(RgbaImage, u32)> =
        [16, 24, 32, 48, 64, 128, 256].into_iter().map(|s| (rounded(&square, s), s)).collect();
    let frames: Vec<IcoFrame> = images
        .iter()
        .map(|(img, s)| IcoFrame::as_png(img.as_raw(), *s, *s, ExtendedColorType::Rgba8).expect("encode icon frame"))
        .collect();
    let ico = out.join("mimicord.ico");
    IcoEncoder::new(File::create(&ico).expect("create .ico")).encode_images(&frames).expect("write .ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let name = concat!("Mimicord ", env!("CARGO_PKG_VERSION"));
        winresource::WindowsResource::new()
            .set_icon(ico.to_str().expect("utf-8 path"))
            .set("ProductName", name)
            .set("FileDescription", name)
            .set("Comments", "yes discord but no suck")
            .compile()
            .expect("embed icon resource");
    }
}
