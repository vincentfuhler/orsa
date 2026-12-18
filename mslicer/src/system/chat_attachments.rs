//! ORSA: Dateien im eingebauten Chat anhängen (Datenblatt als PDF, Foto, Tabelle).
//!
//! Eine angehängte Datei wird beim Anhängen nach `<Arbeitsverzeichnis>/uploads/<Zeit>-<Name>`
//! kopiert ([`stage`]) und mit der nächsten Nachricht geschickt ([`message_content`]): eine Zeile
//! „[Datei angehängt: uploads/…]“ vor dem Text und der Inhalt als eigener Block der
//! stream-json-Nachricht – PDF als `document`, Bilder als `image`, Text/CSV als Text und
//! Excel-Tabellen (XLSX) als CSV-Text je Blatt.
//!
//! Claude braucht so kein Lese-Werkzeug: Der Chat bleibt ohne `Read` (die CLI erlaubt `Read` im
//! Arbeitsverzeichnis immer, eine Regel nur für `uploads/` grenzt es nicht ein).

use std::{
    collections::HashMap,
    io::{Cursor, Read},
    path::{Path, PathBuf},
};

use base64::Engine;
use serde_json::{Value, json};

/// Ordner für Anhänge im Arbeitsverzeichnis des Chats.
pub const UPLOADS: &str = "uploads";
/// Größte Datei, die angehängt werden kann.
pub const MAX_BYTES: u64 = 20 * 1024 * 1024;
/// Text (auch aus Tabellen) wird nach so vielen Bytes abgeschnitten (~50 000 Tokens).
const MAX_TEXT: usize = 200 * 1024;
/// Bilder werden auf diese längste Seite verkleinert (größer rechnet Claude ohnehin herunter).
const MAX_IMAGE_SIDE: u32 = 1568;
/// Bilder bis zu dieser Größe gehen unverändert (Grenze der API: 5 MB je Bild, base64).
const MAX_IMAGE_BYTES: u64 = 3_500_000;
/// Mehr Seiten nimmt die API in einem PDF nicht an.
const MAX_PDF_PAGES: usize = 100;

/// Dateiendungen für den Dateidialog.
pub const EXTENSIONS: &[&str] = &[
    "pdf", "png", "jpg", "jpeg", "webp", "gif", "txt", "csv", "tsv", "md", "json", "xlsx",
];

/// Art eines Anhangs (aus der Dateiendung).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Pdf,
    /// Bild mit MIME-Typ
    Image(&'static str),
    Text,
    Xlsx,
}

impl Kind {
    pub fn of(path: &Path) -> Option<Self> {
        let ext = path.extension()?.to_string_lossy().to_ascii_lowercase();
        Some(match ext.as_str() {
            "pdf" => Self::Pdf,
            "png" => Self::Image("image/png"),
            "jpg" | "jpeg" => Self::Image("image/jpeg"),
            "webp" => Self::Image("image/webp"),
            "gif" => Self::Image("image/gif"),
            "txt" | "csv" | "tsv" | "md" | "json" => Self::Text,
            "xlsx" => Self::Xlsx,
            _ => return None,
        })
    }
}

/// Kann die Datei angehängt werden (nach Endung)?
pub fn is_attachable(path: &Path) -> bool {
    Kind::of(path).is_some()
}

/// Angehängte Datei: Anzeigename und Kopie im Ordner `uploads`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attachment {
    /// Ursprünglicher Dateiname
    pub name: String,
    /// Kopie im Arbeitsverzeichnis (absolut)
    pub path: PathBuf,
    /// Pfad der Kopie relativ zum Arbeitsverzeichnis (`uploads/…`, immer mit `/`)
    pub rel: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachError {
    /// Dateityp wird nicht unterstützt (Dateiname)
    Unsupported(String),
    /// Datei zu groß (Dateiname, Größe in Bytes)
    TooLarge(String, u64),
    /// PDF mit zu vielen Seiten (Dateiname, Seiten)
    TooManyPages(String, usize),
    /// Lesen, Kopieren oder Umwandeln gescheitert (Dateiname, Meldung)
    Io(String, String),
}

