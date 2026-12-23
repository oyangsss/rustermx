// Hide the console window for release builds on Windows.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use anyhow::{anyhow, Result};
use rustermx::app::{Bootstrap, RustermXApp};
use rustermx::utils::paths::AppPaths;

fn main() -> std::process::ExitCode {
    if let Some(code) = command_line() {
        std::process::exit(code);
    }
    let _ = rustermx::STARTED.set(std::time::Instant::now());
    init_logging();
    failure::show_panics();
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("{e:#}");
            failure::show(&format!("{e:#}"));
            std::process::ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let paths = AppPaths::discover()?.adopt_old();
    tracing::info!(config = %paths.config_dir.display(), "starting RustermX {}", rustermx::APP_VERSION);

    paths.make_private();
    let mut failed = Vec::new();
    for renderer in renderer::candidates() {
        // An error means that no window came up, so nothing was changed yet.
        match open_window(paths.clone(), renderer) {
            Ok(()) => return Ok(()),
            Err(e) => {
                tracing::warn!("{renderer:?} cannot be used: {e}");
                failed.push(format!("{renderer:?}: {e}"));
            }
        }
    }
    Err(anyhow!(
        "The window could not be opened. RustermX needs OpenGL 2.0 or newer{}.\n\n{}",
        if cfg!(windows) {
            ", or DirectX 12"
        } else if cfg!(target_os = "macos") {
            ", or Metal"
        } else {
            ""
        },
        failed.join("\n")
    ))
}

fn open_window(paths: AppPaths, renderer: renderer::Renderer) -> eframe::Result {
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
            .with_decorations(general.native_frame()),
        ..Default::default()
    };
    renderer.apply(&mut options);
    // Cmd+Q and the like are handled in RustermXApp::mac_keys.
    #[cfg(target_os = "macos")]
    {
        options.event_loop_builder = Some(Box::new(|builder| {
            use winit::platform::macos::EventLoopBuilderExtMacOS;
            builder.with_default_menu(false);
        }));
    }
    #[cfg(target_os = "linux")]
    linux_backend(&mut options, general.linux_x11);

    eframe::run_native(
        rustermx::APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(RustermXApp::new(cc, boot)))),
    )
}

mod renderer {
    /// What draws the window.
    #[derive(Clone, Copy, Debug)]
    pub enum Renderer {
        OpenGl,
        /// The best DirectX 12 device. Without a graphics card that is the
        /// software device of Windows.
        #[cfg(windows)]
        DirectX,
        /// The software device of Windows, for tests and faulty drivers.
        #[cfg(windows)]
        Software,
        #[cfg(target_os = "macos")]
        Metal,
    }

    /// The renderers to try, in order. `RUSTERMX_RENDERER` picks a single one.
    pub fn candidates() -> Vec<Renderer> {
        let wish = std::env::var("RUSTERMX_RENDERER").unwrap_or_default();
        match wish.to_ascii_lowercase().as_str() {
            "opengl" => vec![Renderer::OpenGl],
            #[cfg(windows)]
            "directx" => vec![Renderer::DirectX],
            #[cfg(windows)]
            "software" => vec![Renderer::Software],
            #[cfg(target_os = "macos")]
            "metal" => vec![Renderer::Metal],
            _ => vec![
                Renderer::OpenGl,
                #[cfg(windows)]
                Renderer::DirectX,
                #[cfg(target_os = "macos")]
                Renderer::Metal,
            ],
        }
    }

    impl Renderer {
        #[cfg(target_os = "macos")]
        pub fn apply(self, options: &mut eframe::NativeOptions) {
            use eframe::egui_wgpu::{WgpuSetup, WgpuSetupCreateNew};
            match self {
                Self::OpenGl => options.renderer = eframe::Renderer::Glow,
                Self::Metal => {
                    options.renderer = eframe::Renderer::Wgpu;
                    let mut setup = WgpuSetupCreateNew::without_display_handle();
                    setup.instance_descriptor.backends = wgpu::Backends::METAL;
                    // Drawing text needs no fast graphics card.
                    setup.power_preference = wgpu::PowerPreference::LowPower;
                    options.wgpu_options.wgpu_setup = WgpuSetup::CreateNew(setup);
                }
            }
        }

        #[cfg(not(any(windows, target_os = "macos")))]
        pub fn apply(self, options: &mut eframe::NativeOptions) {
            options.renderer = eframe::Renderer::Glow;
        }

        #[cfg(windows)]
        pub fn apply(self, options: &mut eframe::NativeOptions) {
            use eframe::egui_wgpu::{WgpuSetup, WgpuSetupCreateNew};
            use std::sync::Arc;
            if matches!(self, Self::OpenGl) {
                options.renderer = eframe::Renderer::Glow;
                return;
            }
            options.renderer = eframe::Renderer::Wgpu;
            let mut setup = WgpuSetupCreateNew::without_display_handle();
            setup.instance_descriptor.backends = wgpu::Backends::DX12;
            // Drawing text needs no fast graphics card.
            setup.power_preference = wgpu::PowerPreference::LowPower;
            if matches!(self, Self::Software) {
                setup.native_adapter_selector = Some(Arc::new(|adapters, _| {
                    adapters
                        .iter()
                        .find(|a| a.get_info().device_type == wgpu::DeviceType::Cpu)
                        .cloned()
                        .ok_or_else(|| "there is no software device".to_string())
                }));
            }
            options.wgpu_options.wgpu_setup = WgpuSetup::CreateNew(setup);
        }
    }
}

/// The release program has no console, so without these a failed start would
/// look as if nothing happened.
mod failure {
    #[cfg(windows)]
    pub fn show(text: &str) {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let title = wide(&format!("{} {}", rustermx::APP_NAME, rustermx::APP_VERSION));
        let text = wide(text);
        // SAFETY: both strings end with a zero and live until the call returns.
        unsafe {
            MessageBoxW(
                std::ptr::null_mut(),
                text.as_ptr(),
                title.as_ptr(),
                MB_OK | MB_ICONERROR,
            );
        }
    }

    #[cfg(target_os = "macos")]
    pub fn show(text: &str) {
        let _ = std::process::Command::new("/usr/bin/osascript")
            .args(["-e", "on run argv"])
            .args([
                "-e",
                "display alert (item 1 of argv) message (item 2 of argv) as critical",
            ])
            .args(["-e", "end run"])
            .args([rustermx::APP_NAME, text])
            .stdout(std::process::Stdio::null())
            .status();
    }

    #[cfg(not(any(windows, target_os = "macos")))]
    pub fn show(_text: &str) {}

    /// A panic of the main thread ends the program.
    pub fn show_panics() {
        let main = std::thread::current().id();
        let default = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            default(info);
            if std::thread::current().id() == main {
                show(&format!(
                    "RustermX has to close because of an error.\n\n{info}"
                ));
            }
        }));
    }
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
             RUSTERMX_LOG    log level: error, warn, info (default), debug, trace\n  \
             RUSTERMX_RENDERER  opengl; Windows: directx, software; macOS: metal",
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

/// Logging goes to stdout. The level is taken from `RUSTERMX_LOG`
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
