//! Fallback fonts for scripts the bundled fonts do not cover (CJK, Hangul,
//! extra symbols).
//!
//! They come from the operating system and are loaded lazily, on a
//! background thread, the first time a terminal shows such a character: CJK
//! fonts are 5–20 MB each, which users who never see CJK text should not pay
//! for. The terminal font family (built-in, an installed monospace font or a
//! font file) is chosen in Settings → Terminal; see [`set_terminal_font`].

use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontId};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::sync::{Mutex, OnceLock};

static REQUESTED: AtomicBool = AtomicBool::new(false);

/// Candidate files, best first; every existing file is added.
#[cfg(windows)]
const CANDIDATES: &[&str] = &[
    "C:\\Windows\\Fonts\\msyh.ttc",     // Chinese + Japanese kana
    "C:\\Windows\\Fonts\\YuGothM.ttc",  // Japanese
    "C:\\Windows\\Fonts\\malgun.ttf",   // Korean
    "C:\\Windows\\Fonts\\seguisym.ttf", // symbols
    "C:\\Windows\\Fonts\\seguiemj.ttf", // emoji (monochrome outlines)
];

#[cfg(not(windows))]
const CANDIDATES: &[&str] = &[
    "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc",
    "/usr/share/fonts/truetype/droid/DroidSansFallbackFull.ttf",
    "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
    "/usr/share/fonts/truetype/noto/NotoSansSymbols2-Regular.ttf",
];

/// Characters that may need a system fallback font.
pub fn needs_fallback(c: char) -> bool {
    let u = c as u32;
    u >= 0x2E80 && !(0xE000..=0xF8FF).contains(&u)
}

/// Starts loading the fallback fonts once per process.
pub fn ensure_fallback(ctx: &egui::Context) {
    if REQUESTED.swap(true, Ordering::Relaxed) {
        return;
    }
    let ctx = ctx.clone();
    let spawned = std::thread::Builder::new()
        .name("nexterm-fonts".into())
        .spawn(move || {
            let mut added = 0;
            let mut loaded = Vec::new();
            for path in CANDIDATES {
                let Ok(bytes) = std::fs::read(Path::new(path)) else {
                    continue;
                };
                loaded.push((
                    format!("fallback-{added}"),
                    Arc::new(FontData::from_owned(bytes)),
                ));
                added += 1;
            }
            tracing::info!("loaded {added} fallback font(s)");
            if added > 0 {
                STATE.lock().unwrap_or_else(|e| e.into_inner()).fallbacks = loaded;
                rebuild(&ctx);
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("could not start the font loader: {e}");
    }
}

// ----- font state ------------------------------------------------------------------

/// The egui font family the terminal draws with.
pub const TERMINAL_FAMILY: &str = "nexterm-terminal";
/// Settings value for egui's own monospace font (Hack).
pub const BUILTIN: &str = "Built-in monospace";
/// Settings value for the bundled JetBrains Mono (the default).
pub const BUNDLED_MONO: &str = crate::core::settings::DEFAULT_TERMINAL_FONT;
/// Medium-weight UI face, for titles and the active tab.
pub const UI_MEDIUM_FAMILY: &str = "nexterm-ui-medium";

// Fonts bundled with the application (SIL Open Font License 1.1, see
// assets/fonts/*-OFL.txt). No network access is needed at runtime.
const INTER_REGULAR: &[u8] = include_bytes!("../../assets/fonts/Inter-Regular.ttf");
const INTER_MEDIUM: &[u8] = include_bytes!("../../assets/fonts/Inter-Medium.ttf");
const MONO_REGULAR: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMonoNL-Regular.ttf");
const MONO_MEDIUM: &[u8] = include_bytes!("../../assets/fonts/JetBrainsMonoNL-Medium.ttf");

/// The terminal font at `size` points.
pub fn terminal_font(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(TERMINAL_FAMILY.into()))
}

/// The medium-weight UI font at `size` points.
pub fn ui_medium(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name(UI_MEDIUM_FAMILY.into()))
}

#[derive(Default)]
struct FontState {
    fallbacks: Vec<(String, Arc<FontData>)>,
    /// Name in the settings and the loaded font.
    terminal: Option<(String, Arc<FontData>)>,
    /// Definitions with the terminal family were installed.
    installed: bool,
    /// The whole UI uses the mono face ("Compact mono UI").
    compact_mono: bool,
}

static STATE: Mutex<FontState> = Mutex::new(FontState {
    fallbacks: Vec::new(),
    terminal: None,
    installed: false,
    compact_mono: false,
});

