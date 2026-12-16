// Sync engine — Phase 2 Module 5 Step 3a (spec module-05 §5, §9, §11).
//
// Desktop SQLite is the source of truth. This engine:
//   push: drains sync_outbox → re-reads each entity through the allow-listed
//         queries → projects it (projection.rs) → uploads CLEANED document
//         bytes → pushes one batch → on ack, clears the outbox rows.
//   pull: fetches client-authored items (uploads, disputes, logins), records
//         them locally as INPUT, and acknowledges them. Nothing pulled becomes
//         firm data until an attorney ingests it.
//
// Invariants:
//   * Outbox rows are deleted only after the server acknowledges the batch.
//     A failure increments `attempts` and keeps the row (never dropped).
//   * A document leaves the machine only as `clean_document()` output with
//     outcome Stripped. `Unchanged` (legacy .doc, unknown format) is refused.
//   * Tombstones are sent only for entities the server is known to hold
//     (sync_mirror_index), so a client without a portal never touches the server.

pub mod projection;
pub mod transport;
pub mod wire;

use crate::db::queries::{documents as doc_queries, portal_users as pu_queries, sync as q};
use crate::storage::{metadata, vault};
use projection::*;
use sha2::{Digest, Sha256};
use sqlx::SqlitePool;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use transport::{HttpTransport, SyncTransport, TlsMaterial};
use wire::*;

/// Outbox rows processed per push.
const BATCH_LIMIT: i64 = 500;
/// Push cadence when the outbox has work (spec §11).
const PUSH_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// Pull cadence (spec §11).
const PULL_INTERVAL: Duration = Duration::from_secs(15 * 60);
/// Background loop tick.
const TICK: Duration = Duration::from_secs(60);

/// Keychain entry names for the mTLS material.
pub const SECRET_CLIENT_CERT: &str = "sync_client_cert";
pub const SECRET_CLIENT_KEY: &str = "sync_client_key";
pub const SECRET_SERVER_CA: &str = "sync_server_ca";

/// File formats a client may upload (spec §9.2), by sniffed format.
const UPLOAD_FORMATS: &[(&str, &str)] = &[
    ("pdf", "application/pdf"),
    ("docx", "application/vnd.openxmlformats-officedocument.wordprocessingml.document"),
    ("jpeg", "image/jpeg"),
    ("png", "image/png"),
    ("tiff", "image/tiff"),
];

// ---------------------------------------------------------------------------
// Runtime state shared with commands
// ---------------------------------------------------------------------------

pub struct SyncRuntime {
    is_syncing: AtomicBool,
    /// Serialises push/pull runs (background loop vs. manual trigger).
    run_lock: tokio::sync::Mutex<()>,
}

impl SyncRuntime {
    pub fn new() -> Self {
        Self { is_syncing: AtomicBool::new(false), run_lock: tokio::sync::Mutex::new(()) }
    }

    pub fn is_syncing(&self) -> bool {
        self.is_syncing.load(Ordering::SeqCst)
    }
}

impl Default for SyncRuntime {
    fn default() -> Self {
        Self::new()
    }
}

struct SyncingGuard<'a>(&'a AtomicBool);
impl Drop for SyncingGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

// ---------------------------------------------------------------------------
// Engine
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct PushReport {
    /// Items sent in the batch (upserts + tombstones).
    pub pushed: usize,
    /// Outbox rows that could not be prepared (kept, with last_error).
    pub deferred: usize,
    /// Outbox rows still queued after this run.
    pub remaining: i64,
}

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct PullReport {
    pub new_uploads: usize,
    pub new_disputes: usize,
    pub logins: usize,
}

pub struct Engine<'a, T: SyncTransport> {
    pub pool: &'a SqlitePool,
    pub vault_dir: &'a Path,
    pub vault_key: &'a [u8; 32],
    pub transport: &'a T,
}

type ObjectCache = HashMap<String, (String, String)>; // doc id → (object_key, sha256)

pub fn sha256_hex(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|b| format!("{b:02x}")).collect()
}

impl<'a, T: SyncTransport> Engine<'a, T> {
    // ---- push ---------------------------------------------------------------

