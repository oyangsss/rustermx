//! Regenerates the packaged icon files from the same drawing the window
//! icon uses (`rustermx::ui::icon::render`):
//!
//! * `assets/icons/rustermx.ico` — Windows (exe resource and installer),
//!   16–256 px, PNG-compressed entries;
//! * `assets/icons/rustermx-{size}.png` — Linux hicolor theme sizes.
//!
//! ```text
//! cargo run --example gen_icons
//! ```

use std::path::Path;

const ICO_SIZES: [usize; 7] = [16, 24, 32, 48, 64, 128, 256];
const PNG_SIZES: [usize; 8] = [16, 24, 32, 48, 64, 128, 256, 512];

fn png_bytes(size: usize) -> Vec<u8> {
    let rgba = rustermx::ui::icon::render(size);
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, size as u32, size as u32);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().expect("png header");
        w.write_image_data(&rgba).expect("png data");
    }
    out
}

fn ico_bytes() -> Vec<u8> {
    let images: Vec<(usize, Vec<u8>)> = ICO_SIZES.iter().map(|&s| (s, png_bytes(s))).collect();
    let mut out = Vec::new();
    // ICONDIR
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&(images.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * images.len();
    for (size, data) in &images {
        // ICONDIRENTRY: 0 means 256.
        let dim = if *size >= 256 { 0 } else { *size as u8 };
        out.extend_from_slice(&[dim, dim, 0, 0]);
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += data.len();
    }
    for (_, data) in &images {
        out.extend_from_slice(data);
    }
    out
}

fn main() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/icons");
    std::fs::create_dir_all(&dir).expect("create assets/icons");
    std::fs::write(dir.join("rustermx.ico"), ico_bytes()).expect("write ico");
    for s in PNG_SIZES {
        std::fs::write(dir.join(format!("rustermx-{s}.png")), png_bytes(s)).expect("write png");
    }
    println!("icons written to {}", dir.display());
}
