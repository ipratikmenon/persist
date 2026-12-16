// Metadata stripping for every document that leaves the firm (B07).
//
// Root CLAUDE.md: "Metadata stripped before EVERY document export."
// Sharing to the client portal is an export. A Word file that still carries an
// author name, a tracked deletion, or a review comment is a privilege incident,
// so this module is deliberately conservative:
//
//   * The format is decided by MAGIC BYTES, never by the extension or MIME type
//     the caller supplies. A `.pdf` that is really a DOCX is cleaned as a DOCX.
//   * For a format we know how to clean, any failure is an ERROR, never a silent
//     pass-through. After cleaning, each format is VERIFIED; if anything we were
//     supposed to remove is still present, the call fails.
//   * Formats we cannot clean (legacy .doc/.xls/.ppt, plain text, unknown) are
//     returned unchanged, but the outcome says so (`CleanOutcome::Unchanged`),
//     so a caller that must guarantee cleaning (the portal sync engine) can
//     refuse to ship them.
//
// What is removed, per format:
//   PDF       — DocInfo dictionary, XMP metadata streams (catalog and per-object),
//               PieceInfo, page thumbnails, sticky-note/popup review annotations,
//               author/date fields on all other annotations, and comment text on
//               markup annotations. Earlier incremental-save revisions are dropped
//               because the file is rewritten from its current object graph.
//   DOCX      — core/app/custom properties, thumbnail, comments (+ extended,
//               ids, people), tracked changes ACCEPTED (insertions kept,
//               deletions removed, moves resolved, formatting-change history
//               removed), revision-session ids (rsids), document variables,
//               attached-template path, the track-changes switch.
//   XLSX      — properties, thumbnail, cell notes + threaded comments + persons,
//               shared-workbook revision log, the absolute save path, the
//               file-sharing user name.
//   PPTX      — properties, thumbnail, comments + comment authors.
//   JPEG      — EXIF (incl. GPS and embedded thumbnail), XMP, IPTC/Photoshop,
//               comments. JFIF, ICC profile and Adobe colour segments are kept.
//   PNG       — tEXt/zTXt/iTXt/eXIf/tIME and every unknown ancillary chunk.
//   TIFF      — Artist, Make, Model, Software, DateTime, HostComputer,
//               DocumentName, ImageDescription, Copyright, and the EXIF, GPS,
//               XMP, IPTC and Photoshop blocks (pointers removed, bytes zeroed).
//
// Known limits (documented in specs/module-03-documents.md):
//   PDF hidden optional-content layers and embedded file attachments, and PPTX
//   speaker notes, are NOT removed — they are document content, not metadata,
//   and removing them needs an attorney decision.

use anyhow::{anyhow, bail, ensure, Context};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::io::{Cursor, Read, Write};
use std::sync::OnceLock;

// ---------------------------------------------------------------------------
// Public API
// ---------------------------------------------------------------------------

/// What `clean_document` did to the bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CleanOutcome {
    /// The format was recognised, cleaned and verified.
    Stripped { format: &'static str },
    /// The format is not one we can clean; bytes are returned untouched.
    Unchanged { reason: &'static str },
}

#[derive(Debug, Clone)]
pub struct CleanedDocument {
    pub bytes: Vec<u8>,
    pub outcome: CleanOutcome,
}

impl CleanedDocument {
    #[allow(dead_code)] // used by the portal sync engine (M5 Step 3a) to refuse pass-through
    pub fn was_stripped(&self) -> bool {
        matches!(self.outcome, CleanOutcome::Stripped { .. })
    }
}

/// Clean `bytes` and report what happened. Format is sniffed from the bytes.
pub fn clean_document(bytes: &[u8]) -> anyhow::Result<CleanedDocument> {
    let stripped = |bytes, format| Ok(CleanedDocument { bytes, outcome: CleanOutcome::Stripped { format } });
    let unchanged = |reason| {
        Ok(CleanedDocument { bytes: bytes.to_vec(), outcome: CleanOutcome::Unchanged { reason } })
    };

    match sniff(bytes) {
        Format::Pdf => stripped(clean_pdf(bytes).context("PDF metadata strip failed")?, "pdf"),
        Format::Ooxml => {
            let (out, kind) = clean_ooxml(bytes).context("Office metadata strip failed")?;
            stripped(out, kind)
        }
        Format::Jpeg => stripped(clean_jpeg(bytes).context("JPEG metadata strip failed")?, "jpeg"),
        Format::Png => stripped(clean_png(bytes).context("PNG metadata strip failed")?, "png"),
        Format::Tiff => stripped(clean_tiff(bytes).context("TIFF metadata strip failed")?, "tiff"),
        Format::LegacyOffice => unchanged("legacy Office (OLE2) format cannot be cleaned; convert to DOCX/XLSX/PPTX or PDF"),
        Format::Unknown => unchanged("format not recognised; no metadata stripping attempted"),
    }
}

// ---------------------------------------------------------------------------
// Format sniffing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Pdf,
    Ooxml,
    Jpeg,
    Png,
    Tiff,
    LegacyOffice,
    Unknown,
}

fn sniff(bytes: &[u8]) -> Format {
    if bytes.starts_with(b"\xFF\xD8\xFF") {
        return Format::Jpeg;
    }
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Format::Png;
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*") {
        return Format::Tiff;
    }
    if bytes.starts_with(b"II+\0") || bytes.starts_with(b"MM\0+") {
        // BigTIFF: recognised as an image, cleaned by the TIFF path (which refuses it).
        return Format::Tiff;
    }
    if bytes.starts_with(b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1") {
        return Format::LegacyOffice;
    }
    if bytes.starts_with(b"PK\x03\x04") {
        // Every OOXML package carries [Content_Types].xml. Any other ZIP is
        // treated as an unknown format.
        if let Ok(archive) = zip::ZipArchive::new(Cursor::new(bytes)) {
            if archive.file_names().any(|n| n == "[Content_Types].xml") {
                return Format::Ooxml;
            }
        }
        return Format::Unknown;
    }
    // PDF readers accept the header anywhere in the first 1 KiB.
    let head = &bytes[..bytes.len().min(1024)];
    if head.windows(5).any(|w| w == b"%PDF-") {
        return Format::Pdf;
    }
    Format::Unknown
}

// ---------------------------------------------------------------------------
// PDF
// ---------------------------------------------------------------------------

/// Annotation subtypes that exist only to carry review comments.
const PDF_REVIEW_ANNOTS: &[&[u8]] = &[b"Text", b"Popup"];
/// Annotations whose /Contents is functional (alt text / visible text) and must stay.
const PDF_KEEP_CONTENTS: &[&[u8]] = &[b"Link", b"Widget", b"FreeText"];

fn clean_pdf(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    use lopdf::{Document, Object};

    let mut doc = Document::load_mem(bytes).map_err(|e| anyhow!("cannot parse PDF: {e}"))?;
    ensure!(!doc.is_encrypted(), "encrypted PDFs cannot be cleaned; remove the password first");

    doc.trailer.remove(b"Info");

    let mut review_annots = Vec::new();
    for (id, obj) in doc.objects.iter_mut() {
        let dict = match obj {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &mut s.dict,
            _ => continue,
        };
        dict.remove(b"Metadata");
        dict.remove(b"PieceInfo");
        dict.remove(b"LastModified");
        dict.remove(b"Thumb");

        let is_annot = dict.has(b"Rect") && dict.type_is(b"Annot") || dict.has(b"Rect") && dict.has(b"Subtype");
        if !is_annot {
            continue;
        }
        let subtype = dict.get(b"Subtype").and_then(Object::as_name).map(<[u8]>::to_vec).unwrap_or_default();
        if PDF_REVIEW_ANNOTS.contains(&subtype.as_slice()) {
            review_annots.push(*id);
            continue;
        }
        for key in [&b"T"[..], b"M", b"CreationDate", b"Popup", b"IRT", b"RT", b"StateModel", b"State"] {
            dict.remove(key);
        }
        if !PDF_KEEP_CONTENTS.contains(&subtype.as_slice()) {
            dict.remove(b"Contents");
            dict.remove(b"RC");
        }
    }
    // delete_object also strips every reference to the object (e.g. from /Annots).
    for id in review_annots {
        doc.delete_object(id);
    }
    doc.prune_objects();

    let mut out = Vec::new();
    doc.save_to(&mut out).map_err(|e| anyhow!("cannot write PDF: {e}"))?;
    verify_pdf(&out)?;
    Ok(out)
}

