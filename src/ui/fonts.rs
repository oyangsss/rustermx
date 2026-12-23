//! Fallback fonts for scripts the bundled fonts do not cover (CJK, Hangul,
//! extra symbols).
//!
//! They come from the operating system and are loaded lazily, on a
//! background thread, the first time a terminal shows such a character: CJK
//! fonts are 5–20 MB each, which users who never see CJK text should not pay
//! for. The terminal font family (built-in, an installed monospace font or a
//! font file) is chosen in Settings → Terminal; see [`set_terminal_font`].

use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontId};
use std::collections::{BTreeMap, BTreeSet};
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

#[cfg(target_os = "macos")]
const CANDIDATES: &[&str] = &[
    "/System/Library/Fonts/Hiragino Sans GB.ttc", // Chinese
    // Japanese: Hiragino Kaku Gothic, whose file name is in Japanese.
    "/System/Library/Fonts/\u{30d2}\u{30e9}\u{30ae}\u{30ce}\u{89d2}\u{30b4}\u{30b7}\u{30c3}\u{30af} W3.ttc",
    "/System/Library/Fonts/AppleSDGothicNeo.ttc", // Korean
    "/System/Library/Fonts/Apple Symbols.ttf",
    "/System/Library/Fonts/Supplemental/Arial Unicode.ttf",
];

#[cfg(not(any(windows, target_os = "macos")))]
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
        .name("rustermx-fonts".into())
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
pub const TERMINAL_FAMILY: &str = "rustermx-terminal";
/// Settings value for egui's own monospace font (Hack).
pub const BUILTIN: &str = "Built-in monospace";
/// Settings value for the bundled JetBrains Mono (the default).
pub const BUNDLED_MONO: &str = crate::core::settings::DEFAULT_TERMINAL_FONT;
/// Medium-weight UI face, for titles and the active tab.
pub const UI_MEDIUM_FAMILY: &str = "rustermx-ui-medium";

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
    /// Installed or file fonts used by some tab (by settings value).
    loaded: BTreeMap<String, Faces>,
    /// Settings values that could not be loaded (not retried every frame).
    failed: BTreeSet<String>,
    /// Settings values with a family in the installed definitions.
    families: BTreeSet<String>,
    /// Pass in which the definitions were last installed; they are in
    /// effect from the next pass.
    rebuilt_at: u64,
    /// Name in the settings and the loaded font.
    terminal: Option<(String, Arc<FontData>)>,
    /// Definitions with the terminal family were installed.
    installed: bool,
    /// The whole UI uses the mono face ("Compact mono UI").
    compact_mono: bool,
}