/// Switches the UI between Inter and the mono face. Cheap when unchanged.
pub fn set_compact_mono(ctx: &egui::Context, on: bool) {
    {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.compact_mono == on && state.installed && installed_in(ctx) {
            return;
        }
        state.compact_mono = on;
    }
    rebuild(ctx);
}

/// Builds egui's font definitions from the current state and installs them.
fn rebuild(ctx: &egui::Context) {
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    state.installed = true;
    let mut defs = FontDefinitions::default();
    for (name, bytes) in [
        ("inter", INTER_REGULAR),
        ("inter-medium", INTER_MEDIUM),
        ("jbmono", MONO_REGULAR),
        ("jbmono-medium", MONO_MEDIUM),
    ] {
        defs.font_data
            .insert(name.into(), Arc::new(FontData::from_static(bytes)));
    }
    let (ui_regular, ui_medium) = if state.compact_mono {
        ("jbmono", "jbmono-medium")
    } else {
        ("inter", "inter-medium")
    };
    let proportional = defs.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, ui_regular.into());
    let mut medium = vec![ui_medium.to_string()];
    medium.extend(proportional.iter().skip(1).cloned());
    defs.families
        .entry(FontFamily::Monospace)
        .or_default()
        .insert(0, "jbmono".into());
    defs.families
        .insert(FontFamily::Name(UI_MEDIUM_FAMILY.into()), medium);
    for (name, data) in &state.fallbacks {
        defs.font_data.insert(name.clone(), data.clone());
        for family in [FontFamily::Monospace, FontFamily::Proportional] {
            defs.families.entry(family).or_default().push(name.clone());
        }
    }
    // The terminal family: the chosen font first, then the usual monospace
    // chain (built-in font, emoji, fallbacks) for characters it lacks.
    let mut chain = Vec::new();
    match &state.terminal {
        Some((_, data)) => {
            defs.font_data.insert("terminal-user".into(), data.clone());
            chain.push("terminal-user".to_string());
        }
        // "Built-in monospace" is egui's own Hack, ahead of JetBrains Mono.
        None => chain.push("Hack".to_string()),
    }
    chain.extend(
        defs.families
            .get(&FontFamily::Monospace)
            .cloned()
            .unwrap_or_default(),
    );
    defs.families
        .insert(FontFamily::Name(TERMINAL_FAMILY.into()), chain);
    drop(state);
    ctx.set_fonts(defs);
    ctx.data_mut(|d| d.insert_temp(installed_id(), true));
    ctx.request_repaint();
}

/// Makes the terminal use `choice`: [`BUILTIN`], the name of an installed
/// font from [`system_monospace_fonts`], or the path of a font file.
/// Falls back to the built-in font (and says why) when it cannot be loaded.
pub fn set_terminal_font(ctx: &egui::Context, choice: &str) -> Result<(), String> {
    let loaded = load_choice(choice);
    {
        let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        let unchanged = match (&state.terminal, &loaded) {
            (Some((name, _)), Ok(Some(_))) => name == choice,
            (None, Ok(None)) => true,
            _ => false,
        };
        // The family must exist before the first frame, so always build once.
        if unchanged && state.installed && installed_in(ctx) {
            return Ok(());
        }
        state.terminal = match &loaded {
            Ok(Some(data)) => Some((choice.to_string(), data.clone())),
            _ => None,
        };
    }
    rebuild(ctx);
    loaded.map(|_| ())
}

fn load_choice(choice: &str) -> Result<Option<Arc<FontData>>, String> {
    if choice.is_empty() || choice == BUILTIN {
        return Ok(None);
    }
    if choice == BUNDLED_MONO {
        return Ok(Some(Arc::new(FontData::from_static(MONO_REGULAR))));
    }
    let path = system_monospace_fonts()
        .iter()
        .find(|f| f.name == choice)
        .map(|f| f.path.clone())
        .unwrap_or_else(|| PathBuf::from(choice));
    let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let is_font = bytes.starts_with(&[0, 1, 0, 0])
        || bytes.starts_with(b"OTTO")
        || bytes.starts_with(b"true")
        || bytes.starts_with(b"ttcf");
    if !is_font {
        return Err(format!(
            "{} is not a TrueType/OpenType font",
            path.display()
        ));
    }
    Ok(Some(Arc::new(FontData::from_owned(bytes))))
}

/// True if the terminal font has (nearly) equal advances for narrow and
/// wide letters. Proportional fonts break the character grid.
pub fn terminal_font_is_monospace(ctx: &egui::Context) -> bool {
    let font = terminal_font(14.0);
    let (i, m) = ctx.fonts_mut(|f| (f.glyph_width(&font, 'i'), f.glyph_width(&font, 'M')));
    (i - m).abs() <= m * 0.05
}