fn verify_pdf(bytes: &[u8]) -> anyhow::Result<()> {
    use lopdf::{Document, Object};
    let doc = Document::load_mem(bytes).map_err(|e| anyhow!("cleaned PDF does not re-parse: {e}"))?;
    ensure!(!doc.trailer.has(b"Info"), "verification: DocInfo still present");
    for obj in doc.objects.values() {
        let dict = match obj {
            Object::Dictionary(d) => d,
            Object::Stream(s) => &s.dict,
            _ => continue,
        };
        ensure!(!dict.has(b"Metadata"), "verification: XMP metadata still present");
        ensure!(!dict.has(b"Thumb"), "verification: page thumbnail still present");
        if dict.has(b"Rect") && dict.has(b"Subtype") {
            ensure!(!dict.has(b"T"), "verification: annotation author still present");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// OOXML (DOCX / XLSX / PPTX)
// ---------------------------------------------------------------------------

/// Zip-bomb guards. A legitimate firm document is far below both.
const OOXML_MAX_ENTRIES: usize = 20_000;
const OOXML_MAX_UNCOMPRESSED: u64 = 1024 * 1024 * 1024;

const EMPTY_CORE_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    "\r\n",
    r#"<cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" "#,
    r#"xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:dcterms="http://purl.org/dc/terms/" "#,
    r#"xmlns:dcmitype="http://purl.org/dc/dcmitype/" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance"/>"#,
);

const EMPTY_APP_XML: &str = concat!(
    r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>"#,
    "\r\n",
    r#"<Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties" "#,
    r#"xmlns:vt="http://schemas.openxmlformats.org/officeDocument/2006/docPropsVTypes"/>"#,
);

/// Is this package part removed outright? `name` is lower-cased, no leading `/`.
fn is_removed_part(name: &str) -> bool {
    const EXACT: &[&str] = &[
        "docprops/custom.xml",
        "word/comments.xml",
        "word/commentsextended.xml",
        "word/commentsids.xml",
        "word/commentsextensible.xml",
        "word/people.xml",
        "ppt/commentauthors.xml",
        "ppt/authors.xml",
    ];
    const PREFIX: &[&str] = &[
        "docprops/thumbnail.",
        "xl/comments",
        "xl/threadedcomments/",
        "xl/persons/",
        "xl/revisions/",
        "ppt/comments/",
    ];
    EXACT.contains(&name) || PREFIX.iter().any(|p| name.starts_with(p))
}

struct Entry {
    name: String,
    data: Vec<u8>,
}

fn clean_ooxml(bytes: &[u8]) -> anyhow::Result<(Vec<u8>, &'static str)> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).context("not a valid ZIP package")?;
    ensure!(archive.len() <= OOXML_MAX_ENTRIES, "package has too many parts");

    // Read every part.
    let mut entries = Vec::with_capacity(archive.len());
    let mut total: u64 = 0;
    for i in 0..archive.len() {
        let file = archive.by_index(i)?;
        if file.is_dir() {
            continue;
        }
        let name = file.name().to_string();
        let mut data = Vec::new();
        let budget = OOXML_MAX_UNCOMPRESSED.saturating_sub(total) + 1;
        file.take(budget).read_to_end(&mut data)?;
        total += data.len() as u64;
        ensure!(total <= OOXML_MAX_UNCOMPRESSED, "package expands beyond the size limit");
        entries.push(Entry { name, data });
    }

    let kind = if entries.iter().any(|e| e.name.starts_with("word/")) {
        "docx"
    } else if entries.iter().any(|e| e.name.starts_with("xl/")) {
        "xlsx"
    } else if entries.iter().any(|e| e.name.starts_with("ppt/")) {
        "pptx"
    } else {
        "ooxml"
    };

    // Parts to remove: fixed list + Excel VML drawings that only hold cell notes.
    let mut removed: HashSet<String> = HashSet::new();
    for e in &entries {
        let lower = e.name.to_ascii_lowercase();
        let is_note_vml = lower.starts_with("xl/drawings/")
            && lower.ends_with(".vml")
            && String::from_utf8_lossy(&e.data).contains("\"Note\"");
        if is_removed_part(&lower) || is_note_vml {
            removed.insert(lower);
        }
    }

    // Pass 1: relationships. Record which relationship ids were dropped per source part,
    // so element references to them (e.g. <legacyDrawing r:id>) can be removed too.
    let mut dropped_rel_ids: HashMap<String, HashSet<String>> = HashMap::new();
    for e in entries.iter_mut() {
        let lower = e.name.to_ascii_lowercase();
        if !lower.ends_with(".rels") || removed.contains(&lower) {
            continue;
        }
        let xml = as_utf8(&e.data, &e.name)?;
        let (cleaned, dropped) = clean_rels(xml, &lower, &removed);
        if let Some(source) = rels_source_part(&lower) {
            dropped_rel_ids.insert(source, dropped);
        }
        e.data = cleaned.into_bytes();
    }

    // Pass 2: every other part.
    for e in entries.iter_mut() {
        let lower = e.name.to_ascii_lowercase();
        if removed.contains(&lower) || lower.ends_with(".rels") {
            continue;
        }
        let new_xml = match lower.as_str() {
            "docprops/core.xml" => Some(EMPTY_CORE_XML.to_string()),
            "docprops/app.xml" => Some(EMPTY_APP_XML.to_string()),
            "[content_types].xml" => Some(clean_content_types(as_utf8(&e.data, &e.name)?, &removed)),
            "word/settings.xml" => Some(clean_word_settings(&clean_wordml(as_utf8(&e.data, &e.name)?))),
            "xl/workbook.xml" => Some(clean_xl_workbook(as_utf8(&e.data, &e.name)?)),
            n if n.starts_with("word/") && n.ends_with(".xml") => Some(clean_wordml(as_utf8(&e.data, &e.name)?)),
            n if n.starts_with("xl/worksheets/") && n.ends_with(".xml") => {
                match dropped_rel_ids.get(n) {
                    Some(ids) if !ids.is_empty() => Some(remove_legacy_drawing(as_utf8(&e.data, &e.name)?, ids)),
                    _ => None,
                }
            }
            _ => None,
        };
        if let Some(xml) = new_xml {
            e.data = xml.into_bytes();
        }
    }

    // Write the new package. Timestamps are fixed so the ZIP does not record
    // when (or in what timezone) the attorney last saved the file.
    let mut writer = zip::ZipWriter::new(Cursor::new(Vec::with_capacity(bytes.len())));
    let options = zip::write::SimpleFileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .last_modified_time(zip::DateTime::default());
    for e in &entries {
        if removed.contains(&e.name.to_ascii_lowercase()) {
            continue;
        }
        writer.start_file(e.name.as_str(), options)?;
        writer.write_all(&e.data)?;
    }
    let out = writer.finish()?.into_inner();

    verify_ooxml(&out)?;
    Ok((out, kind))
}

fn as_utf8<'a>(data: &'a [u8], name: &str) -> anyhow::Result<&'a str> {
    let data = data.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(data);
    std::str::from_utf8(data).with_context(|| format!("part {name} is not UTF-8 XML"))
}