    pub async fn push_once(&self) -> anyhow::Result<PushReport> {
        let rows = q::pending_outbox(self.pool, BATCH_LIMIT).await?;
        if rows.is_empty() {
            return Ok(PushReport::default());
        }

        // Coalesce: one decision per entity; the latest op wins.
        let mut order: Vec<(EntityType, String)> = Vec::new();
        let mut groups: HashMap<(EntityType, String), (String, Vec<String>)> = HashMap::new();
        let mut unknown: Vec<String> = Vec::new();
        for r in &rows {
            let Some(et) = EntityType::parse(&r.entity_type) else {
                unknown.push(r.id.clone());
                continue;
            };
            let key = (et, r.entity_id.clone());
            let entry = groups.entry(key.clone()).or_insert_with(|| {
                order.push(key.clone());
                (r.op.clone(), Vec::new())
            });
            entry.0 = r.op.clone();
            entry.1.push(r.id.clone());
        }

        let mut items: Vec<PushItem> = Vec::new();
        let mut ok_ids: Vec<String> = Vec::new();
        let mut deferred: Vec<(Vec<String>, String)> = Vec::new();
        if !unknown.is_empty() {
            deferred.push((unknown, "unknown entity type".into()));
        }
        let mut cache = ObjectCache::new();

        for key in &order {
            let (op, ids) = &groups[key];
            let (et, id) = (key.0, key.1.as_str());
            let prepared = if op == "Delete" {
                self.tombstone(et, id).await.map(|t| t.into_iter().collect())
            } else {
                self.prepare_upsert(et, id, &mut cache).await
            };
            match prepared {
                Ok(v) => {
                    items.extend(v);
                    ok_ids.extend(ids.iter().cloned());
                }
                Err(e) => deferred.push((ids.clone(), format!("{} {id}: {e:#}", et.as_str()))),
            }
        }

        let items = order_items(items);
        let pushed = items.len();

        if !items.is_empty() {
            let batch = PushBatch { batch_id: uuid::Uuid::new_v4().to_string(), items };
            if let Err(e) = self.transport.push(&batch).await {
                let msg = format!("{e:#}");
                q::fail_outbox(self.pool, &ok_ids, &msg).await?;
                for (ids, err) in &deferred {
                    q::fail_outbox(self.pool, ids, err).await?;
                }
                q::set_last_error(self.pool, &msg).await?;
                return Err(e);
            }
            // Acknowledged: record what the server now holds.
            let mut upserts = Vec::new();
            let mut deletes = Vec::new();
            for item in &batch.items {
                match item {
                    PushItem::Upsert { record } => upserts.push((
                        record.entity().as_str().to_string(),
                        record.id().to_string(),
                        record.client_id().to_string(),
                    )),
                    PushItem::Delete { entity, id } => deletes.push((entity.as_str().to_string(), id.clone())),
                }
            }
            q::apply_to_mirror_index(self.pool, &upserts, &deletes).await?;
        }

        q::delete_outbox(self.pool, &ok_ids).await?;
        q::mark_pushed(self.pool).await?;
        for (ids, err) in &deferred {
            q::fail_outbox(self.pool, ids, err).await?;
            log::warn!("sync: deferred {err}");
        }
        if let Some((_, err)) = deferred.first() {
            q::set_last_error(self.pool, err).await?;
        }

        Ok(PushReport { pushed, deferred: deferred.iter().map(|(i, _)| i.len()).sum(), remaining: q::count_outbox(self.pool).await? })
    }

    /// A tombstone, but only for something the server actually holds.
    async fn tombstone(&self, et: EntityType, id: &str) -> anyhow::Result<Option<PushItem>> {
        Ok(q::mirrored_client(self.pool, et.as_str(), id).await?
            .map(|_| PushItem::Delete { entity: et, id: id.to_string() }))
    }