static STATE: Mutex<FontState> = Mutex::new(FontState {
    fallbacks: Vec::new(),
    loaded: BTreeMap::new(),
    failed: BTreeSet::new(),
    families: BTreeSet::new(),
    rebuilt_at: 0,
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
    register_terminal_faces(&mut defs, &mut state);
    state.rebuilt_at = ctx.cumulative_pass_nr();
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
    if let Some(b) = bundled(choice) {
        return Ok(Some(Arc::new(FontData::from_static(b.regular))));
    }
    let path = system_font(choice)
        .map(|f| f.regular)
        .unwrap_or_else(|| PathBuf::from(choice));
    let bytes = std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    if !is_font_file(&bytes) {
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

/// A well-known monospace font found by its file name.
#[derive(Debug, Clone)]
pub struct KnownFont {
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
    ("Menlo", &["Menlo-Regular.ttf", "Menlo.ttc"]),
    ("Monaco", &["Monaco.ttf"]),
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
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        dirs.push(PathBuf::from("/Library/Fonts"));
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join("Library/Fonts"));
        }
    }
    #[cfg(not(any(windows, target_os = "macos")))]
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
pub fn system_monospace_fonts() -> &'static [KnownFont] {
    static FOUND: OnceLock<Vec<KnownFont>> = OnceLock::new();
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
                out.push(KnownFont {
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
    egui::Id::unique("rustermx_terminal_fonts_installed")
}

// ----- terminal fonts: bundled catalogue and per-font families ---------------------

/// A terminal font bundled with RustermX (regular and bold faces).
pub struct Bundled {
    pub name: &'static str,
    regular: &'static [u8],
    bold: &'static [u8],
    /// Licence of the font files (`assets/fonts/terminal/*`).
    pub license: &'static str,
    /// Has programming ligatures (`=>`, `!=`…), drawn when they are on.
    pub ligatures: bool,
}

macro_rules! term_font {
    ($file:literal) => {
        include_bytes!(concat!("../../assets/fonts/terminal/", $file))
    };
}

const OFL: &str = "SIL Open Font License 1.1";

/// Fonts bundled for the terminal, the default first. Each has a regular and
/// a bold face; italics are slanted by the renderer.
pub const BUNDLED: &[Bundled] = &[
    Bundled {
        name: BUNDLED_MONO,
        regular: MONO_REGULAR,
        bold: term_font!("JetBrainsMono-Bold.ttf"),
        license: OFL,
        ligatures: false,
    },
    Bundled {
        name: "Fira Code",
        regular: term_font!("FiraCode-Regular.ttf"),
        bold: term_font!("FiraCode-Bold.ttf"),
        license: OFL,
        ligatures: true,
    },
    Bundled {
        name: "Cascadia Code",
        regular: term_font!("CascadiaCode-Regular.ttf"),
        bold: term_font!("CascadiaCode-Bold.ttf"),
        license: OFL,
        ligatures: true,
    },
    Bundled {
        name: "Cascadia Mono",
        regular: term_font!("CascadiaMono-Regular.ttf"),
        bold: term_font!("CascadiaMono-Bold.ttf"),
        license: OFL,
        ligatures: false,
    },
    Bundled {
        name: "Source Code Pro",
        regular: term_font!("SourceCodePro-Regular.ttf"),
        bold: term_font!("SourceCodePro-Bold.ttf"),
        license: OFL,
        ligatures: false,
    },
    Bundled {
        name: "IBM Plex Mono",
        regular: term_font!("IBMPlexMono-Regular.ttf"),
        bold: term_font!("IBMPlexMono-Bold.ttf"),
        license: OFL,
        ligatures: false,
    },
    Bundled {
        name: "Hack",
        regular: term_font!("Hack-Regular.ttf"),
        bold: term_font!("Hack-Bold.ttf"),
        license: "MIT and Bitstream Vera License",
        ligatures: false,
    },
    Bundled {
        name: "Ubuntu Mono",
        regular: term_font!("UbuntuMono-Regular.ttf"),
        bold: term_font!("UbuntuMono-Bold.ttf"),
        license: "Ubuntu Font Licence 1.0",
        ligatures: false,
    },
    Bundled {
        name: "Roboto Mono",
        regular: term_font!("RobotoMono-Regular.ttf"),
        bold: term_font!("RobotoMono-Bold.ttf"),
        license: OFL,
        ligatures: false,
    },
    Bundled {
        name: "Inconsolata",
        regular: term_font!("Inconsolata-Regular.ttf"),
        bold: term_font!("Inconsolata-Bold.ttf"),
        license: OFL,
        ligatures: false,
    },
    Bundled {
        name: "Victor Mono",
        regular: term_font!("VictorMono-Regular.ttf"),
        bold: term_font!("VictorMono-Bold.ttf"),
        license: OFL,
        ligatures: true,
    },
    Bundled {
        name: "Geist Mono",
        regular: term_font!("GeistMono-Regular.ttf"),
        bold: term_font!("GeistMono-Bold.ttf"),
        license: OFL,
        ligatures: true,
    },
    Bundled {
        name: "Commit Mono",
        regular: term_font!("CommitMono-Regular.ttf"),
        bold: term_font!("CommitMono-Bold.ttf"),
        license: OFL,
        ligatures: false,
    },
];

/// The bundled font called `name`.
pub fn bundled(name: &str) -> Option<&'static Bundled> {
    BUNDLED.iter().find(|b| b.name == name)
}

/// Regular and (when the font has one) bold face of a loaded font.
#[derive(Clone)]
struct Faces {
    regular: Arc<FontData>,
    bold: Option<Arc<FontData>>,
}

fn regular_family(choice: &str) -> String {
    format!("nt-term:{choice}")
}

fn bold_family(choice: &str) -> String {
    format!("nt-term-bold:{choice}")
}

/// Adds a regular and a bold family for every bundled font, the built-in
/// font and each loaded font, each followed by the monospace fallbacks.
fn register_terminal_faces(defs: &mut FontDefinitions, state: &mut FontState) {
    let chain = defs
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();
    let add = |defs: &mut FontDefinitions,
               choice: &str,
               regular: Option<String>,
               bold: Option<String>| {
        let mut r: Vec<String> = regular.iter().cloned().collect();
        r.extend(chain.iter().cloned());
        let mut b: Vec<String> = bold.iter().chain(regular.iter()).cloned().collect();
        b.extend(chain.iter().cloned());
        defs.families
            .insert(FontFamily::Name(regular_family(choice).into()), r);
        defs.families
            .insert(FontFamily::Name(bold_family(choice).into()), b);
    };
    let mut families = BTreeSet::new();
    // egui's own Hack leads the built-in chain.
    add(defs, BUILTIN, Some("Hack".into()), None);
    families.insert(BUILTIN.to_string());
    for f in BUNDLED {
        let (r, b) = (format!("tb:{}", f.name), format!("tb:{}:bold", f.name));
        defs.font_data
            .insert(r.clone(), Arc::new(FontData::from_static(f.regular)));
        defs.font_data
            .insert(b.clone(), Arc::new(FontData::from_static(f.bold)));
        add(defs, f.name, Some(r), Some(b));
        families.insert(f.name.to_string());
    }
    for (choice, faces) in &state.loaded {
        let r = format!("tl:{choice}");
        defs.font_data.insert(r.clone(), faces.regular.clone());
        let b = faces.bold.as_ref().map(|data| {
            let b = format!("tl:{choice}:bold");
            defs.font_data.insert(b.clone(), data.clone());
            b
        });
        add(defs, choice, Some(r), b);
        families.insert(choice.clone());
    }
    state.families = families;
}

/// Faces the terminal draws with.
#[derive(Clone, Debug, PartialEq)]
pub struct TermFaces {
    pub regular: FontId,
    pub bold: FontId,
    /// `bold` is a real bold face (else bold text is overstruck).
    pub has_bold: bool,
}

/// Regular and bold font of `choice` (a bundled font, [`BUILTIN`], an
/// installed font or a font file) at `size`, usable in this frame. A font not
/// loaded yet is loaded now and used from the next frame; until then, and if
/// it cannot be loaded, the default terminal font stands in.
pub fn terminal_faces(ctx: &egui::Context, choice: &str, size: f32) -> TermFaces {
    let choice = if choice.is_empty() { BUILTIN } else { choice };
    let fallback = || TermFaces {
        regular: terminal_font(size),
        bold: terminal_font(size),
        has_bold: false,
    };
    let ready = {
        let state = STATE.lock().unwrap_or_else(|e| e.into_inner());
        if state.families.contains(choice) {
            let has_bold = bundled(choice).is_some()
                || state.loaded.get(choice).is_some_and(|f| f.bold.is_some());
            Some((
                ctx.cumulative_pass_nr() > state.rebuilt_at && installed_in(ctx),
                has_bold,
            ))
        } else if state.failed.contains(choice) {
            Some((false, false))
        } else {
            None
        }
    };
    match ready {
        Some((true, has_bold)) => TermFaces {
            regular: FontId::new(size, FontFamily::Name(regular_family(choice).into())),
            bold: FontId::new(size, FontFamily::Name(bold_family(choice).into())),
            has_bold,
        },
        Some((false, _)) => fallback(),
        None => {
            match load_faces(choice) {
                Ok(faces) => {
                    STATE
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .loaded
                        .insert(choice.to_string(), faces);
                    rebuild(ctx);
                }
                Err(e) => {
                    tracing::warn!("terminal font {choice:?}: {e}");
                    STATE
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .failed
                        .insert(choice.to_string());
                }
            }
            fallback()
        }
    }
}

/// The font files of an installed font or a font file path.
fn load_faces(choice: &str) -> Result<Faces, String> {
    let (regular, bold) = match system_font(choice) {
        Some(f) => (f.regular.clone(), f.bold.clone()),
        None => (PathBuf::from(choice), None),
    };
    let read = |p: &Path| -> Result<Arc<FontData>, String> {
        let bytes = std::fs::read(p).map_err(|e| format!("cannot read {}: {e}", p.display()))?;
        if !is_font_file(&bytes) {
            return Err(format!("{} is not a TrueType/OpenType font", p.display()));
        }
        Ok(Arc::new(FontData::from_owned(bytes)))
    };
    Ok(Faces {
        regular: read(&regular)?,
        bold: bold.as_deref().and_then(|p| read(p).ok()),
    })
}

fn is_font_file(bytes: &[u8]) -> bool {
    bytes.starts_with(&[0, 1, 0, 0])
        || bytes.starts_with(b"OTTO")
        || bytes.starts_with(b"true")
        || bytes.starts_with(b"ttcf")
}

// ----- installed monospace fonts ---------------------------------------------------

/// An installed monospace font family.
#[derive(Debug, Clone)]
pub struct SystemFont {
    pub name: String,
    pub regular: PathBuf,
    pub bold: Option<PathBuf>,
}

static SCAN: OnceLock<Vec<SystemFont>> = OnceLock::new();
static SCAN_STARTED: AtomicBool = AtomicBool::new(false);

/// Installed monospace fonts (not the bundled ones), sorted by name, or
/// `None` while the font folders are still being read (started on the first
/// call, on a background thread; `ctx` is repainted when done).
pub fn system_fonts(ctx: &egui::Context) -> Option<&'static [SystemFont]> {
    if let Some(found) = SCAN.get() {
        return Some(found);
    }
    if !SCAN_STARTED.swap(true, Ordering::Relaxed) {
        let ctx = ctx.clone();
        let spawned = std::thread::Builder::new()
            .name("rustermx-font-scan".into())
            .spawn(move || {
                let _ = SCAN.get_or_init(scan_system_fonts);
                ctx.request_repaint();
            });
        if spawned.is_err() {
            let _ = SCAN.set(Vec::new());
        }
    }
    None
}

