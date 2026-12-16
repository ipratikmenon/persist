// End-to-end engine tests: real migrations (incl. outbox triggers), real vault,
// real metadata cleaning, in-memory transport standing in for the server.

use super::*;
use std::sync::Mutex;

// ---------------------------------------------------------------------------
// Fake server
// ---------------------------------------------------------------------------

#[derive(Default)]
struct FakeServer {
    pushes: Mutex<Vec<PushBatch>>,
    objects: Mutex<HashMap<String, Vec<u8>>>, // object_key → bytes as received
    fail_push: AtomicBool,
    pull: Mutex<PullResponse>,
    acks: Mutex<Vec<AckRequest>>,
    uploads: Mutex<HashMap<String, Vec<u8>>>, // quarantined client uploads
}

impl SyncTransport for FakeServer {
    async fn push(&self, batch: &PushBatch) -> anyhow::Result<()> {
        if self.fail_push.load(Ordering::SeqCst) {
            anyhow::bail!("HTTP 503 server unavailable");
        }
        self.pushes.lock().unwrap().push(batch.clone());
        Ok(())
    }
    async fn upload_object(&self, kind: ObjectKind, entity_id: &str, bytes: Vec<u8>, sha256: &str) -> anyhow::Result<String> {
        assert_eq!(sha256_hex(&bytes), sha256, "hash must describe the uploaded bytes");
        let key = format!("{}/{entity_id}", kind.as_str());
        self.objects.lock().unwrap().insert(key.clone(), bytes);
        Ok(key)
    }
    async fn pull(&self) -> anyhow::Result<PullResponse> {
        Ok(self.pull.lock().unwrap().clone())
    }
    async fn ack(&self, ack: &AckRequest) -> anyhow::Result<()> {
        self.acks.lock().unwrap().push(ack.clone());
        Ok(())
    }
    async fn download_upload(&self, id: &str) -> anyhow::Result<Vec<u8>> {
        self.uploads.lock().unwrap().get(id).cloned().ok_or_else(|| anyhow::anyhow!("HTTP 404"))
    }
}

impl FakeServer {
    fn last_batch(&self) -> PushBatch {
        self.pushes.lock().unwrap().last().cloned().expect("a batch was pushed")
    }
    fn push_count(&self) -> usize {
        self.pushes.lock().unwrap().len()
    }
}

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

struct Fx {
    pool: SqlitePool,
    vault: tempfile::TempDir,
    key: [u8; 32],
    server: FakeServer,
}

impl Fx {
    fn engine(&self) -> Engine<'_, FakeServer> {
        Engine { pool: &self.pool, vault_dir: self.vault.path(), vault_key: &self.key, transport: &self.server }
    }
    async fn exec(&self, sql: &str) {
        sqlx::query(sql).execute(&self.pool).await.unwrap_or_else(|e| panic!("{e}\n{sql}"));
    }
    async fn outbox(&self) -> i64 {
        q::count_outbox(&self.pool).await.unwrap()
    }
    /// Put bytes in the vault and register a document row.
    async fn document(&self, id: &str, matter: &str, filename: &str, bytes: &[u8], shared: bool) {
        let path = vault::encrypt_to_vault(self.vault.path(), &self.key, bytes, matter, id).unwrap();
        sqlx::query("INSERT INTO documents (id, matter_id, filename, mime_type, vault_path, is_shared_with_client, file_size_bytes)
                     VALUES (?, ?, ?, 'application/octet-stream', ?, ?, ?)")
            .bind(id).bind(matter).bind(filename).bind(path).bind(shared as i64).bind(bytes.len() as i64)
            .execute(&self.pool).await.unwrap();
    }
}