    async fn prepare_upsert(&self, et: EntityType, id: &str, cache: &mut ObjectCache) -> anyhow::Result<Vec<PushItem>> {
        if et != EntityType::Client {
            return self.prepare_entity(et, id, cache).await;
        }

        // A client upsert is a full snapshot: the client may have just become
        // portal-enabled, so everything of theirs that is visible goes up.
        let enabled = q::client_portal_enabled(self.pool, id).await?;
        let Some(src) = q::client_src(self.pool, id).await?.filter(|_| enabled) else {
            return Ok(self.tombstone(et, id).await?.into_iter().collect());
        };
        let mut out = vec![PushItem::Upsert { record: Record::Client(project_client(&src)) }];
        let ids = q::client_entity_ids(self.pool, id).await?;
        let groups = [
            (EntityType::PortalUser, ids.portal_users),
            (EntityType::Matter, ids.matters),
            (EntityType::Deadline, ids.deadlines),
            (EntityType::IpAsset, ids.ip_assets),
            (EntityType::Document, ids.documents),
            (EntityType::Invoice, ids.invoices),
            (EntityType::Payment, ids.payments),
            (EntityType::Notification, ids.notifications),
        ];
        for (child, list) in groups {
            for child_id in list {
                match self.prepare_entity(child, &child_id, cache).await {
                    Ok(v) => out.extend(v),
                    Err(e) => {
                        // One bad document must not keep the whole client off the
                        // portal. Queue it on its own row, where the error is visible
                        // and it is retried — never silently dropped.
                        log::warn!("sync: snapshot of {id} deferred {} {child_id}: {e:#}", child.as_str());
                        q::enqueue(self.pool, child.as_str(), &child_id, "Upsert").await?;
                    }
                }
            }
        }
        Ok(out)
    }

    async fn prepare_entity(&self, et: EntityType, id: &str, cache: &mut ObjectCache) -> anyhow::Result<Vec<PushItem>> {
        let record: Option<Record> = match et {
            EntityType::Client => unreachable!("clients are prepared by prepare_upsert"),
            EntityType::PortalUser => match q::portal_user_src(self.pool, id).await? {
                Some(s) if self.enabled(&s.client_id).await? => Some(Record::PortalUser(project_portal_user(&s))),
                _ => None,
            },
            EntityType::Matter => match q::matter_src(self.pool, id).await? {
                Some(s) if self.enabled(&s.client_id).await? => Some(Record::Matter(project_matter(&s))),
                _ => None,
            },
            EntityType::Deadline => match q::deadline_src(self.pool, id).await? {
                Some(s) if self.enabled(&s.client_id).await? => project_deadline(&s).map(Record::Deadline),
                _ => None,
            },
            EntityType::IpAsset => match q::ip_asset_src(self.pool, id).await? {
                Some(s) if self.enabled(&s.client_id).await? => Some(Record::IpAsset(project_ip_asset(&s))),
                _ => None,
            },
            EntityType::Document => match q::document_src(self.pool, id).await? {
                Some(s) if document_is_shared(&s) && self.enabled(&s.client_id).await? => {
                    let (key, sha) = self.store_object(ObjectKind::Document, &s.id, &s.vault_path, cache).await?;
                    project_document(&s, &key, &sha).map(Record::Document)
                }
                _ => None,
            },
            EntityType::Invoice => match q::invoice_src(self.pool, id).await? {
                Some(s) if invoice_is_issued(&s) && self.enabled(&s.client_id).await? => {
                    let pdf_key = match s.pdf_doc_id.as_deref() {
                        Some(pdf_id) => match doc_queries::get_by_id(self.pool, pdf_id).await? {
                            Some(pdf) => Some(self.store_object(ObjectKind::InvoicePdf, pdf_id, &pdf.vault_path, cache).await?.0),
                            None => None,
                        },
                        None => None,
                    };
                    project_invoice(&s, pdf_key.as_deref()).map(Record::Invoice)
                }
                _ => None,
            },
            EntityType::Payment => match q::payment_src(self.pool, id).await? {
                Some(s) if self.enabled(&s.client_id).await? => project_payment(&s).map(Record::Payment),
                _ => None,
            },
            EntityType::Notification => match q::notification_src(self.pool, id).await? {
                Some(s) if self.enabled(&s.client_id).await? => Some(Record::Notification(project_notification(&s))),
                _ => None,
            },
        };
        Ok(match record {
            Some(record) => vec![PushItem::Upsert { record }],
            None => self.tombstone(et, id).await?.into_iter().collect(),
        })
    }

    async fn enabled(&self, client_id: &str) -> anyhow::Result<bool> {
        q::client_portal_enabled(self.pool, client_id).await
    }

