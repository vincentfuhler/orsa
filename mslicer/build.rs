fn main() {
    // ORSA: eigenes Fenster-/Dock-Icon, sobald `assets/orsa/orsa-256.png` vorliegt.
    println!("cargo::rustc-check-cfg=cfg(orsa_icon)");
    let assets = std::path::Path::new("assets/orsa");
    if assets.is_dir() {
        println!("cargo::rerun-if-changed=assets/orsa");
    } else {
        println!("cargo::rerun-if-changed=build.rs");
        println!("cargo::rerun-if-changed=assets");
    }
    if assets.join("orsa-256.png").is_file() {
        println!("cargo::rustc-cfg=orsa_icon");
    }

    #[cfg(target_os = "windows")]
    windows_resources();
}

#[cfg(target_os = "windows")]
fn windows_resources() {
    let mut res = winres::WindowsResource::new();
    res.set_icon("../dist/icon.ico");
    res.set_manifest(include_str!("../dist/windows/manifest.xml"));
    res.compile().unwrap();
}
