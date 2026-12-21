//! Box-drawing (U+2500–U+257F) and block-element (U+2580–U+259F) characters
//! drawn as geometry instead of font glyphs.
//!
//! Font glyphs for these rarely fill the cell exactly (line height, fallback
//! fonts, fractional cell widths), which leaves gaps in the borders drawn by
//! tmux, htop, mc and dialog. Drawing them snapped to the pixel grid makes
//! adjacent cells join seamlessly at any font size.

use eframe::egui::{Color32, CornerRadius, Painter, Pos2, Rect};

/// Arm weights (up, right, down, left) for U+2500..=U+257F:
/// 0 none, 1 light, 2 heavy, 3 double.
const BOX: [&str; 128] = [
    // 2500
    "0101", "0202", "1010", "2020", "0101", "0202", "1010", "2020", //
    "0101", "0202", "1010", "2020", "0110", "0210", "0120", "0220", //
    // 2510
    "0011", "0012", "0021", "0022", "1100", "1200", "2100", "2200", //
    "1001", "1002", "2001", "2002", "1110", "1210", "2110", "1120", //
    // 2520
    "2120", "2210", "1220", "2220", "1011", "1012", "2011", "1021", //
    "2021", "2012", "1022", "2022", "0111", "0112", "0211", "0212", //
    // 2530
    "0121", "0122", "0221", "0222", "1101", "1102", "1201", "1202", //
    "2101", "2102", "2201", "2202", "1111", "1112", "1211", "1212", //
    // 2540
    "2111", "1121", "2121", "2112", "2211", "1122", "1221", "2212", //
    "1222", "2122", "2221", "2222", "0101", "0202", "1010", "2020", //
    // 2550
    "0303", "3030", "0310", "0130", "0330", "0013", "0031", "0033", //
    "1300", "3100", "3300", "1003", "3001", "3003", "1310", "3130", //
    // 2560
    "3330", "1013", "3031", "3033", "0313", "0131", "0333", "1303", //
    "3101", "3303", "1313", "3131", "3333", "0110", "0011", "1001", //
    // 2570 (diagonals 2571-2573 are left to the font)
    "1100", "", "", "", "0001", "1000", "0100", "0010", //
    "0002", "2000", "0200", "0020", "0201", "1020", "0102", "2010", //
];

/// Is `c` drawn by [`draw`]?
pub fn is_special(c: char) -> bool {
    let u = c as u32;
    (0x2500..=0x259F).contains(&u) && !(0x2571..=0x2573).contains(&u)
}

/// Draws `c` into `cell`; returns false when `c` is not handled here.
pub fn draw(painter: &Painter, cell: Rect, c: char, color: Color32, ppp: f32) -> bool {
    let u = c as u32;
    if !is_special(c) {
        return false;
    }
    let snap = |v: f32| (v * ppp).round() / ppp;
    let cell = Rect::from_min_max(
        Pos2::new(snap(cell.min.x), snap(cell.min.y)),
        Pos2::new(snap(cell.max.x), snap(cell.max.y)),
    );
    let fill = |r: Rect, col: Color32| {
        let r = Rect::from_min_max(
            Pos2::new(snap(r.min.x), snap(r.min.y)),
            Pos2::new(snap(r.max.x), snap(r.max.y)),
        );
        if r.width() > 0.0 && r.height() > 0.0 {
            painter.rect_filled(r, CornerRadius::ZERO, col);
        }
    };

    if u >= 0x2580 {
        block(cell, u, color, &fill);
        return true;
    }

    let spec = BOX[(u - 0x2500) as usize].as_bytes();
    let w = cell.width();
    let light = (w / 8.0).round().max(1.0 / ppp).max(1.0);
    let heavy = light * 2.0;
    let (cx, cy) = (snap(cell.center().x), snap(cell.center().y));
    let gap = light; // half distance between the strokes of a double line
    let thick = |weight: u8| if weight == b'2' { heavy } else { light };
    // Arms: up, right, down, left.
    let arms = [spec[0], spec[1], spec[2], spec[3]];
    // How far a perpendicular arm reaches past the centre so joins close.
    let vert_reach = arms[0].max(arms[2]);
    let horiz_reach = arms[1].max(arms[3]);
    let ext = |other: u8| match other {
        b'3' => gap + light / 2.0,
        b'2' => heavy / 2.0,
        b'1' => light / 2.0,
        _ => 0.0,
    };
    for (dir, &weight) in arms.iter().enumerate() {
        if weight == b'0' {
            continue;
        }
        let vertical = dir % 2 == 0;
        let reach = ext(if vertical { horiz_reach } else { vert_reach });
        let offsets: &[f32] = if weight == b'3' { &[-gap, gap] } else { &[0.0] };
        let t = thick(weight);
        for &off in offsets {
            let r = match dir {
                0 => Rect::from_min_max(
                    Pos2::new(cx + off - t / 2.0, cell.top()),
                    Pos2::new(cx + off + t / 2.0, cy + reach),
                ),
                2 => Rect::from_min_max(
                    Pos2::new(cx + off - t / 2.0, cy - reach),
                    Pos2::new(cx + off + t / 2.0, cell.bottom()),
                ),
                1 => Rect::from_min_max(
                    Pos2::new(cx - reach, cy + off - t / 2.0),
                    Pos2::new(cell.right(), cy + off + t / 2.0),
                ),
                _ => Rect::from_min_max(
                    Pos2::new(cell.left(), cy + off - t / 2.0),
                    Pos2::new(cx + reach, cy + off + t / 2.0),
                ),
            };
            fill(r, color);
        }
    }
    true
}