/// An installed monospace font.
#[derive(Debug, Clone)]
pub struct SystemFont {
    pub name: String,
    pub path: PathBuf,
}

/// Well-known monospace fonts: display name and regular-weight file names.
const KNOWN: &[(&str, &[&str])] = &[
    (
        "Cascadia Mono",
        &["CascadiaMono.ttf", "CascadiaMono-Regular.ttf"],
    ),
    (
        "Cascadia Code",
        &["CascadiaCode.ttf", "CascadiaCode-Regular.ttf"],
    ),
    ("Consolas", &["consola.ttf"]),
    ("Courier New", &["cour.ttf"]),
    ("Lucida Console", &["lucon.ttf"]),
    ("DejaVu Sans Mono", &["DejaVuSansMono.ttf"]),
    (
        "Ubuntu Mono",
        &["UbuntuMono-R.ttf", "UbuntuMono-Regular.ttf"],
    ),
    ("Liberation Mono", &["LiberationMono-Regular.ttf"]),
    ("Noto Sans Mono", &["NotoSansMono-Regular.ttf"]),
    // JetBrains Mono is bundled (BUNDLED_MONO), so it is not searched for.
    (
        "Iosevka",
        &[
            "Iosevka-Regular.ttf",
            "IosevkaTerm-Regular.ttf",
            "iosevka-regular.ttf",
        ],
    ),
    ("Fira Code", &["FiraCode-Regular.ttf"]),
    (
        "Fira Mono",
        &["FiraMono-Regular.ttf", "FiraMono-Regular.otf"],
    ),
    (
        "Source Code Pro",
        &["SourceCodePro-Regular.ttf", "SourceCodePro-Regular.otf"],
    ),
    ("Hack", &["Hack-Regular.ttf"]),
    (
        "Inconsolata",
        &["Inconsolata-Regular.ttf", "Inconsolata.otf"],
    ),
    (
        "IBM Plex Mono",
        &["IBMPlexMono-Regular.ttf", "IBMPlexMono-Regular.otf"],
    ),
    ("Roboto Mono", &["RobotoMono-Regular.ttf"]),
    ("Menlo", &["Menlo-Regular.ttf"]),
];

fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        let windir = std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into());
        dirs.push(PathBuf::from(windir).join("Fonts"));
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            dirs.push(PathBuf::from(local).join("Microsoft\\Windows\\Fonts"));
        }
    }
    #[cfg(not(windows))]
    {
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
        if let Some(home) = std::env::var_os("HOME") {
            let home = PathBuf::from(home);
            dirs.push(home.join(".local/share/fonts"));
            dirs.push(home.join(".fonts"));
        }
    }
    dirs
}

/// Installed fonts from [`KNOWN`], found by file name (searched once).
pub fn system_monospace_fonts() -> &'static [SystemFont] {
    static FOUND: OnceLock<Vec<SystemFont>> = OnceLock::new();
    FOUND.get_or_init(|| {
        let mut files: Vec<PathBuf> = Vec::new();
        let mut stack: Vec<(PathBuf, u8)> = font_dirs().into_iter().map(|d| (d, 0)).collect();
        while let Some((dir, depth)) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                match e.file_type() {
                    Ok(t) if t.is_dir() && depth < 4 => stack.push((p, depth + 1)),
                    Ok(t) if t.is_file() => files.push(p),
                    _ => {}
                }
            }
        }
        let mut out = Vec::new();
        for (name, candidates) in KNOWN {
            let hit = files.iter().find(|p| {
                p.file_name().is_some_and(|f| {
                    candidates
                        .iter()
                        .any(|c| f.to_string_lossy().eq_ignore_ascii_case(c))
                })
            });
            if let Some(path) = hit {
                out.push(SystemFont {
                    name: (*name).to_string(),
                    path: path.clone(),
                });
            }
        }
        out
    })
}

/// How a font setting is shown: font names as they are, files by file name.
pub fn font_label(choice: &str) -> String {
    let p = Path::new(choice);
    if p.is_absolute() {
        p.file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| choice.to_string())
    } else {
        choice.to_string()
    }
}

/// Whether [`rebuild`] ran on this context. The font state above is per
/// process; this guards the (test-only) case of several egui contexts.
fn installed_in(ctx: &egui::Context) -> bool {
    ctx.data(|d| d.get_temp::<bool>(installed_id()))
        .unwrap_or(false)
}

fn installed_id() -> egui::Id {
    egui::Id::unique("nexterm_terminal_fonts_installed")
}
