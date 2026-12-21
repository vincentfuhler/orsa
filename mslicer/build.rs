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

    // ORSA: eigene Versionsnummer (Releases 0.1.0, 0.2.0 …), unabhängig von mslicers Crate-Version
    // (`CARGO_PKG_VERSION`, die bleibt für das Projektformat). Die Update-Prüfung vergleicht diese
    // Nummer mit dem neuesten GitHub-Release (`orsa-vX.Y.Z`). Die CI setzt
    // `ORSA_VERSION` aus der Release-Eingabe, sonst gilt `orsa-version.txt`.
    let version = orsa_version();
    println!("cargo::rustc-env=ORSA_VERSION={version}");

    // Build-Skripte laufen auf dem Host: `cfg(target_os)` hier ist das des Hosts. winres (und
    // rc.exe) gibt es nur auf Windows-Hosts; eingebettet wird nur, wenn auch das Ziel Windows ist
    // (auf dem Windows-Runner der CI sind Host und Ziel gleich).
    #[cfg(target_os = "windows")]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        windows_resources(&version);
    }
}

/// `ORSA_VERSION` aus der Umgebung, sonst `orsa-version.txt`; Form `x.y.z` (Ziffern).
fn orsa_version() -> String {
    println!("cargo::rerun-if-env-changed=ORSA_VERSION");
    println!("cargo::rerun-if-changed=orsa-version.txt");
    let version = match std::env::var("ORSA_VERSION") {
        Ok(v) if !v.trim().is_empty() => v.trim().trim_start_matches('v').to_owned(),
        _ => std::fs::read_to_string("orsa-version.txt")
            .expect("mslicer/orsa-version.txt")
            .trim()
            .to_owned(),
    };
    assert!(
        version_parts(&version).is_some(),
        "ORSA_VERSION must look like 1.2.3, got {version:?}"
    );
    version
}

/// `x.y.z` → [x, y, z] (je höchstens 65535, wie es die Windows-Versionsressource verlangt).
fn version_parts(version: &str) -> Option<[u16; 3]> {
    let mut parts = version.split('.').map(|p| p.parse::<u16>().ok());
    let out = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(out)
}

#[cfg(target_os = "windows")]
fn windows_resources(version: &str) {
    // ORSA: Exe-Icon aus den ORSA-Grafiken (`mslicer/assets/orsa/orsa-1024.png`, 16–256 px).
    println!("cargo::rerun-if-changed=../dist/orsa.ico");
    let [major, minor, patch] = version_parts(version).unwrap();
    let numeric = (major as u64) << 48 | (minor as u64) << 32 | (patch as u64) << 16;
    let mut res = winres::WindowsResource::new();
    res.set_icon("../dist/orsa.ico");
    res.set_manifest(include_str!("../dist/windows/manifest.xml"));
    // Metadaten für die Code-Signatur (SignPath: Produktname = Projektname, einheitliche Version)
    res.set("ProductName", "ORSA")
        .set("FileDescription", "ORSA – Open Resin Slicing Assistant")
        .set("CompanyName", "ORSA contributors")
        .set(
            "LegalCopyright",
            "GPL-3.0. ORSA contributors; based on mslicer by Connor Slade and contributors",
        )
        .set("OriginalFilename", "orsa.exe")
        .set("InternalName", "orsa")
        .set("ProductVersion", version)
        .set("FileVersion", version)
        .set_version_info(winres::VersionInfo::PRODUCTVERSION, numeric)
        .set_version_info(winres::VersionInfo::FILEVERSION, numeric);
    res.compile().unwrap();
}
