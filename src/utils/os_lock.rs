//! Notices when the operating system locks the screen or wakes from sleep,
//! so RustermX can lock itself too (Settings › Security).
//!
//! A background thread checks every [`POLL`]:
//! - sleep: the wall clock jumped much further than the thread slept;
//! - Windows: the session state of the current session is "locked"
//!   (`WTSQuerySessionInformationW`, `WTSSessionInfoEx`);
//! - Linux: logind's `LockedHint` of the current session (`loginctl`), set
//!   by GNOME, KDE and other desktops when their screen locker is up;
//! - macOS: `CGSSessionScreenIsLocked` of the login session.
//!
//! Only the moment the OS becomes locked (not "is locked") triggers, so an
//! unlock in RustermX is not undone while the OS screen is still locked.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

const POLL: Duration = Duration::from_secs(2);
/// A wall-clock jump beyond this (over [`POLL`]) means the machine slept.
const SLEEP_GAP: Duration = Duration::from_secs(20);

/// A running watcher; stops when dropped.
pub struct Watcher {
    trigger: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl Watcher {
    pub fn start(ctx: &eframe::egui::Context) -> Self {
        let trigger = Arc::new(AtomicBool::new(false));
        let stop = Arc::new(AtomicBool::new(false));
        let (t, s, ctx) = (trigger.clone(), stop.clone(), ctx.clone());
        let spawned = std::thread::Builder::new()
            .name("os-lock-watch".into())
            .spawn(move || {
                let mut was_locked = session_locked().unwrap_or(false);
                let mut last = SystemTime::now();
                while !s.load(Ordering::Relaxed) {
                    std::thread::sleep(POLL);
                    let now = SystemTime::now();
                    let slept = now.duration_since(last).is_ok_and(|d| d > POLL + SLEEP_GAP);
                    last = now;
                    let locked = session_locked().unwrap_or(false);
                    if slept || (locked && !was_locked) {
                        tracing::info!("{} detected", if slept { "sleep" } else { "screen lock" });
                        t.store(true, Ordering::Relaxed);
                        ctx.request_repaint();
                    }
                    was_locked = locked;
                }
            });
        if let Err(e) = spawned {
            tracing::warn!("cannot watch the OS lock state: {e}");
        }
        Self { trigger, stop }
    }

    /// Whether the OS locked or slept since the last call.
    pub fn take_trigger(&self) -> bool {
        self.trigger.swap(false, Ordering::Relaxed)
    }
}

impl Drop for Watcher {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// Starts or stops the watcher to match the setting.
pub fn sync(slot: &mut Option<Watcher>, ctx: &eframe::egui::Context, on: bool) {
    match (on, slot.is_some()) {
        (true, false) => *slot = Some(Watcher::start(ctx)),
        (false, true) => *slot = None,
        _ => {}
    }
}

/// Is the current OS session locked? `None` when it cannot be told.
#[cfg(windows)]
fn session_locked() -> Option<bool> {
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSFreeMemory, WTSQuerySessionInformationW, WTSSessionInfoEx, WTSINFOEXW,
        WTS_CURRENT_SERVER_HANDLE, WTS_CURRENT_SESSION,
    };
    const WTS_SESSIONSTATE_LOCK: i32 = 0;
    let mut buf: *mut u16 = std::ptr::null_mut();
    let mut len = 0u32;
    // SAFETY: documented call for the current session; on success `buf`
    // points to a WTSINFOEXW owned by the system, freed below.
    unsafe {
        if WTSQuerySessionInformationW(
            WTS_CURRENT_SERVER_HANDLE,
            WTS_CURRENT_SESSION,
            WTSSessionInfoEx,
            &mut buf,
            &mut len,
        ) == 0
            || buf.is_null()
        {
            return None;
        }
        let info = &*(buf as *const WTSINFOEXW);
        let flags = if info.Level == 1 {
            Some(info.Data.WTSInfoExLevel1.SessionFlags)
        } else {
            None
        };
        WTSFreeMemory(buf.cast());
        flags.map(|f| f == WTS_SESSIONSTATE_LOCK)
    }
}

#[cfg(target_os = "linux")]
fn session_locked() -> Option<bool> {
    let id = std::env::var("XDG_SESSION_ID").unwrap_or_else(|_| "self".into());
    let out = std::process::Command::new("loginctl")
        .args(["show-session", &id, "-p", "LockedHint", "--value"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    match String::from_utf8_lossy(&out.stdout).trim() {
        "yes" => Some(true),
        "no" => Some(false),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
fn session_locked() -> Option<bool> {
    use core_foundation::base::{CFType, TCFType};
    use core_foundation::boolean::CFBoolean;
    use core_foundation::dictionary::{CFDictionary, CFDictionaryRef};
    use core_foundation::string::CFString;
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGSessionCopyCurrentDictionary() -> CFDictionaryRef;
    }
    // SAFETY: takes nothing and returns a dictionary the caller owns, or null
    // outside a login session.
    let session: CFDictionary<CFString, CFType> = unsafe {
        let d = CGSessionCopyCurrentDictionary();
        if d.is_null() {
            return None;
        }
        CFDictionary::wrap_under_create_rule(d)
    };
    // The entry is only there while the screen is locked.
    let locked = session
        .find(CFString::from_static_string("CGSSessionScreenIsLocked"))
        .and_then(|v| v.downcast::<CFBoolean>())
        .is_some_and(bool::from);
    Some(locked)
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn session_locked() -> Option<bool> {
    None
}
