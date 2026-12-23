//! Drives the real RustermX window from a small script, for reproducing bugs
//! and taking screenshots. It runs with a throw-away profile (passwords are
//! never stored) and a "Dev server" session pointing at
//! `examples/dev_ssh_server.rs` (account `tester` / `secret`, typed into the
//! prompts by this driver).
//!
//! ```text
//! cargo run --release --example dev_ssh_server -- 2222   # in another shell
//! cargo run --release --example ui_script -- script.txt out-dir [port]
//! ```
//!
//! Script lines (`#` starts a comment):
//!
//! ```text
//! connect                 open the Dev server session, wait until connected
//! files                   toggle the file panel of the first tab
//! wait 30                 run 30 frames
//! move 100 200            move the pointer
//! click 100 200           left click (also: rclick, dclick)
//! press 10 20 / release   mouse button down / up (drags in between with move)
//! scroll 100 200 -3       mouse wheel lines at a point (negative: down)
//! key Escape              press a key (egui::Key name; Ctrl+K style allowed)
//! type ls -la             type text and press Enter
//! hover_file C:\a.txt     an OS file drag hovering over the window
//! drop C:\a.txt           drop files (separate several with |)
//! theme github-light      the default terminal theme
//! mode light              interface mode: dark, light or match
//! clip a\nb               put text on the (private) clipboard
//! bigclip 1024            put that many KB of lines on it
//! ask on                  the questions before pasting: on or off
//! sessions 500            add saved sessions
//! animate on              animate even if the system says not to: on or off
//! nexttab / panel         next tab / show or hide the sidebar
//! stats name              print the time between frames since the last stats
//! snippet Name|command    add a snippet
//! forward dynamic 1080    add a port forwarding to the session (before connect):
//!                         local|remote|dynamic, port, host, port
//! show what               snippets, forwards, key, install, edits
//! use 0                   send the snippet with this number
//! edit /README.txt        edit a server file (the "editor" does nothing)
//! save text               write text into the copy being edited
//! import C:\f.csv         read a MobaXterm or Termius (.csv) file, show the preview
//! shot name               save out-dir/name.png
//! ```

use eframe::egui;
use rustermx::app::{Bootstrap, RustermXApp};
use rustermx::core::session::{AuthMethod, Protocol, SessionConfig};
use rustermx::core::settings::{CredentialStorage, StartupBehavior, UiMode};
use rustermx::terminal::session::{ConnState, PromptAnswer, PromptKind};
use rustermx::ui::actions::Action;
use rustermx::utils::clipboard::Clipboard;
use rustermx::utils::paths::AppPaths;
use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use zeroize::Zeroizing;

struct Driver {
    app: RustermXApp,
    out: PathBuf,
    session: uuid::Uuid,
    script: VecDeque<String>,
    wait: u32,
    /// `sleep S`: real seconds, for things that happen on a timer.
    sleep_until: Option<std::time::Instant>,
    waiting_connect: bool,
    shot_done: Arc<AtomicBool>,
    shot_pending: bool,
    inject: Vec<egui::Event>,
    hover: Vec<egui::HoveredFile>,
    drop: Vec<egui::DroppedFileHandle>,
    pointer: egui::Pos2,
    /// Time between frames since the last `stats` (they are continuous).
    gaps: Vec<f32>,
    last_frame: Option<std::time::Instant>,
}

fn parse_key(s: &str) -> (egui::Key, egui::Modifiers) {
    let mut mods = egui::Modifiers::NONE;
    let mut key = None;
    for part in s.split('+') {
        match part.to_ascii_lowercase().as_str() {
            "ctrl" | "cmd" => mods |= egui::Modifiers::COMMAND,
            "shift" => mods |= egui::Modifiers::SHIFT,
            "alt" => mods |= egui::Modifiers::ALT,
            _ => key = egui::Key::from_name(part),
        }
    }
    (key.unwrap_or_else(|| panic!("unknown key {s}")), mods)
}

impl Driver {
    fn button(&mut self, pos: egui::Pos2, button: egui::PointerButton, pressed: bool) {
        self.inject.push(egui::Event::PointerButton {
            pos,
            button,
            pressed,
            modifiers: egui::Modifiers::NONE,
        });
    }

    fn move_to(&mut self, pos: egui::Pos2) {
        self.pointer = pos;
        self.inject.push(egui::Event::PointerMoved(pos));
    }

    fn answer_prompts(&mut self) {
        for sess in self.app.terminals.values_mut() {
            while let Some(p) = sess.prompts.pop_front() {
                let a = match &p.kind {
                    PromptKind::HostKey { .. } => PromptAnswer::TrustAndSave,
                    PromptKind::Secret { .. } => {
                        PromptAnswer::Values(vec![Zeroizing::new("secret".to_string())])
                    }
                    _ => PromptAnswer::Cancel,
                };
                p.answer(a);
            }
        }
    }

