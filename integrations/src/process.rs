//! Läuft das Zielprogramm? (Beide schreiben ihre Einstellungen beim Beenden zurück.)

use std::process::Command;

/// Kommandozeilen aller laufenden Prozesse (`ps -axww -o args=`). Leer, wenn `ps` fehlt.
pub fn command_lines() -> Vec<String> {
    Command::new("ps")
        .args(["-axww", "-o", "args="])
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .lines()
                .map(|l| l.trim().to_owned())
                .filter(|l| !l.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Fusion: das Programm liegt im webdeploy-Ordner oder unter /Applications, das Bundle heißt
/// „Autodesk Fusion.app“ (früher „Autodesk Fusion 360.app“).
pub fn is_fusion(cmd: &str) -> bool {
    [
        "Autodesk Fusion.app/Contents/MacOS/",
        "Autodesk Fusion 360.app/Contents/MacOS/",
    ]
    .iter()
    .any(|p| cmd.contains(p))
}

/// SolidCraft-Oberfläche. Kopflose MCP-Server (`SolidCraft --cli mcp`, `solidcraft-cli`)
/// zählen nicht: sie öffnen kein Fenster und – soweit erkennbar – schreiben `app.ron` nicht.
pub fn is_solidcraft_gui(cmd: &str) -> bool {
    let Some(pos) = cmd.find("SolidCraft.app/Contents/MacOS/SolidCraft") else {
        return false;
    };
    let rest = &cmd[pos + "SolidCraft.app/Contents/MacOS/SolidCraft".len()..];
    // "SolidCraft" genau als Programmname (nicht solidcraft-cli), ohne --cli
    !rest.starts_with(|c: char| c.is_alphanumeric() || c == '-' || c == '_')
        && !rest.split_whitespace().any(|a| a == "--cli")
}

pub fn fusion_running() -> bool {
    command_lines().iter().any(|c| is_fusion(c))
}

pub fn solidcraft_running() -> bool {
    command_lines().iter().any(|c| is_solidcraft_gui(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_processes() {
        let home = "/Users/x/Library/Application Support/Autodesk/webdeploy/production/abc";
        assert!(is_fusion(&format!(
            "{home}/Autodesk Fusion.app/Contents/MacOS/Autodesk Fusion"
        )));
        assert!(!is_fusion("/Applications/ORSA.app/Contents/MacOS/orsa"));

        assert!(is_solidcraft_gui(
            "/Applications/SolidCraft.app/Contents/MacOS/SolidCraft"
        ));
        assert!(is_solidcraft_gui(
            "/Applications/SolidCraft.app/Contents/MacOS/SolidCraft -psn_0_1"
        ));
        assert!(!is_solidcraft_gui(
            "/Applications/SolidCraft.app/Contents/MacOS/SolidCraft --cli mcp"
        ));
        assert!(!is_solidcraft_gui(
            "/Applications/SolidCraft.app/Contents/MacOS/solidcraft-cli mcp"
        ));
    }
}