    /// Decrypt → clean → refuse anything not actually stripped → hash → upload.
    async fn store_object(&self, kind: ObjectKind, doc_id: &str, vault_path: &str, cache: &mut ObjectCache) -> anyhow::Result<(String, String)> {
        if let Some(hit) = cache.get(doc_id) {
            return Ok(hit.clone());
        }
        let (dir, key, path) = (self.vault_dir.to_path_buf(), *self.vault_key, vault_path.to_string());
        let cleaned = tokio::task::spawn_blocking(move || -> anyhow::Result<Vec<u8>> {
            let bytes = vault::decrypt_from_vault(&dir, &key, &path)?;
            let cleaned = metadata::clean_document(&bytes)?;
            match cleaned.outcome {
                metadata::CleanOutcome::Stripped { .. } => Ok(cleaned.bytes),
                metadata::CleanOutcome::Unchanged { reason } => {
                    anyhow::bail!("refusing to share: metadata cannot be removed ({reason})")
                }
            }
        })
        .await??;
        let sha = sha256_hex(&cleaned);
        let object_key = self.transport.upload_object(kind, doc_id, cleaned, &sha).await?;
        cache.insert(doc_id.to_string(), (object_key.clone(), sha.clone()));
        Ok((object_key, sha))
    }

    // ---- pull ---------------------------------------------------------------

    pub async fn pull_once(&self) -> anyhow::Result<PullReport> {
        let resp = self.transport.pull().await?;
        let mut report = PullReport::default();
        let mut ack = AckRequest::default();

        let mut seen_uploads = Vec::new();
        for u in &resp.uploads {
            if !safe_id(&u.id) {
                log::warn!("sync: ignoring upload with malformed id");
                continue;
            }
            if !pu_queries::client_exists(self.pool, &u.client_id).await? {
                ack.uploads.push(UploadAck { id: u.id.clone(), status: "Rejected".into(), reason: Some("unknown client".into()) });
                continue;
            }
            let scan = u.scan_status.as_str();
            if !matches!(scan, "Clean" | "Infected" | "Failed") {
                continue; // not finished scanning; the server should not have sent it
            }
            let new = q::record_upload(self.pool, &q::NewUpload {
                id: &u.id,
                client_id: &u.client_id,
                portal_user_id: Some(&u.portal_user_id),
                matter_id: u.matter_id.as_deref(),
                filename: &u.filename,
                sha256: &u.sha256,
                mime_type: &u.mime_type,
                scan_status: scan,
                uploaded_at: &u.uploaded_at,
            }).await?;
            if scan != "Clean" {
                q::mark_upload_rejected(self.pool, &u.id, &format!("virus scan result: {scan}")).await?;
            } else if new {
                report.new_uploads += 1;
            }
            seen_uploads.push(u.id.clone());
        }
        // Re-acknowledge every upload already decided here (idempotent).
        for (id, status, reason) in q::decided_upload_ids(self.pool, &seen_uploads).await? {
            ack.uploads.push(UploadAck { id, status, reason });
        }

        for d in &resp.disputes {
            if !safe_id(&d.id) {
                continue;
            }
            let recorded = q::record_dispute(self.pool, &d.id, &d.client_id, &d.invoice_id,
                                             &d.portal_user_id, &d.reason, &d.raised_at).await?;
            if recorded {
                report.new_disputes += 1;
            } else {
                // Invoice unknown or not this client's — the server should have
                // prevented it (RLS); log and acknowledge so it is not re-sent.
                log::warn!("sync: dropped dispute {} for an invoice not owned by its client", d.id);
            }
            ack.disputes.push(d.id.clone());
        }

        for l in &resp.logins {
            q::record_login(self.pool, &l.portal_user_id, &l.client_id, &l.logged_in_at).await?;
            report.logins += 1;
            ack.logins.push(l.id.clone());
        }

        if !ack.is_empty() {
            self.transport.ack(&ack).await?;
        }
        q::mark_pulled(self.pool).await?;
        Ok(report)
    }

    // ---- inbound decisions ----------------------------------------------------

