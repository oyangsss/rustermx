//! The single icon set: line icons in the Lucide style (24-unit grid,
//! drawn at 16 px with a 1.5 px stroke), painted as vectors so they stay
//! sharp at any UI scale and need no font or image asset. OS marks for the
//! session list are the only coloured icons.
//!
//! Use [`atom`] to put an icon inside any egui button, menu entry or
//! selectable, and [`icon_button`] for icon-only ghost buttons.

use super::tokens::{self, size, Tokens};
use crate::core::session::OsKind;
use eframe::egui::{
    self, epaint::PathShape, pos2, vec2, Atom, Color32, CornerRadius, Painter, Pos2, Rect,
    Response, Sense, Stroke, StrokeKind, Ui,
};
use std::f32::consts::{PI, TAU};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icon {
    Plus,
    Minus,
    Close,
    ChevronDown,
    ChevronUp,
    ChevronLeft,
    ChevronRight,
    Search,
    Settings,
    Activity,
    PanelLeft,
    PanelBottom,
    Columns,
    Rows,
    Terminal,
    Folder,
    FolderPlus,
    File,
    Upload,
    Download,
    Lock,
    Key,
    Trash,
    Pencil,
    Star,
    StarFilled,
    Pin,
    Check,
    Alert,
    Info,
    Refresh,
    Undo,
    Home,
    ArrowUp,
    Play,
    Stop,
    Plug,
    Power,
    Maximize,
    Restore,
    /// Window button: maximise (a square).
    WindowMaximize,
    /// Window button: restore (two overlapping squares).
    WindowRestore,
    More,
    Palette,
    Copy,
    Clock,
    Book,
    Server,
    Monitor,
    Zap,
    Eye,
    EyeOff,
    Record,
    Sort,
    Menu,
    Filter,
    Command,
    Clipboard,
    TextCursor,
    SelectAll,
    Link,
    ExternalLink,
    Eraser,
    Type,
    /// Two arrows in opposite directions (port forwarding).
    Exchange,
}

/// Scales the 24-unit design grid into `rect`.
struct Pen<'a> {
    p: &'a Painter,
    o: Pos2,
    s: f32,
    stroke: Stroke,
    color: Color32,
}

impl Pen<'_> {
    fn pt(&self, x: f32, y: f32) -> Pos2 {
        pos2(self.o.x + x * self.s, self.o.y + y * self.s)
    }
    fn line(&self, a: (f32, f32), b: (f32, f32)) {
        self.p
            .line_segment([self.pt(a.0, a.1), self.pt(b.0, b.1)], self.stroke);
    }
    fn poly(&self, pts: &[(f32, f32)]) {
        let v = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(PathShape::line(v, self.stroke));
    }
    fn closed(&self, pts: &[(f32, f32)]) {
        let v = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p.add(PathShape::closed_line(v, self.stroke));
    }
    fn filled(&self, pts: &[(f32, f32)]) {
        let v = pts.iter().map(|&(x, y)| self.pt(x, y)).collect();
        self.p
            .add(PathShape::convex_polygon(v, self.color, Stroke::NONE));
    }
    fn circle(&self, c: (f32, f32), r: f32) {
        self.p
            .circle_stroke(self.pt(c.0, c.1), r * self.s, self.stroke);
    }
    fn dot(&self, c: (f32, f32), r: f32) {
        self.p
            .circle_filled(self.pt(c.0, c.1), r * self.s, self.color);
    }
    fn rect(&self, x: f32, y: f32, w: f32, h: f32, r: f32) {
        let rect = Rect::from_min_size(self.pt(x, y), vec2(w * self.s, h * self.s));
        self.p.rect_stroke(
            rect,
            CornerRadius::same((r * self.s).round() as u8),
            self.stroke,
            StrokeKind::Middle,
        );
    }
    /// Arc around `c` from `a0` to `a1` degrees (0 = right, clockwise).
    fn arc(&self, c: (f32, f32), r: f32, a0: f32, a1: f32) {
        self.p
            .add(PathShape::line(arc_points(self, c, r, a0, a1), self.stroke));
    }
}

