//! WHAT: Embeds Win32 icon and `VERSIONINFO` metadata into `fedelm.exe` on Windows targets.
//! WHY:  Populates File Explorer, Task Manager, and Windows Installed Apps metadata cleanly.
//! FLOW: `CARGO_CFG_TARGET_OS == "windows"` -> `winresource::WindowsResource::compile()`.

fn main() {
    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
            let mut res = winresource::WindowsResource::new();
            let icon_path = "../../assets/fedelm.ico";
            println!("cargo:rerun-if-changed={icon_path}");
            if std::path::Path::new(icon_path).exists() {
                res.set_icon(icon_path);
            }
            res.set("ProductName", "Fedelm");
            res.set("FileDescription", "Fedelm — Stalker & Ministra VOD Studio");
            res.set("OriginalFilename", "fedelm.exe");
            res.set("InternalName", "fedelm");
            res.set("LegalCopyright", "Copyright (c) 2026 Fedelm Contributors");
            if let Err(err) = res.compile() {
                println!("cargo:warning=winresource skipped: {err}");
            }
        }
    }
}