/// JPEG with an EXIF segment naming the author — must be stripped before upload.
fn jpeg_with_exif() -> Vec<u8> {
    let mut j = vec![0xFF, 0xD8];
    let seg = |m: u8, p: &[u8]| {
        let mut v = vec![0xFF, m];
        v.extend_from_slice(&((p.len() + 2) as u16).to_be_bytes());
        v.extend_from_slice(p);
        v
    };
    j.extend(seg(0xE0, b"JFIF\0\x01\x01\0\0\x01\0\x01\0\0"));
    j.extend(seg(0xE1, b"Exif\0\0Artist Sree Lakshmi Menon GPS 28.61N"));
    j.extend(seg(0xDB, &[0u8; 65]));
    j.extend(seg(0xDA, &[1, 1, 0, 0, 63, 0]));
    j.extend_from_slice(&[0x12, 0x34, 0xFF, 0xD9]);
    j
}

const LEGACY_DOC: &[u8] = b"\xD0\xCF\x11\xE0\xA1\xB1\x1A\xE1legacy word file by Kajal Thakur";

/// c1 has data of every kind, some of it private; c2 has no portal at all.
/// Sync is enabled before any data exists, so the triggers see every write.
async fn fixture() -> Fx {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("src/db/migrations").run(&pool).await.unwrap();
    let mut key = [0u8; 32];
    key[0] = 7;
    let fx = Fx { pool, vault: tempfile::tempdir().unwrap(), key, server: FakeServer::default() };

    q::set_server_url(&fx.pool, Some("https://sync.example")).await.unwrap();
    q::set_enabled(&fx.pool, true).await.unwrap();

    for sql in [
        "INSERT INTO users (id, name, email, role, password_hash) VALUES ('u1', 'Sree Lakshmi Menon', 'slm@firm.in', 'Partner', 'x')",
        "INSERT INTO clients (id, name, notes, gstin) VALUES ('c1', 'Acme Corp', 'slow payer, push for advance', '07AAAAA0000A1Z5')",
        "INSERT INTO clients (id, name) VALUES ('c2', 'Quiet Ltd')",
        "INSERT INTO matters (id, client_id, title, matter_type, opened_date, responsible_partner_id, internal_notes, client_notes)
         VALUES ('M-1', 'c1', 'PETALVEDA mark', 'Trademark', '2026-01-01', 'u1', 'STRATEGY: weak prior art', 'Filed, awaiting exam')",
        "INSERT INTO matters (id, client_id, title, matter_type, opened_date) VALUES ('M-2', 'c2', 'Quiet matter', 'Patent', '2026-01-01')",
        "INSERT INTO deadlines (id, matter_id, docketing_event, event_type, due_date, is_client_visible, notes)
         VALUES ('d-stat', 'M-1', 'Renewal', 'Statutory', '2027-01-01', 1, 'consider opposing')",
        "INSERT INTO deadlines (id, matter_id, docketing_event, event_type, due_date, is_client_visible)
         VALUES ('d-proc', 'M-1', 'Internal review', 'Procedural', '2026-06-01', 0)",
        "INSERT INTO deadlines (id, matter_id, docketing_event, event_type, due_date, is_client_visible)
         VALUES ('d-quiet', 'M-2', 'FER response', 'Statutory', '2026-09-01', 1)",
        "INSERT INTO ip_assets (id, matter_id, asset_type, title, classes) VALUES ('a1', 'M-1', 'Trademark', 'PETALVEDA', '[3]')",
        "INSERT INTO invoices (id, client_id, status, invoice_date, created_by, total_with_tax) VALUES ('INV-D', 'c1', 'Draft', '2026-03-01', 'u1', 999)",
        "INSERT INTO invoices (id, client_id, status, invoice_date, created_by, total_with_tax, amount_paid)
         VALUES ('INV-S', 'c1', 'Sent', '2026-02-01', 'u1', 11800.004, 5000)",
        "INSERT INTO payments (id, invoice_id, amount, payment_date, recorded_by) VALUES ('p1', 'INV-S', 5000, '2026-02-10', 'u1')",
        "INSERT INTO time_entries (id, matter_id, user_id, date, hours, rate_per_hour, description)
         VALUES ('t1', 'M-1', 'u1', '2026-01-15', 2.0, 9000, 'called opposing counsel')",
    ] {
        fx.exec(sql).await;
    }
    fx.document("doc-shared", "M-1", "certificate.jpg", &jpeg_with_exif(), false).await;
    fx.document("doc-private", "M-1", "strategy-memo.jpg", &jpeg_with_exif(), false).await;
    fx.exec("UPDATE documents SET is_shared_with_client = 1 WHERE id = 'doc-shared'").await;
    fx
}