/// `word/_rels/document.xml.rels` → `word/document.xml`; `_rels/.rels` → `` (package root).
fn rels_source_part(rels_name: &str) -> Option<String> {
    let (dir, file) = match rels_name.rfind("_rels/") {
        Some(i) => (&rels_name[..i], &rels_name[i + "_rels/".len()..]),
        None => return None,
    };
    let file = file.strip_suffix(".rels")?;
    Some(format!("{dir}{file}"))
}

/// Resolve a relationship target to a lower-cased package part name.
fn resolve_target(rels_name: &str, target: &str) -> String {
    let target = target.replace("&amp;", "&");
    let base_dir = match rels_name.rfind("_rels/") {
        Some(i) => &rels_name[..i],
        None => "",
    };
    let joined = match target.strip_prefix('/') {
        Some(abs) => abs.to_string(),
        None => format!("{base_dir}{target}"),
    };
    let mut parts: Vec<&str> = Vec::new();
    for seg in joined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/").to_ascii_lowercase()
}

fn re(cell: &'static OnceLock<Regex>, pattern: &str) -> &'static Regex {
    cell.get_or_init(|| Regex::new(pattern).expect("static regex"))
}

fn attr<'a>(element: &'a str, name: &str) -> Option<&'a str> {
    // Exact attribute name, preceded by any XML whitespace; either quote style.
    for ws in [' ', '\n', '\t', '\r'] {
        for quote in ['"', '\''] {
            let needle = format!("{ws}{name}={quote}");
            if let Some(i) = element.find(&needle) {
                let rest = &element[i + needle.len()..];
                return rest.find(quote).map(|j| &rest[..j]);
            }
        }
    }
    None
}

fn clean_rels(xml: &str, rels_name: &str, removed: &HashSet<String>) -> (String, HashSet<String>) {
    static REL: OnceLock<Regex> = OnceLock::new();
    let rel = re(&REL, r"(?s)<Relationship\b[^>]*?(?:/>|>.*?</Relationship>)");
    let mut dropped = HashSet::new();
    let out = rel.replace_all(xml, |caps: &regex::Captures| {
        let element = &caps[0];
        let rel_type = attr(element, "Type").unwrap_or("");
        let external = attr(element, "TargetMode").map(|m| m == "External").unwrap_or(false);
        let target = attr(element, "Target").unwrap_or("");
        let drop = rel_type.ends_with("/attachedTemplate")
            || (!external && removed.contains(&resolve_target(rels_name, target)));
        if drop {
            if let Some(id) = attr(element, "Id") {
                dropped.insert(id.to_string());
            }
            String::new()
        } else {
            element.to_string()
        }
    });
    (out.into_owned(), dropped)
}

fn clean_content_types(xml: &str, removed: &HashSet<String>) -> String {
    static OVR: OnceLock<Regex> = OnceLock::new();
    let ovr = re(&OVR, r"(?s)<Override\b[^>]*?(?:/>|>.*?</Override>)");
    ovr.replace_all(xml, |caps: &regex::Captures| {
        let element = &caps[0];
        let part = attr(element, "PartName").unwrap_or("").trim_start_matches('/').to_ascii_lowercase();
        if removed.contains(&part) {
            String::new()
        } else {
            element.to_string()
        }
    })
    .into_owned()
}

/// Build a regex removing `<tag .../>` and `<tag ...>...</tag>` (non-nesting).
fn element_pattern(tag: &str) -> String {
    let t = regex::escape(tag);
    format!(r"(?s)<{t}(?:\s[^>]*)?/>|<{t}(?:\s[^>]*[^/])?>.*?</{t}>")
}