impl AttachError {
    /// Meldung für die Oberfläche.
    pub fn message(&self) -> String {
        match self {
            Self::Unsupported(name) => tr!("{name} can't be attached – use PDF, PNG, JPG, TXT, CSV or XLSX.").replace("{name}", name),
            Self::TooLarge(name, size) => tr!("{name} is too large ({size} MB) – files up to {max} MB can be attached.")
                .replace("{name}", name)
                .replace("{size}", &format!("{:.1}", *size as f64 / 1048576.0))
                .replace("{max}", &(MAX_BYTES / 1048576).to_string()),
            Self::TooManyPages(name, pages) => tr!("{name} has {pages} pages – Claude reads at most {max}. Please attach only the relevant pages.")
                .replace("{name}", name)
                .replace("{pages}", &pages.to_string())
                .replace("{max}", &MAX_PDF_PAGES.to_string()),
            Self::Io(name, err) => format!("{} {name} – {err}", tr!("Could not attach")),
        }
    }
}

/// Dateiname ohne Zeichen, die in Pfaden oder in der Nachricht stören.
fn safe_name(name: &str) -> String {
    let cleaned: String = (name.chars())
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '.' | '-' | '_') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let cleaned = cleaned.trim_start_matches('.');
    match cleaned.is_empty() {
        true => "file".to_owned(),
        false => cleaned.chars().take(80).collect(),
    }
}

/// Kopiert `src` nach `<cwd>/uploads/<stamp>-<Name>` (`stamp` z. B. `20261218-143005`). Prüft Typ,
/// Größe und bei PDFs grob die Seitenzahl.
pub fn stage(cwd: &Path, src: &Path, stamp: &str) -> Result<Attachment, AttachError> {
    let name = (src.file_name()).map_or_else(
        || src.to_string_lossy().into_owned(),
        |n| n.to_string_lossy().into_owned(),
    );
    let kind = Kind::of(src).ok_or_else(|| AttachError::Unsupported(name.clone()))?;
    let io = |err: std::io::Error| AttachError::Io(name.clone(), err.to_string());
    let size = std::fs::metadata(src).map_err(io)?.len();
    if size > MAX_BYTES {
        return Err(AttachError::TooLarge(name, size));
    }
    if kind == Kind::Pdf {
        let bytes = std::fs::read(src).map_err(io)?;
        let pages = pdf_pages(&bytes);
        if pages > MAX_PDF_PAGES {
            return Err(AttachError::TooManyPages(name, pages));
        }
    }
    let dir = cwd.join(UPLOADS);
    std::fs::create_dir_all(&dir).map_err(io)?;
    let base = format!("{stamp}-{}", safe_name(&name));
    let mut file = base.clone();
    let mut n = 1;
    while dir.join(&file).exists() {
        n += 1;
        file = match base.rsplit_once('.') {
            Some((stem, ext)) => format!("{stem}-{n}.{ext}"),
            None => format!("{base}-{n}"),
        };
    }
    let path = dir.join(&file);
    std::fs::copy(src, &path).map_err(io)?;
    Ok(Attachment {
        name,
        path,
        rel: format!("{UPLOADS}/{file}"),
    })
}

/// Entfernt die Kopie eines nicht gesendeten Anhangs.
pub fn discard(attachment: &Attachment) {
    if attachment
        .path
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|d| d == UPLOADS)
    {
        let _ = std::fs::remove_file(&attachment.path);
    }
}

/// Zeile für die Nachricht an Claude: „[Datei angehängt: uploads/…]“.
pub fn reference_line(attachment: &Attachment) -> String {
    format!("[{} {}]", tr!("File attached:"), attachment.rel)
}

/// Inhalt einer Nutzernachricht für stream-json: zuerst der Text (Verweise auf die Anhänge vor
/// `text`), dann je Anhang sein Block.
pub fn message_content(text: &str, attachments: &[Attachment]) -> Result<Vec<Value>, AttachError> {
    let mut lines: Vec<String> = attachments.iter().map(reference_line).collect();
    if !text.trim().is_empty() {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        lines.push(text.to_owned());
    }
    let mut content = vec![json!({"type": "text", "text": lines.join("\n")})];
    for attachment in attachments {
        content.push(block(attachment)?);
    }
    Ok(content)
}

