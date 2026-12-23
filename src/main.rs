// Hide the console window for release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{anyhow, Result};
use rustermx::app::{Bootstrap, RustermXApp};
use rustermx::utils::paths::AppPaths;

fn main() -> Result<()> {
    if let Some(code) = command_line() {
        std::process::exit(code);
    }
    let _ = rustermx::STARTED.set(std::time::Instant::now());
    init_logging();

    let paths = AppPaths::discover()?.adopt_old();
    tracing::info!(config = %paths.config_dir.display(), "starting RustermX {}", rustermx::APP_VERSION);

    paths.make_private();
    let boot = Bootstrap::load(paths);
    let [w, h] = boot.state.window.unwrap_or([1280.0, 800.0]);

    let general = &boot.settings.general;
    #[allow(unused_mut)]
    let mut options = eframe::NativeOptions {
        // Clipboard reads must not run on the UI thread; see RustermXApp::clipboard_keys.
        clipboard_shortcuts: false,
        viewport: eframe::egui::ViewportBuilder::default()
            .with_title(rustermx::APP_NAME)
            .with_app_id("rustermx")
            .with_inner_size([w.clamp(760.0, 7680.0), h.clamp(480.0, 4320.0)])
            .with_min_inner_size([760.0, 480.0])
            .with_icon(rustermx::ui::icon::app_icon())
            // RustermX draws its own title bar unless the system's is asked for
            // (Settings › Appearance › Use native window decorations).
            .with_decorations(general.native_decorations),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    #[cfg(target_os = "linux")]
    linux_backend(&mut options, general.linux_x11);

    eframe::run_native(
        rustermx::APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(RustermXApp::new(cc, boot)))),
    )
    .map_err(|e| anyhow!("failed to start the user interface: {e}"))
}

/// Handles the command-line options that print something and exit. Returns
/// the exit code then, or `None` to start the user interface. Any other
/// argument (desktop launchers may pass some) is ignored.
fn command_line() -> Option<i32> {
    let arg = std::env::args().nth(1)?;
    let out = match arg.as_str() {
        "-V" | "--version" => format!("{} {}", rustermx::APP_NAME, rustermx::APP_VERSION),
        "-h" | "--help" => format!(
            "{name} {ver} - SSH, SFTP and FTP client\n\n\
             Usage: rustermx [OPTION]\n\n\
             Options:\n  \
             -h, --help     show this help and exit\n  \
             -V, --version  show the version and exit\n      \
             --paths    show where settings and data are stored\n\n\
             Environment:\n  \
             RUSTERMX_LOG    log level: error, warn, info (default), debug, trace",
            name = rustermx::APP_NAME,
            ver = rustermx::APP_VERSION,
        ),
        "--paths" => match AppPaths::discover() {
            Ok(p) => format!(
                "config:   {}\ndata:     {}\nportable: {}",
                p.config_dir.display(),
                p.data_dir.display(),
                p.portable
            ),
            Err(e) => {
                console::attach();
                eprintln!("rustermx: {e}");
                return Some(1);
            }
        },
        _ => return None,
    };
    console::attach();
    println!("{out}");
    Some(0)
}

#[cfg(windows)]
mod console {
    /// The release exe is a GUI program, which Windows starts without a
    /// console. When it is run from a terminal and its output is not
    /// redirected, attach to that terminal so `--version` and friends show.
    pub fn attach() {
        use windows_sys::Win32::System::Console::{
            AttachConsole, GetStdHandle, ATTACH_PARENT_PROCESS, STD_OUTPUT_HANDLE,
        };
        // SAFETY: plain Win32 calls; no pointers are passed.
        unsafe {
            if GetStdHandle(STD_OUTPUT_HANDLE).is_null() {
                AttachConsole(ATTACH_PARENT_PROCESS);
            }
        }
    }
}

#[cfg(not(windows))]
mod console {
    pub fn attach() {}
}

/// Logging goes to stderr. The level is taken from `RUSTERMX_LOG`
/// (`error`, `warn`, `info`, `debug`, `trace`), default `info`.
/// Secrets are never passed to tracing macros anywhere in the code base.
fn init_logging() {
    let level = std::env::var("RUSTERMX_LOG")
        .ok()
        .and_then(|v| v.parse::<tracing::Level>().ok())
        .unwrap_or(tracing::Level::INFO);
    let _ = tracing_subscriber::fmt()
        .with_max_level(level)
        .with_target(false)
        .try_init();
}

/// On a Wayland desktop, runs through XWayland unless the user turned that
/// off (Settings › General): the windowing library (winit 0.30) implements
/// file drag-and-drop for X11 but not yet for Wayland, so without XWayland
/// files dropped from the file manager never reach RustermX.
#[cfg(target_os = "linux")]
fn linux_backend(options: &mut eframe::NativeOptions, prefer_x11: bool) {
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty());
    let x11 = std::env::var_os("DISPLAY").is_some_and(|v| !v.is_empty());
    if !(wayland && x11 && prefer_x11) {
        if wayland {
            tracing::info!("native Wayland: dropping files on the window is not supported");
        }
        return;
    }
    tracing::info!("Wayland session: using XWayland so files can be dropped on the window");
    options.event_loop_builder = Some(Box::new(|builder| {
        use winit::platform::x11::EventLoopBuilderExtX11;
        builder.with_x11();
    }));
}