fn arc_points(pen: &Pen, c: (f32, f32), r: f32, a0: f32, a1: f32) -> Vec<Pos2> {
    let n = (((a1 - a0).abs() / 12.0).ceil() as usize).max(2);
    (0..=n)
        .map(|i| {
            let a = (a0 + (a1 - a0) * i as f32 / n as f32).to_radians();
            pen.pt(c.0 + r * a.cos(), c.1 + r * a.sin())
        })
        .collect()
}

fn star(c: (f32, f32), outer: f32, inner: f32) -> Vec<(f32, f32)> {
    (0..10)
        .map(|i| {
            let r = if i % 2 == 0 { outer } else { inner };
            let a = -PI / 2.0 + i as f32 * TAU / 10.0;
            (c.0 + r * a.cos(), c.1 + r * a.sin())
        })
        .collect()
}

/// Paints `icon` centred in `rect` (a square works best).
pub fn paint(p: &Painter, rect: Rect, icon: Icon, color: Color32) {
    let side = rect.width().min(rect.height());
    let o = rect.center() - vec2(side, side) / 2.0;
    let pen = Pen {
        p,
        o,
        s: side / 24.0,
        stroke: Stroke::new(size::ICON_STROKE * (side / size::ICON).max(0.75), color),
        color,
    };
    use Icon::*;
    match icon {
        Clipboard => {
            pen.rect(5.0, 4.0, 14.0, 17.0, 2.0);
            pen.rect(9.0, 2.0, 6.0, 4.0, 1.0);
        }
        TextCursor => {
            pen.line((12.0, 4.0), (12.0, 20.0));
            pen.line((9.0, 4.0), (15.0, 4.0));
            pen.line((9.0, 20.0), (15.0, 20.0));
        }
        SelectAll => {
            for (x, y, dx, dy) in [
                (4.0, 4.0, 1.0, 1.0),
                (20.0, 4.0, -1.0, 1.0),
                (4.0, 20.0, 1.0, -1.0),
                (20.0, 20.0, -1.0, -1.0),
            ] {
                pen.poly(&[(x + 4.0 * dx, y), (x, y), (x, y + 4.0 * dy)]);
            }
            pen.line((8.0, 10.0), (16.0, 10.0));
            pen.line((8.0, 14.0), (14.0, 14.0));
        }
        Link => {
            pen.poly(&[
                (10.0, 7.0),
                (7.0, 7.0),
                (4.0, 9.5),
                (4.0, 14.5),
                (7.0, 17.0),
                (10.0, 17.0),
            ]);
            pen.poly(&[
                (14.0, 7.0),
                (17.0, 7.0),
                (20.0, 9.5),
                (20.0, 14.5),
                (17.0, 17.0),
                (14.0, 17.0),
            ]);
            pen.line((8.5, 12.0), (15.5, 12.0));
        }
        ExternalLink => {
            pen.poly(&[
                (11.0, 5.0),
                (5.0, 5.0),
                (5.0, 19.0),
                (19.0, 19.0),
                (19.0, 13.0),
            ]);
            pen.poly(&[(14.0, 4.0), (20.0, 4.0), (20.0, 10.0)]);
            pen.line((20.0, 4.0), (11.0, 13.0));
        }
        Eraser => {
            pen.closed(&[
                (9.0, 19.0),
                (4.0, 14.0),
                (13.5, 4.5),
                (19.5, 10.5),
                (11.0, 19.0),
            ]);
            pen.line((8.5, 9.5), (14.5, 15.5));
            pen.line((9.0, 20.0), (20.0, 20.0));
        }
        Type => {
            pen.poly(&[(5.0, 7.0), (5.0, 5.0), (19.0, 5.0), (19.0, 7.0)]);
            pen.line((12.0, 5.0), (12.0, 19.0));
            pen.line((9.0, 19.0), (15.0, 19.0));
        }
        Plus => {
            pen.line((5.0, 12.0), (19.0, 12.0));
            pen.line((12.0, 5.0), (12.0, 19.0));
        }
        Minus => pen.line((5.0, 12.0), (19.0, 12.0)),
        Close => {
            pen.line((6.0, 6.0), (18.0, 18.0));
            pen.line((18.0, 6.0), (6.0, 18.0));
        }
        ChevronDown => pen.poly(&[(6.0, 9.0), (12.0, 15.0), (18.0, 9.0)]),
        ChevronUp => pen.poly(&[(6.0, 15.0), (12.0, 9.0), (18.0, 15.0)]),
        ChevronLeft => pen.poly(&[(15.0, 6.0), (9.0, 12.0), (15.0, 18.0)]),
        ChevronRight => pen.poly(&[(9.0, 6.0), (15.0, 12.0), (9.0, 18.0)]),
        Search => {
            pen.circle((11.0, 11.0), 7.0);
            pen.line((16.2, 16.2), (21.0, 21.0));
        }
        Settings => {
            pen.circle((12.0, 12.0), 3.0);
            pen.circle((12.0, 12.0), 7.0);
            for i in 0..8 {
                let a = i as f32 * TAU / 8.0;
                pen.line(
                    (12.0 + 7.0 * a.cos(), 12.0 + 7.0 * a.sin()),
                    (12.0 + 9.8 * a.cos(), 12.0 + 9.8 * a.sin()),
                );
            }
        }
        Activity => pen.poly(&[
            (22.0, 12.0),
            (18.0, 12.0),
            (15.0, 21.0),
            (9.0, 3.0),
            (6.0, 12.0),
            (2.0, 12.0),
        ]),
        PanelLeft => {
            pen.rect(3.0, 3.0, 18.0, 18.0, 2.0);
            pen.line((9.0, 3.0), (9.0, 21.0));
        }
        PanelBottom => {
            pen.rect(3.0, 3.0, 18.0, 18.0, 2.0);
            pen.line((3.0, 15.0), (21.0, 15.0));
        }
        Columns => {
            pen.rect(3.0, 3.0, 18.0, 18.0, 2.0);
            pen.line((12.0, 3.0), (12.0, 21.0));
        }
        Rows => {
            pen.rect(3.0, 3.0, 18.0, 18.0, 2.0);
            pen.line((3.0, 12.0), (21.0, 12.0));
        }
        Terminal => {
            pen.poly(&[(4.0, 17.0), (10.0, 11.0), (4.0, 5.0)]);
            pen.line((12.0, 19.0), (20.0, 19.0));
        }
        Folder => pen.closed(&FOLDER),
        FolderPlus => {
            pen.closed(&FOLDER);
            pen.line((12.0, 10.5), (12.0, 16.5));
            pen.line((9.0, 13.5), (15.0, 13.5));
        }
        File => {
            pen.closed(&[
                (5.5, 2.5),
                (14.0, 2.5),
                (18.5, 7.0),
                (18.5, 21.5),
                (5.5, 21.5),
            ]);
            pen.poly(&[(14.0, 2.5), (14.0, 7.0), (18.5, 7.0)]);
        }
        Upload => {
            pen.line((12.0, 3.0), (12.0, 15.0));
            pen.poly(&[(7.0, 8.0), (12.0, 3.0), (17.0, 8.0)]);
            pen.poly(&TRAY);
        }
        Download => {
            pen.line((12.0, 3.0), (12.0, 15.0));
            pen.poly(&[(7.0, 10.0), (12.0, 15.0), (17.0, 10.0)]);
            pen.poly(&TRAY);
        }
        Lock => {
            pen.rect(4.5, 11.0, 15.0, 10.0, 2.0);
            pen.line((8.0, 11.0), (8.0, 7.0));
            pen.line((16.0, 11.0), (16.0, 7.0));
            pen.arc((12.0, 7.0), 4.0, 180.0, 360.0);
        }
        Key => {
            pen.circle((7.5, 15.5), 4.5);
            pen.line((10.7, 12.3), (21.0, 2.0));
            pen.poly(&[(15.5, 7.5), (18.5, 10.5), (21.5, 7.5), (18.5, 4.5)]);
        }
        Trash => {
            pen.line((3.0, 6.0), (21.0, 6.0));
            pen.poly(&[(19.0, 6.0), (18.0, 20.5), (6.0, 20.5), (5.0, 6.0)]);
            pen.poly(&[(8.5, 6.0), (8.5, 3.5), (15.5, 3.5), (15.5, 6.0)]);
            pen.line((10.0, 10.5), (10.0, 16.5));
            pen.line((14.0, 10.5), (14.0, 16.5));
        }
        Pencil => {
            pen.closed(&[
                (16.5, 3.5),
                (20.5, 7.5),
                (8.0, 20.0),
                (3.0, 21.0),
                (4.0, 16.0),
            ]);
            pen.line((14.5, 5.5), (18.5, 9.5));
        }
        Star => pen.closed(&star((12.0, 12.8), 9.5, 4.2)),
        StarFilled => {
            let pts = star((12.0, 12.8), 9.5, 4.2);
            // Concave: fill as a fan of triangles around the centre.
            for i in 0..pts.len() {
                let (a, b) = (pts[i], pts[(i + 1) % pts.len()]);
                pen.filled(&[(12.0, 12.8), a, b]);
            }
            pen.closed(&pts);
        }
        Pin => {
            pen.line((12.0, 16.0), (12.0, 22.0));
            pen.closed(&[
                (9.0, 3.0),
                (15.0, 3.0),
                (14.0, 4.5),
                (14.0, 10.0),
                (17.5, 14.5),
                (6.5, 14.5),
                (10.0, 10.0),
                (10.0, 4.5),
            ]);
        }
        Check => pen.poly(&[(4.5, 12.5), (9.5, 17.5), (19.5, 6.5)]),
        Alert => {
            pen.closed(&[(12.0, 3.0), (22.0, 20.5), (2.0, 20.5)]);
            pen.line((12.0, 9.5), (12.0, 13.5));
            pen.dot((12.0, 17.0), 1.1);
        }
        Info => {
            pen.circle((12.0, 12.0), 9.5);
            pen.line((12.0, 11.0), (12.0, 16.5));
            pen.dot((12.0, 7.8), 1.1);
        }
        Refresh => {
            pen.arc((12.0, 12.0), 8.5, -40.0, 270.0);
            pen.poly(&[(20.5, 3.5), (20.5, 7.5), (16.5, 7.5)]);
        }
        Undo => {
            pen.arc((12.0, 12.0), 8.5, 220.0, -90.0);
            pen.poly(&[(3.5, 3.5), (3.5, 7.5), (7.5, 7.5)]);
        }
        Home => {
            pen.poly(&[(3.0, 10.5), (12.0, 3.0), (21.0, 10.5)]);
            pen.poly(&[(5.5, 8.5), (5.5, 21.0), (18.5, 21.0), (18.5, 8.5)]);
            pen.poly(&[(10.0, 21.0), (10.0, 14.5), (14.0, 14.5), (14.0, 21.0)]);
        }
        ArrowUp => {
            pen.line((12.0, 19.0), (12.0, 5.0));
            pen.poly(&[(5.5, 11.5), (12.0, 5.0), (18.5, 11.5)]);
        }
        Play => pen.closed(&[(7.0, 4.0), (19.0, 12.0), (7.0, 20.0)]),
        Stop => pen.rect(6.0, 6.0, 12.0, 12.0, 1.5),
        Plug => {
            pen.line((12.0, 17.0), (12.0, 22.0));
            pen.line((9.0, 2.5), (9.0, 8.0));
            pen.line((15.0, 2.5), (15.0, 8.0));
            pen.closed(&[
                (6.0, 8.0),
                (18.0, 8.0),
                (18.0, 12.0),
                (15.0, 17.0),
                (9.0, 17.0),
                (6.0, 12.0),
            ]);
        }
        Power => {
            pen.arc((12.0, 13.0), 8.0, -55.0, 235.0);
            pen.line((12.0, 2.5), (12.0, 11.0));
        }
        Maximize => {
            pen.poly(&[(14.5, 3.0), (21.0, 3.0), (21.0, 9.5)]);
            pen.poly(&[(9.5, 21.0), (3.0, 21.0), (3.0, 14.5)]);
            pen.line((21.0, 3.0), (14.0, 10.0));
            pen.line((3.0, 21.0), (10.0, 14.0));
        }
        Restore => {
            pen.poly(&[(4.0, 14.0), (10.0, 14.0), (10.0, 20.0)]);
            pen.poly(&[(20.0, 10.0), (14.0, 10.0), (14.0, 4.0)]);
            pen.line((14.0, 10.0), (21.0, 3.0));
            pen.line((3.0, 21.0), (10.0, 14.0));
        }
        WindowMaximize => pen.rect(5.0, 5.0, 14.0, 14.0, 1.0),
        WindowRestore => {
            pen.rect(4.0, 8.0, 12.0, 12.0, 1.0);
            pen.poly(&[
                (8.0, 8.0),
                (8.0, 4.0),
                (20.0, 4.0),
                (20.0, 16.0),
                (16.0, 16.0),
            ]);
        }
        More => {
            for x in [5.0, 12.0, 19.0] {
                pen.dot((x, 12.0), 1.5);
            }
        }
        Palette => {
            pen.circle((12.0, 12.0), 9.5);
            pen.dot((7.5, 10.5), 1.3);
            pen.dot((10.5, 6.8), 1.3);
            pen.dot((15.0, 7.5), 1.3);
            pen.circle((15.0, 15.5), 2.0);
        }
        Copy => {
            pen.rect(8.0, 8.0, 13.0, 13.0, 2.0);
            pen.poly(&[
                (5.0, 16.0),
                (3.0, 16.0),
                (3.0, 3.0),
                (16.0, 3.0),
                (16.0, 5.0),
            ]);
        }
        Clock => {
            pen.circle((12.0, 12.0), 9.5);
            pen.poly(&[(12.0, 6.5), (12.0, 12.0), (15.5, 14.0)]);
        }
        Book => {
            pen.closed(&[
                (2.5, 4.0),
                (9.0, 4.0),
                (12.0, 7.0),
                (12.0, 21.0),
                (9.0, 18.0),
                (2.5, 18.0),
            ]);
            pen.closed(&[
                (21.5, 4.0),
                (15.0, 4.0),
                (12.0, 7.0),
                (12.0, 21.0),
                (15.0, 18.0),
                (21.5, 18.0),
            ]);
        }
        Server => {
            pen.rect(3.0, 3.0, 18.0, 8.0, 2.0);
            pen.rect(3.0, 13.0, 18.0, 8.0, 2.0);
            pen.dot((7.0, 7.0), 1.0);
            pen.dot((7.0, 17.0), 1.0);
        }
        Monitor => {
            pen.rect(2.5, 3.0, 19.0, 13.5, 2.0);
            pen.line((8.0, 21.0), (16.0, 21.0));
            pen.line((12.0, 16.5), (12.0, 21.0));
        }
        Zap => pen.closed(&[
            (13.0, 2.0),
            (4.0, 14.0),
            (12.0, 14.0),
            (11.0, 22.0),
            (20.0, 10.0),
            (12.0, 10.0),
        ]),
        Eye | EyeOff => {
            let mut lens = Vec::new();
            for i in 0..=20 {
                let x = 2.0 + i as f32;
                lens.push((x, 12.0 - 7.0 * ((x - 2.0) / 20.0 * PI).sin()));
            }
            for i in (1..20).rev() {
                let x = 2.0 + i as f32;
                lens.push((x, 12.0 + 7.0 * ((x - 2.0) / 20.0 * PI).sin()));
            }
            pen.closed(&lens);
            pen.circle((12.0, 12.0), 3.0);
            if icon == EyeOff {
                pen.line((3.0, 3.0), (21.0, 21.0));
            }
        }
        Exchange => {
            pen.poly(&[(17.0, 3.5), (21.0, 7.5), (17.0, 11.5)]);
            pen.line((21.0, 7.5), (4.0, 7.5));
            pen.poly(&[(7.0, 12.5), (3.0, 16.5), (7.0, 20.5)]);
            pen.line((3.0, 16.5), (20.0, 16.5));
        }
        Record => pen.dot((12.0, 12.0), 5.0),
        Sort => {
            pen.poly(&[(3.0, 8.0), (7.0, 4.0), (11.0, 8.0)]);
            pen.line((7.0, 4.0), (7.0, 20.0));
            pen.poly(&[(21.0, 16.0), (17.0, 20.0), (13.0, 16.0)]);
            pen.line((17.0, 20.0), (17.0, 4.0));
        }
        Menu => {
            for y in [6.0, 12.0, 18.0] {
                pen.line((4.0, y), (20.0, y));
            }
        }
        Filter => pen.closed(&[
            (3.0, 4.0),
            (21.0, 4.0),
            (14.0, 12.5),
            (14.0, 19.0),
            (10.0, 21.0),
            (10.0, 12.5),
        ]),
        Command => {
            pen.rect(3.0, 4.0, 18.0, 16.0, 2.0);
            pen.poly(&[(7.0, 9.0), (10.0, 12.0), (7.0, 15.0)]);
            pen.line((12.0, 15.0), (17.0, 15.0));
        }
    }
}

