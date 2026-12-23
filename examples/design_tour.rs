//! Screenshots of the main screens for design reviews: a live connection
//! with the file panel, the New Tab page, the command palette / tab
//! switcher, and the light theme. Each shot is taken by the app's own
//! renderer (screen capture of OpenGL windows is unreliable).
//!
//! Start the dev SSH server first, then:
//!
//! ```text
//! cargo run --example dev_ssh_server -- 2222
//! cargo run --release --example design_tour -- <output folder> [port]
//! ```
//!
//! Uses a throw-away profile in a temporary folder with a few example
//! sessions (only "Dev server" connects; the dev server's fixed test
//! account `tester` / `secret` is typed into the prompts).

use eframe::egui;
use rustermx::app::{Bootstrap, RustermXApp};
use rustermx::core::session::{AuthMethod, Protocol, SessionConfig};
use rustermx::core::settings::{CredentialStorage, StartupBehavior, UiMode};
use rustermx::terminal::session::{ConnState, PromptAnswer, PromptKind};
use rustermx::ui::actions::Action;
use rustermx::utils::paths::AppPaths;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use zeroize::Zeroizing;

struct Step {
    name: &'static str,
    run: fn(&mut Tour),
    frames: u32,
}

struct Tour {
    app: RustermXApp,
    out: PathBuf,
    session: uuid::Uuid,
    first_tab: Option<u64>,
    step: usize,
    wait: u32,
    shot_done: Arc<AtomicBool>,
    shot_pending: bool,
    inject: Vec<egui::Event>,
}

fn connected(app: &RustermXApp) -> bool {
    !app.terminals.is_empty()
        && app
            .terminals
            .values()
            .all(|t| t.state == ConnState::Connected)
}

const STEPS: &[Step] = &[
    Step {
        name: "",
        run: |t| {
            t.app.actions.push(Action::OpenSession(t.session));
        },
        frames: 60,
    },
    Step {
        name: "",
        run: |t| {
            t.first_tab = t.app.workspace.active_id();
            t.type_line("colors");
        },
        frames: 20,
    },
    Step {
        name: "01-connection-file-panel",
        run: |t| {
            if let Some(id) = t.first_tab {
                t.app.actions.push(Action::ToggleFiles(id));
            }
            t.app.view.selected_session = Some(t.session);
        },
        frames: 120,
    },
    Step {
        name: "02-new-tab",
        run: |t| {
            t.app.actions.push(Action::NewTab);
        },
        frames: 20,
    },
    Step {
        name: "03-palette",
        run: |t| {
            t.app.actions.push(Action::OpenTabSwitcher);
        },
        frames: 20,
    },
    Step {
        name: "04-light-theme",
        run: |t| {
            t.key(egui::Key::Escape);
            if let Some(id) = t.first_tab {
                t.app.actions.push(Action::ActivateTab(id));
            }
            t.app.settings.appearance.mode = UiMode::Light;
            t.app.settings.terminal.default_theme = "github-light".into();
        },
        frames: 30,
    },
];

impl Tour {
    fn key(&mut self, key: egui::Key) {
        for pressed in [true, false] {
            self.inject.push(egui::Event::Key {
                key,
                physical_key: None,
                pressed,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }

    fn type_line(&mut self, text: &str) {
        self.inject.push(egui::Event::Text(text.into()));
        self.key(egui::Key::Enter);
    }

    fn answer_prompts(&mut self) {
        for sess in self.app.terminals.values_mut() {
            while let Some(p) = sess.prompts.pop_front() {
                let a = match &p.kind {
                    PromptKind::HostKey { .. } => PromptAnswer::TrustOnce,
                    PromptKind::Secret { .. } => {
                        PromptAnswer::Values(vec![Zeroizing::new("secret".to_string())])
                    }
                    _ => PromptAnswer::Cancel,
                };
                p.answer(a);
            }
        }
    }
}

impl eframe::App for Tour {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        raw.events.append(&mut self.inject);
        self.app.clipboard_keys(ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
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
        if self.wait > 0 {
            if self.step != 1 || connected(&self.app) {
                self.wait -= 1;
            }
            let name = STEPS[self.step - 1].name;
            if self.wait == 0 && !name.is_empty() {
                let path = self.out.join(format!("{name}.png"));
                self.shot_pending = true;
                let done = self.shot_done.clone();
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
                    egui::ScreenshotCallback::new(move |img: Arc<egui::ColorImage>| {
                        save_png(&path, &img);
                        println!("saved {}", path.display());
                        done.store(true, Ordering::SeqCst);
                    }),
                ));
            }
            return;
        }
        if self.step == STEPS.len() {
            self.app.view.quit_confirmed = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let s = &STEPS[self.step];
        (s.run)(self);
        self.wait = s.frames;
        self.step += 1;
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

fn example(name: &str, host: &str, group: &str, protocol: Protocol) -> SessionConfig {
    let mut s = SessionConfig::new(name, protocol);
    s.host = host.into();
    s.username = "deploy".into();
    s.group = group.into();
    s
}

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    let out = PathBuf::from(args.next().unwrap_or_else(|| "screenshots".into()));
    let port: u16 = args.next().and_then(|p| p.parse().ok()).unwrap_or(2222);
    std::fs::create_dir_all(&out).expect("output folder");

    let profile = tempfile::tempdir().expect("temp profile");
    let mut boot = Bootstrap::load(AppPaths::at(profile.path(), true));
    boot.settings.security.credentials = CredentialStorage::Never;
    boot.settings.general.startup = StartupBehavior::Blank;
    boot.settings.sftp.open_with_ssh = false;
    boot.settings.terminal.default_theme = "kanagawa".into();

    let options = eframe::NativeOptions {
        clipboard_shortcuts: false,
        viewport: egui::ViewportBuilder::default()
            .with_title("RustermX — design tour")
            .with_inner_size([1280.0, 760.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "rustermx-design-tour",
        options,
        Box::new(move |cc| {
            let mut app = RustermXApp::new(cc, boot);
            for s in [
                example("ubuntu-web-01", "10.0.4.21", "Production", Protocol::Ssh),
                example("ubuntu-web-02", "10.0.4.22", "Production", Protocol::Ssh),
                example("debian-db", "10.0.4.30", "Production", Protocol::Ssh),
                example("centos-legacy", "10.0.9.5", "Staging", Protocol::Ssh),
                example("files", "10.0.9.8", "Staging", Protocol::Sftp),
                example("win-build", "10.0.9.12", "Staging", Protocol::Ssh),
            ] {
                app.sessions.add(s);
            }
            let mut s = SessionConfig::new("Dev server", Protocol::Ssh);
            s.host = "127.0.0.1".into();
            s.port = port;
            s.username = "tester".into();
            s.auth = AuthMethod::Password;
            let session = app.sessions.add(s);
            Ok(Box::new(Tour {
                app,
                out,
                session,
                first_tab: None,
                step: 0,
                wait: 0,
                shot_pending: false,
                shot_done: Arc::new(AtomicBool::new(false)),
                inject: Vec::new(),
            }))
        }),
    )
}