/// An installed font by name: from a finished scan, else found by its
/// well-known file names (fast, used at startup).
fn system_font(name: &str) -> Option<SystemFont> {
    if let Some(f) = SCAN.get().and_then(|s| s.iter().find(|f| f.name == name)) {
        return Some(f.clone());
    }
    system_monospace_fonts()
        .iter()
        .find(|f| f.name == name)
        .map(|f| SystemFont {
            name: f.name.clone(),
            regular: f.path.clone(),
            bold: None,
        })
        .or_else(|| {
            // Not a well-known name: wait for the full scan (only when the
            // settings name a font that is neither bundled nor a file).
            if Path::new(name).is_absolute() {
                return None;
            }
            let found = SCAN.get_or_init(scan_system_fonts);
            found.iter().find(|f| f.name == name).cloned()
        })
}

/// Reads the font folders and keeps the monospace families. Only a few
/// small tables of each file are read (name, post, OS/2, head).
fn scan_system_fonts() -> Vec<SystemFont> {
    let started = std::time::Instant::now();
    let mut files = Vec::new();
    let mut stack: Vec<(PathBuf, u8)> = font_dirs().into_iter().map(|d| (d, 0)).collect();
    while let Some((dir, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else {
            continue;
        };
        for e in rd.flatten() {
            let p = e.path();
            match e.file_type() {
                Ok(t) if t.is_dir() && depth < 4 => stack.push((p, depth + 1)),
                Ok(t) if t.is_file() => {
                    let ext = p
                        .extension()
                        .map(|e| e.to_string_lossy().to_ascii_lowercase())
                        .unwrap_or_default();
                    if ext == "ttf" || ext == "otf" {
                        files.push(p);
                    }
                }
                _ => {}
            }
        }
    }
    // family → (regular candidate, bold candidate), by closeness of weight.
    // Best file so far for a weight: (weight, path).
    type Best = Option<(u16, PathBuf)>;
    let mut fams: BTreeMap<String, (Best, Best)> = BTreeMap::new();
    for path in files {
        let Some(info) = font_info(&path) else {
            continue;
        };
        if !info.monospace || info.italic || bundled(&info.family).is_some() {
            continue;
        }
        let e = fams.entry(info.family).or_default();
        let better = |slot: &Option<(u16, PathBuf)>, target: u16| {
            slot.as_ref()
                .is_none_or(|(w, _)| w.abs_diff(target) > info.weight.abs_diff(target))
        };
        if info.weight < 600 {
            if better(&e.0, 400) {
                e.0 = Some((info.weight, path));
            }
        } else if better(&e.1, 700) {
            e.1 = Some((info.weight, path));
        }
    }
    let out: Vec<SystemFont> = fams
        .into_iter()
        .filter_map(|(name, (r, b))| {
            Some(SystemFont {
                name,
                regular: r?.1,
                bold: b.map(|b| b.1),
            })
        })
        .collect();
    tracing::info!(
        "found {} installed monospace font(s) in {} ms",
        out.len(),
        started.elapsed().as_millis()
    );
    out
}

struct FontInfo {
    family: String,
    weight: u16,
    italic: bool,
    monospace: bool,
}

/// Family, weight and pitch of a font file (the first face of a collection).
fn font_info(path: &Path) -> Option<FontInfo> {
    use skrifa::raw::TableProvider;
    use skrifa::string::StringId;
    use skrifa::MetadataProvider;
    let data = sparse_font(path).ok()?;
    let font = skrifa::raw::FileRef::new(&data)
        .ok()?
        .fonts()
        .next()?
        .ok()?;
    let name = |id| {
        font.localized_strings(id)
            .english_or_first()
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty())
    };
    let family = name(StringId::TYPOGRAPHIC_FAMILY_NAME).or_else(|| name(StringId::FAMILY_NAME))?;
    let fixed = font
        .post()
        .map(|p| p.is_fixed_pitch() != 0)
        .unwrap_or(false);
    let os2 = font.os2().ok();
    // PANOSE proportion 9 = monospaced (Latin text families).
    let panose_mono = os2
        .as_ref()
        .map(|o| {
            let p = o.panose_10();
            p.first() == Some(&2) && p.get(3) == Some(&9)
        })
        .unwrap_or(false);
    let weight = os2.as_ref().map(|o| o.us_weight_class()).unwrap_or(400);
    let italic = os2
        .as_ref()
        .map(|o| o.fs_selection().bits() & 1 != 0)
        .unwrap_or(false);
    Some(FontInfo {
        family,
        weight,
        italic,
        monospace: fixed || panose_mono,
    })
}