const FOLDER: [(f32, f32); 6] = [
    (2.5, 5.0),
    (9.0, 5.0),
    (11.0, 7.5),
    (21.5, 7.5),
    (21.5, 19.5),
    (2.5, 19.5),
];
const TRAY: [(f32, f32); 4] = [(3.0, 15.0), (3.0, 21.0), (21.0, 21.0), (21.0, 15.0)];

/// An icon as an egui atom, drawn in the widget's text colour.
pub fn atom(icon: Icon) -> Atom<'static> {
    Atom::paint(vec2(size::ICON, size::ICON), move |ui, args| {
        paint(ui.painter(), args.rect, icon, args.fallback_text_color);
    })
}

/// An icon atom with a fixed colour.
pub fn atom_colored(icon: Icon, color: Color32) -> Atom<'static> {
    Atom::paint(vec2(size::ICON, size::ICON), move |ui, args| {
        paint(ui.painter(), args.rect, icon, color);
    })
}

/// Allocates an icon at the 16 px size (for labels and rows).
pub fn show(ui: &mut Ui, icon: Icon, color: Color32) -> Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(size::ICON, size::ICON), Sense::hover());
    if ui.is_rect_visible(rect) {
        paint(ui.painter(), rect, icon, color);
    }
    resp
}

/// Icon-only ghost button: no frame, `--text-secondary` at rest,
/// `--text-primary` on a `--bg-hover` square when hovered.
pub fn icon_button(ui: &mut Ui, t: &Tokens, icon: Icon, tooltip: &str) -> Response {
    icon_button_tinted(ui, t, icon, tooltip, None, false)
}