    /// Bring a client upload into the vault (spec §9.2). Refuses anything that is
    /// not a clean scan, does not match its hash, cannot be metadata-cleaned, or
    /// is not an allowed file type.
    pub async fn ingest_upload(&self, upload_id: &str, matter_id: &str) -> anyhow::Result<doc_queries::DocumentRow> {
        let up = q::get_upload(self.pool, upload_id).await?
            .ok_or_else(|| anyhow::anyhow!("upload not found"))?;
        anyhow::ensure!(up.status == "Pending", "upload is already {}", up.status);
        anyhow::ensure!(up.scan_status.as_deref() == Some("Clean"), "upload has not passed the virus scan");
        let matter = q::matter_src(self.pool, matter_id).await?
            .ok_or_else(|| anyhow::anyhow!("matter not found"))?;
        anyhow::ensure!(matter.client_id == up.client_id, "matter belongs to a different client");

        let bytes = self.transport.download_upload(upload_id).await?;
        if !sha256_hex(&bytes).eq_ignore_ascii_case(&up.sha256) {
            let reason = "file does not match the hash recorded at upload";
            self.reject_upload(upload_id, reason).await?;
            anyhow::bail!("{reason}; upload rejected");
        }

        let cleaned = tokio::task::spawn_blocking(move || metadata::clean_document(&bytes)).await??;
        let mime = match &cleaned.outcome {
            metadata::CleanOutcome::Stripped { format } => UPLOAD_FORMATS.iter().find(|(f, _)| f == format).map(|(_, m)| *m),
            metadata::CleanOutcome::Unchanged { .. } => None,
        };
        let Some(mime) = mime else {
            let reason = "file type not accepted (pdf, docx, jpg, png, tiff only)";
            self.reject_upload(upload_id, reason).await?;
            anyhow::bail!("{reason}; upload rejected");
        };

        let doc_id = uuid::Uuid::new_v4().to_string();
        let vault_path = vault::encrypt_to_vault(self.vault_dir, self.vault_key, &cleaned.bytes, matter_id, &doc_id)?;
        let filename = sanitize_filename(&up.filename);
        let uploaded_by = format!("client:{}", up.portal_user_id.as_deref().unwrap_or("unknown"));
        let row = doc_queries::create(self.pool, doc_queries::CreateDocumentInput {
            id: &doc_id,
            matter_id,
            filename: &filename,
            category: "Correspondence",
            mime_type: mime,
            file_size_bytes: cleaned.bytes.len() as i64,
            vault_path: &vault_path,
            uploaded_by: &uploaded_by,
            description: Some("Uploaded by the client via the portal"),
        }).await?;
        q::mark_upload_ingested(self.pool, upload_id, &doc_id, matter_id).await?;

        // Best effort: if this fails, the next pull re-acknowledges it.
        let _ = self.transport.ack(&AckRequest {
            uploads: vec![UploadAck { id: upload_id.to_string(), status: "Ingested".into(), reason: None }],
            ..Default::default()
        }).await;
        Ok(row)
    }

    pub async fn reject_upload(&self, upload_id: &str, reason: &str) -> anyhow::Result<()> {
        let up = q::get_upload(self.pool, upload_id).await?
            .ok_or_else(|| anyhow::anyhow!("upload not found"))?;
        anyhow::ensure!(up.status == "Pending", "upload is already {}", up.status);
        q::mark_upload_rejected(self.pool, upload_id, reason).await?;
        let _ = self.transport.ack(&AckRequest {
            uploads: vec![UploadAck { id: upload_id.to_string(), status: "Rejected".into(), reason: Some(reason.to_string()) }],
            ..Default::default()
        }).await;
        Ok(())
    }
}

/// Parents before children for upserts; children before parents for deletes;
/// one item per entity (the last decision wins).
fn order_items(items: Vec<PushItem>) -> Vec<PushItem> {
    let mut last: HashMap<(EntityType, String), usize> = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        let (et, id) = item.key();
        last.insert((et, id.to_string()), i);
    }
    let keep: HashSet<usize> = last.into_values().collect();
    let mut kept: Vec<(usize, PushItem)> = items.into_iter().enumerate().filter(|(i, _)| keep.contains(i)).collect();
    kept.sort_by_key(|(i, item)| match item {
        PushItem::Upsert { record } => (0u8, record.entity() as u8, *i),
        PushItem::Delete { entity, .. } => (1u8, u8::MAX - *entity as u8, *i),
    });
    kept.into_iter().map(|(_, item)| item).collect()
}

fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// Client-supplied filename → safe display name (no paths, no control characters).
fn sanitize_filename(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base.chars().filter(|c| !c.is_control()).collect::<String>().trim().trim_start_matches('.').to_string();
    let cleaned: String = cleaned.chars().take(200).collect();
    if cleaned.is_empty() { "client-upload".to_string() } else { cleaned }
}

// ---------------------------------------------------------------------------
// Running: manual trigger + background loop
// ---------------------------------------------------------------------------

