//! ORSA: Dateien von außen öffnen (Doppelklick im Finder, `open -a ORSA datei.stl`, zweiter
//! Start mit Datei).
//!
//! - macOS schickt im Finder bzw. per `open` geöffnete Dateien als Apple Event `odoc`, nicht als
//!   Argument – beim Start genauso wie an die schon laufende App. winit kennt das Ereignis nicht;
//!   [`install`] hängt dafür einen eigenen Handler ein (in `applicationWillFinishLaunching`, wie
//!   von Apple vorgesehen, damit auch das Ereignis des Starts selbst ankommt).
//! - Startet trotzdem eine zweite Instanz mit Dateien (z. B. `open -n`, direkter Aufruf),
//!   übergibt sie die Dateien per Live-Kanal (`{"cmd":"open_file","path":…}`) an die laufende
//!   und beendet sich ([`forward`]).
//!
//! Alle Wege landen in einer Warteschlange, die die UI in jedem Frame leert ([`take`]).

use std::{
    io::{BufRead, BufReader, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    sync::Mutex,
    time::Duration,
};

use tracing::info;

static PENDING: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Datei zum Öffnen vormerken (beliebiger Thread).
pub fn push(path: PathBuf) {
    info!("Open request for `{}`", path.display());
    PENDING.lock().unwrap_or_else(|e| e.into_inner()).push(path);
    super::live_query::repaint();
}

/// Vorgemerkte Dateien abholen.
pub fn take() -> Vec<PathBuf> {
    std::mem::take(&mut *PENDING.lock().unwrap_or_else(|e| e.into_inner()))
}

/// ORSA: Absender einer von außen geöffneten Datei (nur für die Chat-Zeile).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sender {
    Fusion,
    SolidCraft,
    Unknown,
}

/// Absender nach dem Pfad – nur, wo er sicher erkennbar ist, sonst [`Sender::Unknown`]:
/// - Fusion exportiert für „3D-Druck“ → Druckprogramm nach `$TMPDIR/Neutron/<Entwurf>.<3mf|stl|obj>`
///   (macOS: `/var/folders/…/T/Neutron/`, gefunden in den Zuletzt-Listen von Bambu Studio und
///   ELEGOO SatelLite); wiederholtes Senden hängt „ (1)“, „ (2)“ … an den Namen.
/// - SolidCraft: nur Dateien in seinen eigenen Ordnern (`~/Library/Application Support/SolidCraft`,
///   `~/Library/Caches/SolidCraft`) – sein Slicer-Ordner ist sonst nicht bekannt.
pub fn sender_of(path: &Path) -> Sender {
    if is_fusion_export(path) {
        return Sender::Fusion;
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    let solidcraft = home.iter().flat_map(|h| {
        [h.join("Library/Application Support/SolidCraft"), h.join("Library/Caches/SolidCraft")]
    });
    if solidcraft.into_iter().any(|dir| path.starts_with(dir)) {
        return Sender::SolidCraft;
    }
    Sender::Unknown
}

/// Datei aus Fusions Export-Ordner `<temp>/Neutron/` (3D-Modell)?
pub fn is_fusion_export(path: &Path) -> bool {
    let model = (path.extension())
        .is_some_and(|e| mesh_format::Format::from_extension(&e.to_string_lossy()).is_some());
    let Some(dir) = path.parent() else { return false };
    let in_neutron = dir.file_name().is_some_and(|n| n == "Neutron");
    let Some(temp) = dir.parent() else { return false };
    let system_temp = std::env::temp_dir();
    let is_temp = temp == system_temp.as_path()
        || temp.starts_with("/var/folders") && temp.ends_with("T")
        || temp.starts_with("/private/var/folders") && temp.ends_with("T");
    model && in_neutron && is_temp
}

/// Übergibt `paths` an eine laufende ORSA-Instanz am Live-Port. `true`, wenn sie alle Dateien
/// angenommen hat (dann kann sich diese Instanz beenden). Ältere Instanzen ohne `open_file`
/// oder ein fremder Dienst am Port ergeben `false`.
pub fn forward(paths: &[PathBuf], port: u16) -> bool {
    if paths.is_empty() {
        return false;
    }
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(300)) else {
        return false;
    };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(3)));
    let Ok(mut writer) = stream.try_clone() else {
        return false;
    };
    let mut reader = BufReader::new(stream);
    for path in paths {
        let line = serde_json::json!({ "cmd": "open_file", "path": path }).to_string();
        if writeln!(writer, "{line}").and_then(|()| writer.flush()).is_err() {
            return false;
        }
        let mut reply = String::new();
        if reader.read_line(&mut reply).is_err() || reply.trim_end() != "ok" {
            info!("Running instance at port {port} did not take `{}`: {}", path.display(), reply.trim());
            return false;
        }
    }
    info!("Handed {} file(s) to the running instance at port {port}", paths.len());
    true
}

/// Installiert den Handler für `odoc` (nur macOS; muss vor dem Start der Ereignisschleife laufen).
#[cfg(target_os = "macos")]
pub fn install() {
    apple_events::install();
}

