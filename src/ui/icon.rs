//! Window icon, rendered procedurally so no binary asset is needed at
//! runtime (packaging adds `.ico` / `.png` files generated from the same
//! design, see `assets/icons`).

use eframe::egui::IconData;

const SIZE: usize = 64;

pub fn app_icon() -> IconData {
    IconData {
        rgba: render(SIZE),
        width: SIZE as u32,
        height: SIZE as u32,
    }
}

/// Renders the icon as RGBA8 at `size`×`size` pixels.
pub fn render(size: usize) -> Vec<u8> {
    let s = size as f32;
    let mut rgba = vec![0u8; size * size * 4];
    let radius = s * 0.22;
    let pad = s * 0.03;
    // Flat graphite tile, light chevron, warm accent underscore (the
    // default accent of the design tokens).
    let tile: [u8; 3] = [0x23, 0x24, 0x28];
    let chevron: [u8; 3] = [0xd6, 0xd6, 0xd9];
    let accent: [u8; 3] = [0xc8, 0xa9, 0x6a];
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let cov = rounded_rect_coverage(fx, fy, pad, pad, s - pad, s - pad, radius);
            if cov <= 0.0 {
                continue;
            }
            let mut c = tile.map(f32::from);
            // ">" chevron and "_" underscore.
            let stroke = s * 0.075;
            let d1 = seg_dist(fx, fy, s * 0.27, s * 0.30, s * 0.47, s * 0.50);
            let d2 = seg_dist(fx, fy, s * 0.47, s * 0.50, s * 0.27, s * 0.70);
            let d3 = seg_dist(fx, fy, s * 0.55, s * 0.70, s * 0.74, s * 0.70);
            for (d, ink_rgb) in [(d1.min(d2), chevron), (d3, accent)] {
                let ink = (stroke - d).clamp(0.0, 1.0);
                for i in 0..3 {
                    c[i] += (f32::from(ink_rgb[i]) - c[i]) * ink;
                }
            }
            let o = (y * size + x) * 4;
            rgba[o] = c[0] as u8;
            rgba[o + 1] = c[1] as u8;
            rgba[o + 2] = c[2] as u8;
            rgba[o + 3] = (cov * 255.0) as u8;
        }
    }
    rgba
}

fn rounded_rect_coverage(x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) -> f32 {
    let cx = x.clamp(x0 + r, x1 - r);
    let cy = y.clamp(y0 + r, y1 - r);
    let d = ((x - cx).powi(2) + (y - cy).powi(2)).sqrt();
    (r - d + 0.5).clamp(0.0, 1.0)
}

fn seg_dist(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    let (qx, qy) = (ax + t * dx, ay + t * dy);
    ((px - qx).powi(2) + (py - qy).powi(2)).sqrt()
}

#[cfg(test)]
mod tests {
    #[test]
    fn icon_has_expected_size_and_opaque_center() {
        let px = super::render(64);
        assert_eq!(px.len(), 64 * 64 * 4);
        let center = (32 * 64 + 32) * 4;
        assert_eq!(px[center + 3], 255);
        assert_eq!(px[3], 0, "corner is transparent");
    }
}