async fn invite(fx: &Fx, id: &str, client: &str) {
    sqlx::query("INSERT INTO portal_users (id, client_id, full_name, email, invited_by) VALUES (?, ?, 'Director', ?, 'u1')")
        .bind(id).bind(client).bind(format!("{id}@{client}.example"))
        .execute(&fx.pool).await.unwrap();
}

fn upsert_ids(batch: &PushBatch) -> Vec<String> {
    batch.items.iter().filter_map(|i| match i {
        PushItem::Upsert { record } => Some(format!("{}:{}", record.entity().as_str(), record.id())),
        _ => None,
    }).collect()
}

fn delete_ids(batch: &PushBatch) -> Vec<String> {
    batch.items.iter().filter_map(|i| match i {
        PushItem::Delete { entity, id } => Some(format!("{}:{id}", entity.as_str())),
        _ => None,
    }).collect()
}

// ---------------------------------------------------------------------------
// Push
// ---------------------------------------------------------------------------

#[tokio::test]
async fn clients_without_a_portal_never_reach_the_server() {
    let fx = fixture().await;
    assert!(fx.outbox().await > 0, "triggers queued the writes");
    let report = fx.engine().push_once().await.unwrap();
    assert_eq!(report.pushed, 0);
    assert_eq!(fx.server.push_count(), 0, "nothing is sent — not even a tombstone with an id");
    assert!(fx.server.objects.lock().unwrap().is_empty(), "no document bytes left the machine");
    assert_eq!(fx.outbox().await, 0, "the outbox is cleared once decided");
}

#[tokio::test]
async fn first_invite_pushes_a_full_snapshot_of_visible_data_only() {
    let fx = fixture().await;
    fx.engine().push_once().await.unwrap();
    invite(&fx, "pu1", "c1").await;
    let report = fx.engine().push_once().await.unwrap();
    assert_eq!(report.deferred, 0);

    let batch = fx.server.last_batch();
    let mut got = upsert_ids(&batch);
    got.sort();
    let mut want = vec!["Client:c1", "PortalUser:pu1", "Matter:M-1", "Deadline:d-stat", "IpAsset:a1",
                        "Document:doc-shared", "Invoice:INV-S", "Payment:p1"];
    want.sort();
    assert_eq!(got, want, "hidden deadline, private document, draft invoice and the other client stay home");
    assert!(delete_ids(&batch).is_empty());

    // Parents before children.
    let pos = |k: &str| batch.items.iter().position(|i| matches!(i, PushItem::Upsert { record } if format!("{}:{}", record.entity().as_str(), record.id()) == k)).unwrap();
    assert!(pos("Client:c1") < pos("Matter:M-1"));
    assert!(pos("Matter:M-1") < pos("Deadline:d-stat"));
    assert!(pos("Invoice:INV-S") < pos("Payment:p1"));

    let json = serde_json::to_string(&batch).unwrap();
    for secret in ["STRATEGY", "consider opposing", "slow payer", "07AAAAA", "Internal review", "strategy-memo",
                   "opposing counsel", "9000", "vault", ".enc", "INV-D", "Quiet", "slm@firm.in"] {
        assert!(!json.contains(secret), "{secret:?} leaked into the batch:\n{json}");
    }
    assert!(json.contains("\"11800.00\""), "money is rounded to paise:\n{json}");
    assert!(json.contains("\"next_deadline_event\":\"Renewal\""), "matter summary uses the visible deadline");

    // The shared document went up CLEANED.
    let objects = fx.server.objects.lock().unwrap();
    let bytes = objects.get("Document/doc-shared").expect("shared document uploaded");
    assert!(!String::from_utf8_lossy(bytes).contains("Sree"), "EXIF author must be stripped before upload");
    assert_eq!(objects.len(), 1, "the private document was never uploaded");
}

