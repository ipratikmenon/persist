// Sync query layer — Phase 2 Module 5 Step 3a.
//
// SECURITY: the `*Src` row types and the SELECTs that fill them are the first
// half of the allow-list (spec §5.1). Every SELECT names its columns; there is
// no `SELECT *` here, so a column added to a desktop table cannot reach the
// sync engine until someone adds it to a query below AND to the projection in
// services/sync_engine/projection.rs. Treat changes here as security-relevant.
//
// `DocumentSrc::vault_path` and `InvoiceSrc::pdf_doc_id` are needed to fetch
// bytes for upload; the projection never copies them into a payload.

use sqlx::SqlitePool;

// ---------------------------------------------------------------------------
// Source rows (allow-listed columns only)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ClientSrc {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PortalUserSrc {
    pub id: String,
    pub client_id: String,
    pub full_name: String,
    pub email: String,
    pub phone: Option<String>,
    pub status: String,
    pub last_login_at: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct MatterSrc {
    pub id: String,
    pub client_id: String,
    pub title: String,
    pub matter_type: String,
    pub status: String,
    pub opened_date: String,
    pub forum: Option<String>,
    pub jurisdiction: String,
    pub client_notes: Option<String>,
    /// Display name of the responsible partner — never the user id.
    pub responsible_attorney: Option<String>,
    /// Earliest pending, client-visible deadline.
    pub next_deadline_date: Option<String>,
    pub next_deadline_event: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DeadlineSrc {
    pub id: String,
    pub client_id: String,
    pub matter_id: String,
    pub docketing_event: String,
    pub due_date: String,
    pub status: String,
    pub is_client_visible: i64,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct IpAssetSrc {
    pub id: String,
    pub client_id: String,
    pub matter_id: String,
    pub asset_type: String,
    pub title: String,
    pub application_number: Option<String>,
    pub registration_number: Option<String>,
    pub filing_date: Option<String>,
    pub registration_date: Option<String>,
    pub expiry_date: Option<String>,
    pub status: String,
    pub classes: String,
    pub jurisdiction: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DocumentSrc {
    pub id: String,
    pub client_id: String,
    pub matter_id: String,
    pub filename: String,
    pub category: String,
    pub mime_type: String,
    pub file_size_bytes: i64,
    pub version: i64,
    pub description: Option<String>,
    pub created_at: String,
    pub is_shared_with_client: i64,
    /// For fetching bytes only — NEVER projected.
    pub vault_path: String,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct InvoiceSrc {
    pub id: String,
    pub client_id: String,
    pub status: String,
    pub invoice_date: String,
    pub due_date: Option<String>,
    pub subtotal: f64,
    pub cgst_amount: f64,
    pub sgst_amount: f64,
    pub igst_amount: f64,
    pub total_with_tax: f64,
    pub amount_paid: f64,
    pub notes: Option<String>,
    /// For fetching the PDF bytes only — NEVER projected.
    pub pdf_doc_id: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PaymentSrc {
    pub id: String,
    pub client_id: String,
    pub invoice_id: String,
    pub invoice_status: String,
    pub amount: f64,
    pub payment_date: String,
    pub method: String,
    pub reference: Option<String>,
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct NotificationSrc {
    pub id: String,
    pub client_id: String,
    pub kind: String,
    pub title: String,
    pub body: Option<String>,
    pub matter_id: Option<String>,
    pub created_at: String,
}

// ---------------------------------------------------------------------------
// Source fetchers
// ---------------------------------------------------------------------------

pub async fn client_src(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<ClientSrc>> {
    Ok(sqlx::query_as::<_, ClientSrc>("SELECT id, name FROM clients WHERE id = ?")
        .bind(id).fetch_optional(pool).await?)
}

const PORTAL_USER_COLS: &str = "id, client_id, full_name, email, phone, status, last_login_at";

pub async fn portal_user_src(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<PortalUserSrc>> {
    Ok(sqlx::query_as::<_, PortalUserSrc>(&format!("SELECT {PORTAL_USER_COLS} FROM portal_users WHERE id = ?"))
        .bind(id).fetch_optional(pool).await?)
}

const MATTER_SELECT: &str = "
    SELECT m.id, m.client_id, m.title, m.matter_type, m.status, m.opened_date, m.forum,
           m.jurisdiction, m.client_notes,
           u.name AS responsible_attorney,
           (SELECT d.due_date FROM deadlines d
             WHERE d.matter_id = m.id AND d.is_client_visible = 1 AND d.status = 'Pending'
             ORDER BY d.due_date LIMIT 1) AS next_deadline_date,
           (SELECT d.docketing_event FROM deadlines d
             WHERE d.matter_id = m.id AND d.is_client_visible = 1 AND d.status = 'Pending'
             ORDER BY d.due_date LIMIT 1) AS next_deadline_event
    FROM matters m
    LEFT JOIN users u ON u.id = m.responsible_partner_id";

pub async fn matter_src(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<MatterSrc>> {
    Ok(sqlx::query_as::<_, MatterSrc>(&format!("{MATTER_SELECT} WHERE m.id = ?"))
        .bind(id).fetch_optional(pool).await?)
}

const DEADLINE_SELECT: &str = "
    SELECT d.id, m.client_id, d.matter_id, d.docketing_event, d.due_date, d.status, d.is_client_visible
    FROM deadlines d JOIN matters m ON m.id = d.matter_id";

pub async fn deadline_src(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<DeadlineSrc>> {
    Ok(sqlx::query_as::<_, DeadlineSrc>(&format!("{DEADLINE_SELECT} WHERE d.id = ?"))
        .bind(id).fetch_optional(pool).await?)
}

const IP_ASSET_SELECT: &str = "
    SELECT a.id, m.client_id, a.matter_id, a.asset_type, a.title, a.application_number,
           a.registration_number, a.filing_date, a.registration_date, a.expiry_date,
           a.status, a.classes, a.jurisdiction
    FROM ip_assets a JOIN matters m ON m.id = a.matter_id";

pub async fn ip_asset_src(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<IpAssetSrc>> {
    Ok(sqlx::query_as::<_, IpAssetSrc>(&format!("{IP_ASSET_SELECT} WHERE a.id = ?"))
        .bind(id).fetch_optional(pool).await?)
}

const DOCUMENT_SELECT: &str = "
    SELECT d.id, m.client_id, d.matter_id, d.filename, d.category, d.mime_type, d.file_size_bytes,
           d.version, d.description, d.created_at, d.is_shared_with_client, d.vault_path
    FROM documents d JOIN matters m ON m.id = d.matter_id";

pub async fn document_src(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<DocumentSrc>> {
    Ok(sqlx::query_as::<_, DocumentSrc>(&format!("{DOCUMENT_SELECT} WHERE d.id = ?"))
        .bind(id).fetch_optional(pool).await?)
}

const INVOICE_SELECT: &str = "
    SELECT id, client_id, status, invoice_date, due_date, subtotal, cgst_amount, sgst_amount,
           igst_amount, total_with_tax, amount_paid, notes, pdf_doc_id
    FROM invoices";

pub async fn invoice_src(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<InvoiceSrc>> {
    Ok(sqlx::query_as::<_, InvoiceSrc>(&format!("{INVOICE_SELECT} WHERE id = ?"))
        .bind(id).fetch_optional(pool).await?)
}

const PAYMENT_SELECT: &str = "
    SELECT p.id, i.client_id, p.invoice_id, i.status AS invoice_status, p.amount, p.payment_date,
           p.method, p.reference
    FROM payments p JOIN invoices i ON i.id = p.invoice_id";

pub async fn payment_src(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<PaymentSrc>> {
    Ok(sqlx::query_as::<_, PaymentSrc>(&format!("{PAYMENT_SELECT} WHERE p.id = ?"))
        .bind(id).fetch_optional(pool).await?)
}

const NOTIFICATION_SELECT: &str =
    "SELECT id, client_id, kind, title, body, matter_id, created_at FROM portal_notifications";

pub async fn notification_src(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<NotificationSrc>> {
    Ok(sqlx::query_as::<_, NotificationSrc>(&format!("{NOTIFICATION_SELECT} WHERE id = ?"))
        .bind(id).fetch_optional(pool).await?)
}

/// A client's data leaves the machine only while it has at least one portal
/// user who is not Revoked. Clients without a portal are never mirrored at all.
pub async fn client_portal_enabled(pool: &SqlitePool, client_id: &str) -> anyhow::Result<bool> {
    let n: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM portal_users WHERE client_id = ? AND status <> 'Revoked'",
    )
    .bind(client_id).fetch_one(pool).await?;
    Ok(n > 0)
}

/// Every entity id belonging to a client, for a full snapshot push.
/// Eligibility (visible / shared / non-draft) is re-checked per entity by the engine.
#[derive(Debug, Default)]
pub struct ClientEntityIds {
    pub portal_users: Vec<String>,
    pub matters: Vec<String>,
    pub deadlines: Vec<String>,
    pub ip_assets: Vec<String>,
    pub documents: Vec<String>,
    pub invoices: Vec<String>,
    pub payments: Vec<String>,
    pub notifications: Vec<String>,
}

pub async fn client_entity_ids(pool: &SqlitePool, client_id: &str) -> anyhow::Result<ClientEntityIds> {
    async fn ids(pool: &SqlitePool, sql: &str, client_id: &str) -> anyhow::Result<Vec<String>> {
        Ok(sqlx::query_scalar(sql).bind(client_id).fetch_all(pool).await?)
    }
    Ok(ClientEntityIds {
        portal_users: ids(pool, "SELECT id FROM portal_users WHERE client_id = ? ORDER BY id", client_id).await?,
        matters: ids(pool, "SELECT id FROM matters WHERE client_id = ? ORDER BY id", client_id).await?,
        deadlines: ids(pool,
            "SELECT d.id FROM deadlines d JOIN matters m ON m.id = d.matter_id
             WHERE m.client_id = ? AND d.is_client_visible = 1 ORDER BY d.id", client_id).await?,
        ip_assets: ids(pool,
            "SELECT a.id FROM ip_assets a JOIN matters m ON m.id = a.matter_id
             WHERE m.client_id = ? ORDER BY a.id", client_id).await?,
        documents: ids(pool,
            "SELECT d.id FROM documents d JOIN matters m ON m.id = d.matter_id
             WHERE m.client_id = ? AND d.is_shared_with_client = 1 ORDER BY d.id", client_id).await?,
        invoices: ids(pool,
            "SELECT id FROM invoices WHERE client_id = ? AND status <> 'Draft' ORDER BY id", client_id).await?,
        payments: ids(pool,
            "SELECT p.id FROM payments p JOIN invoices i ON i.id = p.invoice_id
             WHERE i.client_id = ? AND i.status <> 'Draft' ORDER BY p.id", client_id).await?,
        notifications: ids(pool,
            "SELECT id FROM portal_notifications WHERE client_id = ? ORDER BY created_at", client_id).await?,
    })
}

// ---------------------------------------------------------------------------
// Outbox
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct OutboxRow {
    pub id: String,
    pub entity_type: String,
    pub entity_id: String,
    pub op: String,
    pub attempts: i64,
    pub last_error: Option<String>,
    pub created_at: String,
}

pub async fn enqueue(pool: &SqlitePool, entity_type: &str, entity_id: &str, op: &str) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO sync_outbox (id, entity_type, entity_id, op)
         VALUES (lower(hex(randomblob(16))), ?, ?, ?)",
    )
    .bind(entity_type).bind(entity_id).bind(op)
    .execute(pool).await?;
    Ok(())
}

/// Oldest-first batch of pending outbox rows.
pub async fn pending_outbox(pool: &SqlitePool, limit: i64) -> anyhow::Result<Vec<OutboxRow>> {
    Ok(sqlx::query_as::<_, OutboxRow>(
        "SELECT id, entity_type, entity_id, op, attempts, last_error, created_at
         FROM sync_outbox ORDER BY created_at, rowid LIMIT ?",
    )
    .bind(limit).fetch_all(pool).await?)
}

pub async fn count_outbox(pool: &SqlitePool) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar("SELECT COUNT(*) FROM sync_outbox").fetch_one(pool).await?)
}

pub async fn max_outbox_attempts(pool: &SqlitePool) -> anyhow::Result<i64> {
    Ok(sqlx::query_scalar("SELECT COALESCE(MAX(attempts), 0) FROM sync_outbox").fetch_one(pool).await?)
}

/// Remove rows the server has acknowledged.
pub async fn delete_outbox(pool: &SqlitePool, ids: &[String]) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    for id in ids {
        sqlx::query("DELETE FROM sync_outbox WHERE id = ?").bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// Record a failure on rows that stay queued (never dropped).
pub async fn fail_outbox(pool: &SqlitePool, ids: &[String], error: &str) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    for id in ids {
        sqlx::query(
            "UPDATE sync_outbox SET attempts = attempts + 1, last_error = ?, updated_at = datetime('now')
             WHERE id = ?",
        )
        .bind(error).bind(id).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

/// A queued change that has failed at least once, labelled for the attorney.
/// Local display only — never sent anywhere.
#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SyncIssueRow {
    pub entity_type: String,
    pub entity_id: String,
    /// Filename / deadline / matter title / client or person name, if the row still exists.
    pub label: Option<String>,
    /// Matter the item belongs to (documents, deadlines, matters), for navigation.
    pub matter_id: Option<String>,
    pub last_error: String,
    pub attempts: i64,
    pub updated_at: String,
}

/// Failed outbox entries, one per entity (latest error, most attempts), worst first.
pub async fn outbox_issues(pool: &SqlitePool, limit: i64) -> anyhow::Result<Vec<SyncIssueRow>> {
    Ok(sqlx::query_as::<_, SyncIssueRow>(
        "SELECT o.entity_type, o.entity_id,
                CASE o.entity_type
                    WHEN 'Document'   THEN (SELECT filename        FROM documents    WHERE id = o.entity_id)
                    WHEN 'Deadline'   THEN (SELECT docketing_event FROM deadlines    WHERE id = o.entity_id)
                    WHEN 'Matter'     THEN (SELECT title           FROM matters      WHERE id = o.entity_id)
                    WHEN 'Client'     THEN (SELECT name            FROM clients      WHERE id = o.entity_id)
                    WHEN 'PortalUser' THEN (SELECT full_name       FROM portal_users WHERE id = o.entity_id)
                    WHEN 'IpAsset'    THEN (SELECT title           FROM ip_assets    WHERE id = o.entity_id)
                END AS label,
                CASE o.entity_type
                    WHEN 'Document' THEN (SELECT matter_id FROM documents WHERE id = o.entity_id)
                    WHEN 'Deadline' THEN (SELECT matter_id FROM deadlines WHERE id = o.entity_id)
                    WHEN 'IpAsset'  THEN (SELECT matter_id FROM ip_assets WHERE id = o.entity_id)
                    WHEN 'Matter'   THEN o.entity_id
                END AS matter_id,
                o.last_error, o.attempts, o.updated_at
         FROM sync_outbox o
         WHERE o.last_error IS NOT NULL
           AND o.rowid = (SELECT o2.rowid FROM sync_outbox o2
                          WHERE o2.entity_type = o.entity_type AND o2.entity_id = o.entity_id
                            AND o2.last_error IS NOT NULL
                          ORDER BY o2.updated_at DESC, o2.rowid DESC LIMIT 1)
         ORDER BY o.attempts DESC, o.updated_at DESC
         LIMIT ?",
    )
    .bind(limit).fetch_all(pool).await?)
}

// ---------------------------------------------------------------------------
// sync_state
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct SyncStateRow {
    pub is_enabled: i64,
    pub server_url: Option<String>,
    pub last_pushed_at: Option<String>,
    pub last_pulled_at: Option<String>,
    pub last_error: Option<String>,
}

pub async fn get_state(pool: &SqlitePool) -> anyhow::Result<SyncStateRow> {
    Ok(sqlx::query_as::<_, SyncStateRow>(
        "SELECT is_enabled, server_url, last_pushed_at, last_pulled_at, last_error FROM sync_state WHERE id = 1",
    )
    .fetch_one(pool).await?)
}

pub async fn set_server_url(pool: &SqlitePool, url: Option<&str>) -> anyhow::Result<()> {
    sqlx::query("UPDATE sync_state SET server_url = ?, updated_at = datetime('now') WHERE id = 1")
        .bind(url).execute(pool).await?;
    Ok(())
}

/// Switch sync on or off. Switching ON in the same transaction enqueues the
/// full snapshot, so nothing written while it was off is missed.
pub async fn set_enabled(pool: &SqlitePool, enabled: bool) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    let was: i64 = sqlx::query_scalar("SELECT is_enabled FROM sync_state WHERE id = 1")
        .fetch_one(&mut *tx).await?;
    sqlx::query("UPDATE sync_state SET is_enabled = ?, updated_at = datetime('now') WHERE id = 1")
        .bind(enabled as i64).execute(&mut *tx).await?;
    if enabled && was == 0 {
        sqlx::query(
            "INSERT INTO sync_outbox (id, entity_type, entity_id, op)
             SELECT lower(hex(randomblob(16))), 'Client', client_id, 'Upsert'
             FROM portal_users WHERE status <> 'Revoked' GROUP BY client_id",
        )
        .execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}

pub async fn mark_pushed(pool: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query("UPDATE sync_state SET last_pushed_at = datetime('now'), last_error = NULL,
                 updated_at = datetime('now') WHERE id = 1")
        .execute(pool).await?;
    Ok(())
}

pub async fn mark_pulled(pool: &SqlitePool) -> anyhow::Result<()> {
    sqlx::query("UPDATE sync_state SET last_pulled_at = datetime('now'), updated_at = datetime('now') WHERE id = 1")
        .execute(pool).await?;
    Ok(())
}

pub async fn set_last_error(pool: &SqlitePool, error: &str) -> anyhow::Result<()> {
    sqlx::query("UPDATE sync_state SET last_error = ?, updated_at = datetime('now') WHERE id = 1")
        .bind(error).execute(pool).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Inbound: client uploads
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct ClientUploadRow {
    pub id: String,
    pub client_id: String,
    pub portal_user_id: Option<String>,
    pub matter_id: Option<String>,
    pub document_id: Option<String>,
    pub filename: String,
    pub sha256: String,
    pub mime_type: Option<String>,
    pub scan_status: Option<String>,
    pub status: String,
    pub rejection_reason: Option<String>,
    pub uploaded_at: String,
    pub ingested_at: Option<String>,
}

const UPLOAD_COLS: &str = "id, client_id, portal_user_id, matter_id, document_id, filename, sha256, mime_type,
     scan_status, status, rejection_reason, uploaded_at, ingested_at";

pub struct NewUpload<'a> {
    pub id: &'a str,
    pub client_id: &'a str,
    pub portal_user_id: Option<&'a str>,
    pub matter_id: Option<&'a str>,
    pub filename: &'a str,
    pub sha256: &'a str,
    pub mime_type: &'a str,
    pub scan_status: &'a str,
    pub uploaded_at: &'a str,
}

/// Record a pulled upload. Idempotent: a re-pulled id is ignored.
/// Returns true if the row is new.
pub async fn record_upload(pool: &SqlitePool, u: &NewUpload<'_>) -> anyhow::Result<bool> {
    let r = sqlx::query(
        "INSERT OR IGNORE INTO client_uploads
            (id, client_id, portal_user_id, matter_id, filename, sha256, mime_type, scan_status, uploaded_at)
         VALUES (?, ?,
                 (SELECT id FROM portal_users WHERE id = ? AND client_id = ?),
                 (SELECT id FROM matters WHERE id = ? AND client_id = ?),
                 ?, ?, ?, ?, ?)",
    )
    .bind(u.id).bind(u.client_id)
    .bind(u.portal_user_id).bind(u.client_id)
    .bind(u.matter_id).bind(u.client_id)
    .bind(u.filename).bind(u.sha256).bind(u.mime_type).bind(u.scan_status).bind(u.uploaded_at)
    .execute(pool).await?;
    Ok(r.rows_affected() == 1)
}

pub async fn get_upload(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<ClientUploadRow>> {
    Ok(sqlx::query_as::<_, ClientUploadRow>(&format!("SELECT {UPLOAD_COLS} FROM client_uploads WHERE id = ?"))
        .bind(id).fetch_optional(pool).await?)
}

pub async fn list_pending_uploads(pool: &SqlitePool) -> anyhow::Result<Vec<ClientUploadRow>> {
    Ok(sqlx::query_as::<_, ClientUploadRow>(&format!(
        "SELECT {UPLOAD_COLS} FROM client_uploads WHERE status = 'Pending' ORDER BY uploaded_at"))
        .fetch_all(pool).await?)
}

pub async fn mark_upload_ingested(pool: &SqlitePool, id: &str, document_id: &str, matter_id: &str) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE client_uploads SET status = 'Ingested', document_id = ?, matter_id = ?,
                ingested_at = datetime('now'), updated_at = datetime('now')
         WHERE id = ? AND status = 'Pending'",
    )
    .bind(document_id).bind(matter_id).bind(id).execute(pool).await?;
    Ok(())
}

pub async fn mark_upload_rejected(pool: &SqlitePool, id: &str, reason: &str) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE client_uploads SET status = 'Rejected', rejection_reason = ?, updated_at = datetime('now')
         WHERE id = ? AND status = 'Pending'",
    )
    .bind(reason).bind(id).execute(pool).await?;
    Ok(())
}

/// Uploads whose final status has not yet been acknowledged to the server.
/// (Ingested/Rejected rows are re-acked on every pull until the server stops
/// returning them — acks are idempotent.)
pub async fn decided_upload_ids(pool: &SqlitePool, ids: &[String]) -> anyhow::Result<Vec<(String, String, Option<String>)>> {
    let mut out = Vec::new();
    for id in ids {
        if let Some((status, reason)) = sqlx::query_as::<_, (String, Option<String>)>(
            "SELECT status, rejection_reason FROM client_uploads WHERE id = ? AND status <> 'Pending'",
        )
        .bind(id).fetch_optional(pool).await? {
            out.push((id.clone(), status, reason));
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Inbound: invoice disputes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct InvoiceDisputeRow {
    pub id: String,
    pub client_id: String,
    pub invoice_id: String,
    pub portal_user_id: Option<String>,
    pub reason: String,
    pub status: String,
    pub resolution: Option<String>,
    pub resolved_by: Option<String>,
    pub resolved_at: Option<String>,
    pub raised_at: String,
}

const DISPUTE_COLS: &str =
    "id, client_id, invoice_id, portal_user_id, reason, status, resolution, resolved_by, resolved_at, raised_at";

/// Record a pulled dispute. The invoice must exist AND belong to the same client;
/// otherwise nothing is recorded and false is returned.
pub async fn record_dispute(
    pool: &SqlitePool,
    id: &str,
    client_id: &str,
    invoice_id: &str,
    portal_user_id: &str,
    reason: &str,
    raised_at: &str,
) -> anyhow::Result<bool> {
    let owned: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM invoices WHERE id = ? AND client_id = ?")
        .bind(invoice_id).bind(client_id).fetch_one(pool).await?;
    if owned == 0 {
        return Ok(false);
    }
    sqlx::query(
        "INSERT OR IGNORE INTO invoice_disputes (id, client_id, invoice_id, portal_user_id, reason, raised_at)
         VALUES (?, ?, ?, (SELECT id FROM portal_users WHERE id = ? AND client_id = ?), ?, ?)",
    )
    .bind(id).bind(client_id).bind(invoice_id).bind(portal_user_id).bind(client_id).bind(reason).bind(raised_at)
    .execute(pool).await?;
    Ok(true)
}

pub async fn list_disputes(pool: &SqlitePool, status: Option<&str>) -> anyhow::Result<Vec<InvoiceDisputeRow>> {
    let rows = match status {
        Some(s) => sqlx::query_as::<_, InvoiceDisputeRow>(&format!(
                "SELECT {DISPUTE_COLS} FROM invoice_disputes WHERE status = ? ORDER BY raised_at DESC"))
            .bind(s).fetch_all(pool).await?,
        None => sqlx::query_as::<_, InvoiceDisputeRow>(&format!(
                "SELECT {DISPUTE_COLS} FROM invoice_disputes ORDER BY raised_at DESC"))
            .fetch_all(pool).await?,
    };
    Ok(rows)
}

pub async fn resolve_dispute(pool: &SqlitePool, id: &str, resolution: &str, user_id: &str) -> anyhow::Result<bool> {
    let r = sqlx::query(
        "UPDATE invoice_disputes SET status = 'Resolved', resolution = ?, resolved_by = ?,
                resolved_at = datetime('now'), updated_at = datetime('now')
         WHERE id = ? AND status = 'Open'",
    )
    .bind(resolution).bind(user_id).bind(id).execute(pool).await?;
    Ok(r.rows_affected() == 1)
}

// ---------------------------------------------------------------------------
// Inbound: portal logins
// ---------------------------------------------------------------------------

/// Advance last_login_at (never moves backwards). Does not enqueue a sync —
/// the outbox trigger deliberately ignores this column.
pub async fn record_login(pool: &SqlitePool, portal_user_id: &str, client_id: &str, at: &str) -> anyhow::Result<()> {
    sqlx::query(
        "UPDATE portal_users SET last_login_at = ?
         WHERE id = ? AND client_id = ? AND (last_login_at IS NULL OR last_login_at < ?)",
    )
    .bind(at).bind(portal_user_id).bind(client_id).bind(at).execute(pool).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Notifications
// ---------------------------------------------------------------------------

pub async fn create_notification(
    pool: &SqlitePool,
    id: &str,
    client_id: &str,
    kind: &str,
    title: &str,
    body: Option<&str>,
    matter_id: Option<&str>,
    created_by: Option<&str>,
) -> anyhow::Result<()> {
    sqlx::query(
        "INSERT INTO portal_notifications (id, client_id, kind, title, body, matter_id, created_by)
         VALUES (?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(id).bind(client_id).bind(kind).bind(title).bind(body).bind(matter_id).bind(created_by)
    .execute(pool).await?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Mirror index — what the server holds (as acknowledged)
// ---------------------------------------------------------------------------

/// Client id of a mirrored entity, if the server holds it.
pub async fn mirrored_client(pool: &SqlitePool, entity_type: &str, entity_id: &str) -> anyhow::Result<Option<String>> {
    Ok(sqlx::query_scalar("SELECT client_id FROM sync_mirror_index WHERE entity_type = ? AND entity_id = ?")
        .bind(entity_type).bind(entity_id).fetch_optional(pool).await?)
}

/// Apply an acknowledged batch to the index in one transaction.
/// `upserts`: (entity_type, entity_id, client_id). `deletes`: (entity_type, entity_id).
pub async fn apply_to_mirror_index(
    pool: &SqlitePool,
    upserts: &[(String, String, String)],
    deletes: &[(String, String)],
) -> anyhow::Result<()> {
    let mut tx = pool.begin().await?;
    for (t, id) in deletes {
        if t == "Client" {
            sqlx::query("DELETE FROM sync_mirror_index WHERE client_id = ?").bind(id).execute(&mut *tx).await?;
        }
        sqlx::query("DELETE FROM sync_mirror_index WHERE entity_type = ? AND entity_id = ?")
            .bind(t).bind(id).execute(&mut *tx).await?;
    }
    for (t, id, client) in upserts {
        sqlx::query(
            "INSERT INTO sync_mirror_index (entity_type, entity_id, client_id) VALUES (?, ?, ?)
             ON CONFLICT (entity_type, entity_id) DO UPDATE SET client_id = excluded.client_id,
                                                              pushed_at = datetime('now')",
        )
        .bind(t).bind(id).bind(client).execute(&mut *tx).await?;
    }
    tx.commit().await?;
    Ok(())
}
