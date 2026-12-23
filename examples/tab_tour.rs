//! Scripted tour of the tab-management features in the real window, saving
//! a screenshot of each step (taken by the app's own renderer, so it works
//! where screen capture of OpenGL windows does not).
//!
//! Start the dev SSH server first, then:
//!
//! ```text
//! cargo run --example dev_ssh_server -- 2222
//! cargo run --release --example tab_tour -- <output folder> [port]
//! ```
//!
//! Uses a throw-away profile in a temporary folder; the dev server's fixed
//! test account (`tester` / `secret`) is typed into the prompts.

use eframe::egui;
use rustermx::app::{Bootstrap, RustermXApp};
use rustermx::core::session::{AuthMethod, Protocol, SessionConfig};
use rustermx::core::settings::{CredentialStorage, StartupBehavior};
use rustermx::core::workspace::SplitDir;
use rustermx::terminal::session::{ConnState, PromptAnswer, PromptKind};
use rustermx::ui::actions::Action;
use rustermx::utils::paths::AppPaths;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use zeroize::Zeroizing;

/// One step: what to do, then how many frames to wait before the shot.
struct Step {
    name: &'static str,
    run: fn(&mut Tour),
    frames: u32,
}

struct Tour {
    app: RustermXApp,
    out: PathBuf,
    session: uuid::Uuid,
    tabs: Vec<u64>,
    step: usize,
    wait: u32,
    /// Set by the screenshot callback once the file is written.
    shot_done: Arc<AtomicBool>,
    shot_pending: bool,
    /// Pointer events for the next frame (menus, Ctrl+wheel).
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
        name: "01-ssh-connected",
        run: |t| {
            t.app.actions.push(Action::OpenSession(t.session));
        },
        frames: 90,
    },
    Step {
        name: "02-new-tab-landing-page",
        run: |t| {
            t.tabs.extend(t.app.workspace.active_id());
            t.app.actions.push(Action::NewTab);
        },
        frames: 20,
    },
    Step {
        name: "03-view-menu",
        run: |t| {
            // Click "View" in the menu bar.
            t.click(egui::pos2(52.0, 12.0));
        },
        frames: 10,
    },
    Step {
        name: "04-view-tabs-submenu",
        run: |t| {
            t.hover(egui::pos2(80.0, 103.0));
        },
        frames: 15,
    },
    Step {
        name: "05-second-connection",
        run: |t| {
            t.key(egui::Key::Escape);
            t.app.actions.push(Action::OpenSession(t.session));
        },
        frames: 90,
    },
    Step {
        name: "06-split-vertical",
        run: |t| {
            t.tabs.extend(t.app.workspace.active_id());
            let first = t.tabs[0];
            t.app.actions.push(Action::ActivateTab(first));
            t.app
                .actions
                .push(Action::OpenInSplit(t.tabs[1], SplitDir::Vertical));
        },
        frames: 30,
    },
    Step {
        name: "07-ctrl-wheel-zoom",
        run: |t| {
            // Ctrl+wheel up three notches over the left pane's terminal.
            t.inject
                .push(egui::Event::PointerMoved(egui::pos2(450.0, 400.0)));
            for _ in 0..3 {
                t.inject.push(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Line,
                    delta: egui::vec2(0.0, 1.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::COMMAND,
                });
            }
        },
        frames: 12,
    },
    Step {
        name: "08-hidden-tab-manager",
        run: |t| {
            t.app.actions.push(Action::ToggleMaximizePane);
            t.app.actions.push(Action::SetSplit(None));
            t.app.actions.push(Action::HideTab(t.tabs[1]));
            t.app.actions.push(Action::ManageHiddenTabs);
        },
        frames: 30,
    },
    Step {
        name: "09-tab-switcher",
        run: |t| {
            t.app.view.hidden_tabs = None;
            t.app.actions.push(Action::ShowAllTabs);
            t.app.actions.push(Action::SetPinned(t.tabs[0], true));
            t.app.actions.push(Action::OpenTabSwitcher);
        },
        frames: 30,
    },
];

impl Tour {
    fn click(&mut self, pos: egui::Pos2) {
        self.inject.push(egui::Event::PointerMoved(pos));
        for pressed in [true, false] {
            self.inject.push(egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            });
        }
    }

    fn hover(&mut self, pos: egui::Pos2) {
        self.inject.push(egui::Event::PointerMoved(pos));
    }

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
            // A connecting step waits for the connection, then settles.
            let connecting = self.step > 0
                && matches!(
                    STEPS[self.step - 1].name,
                    "01-ssh-connected" | "05-second-connection"
                )
                && !connected(&self.app);
            if !connecting {
                self.wait -= 1;
            }
            if self.wait == 0 {
                let name = STEPS[self.step - 1].name;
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
            // Done: skip the "connections are open" question.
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

    let options = eframe::NativeOptions {
        clipboard_shortcuts: false,
        viewport: egui::ViewportBuilder::default()
            .with_title("RustermX — tab tour")
            .with_inner_size([1280.0, 760.0]),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    eframe::run_native(
        "rustermx-tab-tour",
        options,
        Box::new(move |cc| {
            let mut app = RustermXApp::new(cc, boot);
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
                tabs: Vec::new(),
                step: 0,
                wait: 0,
                shot_pending: false,
                shot_done: Arc::new(AtomicBool::new(false)),
                inject: Vec::new(),
            }))
        }),
    )
}