#[tokio::test]
async fn hiding_unsharing_and_drafting_become_tombstones() {
    let fx = fixture().await;
    invite(&fx, "pu1", "c1").await;
    fx.engine().push_once().await.unwrap();

    fx.exec("UPDATE deadlines SET is_client_visible = 0 WHERE id = 'd-stat'").await;
    fx.exec("UPDATE documents SET is_shared_with_client = 0 WHERE id = 'doc-shared'").await;
    fx.exec("UPDATE invoices SET status = 'Draft' WHERE id = 'INV-S'").await;
    fx.engine().push_once().await.unwrap();

    let batch = fx.server.last_batch();
    let mut deletes = delete_ids(&batch);
    deletes.sort();
    // The payment needs no tombstone of its own: the mirror cascades it with its invoice.
    assert_eq!(deletes, vec!["Deadline:d-stat", "Document:doc-shared", "Invoice:INV-S"],
        "each change that hides data sends a tombstone");
    // The matter summary is refreshed without the hidden deadline.
    let json = serde_json::to_string(&batch).unwrap();
    assert!(json.contains("\"Matter\"") && json.contains("\"next_deadline_date\":null"));

    // Nothing left to say.
    let before = fx.server.push_count();
    fx.engine().push_once().await.unwrap();
    assert_eq!(fx.server.push_count(), before);
}

#[tokio::test]
async fn private_edits_and_urgency_refresh_do_not_enqueue() {
    let fx = fixture().await;
    invite(&fx, "pu1", "c1").await;
    fx.engine().push_once().await.unwrap();
    assert_eq!(fx.outbox().await, 0);

    fx.exec("UPDATE matters SET internal_notes = 'new strategy', tags = '[\"vip\"]' WHERE id = 'M-1'").await;
    fx.exec("UPDATE deadlines SET notes = 'more strategy', urgency = 'Critical'").await;
    fx.exec("UPDATE clients SET notes = 'x', gstin = 'y' WHERE id = 'c1'").await;
    fx.exec("UPDATE time_entries SET description = 'z'").await;
    fx.exec("UPDATE documents SET description = 'only private doc changed' WHERE id = 'doc-private'").await;
    assert_eq!(fx.outbox().await, 0, "changes no client can see must not even wake the engine");
}

#[tokio::test]
async fn failed_push_keeps_every_row_and_records_the_error() {
    let fx = fixture().await;
    invite(&fx, "pu1", "c1").await;
    let queued = fx.outbox().await;
    fx.server.fail_push.store(true, Ordering::SeqCst);

    assert!(fx.engine().push_once().await.is_err());
    assert_eq!(fx.outbox().await, queued, "never dropped");
    assert_eq!(q::max_outbox_attempts(&fx.pool).await.unwrap(), 1);
    assert!(q::get_state(&fx.pool).await.unwrap().last_error.unwrap().contains("503"));
    assert_eq!(q::mirrored_client(&fx.pool, "Client", "c1").await.unwrap(), None, "index only moves on ack");

    fx.server.fail_push.store(false, Ordering::SeqCst);
    fx.engine().push_once().await.unwrap();
    assert_eq!(fx.outbox().await, 0);
    assert!(q::get_state(&fx.pool).await.unwrap().last_error.is_none());
    assert_eq!(q::mirrored_client(&fx.pool, "Client", "c1").await.unwrap().as_deref(), Some("c1"));
}