/// Block der Nachricht für einen Anhang.
pub fn block(attachment: &Attachment) -> Result<Value, AttachError> {
    let name = &attachment.name;
    let io = |err: String| AttachError::Io(name.clone(), err);
    let kind = Kind::of(&attachment.path).ok_or_else(|| AttachError::Unsupported(name.clone()))?;
    let bytes = std::fs::read(&attachment.path).map_err(|e| io(e.to_string()))?;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    Ok(match kind {
        Kind::Pdf => json!({
            "type": "document",
            "source": {"type": "base64", "media_type": "application/pdf", "data": b64(&bytes)},
            "title": name,
        }),
        Kind::Image(mime) => {
            let (mime, bytes) = fit_image(mime, bytes).map_err(io)?;
            json!({"type": "image", "source": {"type": "base64", "media_type": mime, "data": b64(&bytes)}})
        }
        Kind::Text => text_block(&attachment.rel, &String::from_utf8_lossy(&bytes)),
        Kind::Xlsx => text_block(&attachment.rel, &xlsx_to_csv(&bytes).map_err(io)?),
    })
}

/// Text eines Anhangs als Block (abgeschnitten nach [`MAX_TEXT`]).
fn text_block(rel: &str, text: &str) -> Value {
    let mut end = text.len().min(MAX_TEXT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    let cut = match end < text.len() {
        true => format!("\n[… {}]", tr!("truncated")),
        false => String::new(),
    };
    json!({"type": "text", "text": format!("{rel}:\n```\n{}{cut}\n```", &text[..end])})
}

/// Bild für die API: unverändert, solange klein genug, sonst auf [`MAX_IMAGE_SIDE`] verkleinert
/// (JPEG). Gibt MIME-Typ und Bytes zurück.
fn fit_image(mime: &'static str, bytes: Vec<u8>) -> Result<(&'static str, Vec<u8>), String> {
    let img = image::load_from_memory(&bytes).map_err(|e| e.to_string())?;
    let (w, h) = (img.width(), img.height());
    if bytes.len() as u64 <= MAX_IMAGE_BYTES && w.max(h) <= MAX_IMAGE_SIDE {
        return Ok((mime, bytes));
    }
    let img = match w.max(h) > MAX_IMAGE_SIDE {
        true => img.resize(
            MAX_IMAGE_SIDE,
            MAX_IMAGE_SIDE,
            image::imageops::FilterType::Triangle,
        ),
        false => img,
    };
    let mut out = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgb8(img.to_rgb8())
        .write_to(&mut out, image::ImageFormat::Jpeg)
        .map_err(|e| e.to_string())?;
    Ok(("image/jpeg", out.into_inner()))
}

/// Seitenzahl eines PDFs, grob: `/Type /Page`-Objekte (ohne `/Pages`). Seiten in komprimierten
/// Objektströmen zählen nicht mit – dann meldet erst die API ein zu großes Dokument.
fn pdf_pages(bytes: &[u8]) -> usize {
    let mut count = 0;
    let mut i = 0;
    while let Some(pos) = find(&bytes[i..], b"/Type") {
        let mut j = i + pos + 5;
        while j < bytes.len() && matches!(bytes[j], b' ' | b'\r' | b'\n' | b'\t') {
            j += 1;
        }
        if bytes[j..].starts_with(b"/Page") && !bytes[j..].starts_with(b"/Pages") {
            count += 1;
        }
        i = j;
    }
    count
}

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

// ---------------------------------------------------------------- XLSX → CSV

/// Alle Blätter einer XLSX-Datei als CSV (je Blatt „## Blattname“ davor).
pub fn xlsx_to_csv(bytes: &[u8]) -> Result<String, String> {
    let mut zip = zip::ZipArchive::new(Cursor::new(bytes)).map_err(|e| e.to_string())?;
    let mut read = |name: &str| -> Option<String> {
        let mut file = zip.by_name(name).ok()?;
        let mut text = String::new();
        file.read_to_string(&mut text).ok()?;
        Some(text)
    };
    let shared = read("xl/sharedStrings.xml")
        .map(|x| shared_strings(&x))
        .unwrap_or_default();
    let workbook = read("xl/workbook.xml").ok_or("xl/workbook.xml missing")?;
    let rels = read("xl/_rels/workbook.xml.rels")
        .map(|x| relationships(&x))
        .unwrap_or_default();
    let mut out = String::new();
    for (i, (name, rid)) in sheets(&workbook).into_iter().enumerate() {
        let target = rels
            .get(&rid)
            .cloned()
            .unwrap_or_else(|| format!("worksheets/sheet{}.xml", i + 1));
        let path = match target.strip_prefix('/') {
            Some(abs) => abs.to_owned(),
            None => format!("xl/{target}"),
        };
        let Some(xml) = read(&path) else { continue };
        if !out.is_empty() {
            out.push('\n');
        }
        out.push_str(&format!("## {name}\n"));
        for row in sheet_rows(&xml, &shared) {
            out.push_str(
                &row.iter()
                    .map(|c| csv_field(c))
                    .collect::<Vec<_>>()
                    .join(","),
            );
            out.push('\n');
            if out.len() > MAX_TEXT {
                return Ok(out);
            }
        }
    }
    Ok(out)
}

fn csv_field(text: &str) -> String {
    match text.contains([',', '"', '\n', '\r']) {
        true => format!("\"{}\"", text.replace('"', "\"\"")),
        false => text.to_owned(),
    }
}

/// Lokaler Name eines Elements/Attributs (ohne Namensraum-Präfix).
fn local(name: &[u8]) -> &[u8] {
    name.rsplit(|&b| b == b':').next().unwrap_or(name)
}

fn attr(e: &quick_xml::events::BytesStart, key: &[u8]) -> Option<String> {
    (e.attributes().flatten())
        .find(|a| local(a.key.as_ref()) == key)
        .and_then(|a| a.unescape_value().ok().map(|v| v.into_owned()))
}

/// Ruft `f` für jedes Ereignis auf (Fehler im XML beenden das Lesen).
fn each_event(xml: &str, mut f: impl FnMut(quick_xml::events::Event)) {
    let mut reader = quick_xml::Reader::from_str(xml);
    loop {
        match reader.read_event() {
            Ok(quick_xml::events::Event::Eof) | Err(_) => break,
            Ok(event) => f(event),
        }
    }
}

/// Text aus `<t>` (auch in `<r>`-Läufen) je `<si>`.
fn shared_strings(xml: &str) -> Vec<String> {
    use quick_xml::events::Event;
    let mut out = Vec::new();
    let (mut current, mut in_t) = (String::new(), false);
    each_event(xml, |event| match event {
        Event::Start(e) if local(e.name().as_ref()) == b"si" => current.clear(),
        Event::Start(e) if local(e.name().as_ref()) == b"t" => in_t = true,
        Event::End(e) if local(e.name().as_ref()) == b"t" => in_t = false,
        Event::End(e) if local(e.name().as_ref()) == b"si" => {
            out.push(std::mem::take(&mut current))
        }
        Event::Text(t) if in_t => current.push_str(&t.unescape().unwrap_or_default()),
        Event::CData(t) if in_t => current.push_str(&String::from_utf8_lossy(&t)),
        _ => {}
    });
    out
}

/// `Id` → `Target` aus `workbook.xml.rels`.
fn relationships(xml: &str) -> HashMap<String, String> {
    use quick_xml::events::Event;
    let mut out = HashMap::new();
    each_event(xml, |event| {
        if let Event::Empty(e) | Event::Start(e) = event
            && local(e.name().as_ref()) == b"Relationship"
            && let (Some(id), Some(target)) = (attr(&e, b"Id"), attr(&e, b"Target"))
        {
            out.insert(id, target);
        }
    });
    out
}

/// Blätter (Name, Beziehungs-Id) in der Reihenfolge der Arbeitsmappe.
fn sheets(xml: &str) -> Vec<(String, String)> {
    use quick_xml::events::Event;
    let mut out = Vec::new();
    each_event(xml, |event| {
        if let Event::Empty(e) | Event::Start(e) = event
            && local(e.name().as_ref()) == b"sheet"
        {
            out.push((
                attr(&e, b"name").unwrap_or_default(),
                attr(&e, b"id").unwrap_or_default(),
            ));
        }
    });
    out
}

/// Spalte aus einem Zellbezug („C12“ → 2).
fn column(reference: &str) -> Option<usize> {
    let letters: Vec<u8> = reference
        .bytes()
        .take_while(u8::is_ascii_alphabetic)
        .collect();
    if letters.is_empty() {
        return None;
    }
    let n = letters.iter().fold(0usize, |n, &c| {
        n * 26 + (c.to_ascii_uppercase() - b'A' + 1) as usize
    });
    Some(n - 1)
}

/// Zeilen eines Blatts als Zellentexte (Lücken leer, leere Zeilen übersprungen).
fn sheet_rows(xml: &str, shared: &[String]) -> Vec<Vec<String>> {
    use quick_xml::events::Event;
    let mut rows = Vec::new();
    let mut row: Vec<String> = Vec::new();
    let (mut col, mut kind, mut value, mut in_value) =
        (0usize, String::new(), String::new(), false);
    let finish = |row: &mut Vec<String>, col: usize, kind: &str, value: &mut String| {
        let text = match kind {
            "s" => value
                .trim()
                .parse::<usize>()
                .ok()
                .and_then(|i| shared.get(i))
                .cloned()
                .unwrap_or_default(),
            "b" => (if value.trim() == "1" { "TRUE" } else { "FALSE" }).to_owned(),
            _ => value.clone(),
        };
        value.clear();
        if row.len() <= col {
            row.resize(col + 1, String::new());
        }
        row[col] = text;
    };
    each_event(xml, |event| match event {
        Event::Start(e) if local(e.name().as_ref()) == b"row" => row.clear(),
        Event::End(e) if local(e.name().as_ref()) == b"row" => {
            if row.iter().any(|c| !c.trim().is_empty()) {
                rows.push(std::mem::take(&mut row));
            }
        }
        Event::Start(e) | Event::Empty(e) if local(e.name().as_ref()) == b"c" => {
            col = attr(&e, b"r").and_then(|r| column(&r)).unwrap_or(row.len());
            kind = attr(&e, b"t").unwrap_or_default();
            value.clear();
        }
        Event::End(e) if local(e.name().as_ref()) == b"c" => {
            finish(&mut row, col, &kind, &mut value)
        }
        Event::Start(e) if matches!(local(e.name().as_ref()), b"v" | b"t") => in_value = true,
        Event::End(e) if matches!(local(e.name().as_ref()), b"v" | b"t") => in_value = false,
        Event::Text(t) if in_value => value.push_str(&t.unescape().unwrap_or_default()),
        _ => {}
    });
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orsa-attach-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// Anhängen kopiert nach `uploads/<Zeit>-<Name>`; die Nachricht verweist darauf und trägt den
    /// Inhalt als eigenen Block (Text bzw. PDF als `document`).
    #[test]
    fn stage_copies_and_message_references() {
        let dir = temp("stage");
        let cwd = dir.join("cwd");
        std::fs::create_dir_all(&cwd).unwrap();
        let src = dir.join("Harz Werte.csv");
        std::fs::write(&src, "layer,exposure\nnormal,2.5\n").unwrap();

        let a = stage(&cwd, &src, "20261218-120000").unwrap();
        assert_eq!(a.name, "Harz Werte.csv");
        assert_eq!(a.rel, "uploads/20261218-120000-Harz_Werte.csv");
        assert_eq!(
            std::fs::read_to_string(&a.path).unwrap(),
            "layer,exposure\nnormal,2.5\n"
        );
        // gleicher Name in derselben Sekunde: eigene Kopie
        let b = stage(&cwd, &src, "20261218-120000").unwrap();
        assert_eq!(b.rel, "uploads/20261218-120000-Harz_Werte-2.csv");

        let content = message_content("Bitte speichern", std::slice::from_ref(&a)).unwrap();
        let text = content[0]["text"].as_str().unwrap();
        assert_eq!(
            text,
            format!(
                "[{} uploads/20261218-120000-Harz_Werte.csv]\n\nBitte speichern",
                tr!("File attached:")
            )
        );
        assert!(
            content[1]["text"].as_str().unwrap().contains("normal,2.5"),
            "{content:?}"
        );

        // PDF als document-Block (base64)
        let pdf = dir.join("tds.pdf");
        std::fs::write(
            &pdf,
            b"%PDF-1.4\n1 0 obj << /Type /Page >> endobj\n2 0 obj << /Type /Pages >> endobj\n%%EOF",
        )
        .unwrap();
        let p = stage(&cwd, &pdf, "20261218-120001").unwrap();
        let content = message_content("", std::slice::from_ref(&p)).unwrap();
        assert_eq!(
            content[0]["text"],
            format!(
                "[{} uploads/20261218-120001-tds.pdf]",
                tr!("File attached:")
            )
        );
        assert_eq!(content[1]["type"], "document");
        assert_eq!(content[1]["source"]["media_type"], "application/pdf");

        discard(&p);
        assert!(!p.path.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Über 20 MB, unbekannte Typen und PDFs mit zu vielen Seiten: freundliche Meldung, keine Kopie.
    #[test]
    fn size_limit_and_unsupported() {
        let dir = temp("limit");
        let cwd = dir.join("cwd");
        std::fs::create_dir_all(&cwd).unwrap();
        let big = dir.join("big.pdf");
        let f = std::fs::File::create(&big).unwrap();
        f.set_len(MAX_BYTES + 1).unwrap();
        let err = stage(&cwd, &big, "x").unwrap_err();
        assert_eq!(err, AttachError::TooLarge("big.pdf".into(), MAX_BYTES + 1));
        assert!(
            err.message().contains("big.pdf") && err.message().contains("20"),
            "{}",
            err.message()
        );
        assert!(!cwd.join(UPLOADS).exists(), "nichts kopiert");

        let stl = dir.join("model.stl");
        std::fs::write(&stl, "solid").unwrap();
        assert_eq!(
            stage(&cwd, &stl, "x").unwrap_err(),
            AttachError::Unsupported("model.stl".into())
        );

        let many = dir.join("many.pdf");
        std::fs::write(&many, "<< /Type /Page >>\n".repeat(MAX_PDF_PAGES + 1)).unwrap();
        assert_eq!(
            stage(&cwd, &many, "x").unwrap_err(),
            AttachError::TooManyPages("many.pdf".into(), MAX_PDF_PAGES + 1)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    /// XLSX: geteilte und eingebettete Zeichenketten, Zahlen, Lücken; Blattnamen aus der Mappe.
    #[test]
    fn xlsx_becomes_csv() {
        use std::io::Write;
        let mut buf = Cursor::new(Vec::new());
        {
            let mut zip = zip::ZipWriter::new(&mut buf);
            let opts = zip::write::SimpleFileOptions::default();
            let mut put = |name: &str, body: &str| {
                zip.start_file(name, opts).unwrap();
                zip.write_all(body.as_bytes()).unwrap();
            };
            put(
                "xl/workbook.xml",
                r#"<workbook xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheets><sheet name="Resins" sheetId="1" r:id="rId1"/></sheets></workbook>"#,
            );
            put(
                "xl/_rels/workbook.xml.rels",
                r#"<Relationships><Relationship Id="rId1" Target="worksheets/sheet1.xml"/></Relationships>"#,
            );
            put(
                "xl/sharedStrings.xml",
                r#"<sst><si><t>Name</t></si><si><t>Exposure</t></si><si><r><t>Water</t></r><r><t> Wash, grey</t></r></si></sst>"#,
            );
            put(
                "xl/worksheets/sheet1.xml",
                r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c></row><row r="2"><c r="A2" t="s"><v>2</v></c><c r="C2"><v>2.5</v></c></row><row r="3"><c r="A3" t="inlineStr"><is><t>A &amp; B</t></is></c></row></sheetData></worksheet>"#,
            );
            zip.finish().unwrap();
        }
        let csv = xlsx_to_csv(buf.get_ref()).unwrap();
        assert_eq!(
            csv,
            "## Resins\nName,Exposure\n\"Water Wash, grey\",,2.5\nA & B\n"
        );
    }
}
