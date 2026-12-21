//! Keeping the window out of screen captures (Windows 10 2004 and later):
//! screenshots, recordings and screen sharing show a black area instead.
//! Other systems have no such window property; there it is not offered.

/// Whether this system can hide a window from captures.
pub const SUPPORTED: bool = cfg!(windows);

/// Turns capture protection of the main window on or off. Returns whether
/// the system accepted it.
#[cfg(windows)]
pub fn set(frame: &eframe::Frame, on: bool) -> bool {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE,
    };
    let Ok(handle) = frame.window_handle() else {
        return false;
    };
    let RawWindowHandle::Win32(w) = handle.as_raw() else {
        return false;
    };
    let affinity = if on { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    // SAFETY: the handle is the live main window of this process.
    unsafe { SetWindowDisplayAffinity(w.hwnd.get() as _, affinity) != 0 }
}

#[cfg(not(windows))]
pub fn set(_frame: &eframe::Frame, _on: bool) -> bool {
    false
}