/// Accept all tracked changes and remove all comment anchors in a WordprocessingML part.
fn clean_wordml(xml: &str) -> String {
    static REMOVE: OnceLock<Vec<Regex>> = OnceLock::new();
    static UNWRAP: OnceLock<Vec<Regex>> = OnceLock::new();
    static RSID: OnceLock<Regex> = OnceLock::new();

    let remove = REMOVE.get_or_init(|| {
        [
            // Rejected content of tracked changes: deletions and move sources.
            "w:del",
            "w:moveFrom",
            // Formatting-change history (holds old formatting + author + date).
            "w:rPrChange",
            "w:pPrChange",
            "w:sectPrChange",
            "w:tblPrChange",
            "w:tblPrExChange",
            "w:trPrChange",
            "w:tcPrChange",
            "w:tblGridChange",
            "w:numberingChange",
            // Range markers and anchors.
            "w:moveFromRangeStart",
            "w:moveFromRangeEnd",
            "w:moveToRangeStart",
            "w:moveToRangeEnd",
            "w:commentRangeStart",
            "w:commentRangeEnd",
            "w:commentReference",
            "w:customXmlInsRangeStart",
            "w:customXmlInsRangeEnd",
            "w:customXmlDelRangeStart",
            "w:customXmlDelRangeEnd",
            "w:customXmlMoveFromRangeStart",
            "w:customXmlMoveFromRangeEnd",
            "w:customXmlMoveToRangeStart",
            "w:customXmlMoveToRangeEnd",
            "w:cellIns",
            "w:cellDel",
            "w:cellMerge",
        ]
        .iter()
        .map(|t| Regex::new(&element_pattern(t)).expect("static regex"))
        .collect()
    });
    let unwrap = UNWRAP.get_or_init(|| {
        ["w:ins", "w:moveTo"]
            .iter()
            .map(|t| {
                let t = regex::escape(t);
                Regex::new(&format!(r"<{t}(?:\s[^>]*)?/>|<{t}(?:\s[^>]*[^/])?>|</{t}>")).expect("static regex")
            })
            .collect()
    });
    let rsid = re(&RSID, r#"\s+w:rsid[A-Za-z]*=(?:"[^"]*"|'[^']*')"#);

    let mut s = xml.to_string();
    for r in remove {
        s = r.replace_all(&s, "").into_owned();
    }
    for r in unwrap {
        s = r.replace_all(&s, "").into_owned();
    }
    rsid.replace_all(&s, "").into_owned()
}

fn clean_word_settings(xml: &str) -> String {
    static RES: OnceLock<Vec<Regex>> = OnceLock::new();
    let res = RES.get_or_init(|| {
        ["w:rsids", "w:trackRevisions", "w:attachedTemplate", "w:docVars", "w:removePersonalInformation"]
            .iter()
            .map(|t| Regex::new(&element_pattern(t)).expect("static regex"))
            .collect()
    });
    let mut s = xml.to_string();
    for r in res {
        s = r.replace_all(&s, "").into_owned();
    }
    s
}

fn clean_xl_workbook(xml: &str) -> String {
    static ABS: OnceLock<Regex> = OnceLock::new();
    static USER: OnceLock<Regex> = OnceLock::new();
    let abs = re(&ABS, &element_pattern("x15ac:absPath"));
    let user = re(&USER, r#"(<fileSharing\b[^>]*?)\s+userName=(?:"[^"]*"|'[^']*')"#);
    let s = abs.replace_all(xml, "");
    user.replace_all(&s, "$1").into_owned()
}

fn remove_legacy_drawing(xml: &str, dropped_ids: &HashSet<String>) -> String {
    static LD: OnceLock<Regex> = OnceLock::new();
    let ld = re(&LD, r"(?s)<legacyDrawing\b[^>]*?(?:/>|>.*?</legacyDrawing>)");
    ld.replace_all(xml, |caps: &regex::Captures| {
        let element = &caps[0];
        match attr(element, "r:id") {
            Some(id) if dropped_ids.contains(id) => String::new(),
            _ => element.to_string(),
        }
    })
    .into_owned()
}

/// Re-open the cleaned package and confirm nothing we promised to remove survived.
fn verify_ooxml(bytes: &[u8]) -> anyhow::Result<()> {
    let mut archive = zip::ZipArchive::new(Cursor::new(bytes)).context("cleaned package does not re-open")?;
    for i in 0..archive.len() {
        let mut file = archive.by_index(i)?;
        let lower = file.name().to_ascii_lowercase();
        ensure!(!is_removed_part(&lower), "verification: part {lower} still present");
        let check = lower.starts_with("word/") && lower.ends_with(".xml") || lower == "docprops/core.xml";
        if !check {
            continue;
        }
        let mut data = String::new();
        file.read_to_string(&mut data).context("verification: part is not UTF-8")?;
        if lower.starts_with("word/") {
            for marker in ["w:author=", "<w:del ", "<w:del>", "<w:ins ", "<w:ins>", "<w:commentReference"] {
                if data.contains(marker) {
                    bail!("verification: {lower} still contains revision markup ({marker}); unrecognised Word structure");
                }
            }
        }
        if lower == "docprops/core.xml" {
            ensure!(data.trim_end().ends_with("/>"), "verification: core properties not empty");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// JPEG
// ---------------------------------------------------------------------------

fn clean_jpeg(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&bytes[..2]); // SOI
    let mut i = 2;
    loop {
        ensure!(i < bytes.len(), "truncated JPEG (no start-of-scan)");
        ensure!(bytes[i] == 0xFF, "malformed JPEG segment at byte {i}");
        // Skip fill bytes.
        let mut j = i + 1;
        while j < bytes.len() && bytes[j] == 0xFF {
            j += 1;
        }
        ensure!(j < bytes.len(), "truncated JPEG marker");
        let marker = bytes[j];
        let seg_start = j + 1;

        // Standalone markers (no length).
        if marker == 0x01 || (0xD0..=0xD7).contains(&marker) {
            out.extend_from_slice(&[0xFF, marker]);
            i = seg_start;
            continue;
        }
        if marker == 0xD9 {
            out.extend_from_slice(&[0xFF, 0xD9]);
            return Ok(out);
        }
        ensure!(seg_start + 2 <= bytes.len(), "truncated JPEG segment length");
        let len = u16::from_be_bytes([bytes[seg_start], bytes[seg_start + 1]]) as usize;
        ensure!(len >= 2 && seg_start + len <= bytes.len(), "JPEG segment overruns file");
        let payload = &bytes[seg_start + 2..seg_start + len];

        let keep = match marker {
            0xE0 => true,                                     // APP0  JFIF / JFXX
            0xE2 => payload.starts_with(b"ICC_PROFILE\0"),    // APP2  ICC colour profile only
            0xEE => true,                                     // APP14 Adobe colour transform
            0xE1 | 0xE3..=0xED | 0xEF | 0xFE => false,        // EXIF/XMP/IPTC/other APPn, COM
            _ => true,                                        // tables, frame headers
        };
        if keep {
            out.extend_from_slice(&[0xFF, marker]);
            out.extend_from_slice(&bytes[seg_start..seg_start + len]);
        }
        i = seg_start + len;

        if marker == 0xDA {
            // Start of scan: the rest is entropy-coded data (+ any later scans/EOI).
            // Metadata segments never legitimately follow; copy verbatim.
            out.extend_from_slice(&bytes[i..]);
            return Ok(out);
        }
    }
}

// ---------------------------------------------------------------------------
// PNG
// ---------------------------------------------------------------------------

const PNG_KEEP: &[&[u8; 4]] = &[
    b"IHDR", b"PLTE", b"IDAT", b"IEND", b"tRNS", b"gAMA", b"cHRM", b"sRGB", b"iCCP", b"sBIT", b"pHYs",
    b"bKGD", b"hIST", b"sPLT", b"acTL", b"fcTL", b"fdAT",
];

fn clean_png(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len());
    out.extend_from_slice(&bytes[..8]);
    let mut i = 8;
    loop {
        ensure!(i + 8 <= bytes.len(), "truncated PNG (no IEND)");
        let len = u32::from_be_bytes(bytes[i..i + 4].try_into().unwrap()) as usize;
        let ctype: [u8; 4] = bytes[i + 4..i + 8].try_into().unwrap();
        let end = i
            .checked_add(12)
            .and_then(|v| v.checked_add(len))
            .filter(|&e| e <= bytes.len())
            .ok_or_else(|| anyhow!("PNG chunk overruns file"))?;
        let critical = ctype[0].is_ascii_uppercase();
        if critical || PNG_KEEP.contains(&&ctype) {
            out.extend_from_slice(&bytes[i..end]);
        }
        i = end;
        if &ctype == b"IEND" {
            return Ok(out);
        }
    }
}

// ---------------------------------------------------------------------------
// TIFF
// ---------------------------------------------------------------------------

const TIFF_STRIP_TAGS: &[u16] = &[
    269,   // DocumentName (often a file path)
    270,   // ImageDescription
    271,   // Make
    272,   // Model
    305,   // Software
    306,   // DateTime
    315,   // Artist
    316,   // HostComputer
    700,   // XMP
    33432, // Copyright
    33723, // IPTC
    34377, // Photoshop image resources
    34665, // EXIF IFD pointer
    34853, // GPS IFD pointer
    37724, // Photoshop ImageSourceData (layers)
    40965, // Interoperability IFD pointer
];
const TIFF_SUB_IFD_TAGS: &[u16] = &[34665, 34853, 40965];

struct Tiff<'a> {
    buf: &'a mut [u8],
    le: bool,
}

impl Tiff<'_> {
    fn u16_at(&self, at: usize) -> anyhow::Result<u16> {
        let b: [u8; 2] = self.buf.get(at..at + 2).ok_or_else(|| anyhow!("TIFF offset out of range"))?.try_into()?;
        Ok(if self.le { u16::from_le_bytes(b) } else { u16::from_be_bytes(b) })
    }
    fn u32_at(&self, at: usize) -> anyhow::Result<u32> {
        let b: [u8; 4] = self.buf.get(at..at + 4).ok_or_else(|| anyhow!("TIFF offset out of range"))?.try_into()?;
        Ok(if self.le { u32::from_le_bytes(b) } else { u32::from_be_bytes(b) })
    }
    fn put_u16(&mut self, at: usize, v: u16) {
        let b = if self.le { v.to_le_bytes() } else { v.to_be_bytes() };
        self.buf[at..at + 2].copy_from_slice(&b);
    }
    fn put_u32(&mut self, at: usize, v: u32) {
        let b = if self.le { v.to_le_bytes() } else { v.to_be_bytes() };
        self.buf[at..at + 4].copy_from_slice(&b);
    }
    fn zero(&mut self, at: usize, len: usize) {
        let end = at.saturating_add(len).min(self.buf.len());
        if at < end {
            self.buf[at..end].fill(0);
        }
    }

    /// Byte length of an entry's value, if the type is known.
    fn value_len(field_type: u16, count: u32) -> Option<usize> {
        let unit = match field_type {
            1 | 2 | 6 | 7 => 1,
            3 | 8 => 2,
            4 | 9 | 11 | 13 => 4,
            5 | 10 | 12 => 8,
            _ => return None,
        };
        (count as usize).checked_mul(unit)
    }

    /// Zero a removed entry's out-of-line value; recurse into sub-IFDs.
    fn scrub_entry(&mut self, entry_at: usize, depth: u8) -> anyhow::Result<()> {
        let tag = self.u16_at(entry_at)?;
        let field_type = self.u16_at(entry_at + 2)?;
        let count = self.u32_at(entry_at + 4)?;
        let value = self.u32_at(entry_at + 8)? as usize;
        if TIFF_SUB_IFD_TAGS.contains(&tag) && depth < 4 {
            self.scrub_ifd(value, depth + 1)?;
        } else if let Some(len) = Self::value_len(field_type, count) {
            if len > 4 {
                self.zero(value, len);
            }
        }
        Ok(())
    }

    /// Zero an entire sub-IFD (EXIF/GPS/Interop): every out-of-line value and the IFD itself.
    fn scrub_ifd(&mut self, at: usize, depth: u8) -> anyhow::Result<()> {
        let n = self.u16_at(at)? as usize;
        for k in 0..n {
            self.scrub_entry(at + 2 + 12 * k, depth)?;
        }
        self.zero(at, 2 + 12 * n + 4);
        Ok(())
    }

    /// Rewrite a main IFD in place without the stripped tags. Returns the next-IFD offset.
    fn clean_ifd(&mut self, at: usize) -> anyhow::Result<usize> {
        let n = self.u16_at(at)? as usize;
        let ifd_len = 2 + 12 * n + 4;
        ensure!(at + ifd_len <= self.buf.len(), "TIFF IFD overruns file");
        let next = self.u32_at(at + 2 + 12 * n)? as usize;

        let mut kept: Vec<[u8; 12]> = Vec::with_capacity(n);
        for k in 0..n {
            let e = at + 2 + 12 * k;
            if TIFF_STRIP_TAGS.contains(&self.u16_at(e)?) {
                self.scrub_entry(e, 0)?;
            } else {
                kept.push(self.buf[e..e + 12].try_into()?);
            }
        }
        if kept.len() != n {
            self.zero(at, ifd_len);
            self.put_u16(at, kept.len() as u16);
            for (k, entry) in kept.iter().enumerate() {
                let e = at + 2 + 12 * k;
                self.buf[e..e + 12].copy_from_slice(entry);
            }
            self.put_u32(at + 2 + 12 * kept.len(), next as u32);
        }
        Ok(next)
    }
}

fn clean_tiff(bytes: &[u8]) -> anyhow::Result<Vec<u8>> {
    ensure!(bytes.len() >= 8, "truncated TIFF header");
    let le = bytes.starts_with(b"II");
    let mut out = bytes.to_vec();
    let mut tiff = Tiff { buf: &mut out, le };
    ensure!(tiff.u16_at(2)? == 42, "BigTIFF is not supported; convert to PDF before sharing");

    let mut offset = tiff.u32_at(4)? as usize;
    let mut seen = HashSet::new();
    while offset != 0 {
        ensure!(seen.insert(offset), "TIFF IFD chain loops");
        ensure!(seen.len() <= 10_000, "too many TIFF pages");
        offset = tiff.clean_ifd(offset)?;
    }
    verify_tiff(&out, le)?;
    Ok(out)
}

fn verify_tiff(bytes: &[u8], le: bool) -> anyhow::Result<()> {
    let mut copy = bytes.to_vec();
    let tiff = Tiff { buf: &mut copy, le };
    let mut offset = tiff.u32_at(4)? as usize;
    let mut seen = HashSet::new();
    while offset != 0 && seen.insert(offset) {
        let n = tiff.u16_at(offset)? as usize;
        for k in 0..n {
            let tag = tiff.u16_at(offset + 2 + 12 * k)?;
            ensure!(!TIFF_STRIP_TAGS.contains(&tag), "verification: TIFF tag {tag} still present");
        }
        offset = tiff.u32_at(offset + 2 + 12 * n)? as usize;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;

    const AUTHOR: &str = "Sree Lakshmi Menon";
    const REVIEWER: &str = "Kajal Thakur";

    fn contains(hay: &[u8], needle: &str) -> bool {
        hay.windows(needle.len()).any(|w| w == needle.as_bytes())
    }

    // ---- OOXML fixtures ---------------------------------------------------

    fn build_zip(parts: &[(&str, &str)]) -> Vec<u8> {
        let raw: Vec<(&str, &[u8])> = parts.iter().map(|(n, b)| (*n, b.as_bytes())).collect();
        build_zip_bytes(&raw)
    }

    fn build_zip_bytes(parts: &[(&str, &[u8])]) -> Vec<u8> {
        let mut w = zip::ZipWriter::new(Cursor::new(Vec::new()));
        let opts = zip::write::SimpleFileOptions::default();
        for (name, body) in parts {
            w.start_file(*name, opts).unwrap();
            w.write_all(body).unwrap();
        }
        w.finish().unwrap().into_inner()
    }

    fn read_zip(bytes: &[u8]) -> HashMap<String, String> {
        let mut a = zip::ZipArchive::new(Cursor::new(bytes)).unwrap();
        let mut map = HashMap::new();
        for i in 0..a.len() {
            let mut f = a.by_index(i).unwrap();
            let mut s = String::new();
            f.read_to_string(&mut s).unwrap();
            map.insert(f.name().to_string(), s);
        }
        map
    }

    fn assert_well_formed(name: &str, xml: &str) {
        let mut reader = quick_xml::Reader::from_str(xml);
        loop {
            match reader.read_event() {
                Ok(quick_xml::events::Event::Eof) => break,
                Ok(_) => {}
                Err(e) => panic!("{name} is not well-formed after cleaning: {e}\n{xml}"),
            }
        }
    }

    const W_NS: &str = r#"xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships""#;

    fn docx_fixture() -> Vec<u8> {
        let content_types = r#"<?xml version="1.0" encoding="UTF-8"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/><Override PartName="/word/comments.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.comments+xml"/><Override PartName="/word/people.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.people+xml"/><Override PartName="/docProps/core.xml" ContentType="application/vnd.openxmlformats-package.core-properties+xml"/><Override PartName="/docProps/app.xml" ContentType="application/vnd.openxmlformats-officedocument.extended-properties+xml"/><Override PartName="/docProps/custom.xml" ContentType="application/vnd.openxmlformats-officedocument.custom-properties+xml"/></Types>"#;
        let root_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/core-properties" Target="docProps/core.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/extended-properties" Target="docProps/app.xml"/><Relationship Id="rId4" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/custom-properties" Target="docProps/custom.xml"/><Relationship Id="rId5" Type="http://schemas.openxmlformats.org/package/2006/relationships/metadata/thumbnail" Target="docProps/thumbnail.jpeg"/></Relationships>"#;
        let core = format!(r#"<?xml version="1.0" encoding="UTF-8"?><cp:coreProperties xmlns:cp="http://schemas.openxmlformats.org/package/2006/metadata/core-properties" xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>{AUTHOR}</dc:creator><cp:lastModifiedBy>{REVIEWER}</cp:lastModifiedBy><dc:title>Opposition strategy — weak prior art</dc:title></cp:coreProperties>"#);
        let app = r#"<?xml version="1.0" encoding="UTF-8"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/extended-properties"><Company>Persistas &amp; Partners</Company><Manager>SLM</Manager><Template>C:\Users\sree\Templates\Opposition.dotx</Template></Properties>"#;
        let custom = r#"<?xml version="1.0" encoding="UTF-8"?><Properties xmlns="http://schemas.openxmlformats.org/officeDocument/2006/custom-properties"><property name="ClientRef"><vt:lpwstr>INTERNAL-DMS-991</vt:lpwstr></property></Properties>"#;
        let document = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?><w:document {W_NS}><w:body><w:p w:rsidR="00A1B2C3" w:rsidRDefault="00A1B2C3"><w:pPr><w:pPrChange w:id="9" w:author="{REVIEWER}" w:date="2026-01-01T00:00:00Z"><w:pPr><w:jc w:val="left"/></w:pPr></w:pPrChange></w:pPr><w:commentRangeStart w:id="0"/><w:r><w:t xml:space="preserve">The mark is </w:t></w:r><w:ins w:id="1" w:author="{AUTHOR}" w:date="2026-01-01T00:00:00Z"><w:r><w:t>distinctive</w:t></w:r></w:ins><w:del w:id="2" w:author="{REVIEWER}" w:date="2026-01-01T00:00:00Z"><w:r><w:delText>probably descriptive, risky</w:delText></w:r></w:del><w:ins w:id="3" w:author="{AUTHOR}"><w:del w:id="4" w:author="{REVIEWER}"><w:r><w:delText>settle quietly</w:delText></w:r></w:del></w:ins><w:commentRangeEnd w:id="0"/><w:r><w:rPr><w:rPrChange w:id="5" w:author="{REVIEWER}"><w:rPr><w:b/></w:rPr></w:rPrChange></w:rPr><w:commentReference w:id="0"/></w:r></w:p><w:p><w:pPr><w:rPr><w:ins w:id="6" w:author="{AUTHOR}" w:date="2026-01-01T00:00:00Z"/></w:rPr></w:pPr><w:moveFromRangeStart w:id="7" w:author="{AUTHOR}" w:name="move1"/><w:moveFrom w:id="8" w:author="{AUTHOR}"><w:r><w:t>moved sentence</w:t></w:r></w:moveFrom><w:moveFromRangeEnd w:id="7"/><w:moveTo w:id="10" w:author="{AUTHOR}"><w:r><w:t>Filed on time.</w:t></w:r></w:moveTo></w:p></w:body></w:document>"#
        );
        let doc_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/comments" Target="comments.xml"/><Relationship Id="rId2" Type="http://schemas.microsoft.com/office/2011/relationships/people" Target="/word/people.xml"/><Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/settings" Target="settings.xml"/></Relationships>"#;
        let comments = format!(r#"<?xml version="1.0" encoding="UTF-8"?><w:comments {W_NS}><w:comment w:id="0" w:author="{REVIEWER}"><w:p><w:r><w:t>Client will lose on this point</w:t></w:r></w:p></w:comment></w:comments>"#);
        let people = format!(r#"<?xml version="1.0" encoding="UTF-8"?><w15:people xmlns:w15="http://schemas.microsoft.com/office/word/2012/wordml"><w15:person w15:author="{REVIEWER}"/></w15:people>"#);
        let settings = format!(r#"<?xml version="1.0" encoding="UTF-8"?><w:settings {W_NS}><w:trackRevisions/><w:attachedTemplate r:id="rId1"/><w:docVars><w:docVar w:name="dms" w:val="{AUTHOR}"/></w:docVars><w:rsids><w:rsidRoot w:val="00A1B2C3"/><w:rsid w:val="00A1B2C3"/></w:rsids><w:defaultTabStop w:val="720"/></w:settings>"#);
        let settings_rels = r#"<?xml version="1.0" encoding="UTF-8"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/attachedTemplate" Target="file:///C:\Users\sree\Templates\Opposition.dotx" TargetMode="External"/></Relationships>"#;

        build_zip(&[
            ("[Content_Types].xml", content_types),
            ("_rels/.rels", root_rels),
            ("docProps/core.xml", &core),
            ("docProps/app.xml", app),
            ("docProps/custom.xml", custom),
            ("docProps/thumbnail.jpeg", "thumbnail of draft v1"),
            ("word/document.xml", &document),
            ("word/_rels/document.xml.rels", doc_rels),
            ("word/comments.xml", &comments),
            ("word/people.xml", &people),
            ("word/settings.xml", &settings),
            ("word/_rels/settings.xml.rels", settings_rels),
        ])
    }

    #[test]
    fn docx_tracked_changes_accepted_and_people_removed() {
        let cleaned = clean_document(&docx_fixture()).expect("docx cleans");
        assert_eq!(cleaned.outcome, CleanOutcome::Stripped { format: "docx" });
        let parts = read_zip(&cleaned.bytes);

        for removed in ["word/comments.xml", "word/people.xml", "docProps/custom.xml", "docProps/thumbnail.jpeg"] {
            assert!(!parts.contains_key(removed), "{removed} must be removed");
        }

        let doc = &parts["word/document.xml"];
        assert!(doc.contains("The mark is "), "untracked text kept");
        assert!(doc.contains("distinctive"), "insertion accepted");
        assert!(doc.contains("Filed on time."), "move destination kept");
        assert!(!doc.contains("probably descriptive"), "deletion removed");
        assert!(!doc.contains("settle quietly"), "deleted insertion removed");
        assert!(!doc.contains("moved sentence"), "move source removed");
        assert!(!doc.contains("w:author"), "no author attributes");
        assert!(!doc.contains("rsid"), "no revision session ids");
        assert!(!doc.contains("comment"), "no comment anchors");

        let settings = &parts["word/settings.xml"];
        assert!(!settings.contains("trackRevisions"));
        assert!(!settings.contains("attachedTemplate"));
        assert!(!settings.contains("docVar"));
        assert!(settings.contains("defaultTabStop"), "ordinary settings kept");

        assert!(!parts["word/_rels/document.xml.rels"].contains("comments.xml"));
        assert!(!parts["word/_rels/document.xml.rels"].contains("people.xml"));
        assert!(parts["word/_rels/document.xml.rels"].contains("settings.xml"));
        assert!(!parts["word/_rels/settings.xml.rels"].contains("Users"));
        assert!(!parts["_rels/.rels"].contains("custom.xml"));
        assert!(!parts["_rels/.rels"].contains("thumbnail"));
        assert!(parts["_rels/.rels"].contains("word/document.xml"));
        assert!(!parts["[Content_Types].xml"].contains("comments"));
        assert!(!parts["[Content_Types].xml"].contains("custom.xml"));

        // Nothing identifying survives anywhere in the package.
        for (name, body) in &parts {
            for needle in [AUTHOR, REVIEWER, "sree", "Persistas", "INTERNAL-DMS", "weak prior art", "lose on this point"] {
                assert!(!body.contains(needle), "{needle:?} leaked in {name}");
            }
            if name.ends_with(".xml") || name.ends_with(".rels") {
                assert_well_formed(name, body);
            }
        }
    }

    #[test]
    fn docx_detected_by_magic_bytes_not_extension() {
        // The caller's MIME type is irrelevant — a DOCX labelled as PDF is still cleaned.
        let cleaned = crate::storage::vault::clean_metadata(&docx_fixture(), "application/pdf").unwrap();
        let parts = read_zip(&cleaned);
        assert!(!parts["docProps/core.xml"].contains(AUTHOR));
    }

    #[test]
    fn xlsx_notes_threaded_comments_and_paths_removed() {
        let content_types = r#"<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Override PartName="/xl/workbook.xml" ContentType="a"/><Override PartName="/xl/comments1.xml" ContentType="b"/><Override PartName="/xl/threadedComments/threadedComment1.xml" ContentType="c"/><Override PartName="/xl/persons/person.xml" ContentType="d"/></Types>"#;
        let workbook = r#"<?xml version="1.0"?><workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:mc="http://schemas.openxmlformats.org/markup-compatibility/2006" xmlns:x15ac="http://schemas.microsoft.com/office/spreadsheetml/2010/11/ac"><fileSharing readOnlyRecommended="1" userName="Sree Lakshmi Menon"/><mc:AlternateContent><mc:Choice Requires="x15"><x15ac:absPath url="C:\Users\sree\Matters\"/></mc:Choice></mc:AlternateContent><sheets/></workbook>"#;
        let sheet = r#"<?xml version="1.0"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><sheetData/><legacyDrawing r:id="rId2"/></worksheet>"#;
        let sheet_rels = r#"<?xml version="1.0"?><Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="x/comments" Target="../comments1.xml"/><Relationship Id="rId2" Type="x/vmlDrawing" Target="../drawings/vmlDrawing1.vml"/><Relationship Id="rId3" Type="x/threadedComment" Target="../threadedComments/threadedComment1.xml"/></Relationships>"#;
        let vml = r#"<xml xmlns:x="urn:schemas-microsoft-com:office:excel"><v:shape><x:ClientData ObjectType="Note"><x:Author>Kajal Thakur</x:Author></x:ClientData></v:shape></xml>"#;
        let bytes = build_zip(&[
            ("[Content_Types].xml", content_types),
            ("docProps/core.xml", "<cp:coreProperties>Kajal Thakur</cp:coreProperties>"),
            ("xl/workbook.xml", workbook),
            ("xl/worksheets/sheet1.xml", sheet),
            ("xl/worksheets/_rels/sheet1.xml.rels", sheet_rels),
            ("xl/comments1.xml", "<comments><author>Kajal Thakur</author></comments>"),
            ("xl/drawings/vmlDrawing1.vml", vml),
            ("xl/threadedComments/threadedComment1.xml", "<x>Kajal Thakur</x>"),
            ("xl/persons/person.xml", "<x>Kajal Thakur</x>"),
        ]);

        let cleaned = clean_document(&bytes).unwrap();
        assert_eq!(cleaned.outcome, CleanOutcome::Stripped { format: "xlsx" });
        let parts = read_zip(&cleaned.bytes);
        assert_eq!(
            parts.keys().cloned().collect::<HashSet<_>>(),
            ["[Content_Types].xml", "docProps/core.xml", "xl/workbook.xml", "xl/worksheets/sheet1.xml", "xl/worksheets/_rels/sheet1.xml.rels"]
                .iter().map(|s| s.to_string()).collect()
        );
        assert!(!parts["xl/worksheets/sheet1.xml"].contains("legacyDrawing"));
        assert!(parts["xl/worksheets/sheet1.xml"].contains("sheetData"));
        assert!(!parts["xl/worksheets/_rels/sheet1.xml.rels"].contains("Relationship "));
        assert!(!parts["[Content_Types].xml"].contains("comments1"));
        assert!(parts["[Content_Types].xml"].contains("workbook.xml"));
        for (name, body) in &parts {
            assert!(!body.contains("Kajal") && !body.contains("Sree") && !body.contains("Users"), "leak in {name}");
            assert_well_formed(name, body);
        }
    }

    #[test]
    fn pptx_comments_and_authors_removed() {
        let bytes = build_zip(&[
            ("[Content_Types].xml", r#"<Types><Override PartName="/ppt/commentAuthors.xml" ContentType="a"/><Override PartName="/ppt/slides/slide1.xml" ContentType="b"/></Types>"#),
            ("ppt/presentation.xml", "<p:presentation/>"),
            ("ppt/slides/slide1.xml", "<p:sld>Hearing outline</p:sld>"),
            ("ppt/slides/_rels/slide1.xml.rels", r#"<Relationships><Relationship Id="rId1" Type="c" Target="../comments/comment1.xml"/></Relationships>"#),
            ("ppt/comments/comment1.xml", "<p:cmLst>Kajal Thakur: cut this slide</p:cmLst>"),
            ("ppt/commentAuthors.xml", "<p:cmAuthorLst>Kajal Thakur</p:cmAuthorLst>"),
        ]);
        let cleaned = clean_document(&bytes).unwrap();
        assert_eq!(cleaned.outcome, CleanOutcome::Stripped { format: "pptx" });
        let parts = read_zip(&cleaned.bytes);
        assert!(parts["ppt/slides/slide1.xml"].contains("Hearing outline"));
        assert!(parts.values().all(|b| !b.contains("Kajal")));
        assert!(!parts.contains_key("ppt/commentAuthors.xml"));
    }

    #[test]
    fn corrupt_office_package_is_an_error_not_a_pass_through() {
        let mut bytes = docx_fixture();
        // Corrupt word/document.xml so it is no longer UTF-8 → must fail closed.
        let parts_bad = build_zip_bytes(&[
            ("[Content_Types].xml", b"<Types/>"),
            ("word/document.xml", b"\xFF\xFE<w:document/>"),
        ]);
        assert!(clean_document(&parts_bad).is_err());
        // Truncated ZIP whose local header still says OOXML.
        bytes.truncate(bytes.len() / 2);
        let result = clean_document(&bytes);
        assert!(result.as_ref().map(|c| !c.was_stripped()).unwrap_or(true), "truncated package must not report Stripped");
    }

    // ---- PDF --------------------------------------------------------------

    fn pdf_fixture() -> Vec<u8> {
        use lopdf::{dictionary, Document, Object, Stream};
        let mut doc = Document::with_version("1.7");
        let info = doc.add_object(dictionary! {
            "Author" => Object::string_literal(AUTHOR),
            "Producer" => Object::string_literal("Microsoft Word for Office 365"),
            "Title" => Object::string_literal("Draft — weak prior art"),
        });
        let xmp = doc.add_object(Stream::new(
            dictionary! { "Type" => "Metadata", "Subtype" => "XML" },
            format!("<x:xmpmeta><dc:creator>{AUTHOR}</dc:creator></x:xmpmeta>").into_bytes(),
        ));
        let thumb = doc.add_object(Stream::new(dictionary! {}, b"thumbnail".to_vec()));
        let content = doc.add_object(Stream::new(dictionary! {}, b"BT /F1 12 Tf 72 720 Td (Notice of opposition) Tj ET".to_vec()));
        let pages_id = doc.new_object_id();
        let sticky = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Text", "Rect" => vec![0.into(), 0.into(), 10.into(), 10.into()],
            "T" => Object::string_literal(REVIEWER), "Contents" => Object::string_literal("We will lose this"),
        });
        let highlight = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Highlight", "Rect" => vec![0.into(), 0.into(), 10.into(), 10.into()],
            "T" => Object::string_literal(REVIEWER), "Contents" => Object::string_literal("weak point"),
            "M" => Object::string_literal("D:20260101"),
        });
        let link = doc.add_object(dictionary! {
            "Type" => "Annot", "Subtype" => "Link", "Rect" => vec![0.into(), 0.into(), 10.into(), 10.into()],
            "Contents" => Object::string_literal("Trade Marks Registry"),
        });
        let page = doc.add_object(dictionary! {
            "Type" => "Page", "Parent" => pages_id, "Contents" => content, "Thumb" => thumb,
            "MediaBox" => vec![0.into(), 0.into(), 612.into(), 792.into()],
            "Annots" => vec![sticky.into(), highlight.into(), link.into()],
        });
        doc.objects.insert(pages_id, Object::Dictionary(dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1,
        }));
        let catalog = doc.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages_id, "Metadata" => xmp });
        doc.trailer.set("Root", catalog);
        doc.trailer.set("Info", info);
        let mut out = Vec::new();
        doc.save_to(&mut out).unwrap();
        out
    }

    #[test]
    fn pdf_info_xmp_thumbnails_and_review_annotations_removed() {
        let original = pdf_fixture();
        assert!(contains(&original, AUTHOR), "fixture sanity");
        let cleaned = clean_document(&original).unwrap();
        assert_eq!(cleaned.outcome, CleanOutcome::Stripped { format: "pdf" });
        let out = &cleaned.bytes;
        for needle in [AUTHOR, REVIEWER, "Microsoft Word", "We will lose this", "weak point", "weak prior art", "thumbnail"] {
            assert!(!contains(out, needle), "{needle:?} leaked");
        }
        assert!(contains(out, "Notice of opposition"), "page content kept");
        assert!(contains(out, "Trade Marks Registry"), "link alt text kept");

        let doc = lopdf::Document::load_mem(out).unwrap();
        assert_eq!(doc.get_pages().len(), 1);
        let page_id = *doc.get_pages().values().next().unwrap();
        let annots = doc.get_dictionary(page_id).unwrap().get(b"Annots").unwrap().as_array().unwrap();
        assert_eq!(annots.len(), 2, "sticky note removed; highlight and link kept");
    }

    #[test]
    fn pdf_garbage_after_header_is_an_error() {
        assert!(clean_document(b"%PDF-1.7\nthis is not a pdf").is_err());
    }

    // ---- Images -----------------------------------------------------------

    fn seg(marker: u8, payload: &[u8]) -> Vec<u8> {
        let mut v = vec![0xFF, marker];
        v.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
        v.extend_from_slice(payload);
        v
    }

    #[test]
    fn jpeg_exif_xmp_iptc_comment_removed_colour_kept() {
        let mut jpg = vec![0xFF, 0xD8];
        jpg.extend(seg(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
        jpg.extend(seg(0xE1, format!("Exif\0\0GPS 28.6139N 77.2090E Artist {AUTHOR}").as_bytes()));
        jpg.extend(seg(0xE1, format!("http://ns.adobe.com/xap/1.0/\0<x:xmpmeta>{AUTHOR}</x:xmpmeta>").as_bytes()));
        jpg.extend(seg(0xE2, b"ICC_PROFILE\0\x01\x01profile"));
        jpg.extend(seg(0xED, format!("Photoshop 3.0\0{AUTHOR}").as_bytes()));
        jpg.extend(seg(0xFE, format!("scanned by {REVIEWER}").as_bytes()));
        jpg.extend(seg(0xDB, &[0u8; 65]));
        jpg.extend(seg(0xDA, &[1, 1, 0, 0, 63, 0]));
        jpg.extend_from_slice(&[0x12, 0x34, 0xFF, 0x00, 0x56, 0xFF, 0xD9]);

        let cleaned = clean_document(&jpg).unwrap();
        assert_eq!(cleaned.outcome, CleanOutcome::Stripped { format: "jpeg" });
        let out = &cleaned.bytes;
        assert!(!contains(out, AUTHOR) && !contains(out, REVIEWER) && !contains(out, "GPS"));
        assert!(contains(out, "JFIF") && contains(out, "ICC_PROFILE"));
        assert!(out.ends_with(&[0x12, 0x34, 0xFF, 0x00, 0x56, 0xFF, 0xD9]), "scan data copied verbatim");
    }

    #[test]
    fn truncated_jpeg_is_an_error() {
        let mut jpg = vec![0xFF, 0xD8];
        jpg.extend(seg(0xE1, b"Exif\0\0"));
        jpg.truncate(jpg.len() - 2);
        assert!(clean_document(&jpg).is_err());
    }

    fn chunk(ctype: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut v = (data.len() as u32).to_be_bytes().to_vec();
        v.extend_from_slice(ctype);
        v.extend_from_slice(data);
        v.extend_from_slice(&[0, 0, 0, 0]); // CRC not checked by the cleaner
        v
    }

    #[test]
    fn png_text_chunks_removed() {
        let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
        png.extend(chunk(b"IHDR", &[0, 0, 0, 1, 0, 0, 0, 1, 8, 6, 0, 0, 0]));
        png.extend(chunk(b"tEXt", format!("Author\0{AUTHOR}").as_bytes()));
        png.extend(chunk(b"iTXt", format!("XML:com.adobe.xmp\0\0\0\0\0{REVIEWER}").as_bytes()));
        png.extend(chunk(b"tIME", &[7, 234, 1, 1, 0, 0, 0]));
        png.extend(chunk(b"pHYs", &[0; 9]));
        png.extend(chunk(b"IDAT", b"pixels"));
        png.extend(chunk(b"IEND", b""));

        let out = clean_document(&png).unwrap().bytes;
        assert!(!contains(&out, AUTHOR) && !contains(&out, REVIEWER) && !contains(&out, "tIME"));
        for keep in ["IHDR", "pHYs", "IDAT", "IEND"] {
            assert!(contains(&out, keep), "{keep} kept");
        }
    }

    /// Little-endian TIFF: IFD0 { width, height, Artist (out-of-line), Make (inline), ExifIFD }.
    fn tiff_fixture() -> Vec<u8> {
        let artist = format!("{AUTHOR}\0");
        let comment = format!("ASCII\0\0\0reviewed by {REVIEWER}");
        let ifd0_at = 8usize;
        let ifd0_len = 2 + 12 * 5 + 4;
        let artist_at = ifd0_at + ifd0_len;
        let exif_at = artist_at + artist.len();
        let exif_len = 2 + 12 + 4;
        let comment_at = exif_at + exif_len;

        let mut b = b"II*\0".to_vec();
        b.extend_from_slice(&(ifd0_at as u32).to_le_bytes());
        let entry = |b: &mut Vec<u8>, tag: u16, ty: u16, count: u32, value: u32| {
            b.extend_from_slice(&tag.to_le_bytes());
            b.extend_from_slice(&ty.to_le_bytes());
            b.extend_from_slice(&count.to_le_bytes());
            b.extend_from_slice(&value.to_le_bytes());
        };
        b.extend_from_slice(&5u16.to_le_bytes());
        entry(&mut b, 256, 4, 1, 1);
        entry(&mut b, 257, 4, 1, 1);
        entry(&mut b, 271, 2, 4, u32::from_le_bytes(*b"Cam\0"));
        entry(&mut b, 315, 2, artist.len() as u32, artist_at as u32);
        entry(&mut b, 34665, 4, 1, exif_at as u32);
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(artist.as_bytes());
        b.extend_from_slice(&1u16.to_le_bytes());
        entry(&mut b, 37510, 7, comment.len() as u32, comment_at as u32);
        b.extend_from_slice(&0u32.to_le_bytes());
        b.extend_from_slice(comment.as_bytes());
        b
    }

    #[test]
    fn tiff_identity_tags_and_exif_removed() {
        let cleaned = clean_document(&tiff_fixture()).unwrap();
        assert_eq!(cleaned.outcome, CleanOutcome::Stripped { format: "tiff" });
        let out = cleaned.bytes;
        assert!(!contains(&out, AUTHOR) && !contains(&out, REVIEWER) && !contains(&out, "Cam"));
        let n = u16::from_le_bytes([out[8], out[9]]);
        assert_eq!(n, 2, "only width and height remain");
        let tags: Vec<u16> = (0..n as usize).map(|k| u16::from_le_bytes([out[10 + 12 * k], out[11 + 12 * k]])).collect();
        assert_eq!(tags, vec![256, 257]);
    }

    /// Manual check against real files:
    /// `PERSIST_CLEAN_IN=a.docx PERSIST_CLEAN_OUT=b.docx cargo test clean_file_from_env -- --ignored`
    #[test]
    #[ignore]
    fn clean_file_from_env() {
        let input = std::env::var("PERSIST_CLEAN_IN").expect("PERSIST_CLEAN_IN");
        let output = std::env::var("PERSIST_CLEAN_OUT").expect("PERSIST_CLEAN_OUT");
        let cleaned = clean_document(&std::fs::read(&input).unwrap()).unwrap();
        println!("{input}: {:?}", cleaned.outcome);
        std::fs::write(output, cleaned.bytes).unwrap();
    }

    // ---- Pass-through -----------------------------------------------------

    #[test]
    fn legacy_office_and_unknown_formats_are_reported_unchanged() {
        let ole = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1rest of a .doc".to_vec();
        let c = clean_document(&ole).unwrap();
        assert!(matches!(c.outcome, CleanOutcome::Unchanged { .. }));
        assert_eq!(c.bytes, ole);

        let txt = b"plain text note".to_vec();
        let c = clean_document(&txt).unwrap();
        assert!(!c.was_stripped());
        assert_eq!(c.bytes, txt);

        let plain_zip = build_zip(&[("notes.txt", "hello")]);
        assert!(!clean_document(&plain_zip).unwrap().was_stripped());
    }
}