#[tokio::test]
async fn a_document_that_cannot_be_cleaned_is_refused_but_does_not_block_the_rest() {
    let fx = fixture().await;
    invite(&fx, "pu1", "c1").await;
    fx.engine().push_once().await.unwrap();

    fx.document("doc-legacy", "M-1", "old-opinion.doc", LEGACY_DOC, false).await;
    fx.exec("UPDATE documents SET is_shared_with_client = 1 WHERE id = 'doc-legacy'").await;
    fx.exec("UPDATE matters SET title = 'PETALVEDA word mark' WHERE id = 'M-1'").await;
    let report = fx.engine().push_once().await.unwrap();

    assert_eq!(report.deferred, 1);
    let batch = fx.server.last_batch();
    assert_eq!(upsert_ids(&batch), vec!["Matter:M-1"], "the rest of the batch still went");
    assert!(!fx.server.objects.lock().unwrap().keys().any(|k| k.contains("legacy")), "legacy bytes never uploaded");

    let rows = q::pending_outbox(&fx.pool, 10).await.unwrap();
    assert_eq!(rows.len(), 1, "kept for the attorney to see");
    assert!(rows[0].last_error.as_deref().unwrap().contains("refusing to share"), "{:?}", rows[0].last_error);

    // The attorney sees which document, on which matter, and why.
    let issues = q::outbox_issues(&fx.pool, 50).await.unwrap();
    assert_eq!(issues.len(), 1, "{issues:?}");
    assert_eq!(issues[0].entity_type, "Document");
    assert_eq!(issues[0].label.as_deref(), Some("old-opinion.doc"));
    assert_eq!(issues[0].matter_id.as_deref(), Some("M-1"));
    assert!(issues[0].last_error.contains("refusing to share"));

    // Unsharing resolves it: the tombstone is skipped (never mirrored) and the row clears.
    fx.exec("UPDATE documents SET is_shared_with_client = 0 WHERE id = 'doc-legacy'").await;
    fx.engine().push_once().await.unwrap();
    assert!(q::outbox_issues(&fx.pool, 50).await.unwrap().is_empty());
    assert_eq!(fx.outbox().await, 0);
}

#[tokio::test]
async fn revoking_the_last_portal_user_removes_the_client_from_the_mirror() {
    let fx = fixture().await;
    invite(&fx, "pu1", "c1").await;
    fx.engine().push_once().await.unwrap();

    fx.exec("UPDATE portal_users SET status = 'Revoked' WHERE id = 'pu1'").await;
    fx.engine().push_once().await.unwrap();

    let batch = fx.server.last_batch();
    assert!(delete_ids(&batch).contains(&"Client:c1".to_string()), "{batch:?}");
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sync_mirror_index WHERE client_id = 'c1'")
        .fetch_one(&fx.pool).await.unwrap();
    assert_eq!(left, 0, "mirror cascades; index follows");

    // Further edits to that client no longer reach the server.
    let before = fx.server.push_count();
    fx.exec("UPDATE matters SET title = 'renamed' WHERE id = 'M-1'").await;
    fx.engine().push_once().await.unwrap();
    assert_eq!(fx.server.push_count(), before);
}

#[tokio::test]
async fn disabled_sync_is_silent_and_enabling_enqueues_a_snapshot() {
    let fx = fixture().await;
    invite(&fx, "pu1", "c1").await;
    fx.engine().push_once().await.unwrap();

    q::set_enabled(&fx.pool, false).await.unwrap();
    fx.exec("UPDATE matters SET title = 'changed while offline' WHERE id = 'M-1'").await;
    assert_eq!(fx.outbox().await, 0, "triggers are silent while sync is off");

    q::set_enabled(&fx.pool, true).await.unwrap();
    assert_eq!(fx.outbox().await, 1, "one snapshot request per portal-enabled client");
    fx.engine().push_once().await.unwrap();
    assert!(serde_json::to_string(&fx.server.last_batch()).unwrap().contains("changed while offline"));
}