/// [`icon_button`] that shows it is switched on (`--bg-selected`).
pub fn toggle_button(ui: &mut Ui, t: &Tokens, icon: Icon, tooltip: &str, on: bool) -> Response {
    icon_button_tinted(ui, t, icon, tooltip, None, on)
}

/// [`icon_button`] whose icon turns `hover_color` (e.g. `--err`) on hover.
pub fn icon_button_tinted(
    ui: &mut Ui,
    t: &Tokens,
    icon: Icon,
    tooltip: &str,
    hover_color: Option<Color32>,
    on: bool,
) -> Response {
    let side = size::ICON_BUTTON;
    let (rect, resp) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    if ui.is_rect_visible(rect) {
        let enabled = ui.is_enabled();
        let hot = enabled && (resp.hovered() || resp.has_focus());
        let k = hover_fade(ui, resp.id, hot);
        let p = ui.painter();
        let radius = CornerRadius::same(tokens::radius::CONTROL);
        if enabled && resp.is_pointer_button_down_on() {
            p.rect_filled(rect, radius, t.pressed());
        } else if on {
            p.rect_filled(rect, radius, t.bg_selected);
        } else if k > 0.0 {
            p.rect_filled(rect, radius, t.bg_hover.gamma_multiply(k));
        }
        if resp.has_focus() {
            p.rect_stroke(rect, radius, Stroke::new(1.0, t.accent), StrokeKind::Inside);
        }
        let rest = if on { t.text_primary } else { t.text_secondary };
        let hot_color = hover_color.unwrap_or(t.text_primary);
        let color = if !enabled {
            t.text_muted
        } else {
            lerp(rest, hot_color, k)
        };
        let icon_rect = Rect::from_center_size(rect.center(), vec2(size::ICON, size::ICON));
        paint(p, icon_rect, icon, color);
    }
    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    if tooltip.is_empty() {
        resp
    } else {
        resp.on_hover_text(super::keys::shown(tooltip))
    }
}