#[derive(Debug, Default, Clone, serde::Serialize)]
pub struct RunReport {
    pub push: Option<PushReport>,
    pub pull: Option<PullReport>,
}

/// Load the mTLS material from the keychain. None if any part is missing.
pub fn load_tls(keychain: &crate::services::keychain::Keychain) -> Option<TlsMaterial> {
    Some(TlsMaterial {
        client_cert_pem: keychain.load_secret(SECRET_CLIENT_CERT)?,
        client_key_pem: keychain.load_secret(SECRET_CLIENT_KEY)?,
        server_ca_pem: keychain.load_secret(SECRET_SERVER_CA)?,
    })
}

/// Build the real transport from sync_state + keychain, if sync is enabled and configured.
pub async fn configured_transport(pool: &SqlitePool, keychain: &crate::services::keychain::Keychain) -> anyhow::Result<Option<HttpTransport>> {
    let state = q::get_state(pool).await?;
    if state.is_enabled != 1 {
        return Ok(None);
    }
    let url = state.server_url.ok_or_else(|| anyhow::anyhow!("sync is enabled but no server URL is set"))?;
    let tls = load_tls(keychain).ok_or_else(|| anyhow::anyhow!("sync is enabled but the client certificate is missing"))?;
    Ok(Some(HttpTransport::new(&url, &tls)?))
}

/// One push and/or pull, serialised against every other run.
pub async fn run<T: SyncTransport>(runtime: &SyncRuntime, engine: &Engine<'_, T>, push: bool, pull: bool) -> anyhow::Result<RunReport> {
    let _lock = runtime.run_lock.lock().await;
    runtime.is_syncing.store(true, Ordering::SeqCst);
    let _guard = SyncingGuard(&runtime.is_syncing);
    let mut report = RunReport::default();
    if push {
        report.push = Some(engine.push_once().await?);
    }
    if pull {
        report.pull = Some(engine.pull_once().await?);
    }
    Ok(report)
}

/// Retry delay after `attempts` consecutive failures: 1, 2, 4 … minutes, capped at 30.
pub fn backoff(attempts: i64) -> Duration {
    if attempts <= 0 {
        return PUSH_INTERVAL;
    }
    let secs = 60u64.saturating_mul(1u64 << attempts.min(10) as u32 >> 1);
    Duration::from_secs(secs.clamp(60, 30 * 60))
}

/// Background service: push every 5 minutes when there is work (with
/// exponential backoff after failures), pull every 15 minutes. Same pattern as
/// deadline_watcher. Does nothing while sync is disabled.
pub async fn start(
    pool: SqlitePool,
    vault_dir: PathBuf,
    vault_key: Arc<[u8; 32]>,
    keychain: Arc<crate::services::keychain::Keychain>,
    runtime: Arc<SyncRuntime>,
) {
    tokio::spawn(async move {
        let mut next_push = Instant::now();
        let mut next_pull = Instant::now();
        let mut interval = tokio::time::interval(TICK);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let transport = match configured_transport(&pool, &keychain).await {
                Ok(Some(t)) => t,
                Ok(None) => continue,
                Err(e) => {
                    let _ = q::set_last_error(&pool, &format!("{e:#}")).await;
                    continue;
                }
            };
            let engine = Engine { pool: &pool, vault_dir: &vault_dir, vault_key: &vault_key, transport: &transport };
            let now = Instant::now();

            let pending = q::count_outbox(&pool).await.unwrap_or(0);
            let do_push = pending > 0 && now >= next_push;
            let do_pull = now >= next_pull;
            if !do_push && !do_pull {
                continue;
            }
            let result = run(&runtime, &engine, do_push, do_pull).await;
            if do_pull {
                next_pull = now + PULL_INTERVAL;
            }
            if do_push {
                next_push = match &result {
                    // More than one batch of work: carry on at the next tick.
                    Ok(RunReport { push: Some(p), .. }) if p.remaining > 0 && p.deferred == 0 => now,
                    Ok(_) => now + PUSH_INTERVAL,
                    Err(_) => now + backoff(q::max_outbox_attempts(&pool).await.unwrap_or(1)),
                };
            }
            if let Err(e) = result {
                log::warn!("sync: run failed: {e:#}");
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Tests — the engine end-to-end against an in-memory transport
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests;