#[tokio::test]
async fn sync_cannot_be_enabled_without_a_server_url() {
    let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
    sqlx::migrate!("src/db/migrations").run(&pool).await.unwrap();
    assert!(q::set_enabled(&pool, true).await.is_err());
}

#[test]
fn items_are_deduplicated_and_ordered() {
    let c = |id: &str| PushItem::Upsert { record: Record::Client(ClientPublic { id: id.into(), name: "n".into() }) };
    let del = |e: EntityType, id: &str| PushItem::Delete { entity: e, id: id.into() };
    let items = vec![del(EntityType::Matter, "m"), c("c1"), del(EntityType::Deadline, "d"), c("c1"), del(EntityType::Client, "c9")];
    let out = order_items(items);
    assert_eq!(out.len(), 4, "duplicate client collapsed");
    assert!(matches!(&out[0], PushItem::Upsert { .. }));
    // Deletes: children first.
    let order: Vec<_> = out[1..].iter().map(|i| i.key().0).collect();
    assert_eq!(order, vec![EntityType::Deadline, EntityType::Matter, EntityType::Client]);
}

#[test]
fn backoff_grows_and_caps() {
    assert_eq!(backoff(0), PUSH_INTERVAL);
    assert_eq!(backoff(1), Duration::from_secs(60));
    assert_eq!(backoff(2), Duration::from_secs(120));
    assert_eq!(backoff(4), Duration::from_secs(480));
    assert_eq!(backoff(50), Duration::from_secs(1800));
}

// ---------------------------------------------------------------------------
// Pull + ingest
// ---------------------------------------------------------------------------

fn inbound_upload(id: &str, client: &str, scan: &str, sha: &str) -> InboundUpload {
    InboundUpload {
        id: id.into(), client_id: client.into(), portal_user_id: "pu1".into(), matter_id: Some("M-1".into()),
        filename: "../../etc/scan.jpg".into(), mime_type: "image/jpeg".into(), file_size_bytes: 10,
        sha256: sha.into(), scan_status: scan.into(), uploaded_at: "2026-12-16T10:00:00Z".into(),
    }
}

#[tokio::test]
async fn pull_records_input_and_acknowledges_it() {
    let fx = fixture().await;
    invite(&fx, "pu1", "c1").await;
    let photo = jpeg_with_exif();
    let sha = sha256_hex(&photo);
    *fx.server.pull.lock().unwrap() = PullResponse {
        uploads: vec![
            inbound_upload("up-clean", "c1", "Clean", &sha),
            inbound_upload("up-virus", "c1", "Infected", &sha),
            inbound_upload("up-ghost", "c-unknown", "Clean", &sha),
        ],
        disputes: vec![
            InboundDispute { id: "dis-1".into(), client_id: "c1".into(), portal_user_id: "pu1".into(),
                             invoice_id: "INV-S".into(), reason: "GST looks wrong".into(), raised_at: "2026-12-16T10:00:00Z".into() },
            InboundDispute { id: "dis-x".into(), client_id: "c2".into(), portal_user_id: "pu1".into(),
                             invoice_id: "INV-S".into(), reason: "probe".into(), raised_at: "2026-12-16T10:00:00Z".into() },
        ],
        logins: vec![InboundLogin { id: "l1".into(), portal_user_id: "pu1".into(), client_id: "c1".into(),
                                    logged_in_at: "2026-12-16 10:00:00".into() }],
    };

    let report = fx.engine().pull_once().await.unwrap();
    assert_eq!((report.new_uploads, report.new_disputes, report.logins), (1, 1, 1));

    let pending = q::list_pending_uploads(&fx.pool).await.unwrap();
    assert_eq!(pending.iter().map(|u| u.id.as_str()).collect::<Vec<_>>(), vec!["up-clean"]);
    let virus = q::get_upload(&fx.pool, "up-virus").await.unwrap().unwrap();
    assert_eq!(virus.status, "Rejected");

    let disputes = q::list_disputes(&fx.pool, None).await.unwrap();
    assert_eq!(disputes.len(), 1, "a dispute on another client's invoice is not recorded");

    let ack = fx.server.acks.lock().unwrap().last().cloned().unwrap();
    let mut acked: Vec<_> = ack.uploads.iter().map(|a| format!("{}={}", a.id, a.status)).collect();
    acked.sort();
    assert_eq!(acked, vec!["up-ghost=Rejected", "up-virus=Rejected"], "clean upload waits for an attorney");
    assert_eq!(ack.disputes.len(), 2);
    assert_eq!(ack.logins, vec!["l1"]);

    let login: Option<String> = sqlx::query_scalar("SELECT last_login_at FROM portal_users WHERE id = 'pu1'")
        .fetch_one(&fx.pool).await.unwrap();
    assert!(login.is_some());

    // Pulling again is idempotent.
    fx.engine().pull_once().await.unwrap();
    assert_eq!(q::list_disputes(&fx.pool, None).await.unwrap().len(), 1);
}