/// 0..1 hover progress, animated over [`tokens::motion::HOVER`] unless the
/// style's animation time is 0 (reduced motion).
pub fn hover_fade(ui: &Ui, id: egui::Id, hot: bool) -> f32 {
    let secs = if ui.style().animation_time <= 0.0 {
        0.0
    } else {
        tokens::motion::HOVER
    };
    ui.ctx().animate_bool_with_time(id.with("hover"), hot, secs)
}

pub fn lerp(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(
        f(a.r(), b.r()),
        f(a.g(), b.g()),
        f(a.b(), b.b()),
        f(a.a(), b.a()),
    )
}

// ----- OS marks ---------------------------------------------------------------

/// Paints a small coloured OS mark. `bg` is the colour behind it (used for
/// cut-outs). [`OsKind::Auto`] / unknown draws nothing and returns false.
pub fn paint_os(p: &Painter, rect: Rect, os: OsKind, bg: Color32) -> bool {
    let Some(color) = tokens::os_color(os) else {
        return false;
    };
    let side = rect.width().min(rect.height());
    let o = rect.center() - vec2(side, side) / 2.0;
    let pen = Pen {
        p,
        o,
        s: side / 24.0,
        stroke: Stroke::new((side / 10.0).max(1.2), bg),
        color,
    };
    let ink = Pen {
        stroke: Stroke::new((side / 9.0).max(1.3), color),
        ..pen
    };
    match os {
        OsKind::Ubuntu => {
            pen.dot((12.0, 12.0), 11.0);
            pen.circle((12.0, 12.0), 5.2);
            let cut = Pen { color: bg, ..pen };
            for i in 0..3 {
                let a = (-90.0 + i as f32 * 120.0f32).to_radians();
                let c = (12.0 + 7.0 * a.cos(), 12.0 + 7.0 * a.sin());
                cut.dot(c, 3.2);
                pen.dot(c, 2.1);
            }
        }
        OsKind::Debian => {
            let pts: Vec<Pos2> = (0..=40)
                .map(|i| {
                    let t = i as f32 / 40.0;
                    let a = (-30.0 + t * 520.0f32).to_radians();
                    let r = 9.5 - t * 6.5;
                    ink.pt(12.0 + r * a.cos(), 12.0 + r * a.sin())
                })
                .collect();
            p.add(PathShape::line(pts, ink.stroke));
        }
        OsKind::CentOs | OsKind::RedHat | OsKind::Fedora | OsKind::Alpine | OsKind::Arch => {
            match os {
                OsKind::CentOs => {
                    pen.filled(&[(12.0, 1.5), (22.5, 12.0), (12.0, 22.5), (1.5, 12.0)]);
                    pen.line((12.0, 4.0), (12.0, 20.0));
                    pen.line((4.0, 12.0), (20.0, 12.0));
                }
                OsKind::RedHat => {
                    pen.filled(&[(5.0, 13.0), (7.5, 6.0), (16.5, 6.0), (19.0, 13.0)]);
                    pen.filled(&[(1.5, 13.0), (22.5, 13.0), (19.0, 18.0), (5.0, 18.0)]);
                }
                OsKind::Fedora => {
                    pen.dot((12.0, 12.0), 11.0);
                    pen.arc((15.0, 9.0), 3.5, 180.0, 330.0);
                    pen.line((11.5, 9.0), (11.5, 19.0));
                    pen.line((8.0, 13.0), (15.0, 13.0));
                }
                OsKind::Alpine => {
                    pen.filled(&[(1.5, 20.0), (9.0, 7.0), (16.5, 20.0)]);
                    pen.filled(&[(9.5, 20.0), (15.5, 10.0), (22.5, 20.0)]);
                }
                _ => {
                    // Arch: a tall "A" peak.
                    pen.filled(&[(12.0, 1.5), (22.5, 22.5), (12.0, 17.0)]);
                    pen.filled(&[(12.0, 1.5), (12.0, 17.0), (1.5, 22.5)]);
                }
            }
        }
        OsKind::Windows => {
            for (x, y) in [(2.5, 2.5), (12.75, 2.5), (2.5, 12.75), (12.75, 12.75)] {
                pen.filled(&[(x, y), (x + 8.75, y), (x + 8.75, y + 8.75), (x, y + 8.75)]);
            }
        }
        OsKind::MacOs => {
            pen.dot((12.0, 14.5), 8.0);
            let cut = Pen { color: bg, ..pen };
            cut.dot((20.0, 13.0), 2.6);
            pen.filled(&[(12.0, 6.0), (13.5, 2.0), (16.5, 1.5), (14.5, 5.5)]);
        }
        OsKind::FreeBsd => {
            pen.dot((12.0, 13.0), 9.0);
            pen.filled(&[(3.0, 7.0), (2.0, 1.5), (7.5, 3.5)]);
            pen.filled(&[(21.0, 7.0), (22.0, 1.5), (16.5, 3.5)]);
        }
        OsKind::Linux => {
            // A neutral tux-like silhouette.
            pen.dot((12.0, 15.0), 7.5);
            pen.dot((12.0, 7.0), 5.0);
            let cut = Pen { color: bg, ..pen };
            cut.dot((12.0, 16.0), 4.5);
        }
        OsKind::Auto => return false,
    }
    true
}

