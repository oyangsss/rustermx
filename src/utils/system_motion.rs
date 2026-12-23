//! Whether the system asks applications to leave out animations (Windows:
//! Accessibility › Visual effects › Animation effects; GNOME: Reduce
//! Animation; macOS: Accessibility › Display › Reduce motion). Read once, when RustermX starts.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Once;

static REDUCED: AtomicBool = AtomicBool::new(false);
static READ: Once = Once::new();

/// The system's choice; `false` until it is known.
pub fn reduced() -> bool {
    READ.call_once(|| {
        // Asking GNOME or macOS starts a program, so not on the window's thread.
        std::thread::spawn(|| REDUCED.store(ask(), Ordering::Relaxed));
    });
    REDUCED.load(Ordering::Relaxed)
}

#[cfg(windows)]
fn ask() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION,
    };
    let mut on: i32 = 1;
    // SAFETY: this query writes one BOOL to the given address.
    let ok =
        unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, (&raw mut on).cast(), 0) };
    ok != 0 && on == 0
}

#[cfg(target_os = "linux")]
fn ask() -> bool {
    std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "false")
}

#[cfg(target_os = "macos")]
fn ask() -> bool {
    std::process::Command::new("/usr/bin/defaults")
        .args(["read", "com.apple.universalaccess", "reduceMotion"])
        .output()
        .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim() == "1")
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn ask() -> bool {
    false
}
