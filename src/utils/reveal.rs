//! "Show in folder" and "Open" for files on this computer, using the
//! system's file manager and default applications. Paths are passed as
//! program arguments, never through a shell.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The folder downloads go to when none is set: the user's Downloads folder,
/// or the home folder where there is none.
pub fn system_downloads() -> PathBuf {
    directories::UserDirs::new()
        .and_then(|u| u.download_dir().map(Path::to_path_buf))
        .unwrap_or_else(crate::sftp::home_dir)
}

/// Opens the folder containing `path` with `path` selected where the file
/// manager supports it.
pub fn show_in_folder(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Explorer parses its own command line: the path must be quoted
        // after the comma. Windows paths cannot contain quotes.
        Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{}\"", path.display()))
            .spawn()
            .map(drop)
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg("-R").arg(path).spawn().map(drop)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        // The freedesktop file-manager interface selects the item (Nautilus,
        // Dolphin, Nemo, …); without it, open the folder.
        let uri = file_uri(path);
        let selected = Command::new("dbus-send")
            .args([
                "--session",
                "--dest=org.freedesktop.FileManager1",
                "--type=method_call",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
            ])
            .arg(format!("array:string:{uri}"))
            .arg("string:")
            .status()
            .is_ok_and(|s| s.success());
        if selected {
            return Ok(());
        }
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        Command::new("xdg-open").arg(dir).spawn().map(drop)
    }
}

/// Opens `path` with its default application (a folder in the file manager).
pub fn open(path: &Path) -> std::io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        Command::new("explorer.exe")
            .raw_arg(format!("\"{}\"", path.display()))
            .spawn()
            .map(drop)
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(path).spawn().map(drop)
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(path).spawn().map(drop)
    }
}

/// Opens a file for editing: in `editor`, or the system's text editor. Never
/// with the program registered for its type on Windows, which would run a
/// script instead of showing it.
pub fn edit(path: &Path, editor: Option<&Path>) -> std::io::Result<()> {
    let mut cmd = match editor {
        Some(e) => Command::new(e),
        #[cfg(windows)]
        None => Command::new("notepad.exe"),
        #[cfg(target_os = "macos")]
        None => {
            let mut c = Command::new("open");
            c.arg("-t");
            c
        }
        // The file is not executable, so this shows it.
        #[cfg(all(unix, not(target_os = "macos")))]
        None => Command::new("xdg-open"),
    };
    let mut child = cmd.arg(path).spawn()?;
    std::thread::spawn(move || child.wait());
    Ok(())
}

/// Opens a web address in the default browser. The caller has checked that it
/// is one (`terminal::links::is_safe_url`).
pub fn open_url(url: &str) -> std::io::Result<()> {
    // `rundll32 url.dll` takes the address as it is; `start` would go through
    // the command interpreter.
    #[cfg(windows)]
    let mut cmd = Command::new("rundll32.exe");
    #[cfg(windows)]
    cmd.arg("url.dll,FileProtocolHandler");
    #[cfg(target_os = "macos")]
    let mut cmd = Command::new("open");
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = Command::new("xdg-open");
    cmd.arg(url).status().map(drop)
}

/// `file://` URI of an absolute path, percent-encoding what a URI may not
/// contain.
#[cfg_attr(windows, allow(dead_code))]
fn file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for b in path.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_uri_escapes() {
        assert_eq!(
            file_uri(Path::new("/home/a b/ü#.txt")),
            "file:///home/a%20b/%C3%BC%23.txt"
        );
    }
}