#[tokio::test]
async fn ingest_verifies_hash_cleans_and_vaults_the_upload() {
    let fx = fixture().await;
    invite(&fx, "pu1", "c1").await;
    let photo = jpeg_with_exif();
    let good_sha = sha256_hex(&photo);
    fx.server.uploads.lock().unwrap().insert("up-ok".into(), photo.clone());
    fx.server.uploads.lock().unwrap().insert("up-tampered".into(), b"different bytes".to_vec());
    *fx.server.pull.lock().unwrap() = PullResponse {
        uploads: vec![inbound_upload("up-ok", "c1", "Clean", &good_sha), inbound_upload("up-tampered", "c1", "Clean", &good_sha)],
        ..Default::default()
    };
    fx.engine().pull_once().await.unwrap();

    // Wrong client's matter is refused before any download.
    let err = fx.engine().ingest_upload("up-ok", "M-2").await.unwrap_err();
    assert!(err.to_string().contains("different client"), "{err}");

    let doc = fx.engine().ingest_upload("up-ok", "M-1").await.unwrap();
    assert_eq!(doc.uploaded_by, "client:pu1");
    assert_eq!(doc.filename, "scan.jpg", "path components stripped from the client's filename");
    assert_eq!(doc.mime_type, "image/jpeg");
    assert_eq!(doc.is_shared_with_client, 0);
    let stored = vault::decrypt_from_vault(fx.vault.path(), &fx.key, &doc.vault_path).unwrap();
    assert!(!String::from_utf8_lossy(&stored).contains("GPS"), "inbound files are cleaned too");
    assert_eq!(q::get_upload(&fx.pool, "up-ok").await.unwrap().unwrap().status, "Ingested");
    assert!(fx.engine().ingest_upload("up-ok", "M-1").await.is_err(), "cannot ingest twice");

    let err = fx.engine().ingest_upload("up-tampered", "M-1").await.unwrap_err();
    assert!(err.to_string().contains("hash"), "{err}");
    assert_eq!(q::get_upload(&fx.pool, "up-tampered").await.unwrap().unwrap().status, "Rejected");
    let last_ack = fx.server.acks.lock().unwrap().last().cloned().unwrap();
    assert_eq!(last_ack.uploads[0].status, "Rejected");
}

#[test]
fn filenames_are_sanitised() {
    assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
    assert_eq!(sanitize_filename("C:\\Users\\x\\scan.pdf"), "scan.pdf");
    assert_eq!(sanitize_filename(".hidden"), "hidden");
    assert_eq!(sanitize_filename("a\u{0}b\nc.pdf"), "abc.pdf");
    assert_eq!(sanitize_filename(""), "client-upload");
}