/// The file with only the tables [`font_info`] needs read in; the rest
/// stays zero (never read). Collections: their first face.
fn sparse_font(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    const WANTED: [&[u8; 4]; 4] = [b"name", b"post", b"OS/2", b"head"];
    let mut f = std::fs::File::open(path)?;
    let len = f.metadata()?.len();
    if !(12..=64 * 1024 * 1024).contains(&len) {
        return Err(std::io::ErrorKind::InvalidData.into());
    }
    let mut buf = vec![0u8; len as usize];
    let mut read_at = |buf: &mut [u8], off: usize, n: usize| -> std::io::Result<()> {
        let end = off.checked_add(n).filter(|e| *e <= buf.len());
        let Some(end) = end else {
            return Err(std::io::ErrorKind::InvalidData.into());
        };
        f.seek(SeekFrom::Start(off as u64))?;
        f.read_exact(&mut buf[off..end])
    };
    let be32 = |b: &[u8], at: usize| u32::from_be_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]]);
    read_at(&mut buf, 0, 12)?;
    let start = if &buf[0..4] == b"ttcf" {
        read_at(&mut buf, 12, 4)?;
        be32(&buf, 12) as usize
    } else {
        0
    };
    read_at(&mut buf, start, 12)?;
    let tables = u16::from_be_bytes([buf[start + 4], buf[start + 5]]) as usize;
    read_at(&mut buf, start + 12, tables * 16)?;
    for i in 0..tables {
        let rec = start + 12 + i * 16;
        let tag = &buf[rec..rec + 4];
        if WANTED.iter().any(|w| &w[..] == tag) {
            let (off, n) = (be32(&buf, rec + 8) as usize, be32(&buf, rec + 12) as usize);
            read_at(&mut buf, off, n)?;
        }
    }
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    use skrifa::instance::{LocationRef, Size};
    use skrifa::MetadataProvider;

    fn advance(data: &[u8], c: char) -> f32 {
        let font = skrifa::FontRef::new(data).expect("font parses");
        let gid = font.charmap().map(c).expect("glyph");
        font.glyph_metrics(Size::unscaled(), LocationRef::default())
            .advance_width(gid)
            .expect("advance")
    }

    #[test]
    fn bundled_fonts_are_monospaced_with_matching_bold() {
        for f in BUNDLED {
            for (face, data) in [("regular", f.regular), ("bold", f.bold)] {
                let (i, m, w) = (advance(data, 'i'), advance(data, 'M'), advance(data, '='));
                assert!(
                    (i - m).abs() < 0.5 && (w - m).abs() < 0.5,
                    "{} {face} is not monospaced",
                    f.name
                );
            }
            // Bold cells must line up with regular ones.
            let (r, b) = (advance(f.regular, 'M'), advance(f.bold, 'M'));
            assert!((r - b).abs() < 0.5, "{}: bold width differs", f.name);
        }
    }

    #[test]
    fn bundled_names_are_unique_and_have_licences() {
        let mut seen = BTreeSet::new();
        for f in BUNDLED {
            assert!(seen.insert(f.name), "{} twice", f.name);
            assert!(!f.license.is_empty());
        }
        assert_eq!(
            BUNDLED[0].name,
            crate::core::settings::DEFAULT_TERMINAL_FONT
        );
    }

    #[test]
    fn font_files_are_read_from_a_few_tables() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/terminal");
        let info = font_info(&dir.join("FiraCode-Bold.ttf")).expect("readable");
        assert_eq!(info.family, "Fira Code");
        assert!(info.monospace);
        assert!(info.weight >= 600 && !info.italic);
        let inter = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/fonts/Inter-Regular.ttf");
        assert!(!font_info(&inter).expect("readable").monospace);
    }
}
