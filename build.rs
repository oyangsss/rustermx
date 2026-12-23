//! Embeds the icon and version information into `rustermx.exe` on Windows,
//! so Explorer, the taskbar and "Apps & features" show them. Other targets
//! need nothing.

fn main() {
    println!("cargo:rerun-if-changed=assets/icons/rustermx.ico");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let mut res = winresource::WindowsResource::new();
    res.set_icon("assets/icons/rustermx.ico")
        .set("ProductName", "RustermX")
        .set("FileDescription", "RustermX SSH, SFTP and FTP client")
        .set("CompanyName", "The RustermX developers")
        .set("LegalCopyright", "MIT OR Apache-2.0")
        .set("OriginalFilename", "rustermx.exe");
    if let Err(e) = res.compile() {
        // A missing Windows SDK resource compiler must not break the build:
        // the exe then just has no embedded icon.
        println!("cargo:warning=no icon/version resource embedded: {e}");
    }
}
