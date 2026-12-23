//! Notifications of the operating system, for when the user is in another
//! window. Best effort: a desktop without them just shows nothing.

/// The main window, as Windows needs it to show a notification.
pub fn window(_frame: &eframe::Frame) -> Option<isize> {
    #[cfg(windows)]
    {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(RawWindowHandle::Win32(w)) = _frame.window_handle().map(|h| h.as_raw()) {
            return Some(w.hwnd.get());
        }
    }
    None
}

/// Shows a notification without waiting for it.
pub fn show(window: Option<isize>, title: String, body: String) {
    let r = std::thread::Builder::new()
        .name("rustermx-notify".into())
        .spawn(move || {
            if let Err(e) = send(window, &title, &body) {
                tracing::debug!("no desktop notification: {e}");
            }
        });
    if let Err(e) = r {
        tracing::debug!("no desktop notification: {e}");
    }
}

/// Through a notification-area icon that is there only for this long:
/// needs no registration of the program, unlike the newer interface.
#[cfg(windows)]
fn send(window: Option<isize>, title: &str, body: &str) -> Result<(), String> {
    use std::sync::atomic::{AtomicU32, Ordering};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_TIP, NIIF_NONE, NIM_ADD, NIM_DELETE,
        NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{LoadIconW, IDI_APPLICATION};
    static NEXT: AtomicU32 = AtomicU32::new(1);

    fn fill(to: &mut [u16], text: &str) {
        let room = to.len() - 1;
        let mut n = 0;
        for c in text.chars() {
            let mut b = [0; 2];
            let units = c.encode_utf16(&mut b);
            if n + units.len() > room {
                break;
            }
            to[n..n + units.len()].copy_from_slice(units);
            n += units.len();
        }
        to[n] = 0;
    }

    let window = window.ok_or("no window")?;
    // SAFETY: plain Win32 calls; the structure is valid when zeroed, its
    // size is set, and the strings end with a zero.
    unsafe {
        let mut d: NOTIFYICONDATAW = std::mem::zeroed();
        d.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        d.hWnd = window as _;
        d.uID = NEXT.fetch_add(1, Ordering::Relaxed);
        d.uFlags = NIF_ICON | NIF_TIP | NIF_INFO;
        // The program's own icon is resource 1 (build.rs).
        let own = LoadIconW(GetModuleHandleW(std::ptr::null()), 1 as _);
        d.hIcon = if own.is_null() {
            LoadIconW(std::ptr::null_mut(), IDI_APPLICATION)
        } else {
            own
        };
        d.dwInfoFlags = NIIF_NONE;
        fill(&mut d.szTip, crate::APP_NAME);
        fill(&mut d.szInfoTitle, title);
        fill(&mut d.szInfo, body);
        if Shell_NotifyIconW(NIM_ADD, &d) == 0 {
            return Err("Windows refused it".into());
        }
        std::thread::sleep(std::time::Duration::from_secs(8));
        Shell_NotifyIconW(NIM_DELETE, &d);
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn send(_window: Option<isize>, title: &str, body: &str) -> Result<(), String> {
    use std::collections::HashMap;
    use zbus::zvariant::Value;
    // The body may contain markup; a session's name must not be read as it.
    let body = body
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let hints: HashMap<&str, Value> = HashMap::from([("desktop-entry", Value::from("rustermx"))]);
    let actions: Vec<&str> = Vec::new();
    const NAME: &str = "org.freedesktop.Notifications";
    zbus::blocking::Connection::session()
        .and_then(|c| {
            c.call_method(
                Some(NAME),
                "/org/freedesktop/Notifications",
                Some(NAME),
                "Notify",
                &(
                    crate::APP_NAME,
                    0u32,
                    "rustermx",
                    title,
                    body.as_str(),
                    actions,
                    hints,
                    -1i32,
                ),
            )
        })
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Through AppleScript, which needs no signed program. The texts are
/// arguments, never part of the script.
#[cfg(target_os = "macos")]
fn send(_window: Option<isize>, title: &str, body: &str) -> Result<(), String> {
    let ok = std::process::Command::new("/usr/bin/osascript")
        .args(["-e", "on run argv"])
        .args([
            "-e",
            "display notification (item 3 of argv) with title (item 1 of argv) subtitle (item 2 of argv)",
        ])
        .args(["-e", "end run"])
        .args([crate::APP_NAME, title, body])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map_err(|e| e.to_string())?
        .success();
    ok.then_some(()).ok_or_else(|| "macOS refused it".into())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
fn send(_window: Option<isize>, _title: &str, _body: &str) -> Result<(), String> {
    Err("not supported here".into())
}