fn block(cell: Rect, u: u32, color: Color32, fill: &dyn Fn(Rect, Color32)) {
    let (x0, y0, w, h) = (cell.left(), cell.top(), cell.width(), cell.height());
    let part = |fx0: f32, fy0: f32, fx1: f32, fy1: f32| {
        Rect::from_min_max(
            Pos2::new(x0 + w * fx0, y0 + h * fy0),
            Pos2::new(x0 + w * fx1, y0 + h * fy1),
        )
    };
    match u {
        0x2580 => fill(part(0.0, 0.0, 1.0, 0.5), color),
        0x2581..=0x2588 => {
            let n = (u - 0x2580) as f32 / 8.0;
            fill(part(0.0, 1.0 - n, 1.0, 1.0), color)
        }
        0x2589..=0x258F => {
            let n = (0x2590 - u) as f32 / 8.0;
            fill(part(0.0, 0.0, n, 1.0), color)
        }
        0x2590 => fill(part(0.5, 0.0, 1.0, 1.0), color),
        0x2591..=0x2593 => {
            let alpha = [0.25, 0.5, 0.75][(u - 0x2591) as usize];
            fill(cell, color.gamma_multiply(alpha))
        }
        0x2594 => fill(part(0.0, 0.0, 1.0, 0.125), color),
        0x2595 => fill(part(0.875, 0.0, 1.0, 1.0), color),
        _ => {
            // Quadrants 2596..=259F: bits UL, UR, LL, LR.
            const Q: [u8; 10] = [
                0b0010, 0b0001, 0b1000, 0b1011, 0b1001, 0b1110, 0b1101, 0b0100, 0b0110, 0b0111,
            ];
            let bits = Q[(u - 0x2596) as usize];
            if bits & 0b1000 != 0 {
                fill(part(0.0, 0.0, 0.5, 0.5), color);
            }
            if bits & 0b0100 != 0 {
                fill(part(0.5, 0.0, 1.0, 0.5), color);
            }
            if bits & 0b0010 != 0 {
                fill(part(0.0, 0.5, 0.5, 1.0), color);
            }
            if bits & 0b0001 != 0 {
                fill(part(0.5, 0.5, 1.0, 1.0), color);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_covers_every_box_character() {
        for u in 0x2500u32..=0x257F {
            let spec = BOX[(u - 0x2500) as usize];
            let c = char::from_u32(u).unwrap();
            if is_special(c) {
                assert_eq!(spec.len(), 4, "U+{u:04X}");
                assert!(spec.bytes().any(|b| b != b'0'), "U+{u:04X} has no arms");
            }
        }
        assert!(!is_special('\u{2571}'));
        assert!(is_special('\u{2588}'));
        assert!(!is_special('a'));
    }
}