#[cfg(not(target_os = "macos"))]
pub fn install() {}

#[cfg(target_os = "macos")]
mod apple_events {
    use std::path::PathBuf;

    use objc2::{
        define_class, msg_send,
        rc::Retained,
        runtime::{AnyObject, NSObject, Sel},
        sel, ClassType,
    };
    use objc2_foundation::NSString;
    use tracing::warn;

    /// `kCoreEventClass` ('aevt'), `kAEOpenDocuments` ('odoc'), `keyDirectObject` ('----')
    const CORE_EVENT_CLASS: u32 = u32::from_be_bytes(*b"aevt");
    const OPEN_DOCUMENTS: u32 = u32::from_be_bytes(*b"odoc");
    const KEY_DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "OrsaOpenDocumentsHandler"]
        struct Handler;

        impl Handler {
            #[unsafe(method(orsaWillFinishLaunching:))]
            fn will_finish_launching(&self, _note: &AnyObject) {
                // NSApplication hat seine Standard-Handler jetzt installiert; unser `odoc`
                // ersetzt den (der ohne NSDocument nichts täte).
                unsafe {
                    let manager: Retained<AnyObject> =
                        msg_send![objc2::class!(NSAppleEventManager), sharedAppleEventManager];
                    let _: () = msg_send![
                        &*manager,
                        setEventHandler: self,
                        andSelector: sel!(handleOpenDocuments:withReplyEvent:),
                        forEventClass: CORE_EVENT_CLASS,
                        andEventID: OPEN_DOCUMENTS
                    ];
                }
            }

            #[unsafe(method(handleOpenDocuments:withReplyEvent:))]
            fn handle_open_documents(&self, event: &AnyObject, _reply: &AnyObject) {
                let paths = unsafe { document_paths(event) };
                if paths.is_empty() {
                    warn!("Open documents event without files");
                }
                paths.into_iter().for_each(super::push);
            }
        }
    );

    /// Dateipfade aus dem direkten Objekt eines `odoc` (Liste oder einzelner Verweis).
    unsafe fn document_paths(event: &AnyObject) -> Vec<PathBuf> {
        unsafe {
            let direct: Option<Retained<AnyObject>> =
                msg_send![event, paramDescriptorForKeyword: KEY_DIRECT_OBJECT];
            let Some(direct) = direct else { return Vec::new() };
            let count: isize = msg_send![&*direct, numberOfItems];
            let items: Vec<Retained<AnyObject>> = if count > 0 {
                (1..=count)
                    .filter_map(|i| {
                        let item: Option<Retained<AnyObject>> =
                            msg_send![&*direct, descriptorAtIndex: i];
                        item
                    })
                    .collect()
            } else {
                vec![direct]
            };
            items
                .iter()
                .filter_map(|item| {
                    let url: Option<Retained<AnyObject>> = msg_send![&**item, fileURLValue];
                    let url = url?;
                    let path: Option<Retained<NSString>> = msg_send![&*url, path];
                    Some(PathBuf::from(path?.to_string()))
                })
                .collect()
        }
    }

    pub fn install() {
        unsafe {
            let handler: Retained<Handler> = msg_send![Handler::class(), new];
            let center: Retained<AnyObject> =
                msg_send![objc2::class!(NSNotificationCenter), defaultCenter];
            let name = NSString::from_str("NSApplicationWillFinishLaunchingNotification");
            let selector: Sel = sel!(orsaWillFinishLaunching:);
            let _: () = msg_send![
                &*center,
                addObserver: &*handler,
                selector: selector,
                name: &*name,
                object: Option::<&AnyObject>::None
            ];
            // Notification Center und Apple Event Manager halten den Handler nicht fest; er lebt
            // so lange wie die App.
            std::mem::forget(handler);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sender_by_path() {
        let s = |p: &str| sender_of(Path::new(p));
        let t = "/private/var/folders/1g/drxtxvz10795_fgs23x0384m0000gn/T";
        assert_eq!(s(&format!("{t}/Neutron/HalterungKondensator (1).3mf")), Sender::Fusion);
        assert_eq!(s("/var/folders/1g/abc/T/Neutron/Knopf S.stl"), Sender::Fusion);
        // irgendein temporärer Ordner ist nicht Fusion
        assert_eq!(s(&format!("{t}/Halter.3mf")), Sender::Unknown);
        assert_eq!(s("/private/tmp/x.3mf"), Sender::Unknown);
        assert_eq!(s("/tmp/Neutron/x.3mf"), Sender::Unknown);
        assert_eq!(s("/var/folders/1g/abc/T/Neutron/notiz.txt"), Sender::Unknown);
        let home = std::env::var("HOME").unwrap();
        assert_eq!(s(&format!("{home}/Library/Application Support/SolidCraft/x/Halter.3mf")), Sender::SolidCraft);
        assert_eq!(s(&format!("{home}/SolidCraft-Test/x.3mf")), Sender::Unknown);
        assert_eq!(s("/Users/v/Downloads/Halter.3mf"), Sender::Unknown);
    }
}
