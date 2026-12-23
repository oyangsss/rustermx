//! Window icon, rendered procedurally so no binary asset is needed at
//! runtime (packaging adds `.ico` / `.png` files generated from the same
//! design, see `assets/icons`).

use eframe::egui::IconData;

const SIZE: usize = 64;

// The mark: two prompt chevrons, `>` and `<`, that meet as an X, on a tile
// the colour of rust. Coordinates are fractions of the size.
type Rgb = [f32; 3];
const TILE_TOP: Rgb = [232.0, 114.0, 58.0];
const TILE_BOTTOM: Rgb = [178.0, 66.0, 22.0];
const LIGHT: Rgb = [255.0, 246.0, 238.0];
const DARK: Rgb = [48.0, 20.0, 10.0];
const LEFT: [(f32, f32); 3] = [(0.225, 0.265), (0.43, 0.5), (0.225, 0.735)];
const RIGHT: [(f32, f32); 3] = [(0.775, 0.265), (0.57, 0.5), (0.775, 0.735)];
/// Half the width of a stroke.
const STROKE: f32 = 0.062;

fn blend(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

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
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let cov = rounded_rect_coverage(fx, fy, pad, pad, s - pad, s - pad, radius);
            if cov <= 0.0 {
                continue;
            }
            let mut c = blend(TILE_TOP, TILE_BOTTOM, fy / s);
            let stroke = s * STROKE;
            for (points, ink) in [(LEFT, LIGHT), (RIGHT, DARK)] {
                let [a, b, e] = points.map(|(px, py)| (px * s, py * s));
                let d =
                    seg_dist(fx, fy, a.0, a.1, b.0, b.1).min(seg_dist(fx, fy, b.0, b.1, e.0, e.1));
                c = blend(c, ink, (stroke - d + 0.5).clamp(0.0, 1.0));
            }
            let o = (y * size + x) * 4;
            for i in 0..3 {
                rgba[o + i] = c[i].round() as u8;
            }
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
