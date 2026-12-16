# Session S13 — Real `clean_metadata()` (B07 closed)

**Date:** 2026-12-16
**Session #:** S13
**Phase:** Phase 2 — Billing & Client Portal
**Module:** Module 3 (Documents) / Module 5 (Portal) prerequisite — B07
**Step:** M5 Step 3a prerequisite (Keel)
**Duration:** ~1 session
**Model used:** Claude Code (no Deep Analysis)
**Commit:** `[p2/m5] feat: real metadata stripping in clean_metadata (B07)`

---

## 🎯 Goal

Replace the pass-through `clean_metadata()` stub with real, verified metadata stripping so
documents can be shared to the client portal without leaking authors, tracked changes or comments.

---

## 📋 Starting State

- PROGRESS.md: M5 Step 1 (spec) complete, **awaiting attorney approval** before Step 2 (schema).
- B07 (High, Open): `clean_metadata()` pass-through; blocks M5 Step 3a.
- `cargo test`: 67/67 (after installing B05 GTK/WebKit libs in this container).

Spec approval was not given in this session, so Step 2 (which encodes several decisions flagged
for review) was **not** started. B07 is independent of those decisions and was taken instead.

---

## 🔧 Actions Taken

### 1. Environment
**What:** Installed `libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev` (B05) so Keel builds.

### 2. Dependencies
**File(s):** `src-tauri/Cargo.toml`
- `zip = { version = "2", default-features = false, features = ["deflate"] }` — OOXML packages
- `lopdf = "0.34"` — PDF object graph
- `regex = "1"` — WordprocessingML/relationship rewriting
- dev: `quick-xml = "0.37"` — tests assert every cleaned XML part is well-formed

### 3. `storage/metadata.rs` (new)
**What:** `clean_document(bytes) -> CleanedDocument { bytes, outcome }` with
`CleanOutcome::{Stripped { format }, Unchanged { reason }}`.
- Magic-byte sniffing: PDF, OOXML (ZIP containing `[Content_Types].xml`), JPEG, PNG, TIFF, legacy OLE2, unknown.
- **PDF:** remove trailer `/Info`; `/Metadata`, `/PieceInfo`, `/LastModified`, `/Thumb` from every object;
  delete Text/Popup annotations (and every reference to them); strip `/T /M /CreationDate /Popup /IRT /RT /State*`
  from other annotations; strip `/Contents /RC` except Link/Widget/FreeText; `prune_objects`; rewrite; re-parse and verify. Encrypted PDFs refused.
- **OOXML:** read all parts (zip-bomb guard: 20k entries / 1 GiB); remove comments/people/custom props/thumbnail/
  xl comments+threaded+persons+revisions+note VML/ppt comments+authors; rewrite every `.rels` (drop targets to removed
  parts + attachedTemplate) and `[Content_Types].xml`; empty core/app props; in every `word/*.xml` accept tracked changes
  (remove `w:del`, `w:moveFrom`, `*PrChange`, range markers, comment anchors; unwrap `w:ins`, `w:moveTo`; drop rsid attrs);
  settings: drop rsids/trackRevisions/attachedTemplate/docVars; workbook: drop `x15ac:absPath`, fileSharing userName;
  sheets: drop `<legacyDrawing>` for removed VML. Fixed ZIP timestamps. Re-open and verify (no removed part, no `w:author=`, no ins/del/comment markup).
- **JPEG:** segment walk; keep APP0, APP2 ICC, APP14, tables; drop other APPn + COM; copy scan data verbatim.
- **PNG:** keep rendering chunks + unknown critical; drop text/time/eXIf/unknown ancillary.
- **TIFF:** in-place IFD rewrite without identity tags; zero their out-of-line bytes; zero EXIF/GPS/Interop sub-IFDs; verify. BigTIFF refused.

### 4. `storage/vault.rs`
`clean_metadata(bytes, doc_type)` now delegates to `clean_document`, logs a warning on `Unchanged`. Signature unchanged — `commands/documents.rs::get_document` untouched.

### 5. Tests (12 new + 1 ignored manual)
docx (full accept-changes fixture), docx-labelled-as-pdf, xlsx, pptx, corrupt OOXML fails closed, PDF, PDF garbage errors,
JPEG, truncated JPEG errors, PNG, TIFF, pass-through reporting. `clean_file_from_env` (ignored) cleans a real file from env vars.

### 6. Real-file check
LibreOffice-generated DOCX (tracked insert + delete + comment + author + custom property) and PDF:
both `Stripped`; no identifying string in any DOCX part; all parts parse; LibreOffice reopens the
cleaned DOCX and reads "The mark is distinctive." PDF `/Info /Author /Producer` gone.

---

## 💻 Commands Run

```bash
apt-get update && apt-get install -y libgtk-3-dev libwebkit2gtk-4.1-dev libsoup-3.0-dev libjavascriptcoregtk-4.1-dev
cd src-tauri && cargo test                       # baseline 67/67
cargo add zip@2 --no-default-features --features deflate; cargo add lopdf@0.34; cargo add regex@1; cargo add --dev quick-xml@0.37
cargo test metadata                              # 12/12
soffice --headless --convert-to docx|pdf memo.fodt
PERSIST_CLEAN_IN=… PERSIST_CLEAN_OUT=… cargo test clean_file_from_env -- --ignored --nocapture
cargo test                                       # 79 passed, 1 ignored
```

---

## 📁 Files Created
- `src-tauri/src/storage/metadata.rs`
- `SESSION-LOG/2026-12-16-S13-clean-metadata-b07.md`

## 📝 Files Modified
- `src-tauri/src/storage/vault.rs`, `src-tauri/src/storage/mod.rs`, `src-tauri/Cargo.toml`, `src-tauri/Cargo.lock`
- `specs/module-03-documents.md` (implementation + known limits), `specs/module-05-portal.md` (§9.1)
- `PROGRESS.md`

---

## ✅ Tasks Completed
- B07 resolved; M5 Step 3a "clean_metadata() made real" ✅

## ❌ Tasks NOT Completed (and why)
- M5 Step 2 (schema) — spec still awaiting attorney approval (four decisions flagged in PROGRESS.md).
- `pnpm build` not run — no Deck changes.

## 🐛 Bugs Found
- **B08 (Medium):** `get_document` cleans on every read, so in-app viewing shows tracked changes accepted
  and an encrypted PDF cannot be opened in-app. Internal viewing should read the raw vault copy; only
  `export_document(clean)` should be an external path. Fix alongside DocumentViewer.

## 🤔 Decisions Made
- Fail closed for recognised formats; verify after cleaning.
- Magic bytes, never caller MIME type.
- DOCX tracked changes are accepted on export.
- Unknown/legacy formats pass through but report `Unchanged`; sync engine must refuse those.

## ⚠️ Warnings / Watch Out
- Not removed (need an attorney decision): PDF hidden optional-content layers, PDF embedded attachments,
  PPTX speaker notes. Markup visibly printed onto PDF pages is page content and stays.
- JPEG EXIF orientation is lost — rotated phone photos may display rotated.
- Word structures beyond the fixture set that still carry `w:author` make cleaning **fail** (by design) — if an
  attorney hits this on a real file, extend `clean_wordml`, don't loosen the verifier.

## 📌 Next Session
1. Attorney approval of `specs/module-05-portal.md` (§6 deadline visibility, §16 scope cuts, §15.9 sync-off default).
2. Then M5 Step 2 — `0009_portal_sync.sql`, `server/migrations/`, RLS; gate `test_rls_blocks_cross_client_read`.
