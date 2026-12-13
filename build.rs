//! Puts the Zakoland icon into the Windows executables (Explorer, taskbar, shortcuts).
//! macOS takes it from the .app bundle and Linux from the .desktop entry (scripts/build_release.py).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icons/zakoland.ico");
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/icons/zakoland.ico");
        res.compile().expect("Nie udało się dołączyć ikony do pliku .exe");
    }
}