    /// Runs one script line. Returns the frames to wait afterwards.
    fn run(&mut self, line: &str, ctx: &egui::Context) -> u32 {
        let (cmd, rest) = line.split_once(' ').unwrap_or((line, ""));
        let nums: Vec<f32> = rest
            .split_whitespace()
            .filter_map(|n| n.parse().ok())
            .collect();
        let pt = |i: usize| egui::pos2(nums[i], nums[i + 1]);
        match cmd {
            "connect" => {
                self.app.actions.push(Action::OpenSession(self.session));
                self.waiting_connect = true;
                10
            }
            "files" => {
                if let Some(id) = self.app.workspace.active_id() {
                    self.app.actions.push(Action::ToggleFiles(id));
                }
                30
            }
            "wait" => nums.first().copied().unwrap_or(10.0) as u32,
            "sleep" => {
                let secs = nums.first().copied().unwrap_or(1.0);
                self.sleep_until =
                    Some(std::time::Instant::now() + std::time::Duration::from_secs_f32(secs));
                0
            }
            "move" => {
                self.move_to(pt(0));
                3
            }
            "click" | "rclick" | "dclick" => {
                let p = pt(0);
                self.move_to(p);
                let b = if cmd == "rclick" {
                    egui::PointerButton::Secondary
                } else {
                    egui::PointerButton::Primary
                };
                let n = if cmd == "dclick" { 2 } else { 1 };
                for _ in 0..n {
                    self.button(p, b, true);
                    self.button(p, b, false);
                }
                5
            }
            "press" => {
                let p = pt(0);
                self.move_to(p);
                self.button(p, egui::PointerButton::Primary, true);
                3
            }
            "release" => {
                let p = pt(0);
                self.move_to(p);
                self.button(p, egui::PointerButton::Primary, false);
                3
            }
            "scroll" => {
                let p = pt(0);
                self.move_to(p);
                self.inject.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, nums.get(2).copied().unwrap_or(-3.0)),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Wheel,
                    modifiers: egui::Modifiers::NONE,
                });
                5
            }
            "key" => {
                let (key, modifiers) = parse_key(rest.trim());
                for pressed in [true, false] {
                    self.inject.push(egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers,
                    });
                }
                5
            }
            "type" => {
                self.inject.push(egui::Event::Text(rest.into()));
                for pressed in [true, false] {
                    self.inject.push(egui::Event::Key {
                        key: egui::Key::Enter,
                        physical_key: None,
                        pressed,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    });
                }
                10
            }
            "hover_file" => {
                self.hover = rest
                    .split('|')
                    .map(|p| egui::HoveredFile {
                        path: Some(PathBuf::from(p.trim())),
                        ..Default::default()
                    })
                    .collect();
                5
            }
            "drop" => {
                self.hover.clear();
                self.drop = rest
                    .split('|')
                    .map(|p| -> egui::DroppedFileHandle {
                        Arc::new(ScriptFile(PathBuf::from(p.trim())))
                    })
                    .collect();
                5
            }
            "theme" => {
                self.app.settings.terminal.default_theme = rest.trim().into();
                10
            }
            "mode" => {
                self.app.settings.appearance.mode = match rest.trim() {
                    "light" => UiMode::Light,
                    "match" => UiMode::MatchTerminal,
                    _ => UiMode::Dark,
                };
                10
            }
            "clip" => {
                self.app.clipboard.write(rest.replace("\\n", "\n"));
                5
            }
            "bigclip" => {
                let kb = nums.first().copied().unwrap_or(1024.0) as usize;
                self.app
                    .clipboard
                    .write("0123456789abcde\n".repeat(kb * 64));
                5
            }
            "sessions" => {
                for i in 0..nums.first().copied().unwrap_or(100.0) as usize {
                    let mut s = SessionConfig::new(format!("server-{i:04}"), Protocol::Ssh);
                    s.host = format!("10.0.{}.{}", i / 250, i % 250);
                    s.group = format!("Group {:02}", i % 12);
                    self.app.sessions.add(s);
                }
                5
            }
            "nexttab" => {
                self.app.actions.push(Action::NextTab);
                1
            }
            "animate" => {
                self.app.settings.appearance.animate_anyway = rest == "on";
                2
            }
            "panel" => {
                let a = &mut self.app.settings.appearance;
                a.show_sidebar = !a.show_sidebar;
                1
            }
            "ask" => {
                let p = &mut self.app.settings.terminal.paste;
                (p.confirm_multiline, p.confirm_large) = (rest == "on", rest == "on");
                1
            }
            "snippet" => {
                let (name, command) = rest.split_once('|').expect("Name|command");
                self.app.snippets.save(rustermx::core::snippets::Snippet {
                    name: name.into(),
                    command: command.into(),
                    ..Default::default()
                });
                1
            }
            "use" => {
                let id = self.app.snippets.all()[nums[0] as usize].id;
                self.app.actions.push(Action::UseSnippet(id));
                20
            }
            "forward" => {
                use rustermx::core::forward::{ForwardKind, PortForward};
                let p: Vec<&str> = rest.split_whitespace().collect();
                let mut s = self.app.sessions.get(self.session).unwrap().clone();
                s.forwards.push(PortForward {
                    kind: match p[0] {
                        "local" => ForwardKind::Local,
                        "remote" => ForwardKind::Remote,
                        _ => ForwardKind::Dynamic,
                    },
                    listen_port: p[1].parse().unwrap(),
                    host: p.get(2).copied().unwrap_or("localhost").into(),
                    port: p.get(3).map_or(0, |n| n.parse().unwrap()),
                    ..Default::default()
                });
                self.app.sessions.update(s);
                1
            }
            "show" => {
                use rustermx::ui::key_dialog::Purpose;
                let tab = self.app.workspace.active_id().unwrap_or_default();
                let session = self.session;
                match rest {
                    "snippets" => self.app.actions.push(Action::ManageSnippets),
                    "forwards" => self.app.actions.push(Action::EditForwards(session)),
                    "key" => {
                        let a = Action::OpenKeyDialog(Purpose::Create);
                        self.app.actions.push(a);
                    }
                    "install" => {
                        let a = Action::OpenKeyDialog(Purpose::Install { tab, session });
                        self.app.actions.push(a);
                    }
                    "edits" => self.app.view.show_edits = true,
                    other => panic!("unknown: show {other}"),
                }
                30
            }
            "import" => {
                let path = std::path::Path::new(rest);
                if rest.ends_with(".csv") {
                    self.app.read_termius(path);
                } else {
                    self.app.read_mobaxterm(path);
                }
                30
            }
            "edit" => {
                // A program that ends at once instead of an editor.
                self.app.settings.sftp.editor = Some("whoami".into());
                let tab = self.app.workspace.active_id().unwrap();
                self.app.edit_remote(tab, rest);
                30
            }
            "save" => {
                let path = &self.app.edits.items[0].local;
                std::fs::write(path, rest).unwrap();
                1
            }
            "stats" => {
                self.gaps.sort_by(f32::total_cmp);
                let n = self.gaps.len().max(1);
                let at = |q: f32| {
                    let i = ((n as f32 * q) as usize).min(n - 1);
                    self.gaps.get(i).copied().unwrap_or(0.0)
                };
                println!(
                    "frames {rest}: {n}, median {:.1} ms, p99 {:.1} ms, longest {:.1} ms",
                    at(0.5),
                    at(0.99),
                    at(1.0)
                );
                self.gaps.clear();
                0
            }
            "shot" => {
                let path = self.out.join(format!("{}.png", rest.trim()));
                self.shot_pending = true;
                let done = self.shot_done.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::ScreenshotCallback::new(move |img: Arc<egui::ColorImage>| {
                        save_png(&path, &img);
                        println!("saved {}", path.display());
                        done.store(true, Ordering::SeqCst);
                    }),
                ));
                0
            }
            other => panic!("unknown script command: {other}"),
        }
    }
}