/// A frameless (ghost) button holding just an icon, for use with
/// [`menu`]: the frame appears on hover only.
pub fn ghost(icon: Icon) -> egui::Button<'static> {
    egui::Button::new(atom(icon))
        .frame_when_inactive(false)
        .min_size(vec2(size::ICON_BUTTON, size::ICON_BUTTON))
}

/// Icon-only ghost button that opens a menu.
pub fn menu<R>(ui: &mut Ui, icon: Icon, tooltip: &str, add: impl FnOnce(&mut Ui) -> R) -> Response {
    let (resp, _) = egui::containers::menu::MenuButton::from_button(ghost(icon)).ui(ui, add);
    resp.on_hover_text(super::keys::shown(tooltip))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_icon_paints_inside_its_rect() {
        let ctx = egui::Context::default();
        let layer = egui::LayerId::background();
        let painter = egui::Painter::new(ctx, layer, Rect::EVERYTHING);
        let rect = Rect::from_min_size(pos2(10.0, 10.0), vec2(16.0, 16.0));
        for icon in ALL {
            paint(&painter, rect, *icon, Color32::GRAY);
        }
    }

    const ALL: &[Icon] = &[
        Icon::Plus,
        Icon::Minus,
        Icon::Close,
        Icon::ChevronDown,
        Icon::Search,
        Icon::Settings,
        Icon::Refresh,
        Icon::Undo,
        Icon::Eye,
        Icon::EyeOff,
        Icon::StarFilled,
        Icon::Power,
        Icon::Folder,
        Icon::Terminal,
        Icon::WindowMaximize,
        Icon::WindowRestore,
        Icon::Clipboard,
        Icon::TextCursor,
        Icon::SelectAll,
        Icon::Link,
        Icon::ExternalLink,
        Icon::Eraser,
        Icon::Type,
        Icon::Exchange,
    ];
}