impl eframe::App for Driver {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        raw.events.append(&mut self.inject);
        self.app.clipboard_keys(ctx, raw);
        raw.hovered_files.clone_from(&self.hover);
        raw.dropped_files.append(&mut self.drop);
    }

    fn logic(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        self.app.logic(ctx, frame);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let now = std::time::Instant::now();
        if let Some(t) = self.last_frame.replace(now) {
            self.gaps.push((now - t).as_secs_f32() * 1000.0);
        }
        self.answer_prompts();
        self.app.run_frame(ui);
        let ctx = ui.ctx().clone();
        ctx.request_repaint();
        if self.shot_pending {
            if !self.shot_done.swap(false, Ordering::SeqCst) {
                return;
            }
            self.shot_pending = false;
        }
        if self.waiting_connect {
            let ok = !self.app.terminals.is_empty()
                && self
                    .app
                    .terminals
                    .values()
                    .all(|t| t.state == ConnState::Connected);
            if !ok {
                return;
            }
            self.waiting_connect = false;
            self.wait = 30;
        }
        if self.wait > 0 {
            self.wait -= 1;
            return;
        }
        if let Some(t) = self.sleep_until {
            if std::time::Instant::now() < t {
                return;
            }
            self.sleep_until = None;
        }
        match self.script.pop_front() {
            Some(line) => self.wait = self.run(&line, &ctx),
            None => {
                self.app.view.quit_confirmed = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }
}

#[derive(Debug)]
struct ScriptFile(PathBuf);

impl egui::DroppedFile for ScriptFile {
    fn path(&self) -> &std::path::Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

fn save_png(path: &std::path::Path, img: &egui::ColorImage) {
    let [w, h] = img.resolution();
    let mut bytes = Vec::with_capacity(w * h * 4);
    for p in img.pixels() {
        bytes.extend_from_slice(&p.to_srgba_unmultiplied());
    }
    let file = std::fs::File::create(path).expect("create png");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut writer = enc.write_header().expect("png header");
    writer.write_image_data(&bytes).expect("png data");
}

fn main() -> eframe::Result {
    let _ = tracing_subscriber::fmt()
        .with_target(false)
        .with_max_level(if std::env::var_os("UI_SCRIPT_DEBUG").is_some() {
            tracing::Level::DEBUG
        } else {
            tracing::Level::INFO
        })
        .try_init();
    let mut args = std::env::args().skip(1);
    let script_path = PathBuf::from(args.next().expect("script file"));
    let out = PathBuf::from(args.next().unwrap_or_else(|| "screenshots".into()));
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(2222);
    std::fs::create_dir_all(&out).expect("output folder");
    let script: VecDeque<String> = std::fs::read_to_string(&script_path)
        .expect("script")
        .lines()
        .map(|l| l.split('#').next().unwrap_or("").trim().to_string())
        .filter(|l| !l.is_empty())
        .collect();

    // UI_SCRIPT_PROFILE: keep the profile in this folder (to test what
    // survives a restart); otherwise a throw-away one.
    let kept = std::env::var_os("UI_SCRIPT_PROFILE").map(PathBuf::from);
    let profile = tempfile::tempdir().expect("temp profile");
    let root = kept.clone().unwrap_or_else(|| profile.path().to_path_buf());
    let fresh = !root.join("config").join("settings.toml").exists();
    let mut boot = Bootstrap::load(AppPaths::at(&root, true));
    boot.settings.security.credentials = CredentialStorage::Never;
    boot.settings.general.startup = StartupBehavior::Blank;
    if fresh {
        boot.settings.terminal.default_theme = "kanagawa".into();
    }
    // Downloads of a script run stay inside its throw-away profile.
    boot.settings.general.default_download_dir = Some(root.join("downloads"));
    let _ = std::fs::create_dir_all(root.join("downloads"));
    // UI_SCRIPT_MASTER: give the throw-away profile a master password (vault).
    let master = std::env::var("UI_SCRIPT_MASTER").ok();

    let options = eframe::NativeOptions {
        clipboard_shortcuts: false,
        viewport: egui::ViewportBuilder::default()
            .with_title("RustermX — ui script")
            .with_inner_size([1280.0, 768.0])
            .with_decorations(false),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "rustermx-ui-script",
        options,
        Box::new(move |cc| {
            let mut app = RustermXApp::new(cc, boot);
            // The user's clipboard is left alone unless the test is about it.
            if std::env::var_os("UI_SCRIPT_SYSTEM_CLIPBOARD").is_none() {
                app.clipboard = Clipboard::in_memory(cc.egui_ctx.clone());
            }
            let mut s = SessionConfig::new("Dev server", Protocol::Ssh);
            s.host = "127.0.0.1".into();
            s.port = port;
            s.username = "tester".into();
            s.auth = AuthMethod::Password;
            // A kept profile already has the session from an earlier run.
            let existing = app
                .sessions
                .all()
                .iter()
                .find(|x| x.name == "Dev server" && x.port == port)
                .map(|x| x.id);
            let session = existing.unwrap_or_else(|| app.sessions.add(s));
            if let Some(m) = &master {
                app.credentials.vault.create(m).expect("vault");
            }
            // Keep the profile alive for the whole run.
            std::mem::forget(profile);
            Ok(Box::new(Driver {
                app,
                out,
                session,
                script,
                wait: 0,
                sleep_until: None,
                waiting_connect: false,
                shot_pending: false,
                shot_done: Arc::new(AtomicBool::new(false)),
                inject: Vec::new(),
                hover: Vec::new(),
                drop: Vec::new(),
                pointer: egui::Pos2::ZERO,
                gaps: Vec::new(),
                last_frame: None,
            }))
        }),
    )
}
