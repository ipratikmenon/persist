// Client portal sync commands — Phase 2 Module 5 Step 3a.
// See specs/module-05-portal.md §11. The engine lives in services/sync_engine/;
// these handlers only check the session/role and call it.

use crate::commands::deadlines::Deadline;
use crate::commands::documents::DocumentMeta;
use crate::db::queries::{deadlines as dq, documents as docq, matters as mq, portal_users as pq, sync as sq};
use crate::services::sync_engine::{self, transport::validate_server_url, Engine};
use crate::{AppState, SessionData};
use serde::{Deserialize, Serialize};
use sqlx::SqlitePool;

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub last_synced_at: Option<String>,
    pub is_syncing: bool,
    pub pending_changes: u32,
    pub is_enabled: bool,
    /// Server URL set AND the client certificate, key and CA are in the keychain.
    pub server_configured: bool,
    pub server_url: Option<String>,
    pub last_error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalUser {
    pub id: String,
    pub client_id: String,
    pub full_name: String,
    pub email: String,
    pub phone: Option<String>,
    pub status: String,
    pub invited_by: String,
    pub invited_at: String,
    pub last_login_at: Option<String>,
}

impl From<pq::PortalUserRow> for PortalUser {
    fn from(r: pq::PortalUserRow) -> Self {
        PortalUser {
            id: r.id, client_id: r.client_id, full_name: r.full_name, email: r.email, phone: r.phone,
            status: r.status, invited_by: r.invited_by, invited_at: r.invited_at, last_login_at: r.last_login_at,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClientUpload {
    pub id: String,
    pub client_id: String,
    pub portal_user_id: Option<String>,
    pub matter_id: Option<String>,
    pub document_id: Option<String>,
    pub filename: String,
    pub mime_type: Option<String>,
    pub scan_status: Option<String>,
    pub status: String,
    pub rejection_reason: Option<String>,
    pub uploaded_at: String,
}

impl From<sq::ClientUploadRow> for ClientUpload {
    fn from(r: sq::ClientUploadRow) -> Self {
        ClientUpload {
            id: r.id, client_id: r.client_id, portal_user_id: r.portal_user_id, matter_id: r.matter_id,
            document_id: r.document_id, filename: r.filename, mime_type: r.mime_type, scan_status: r.scan_status,
            status: r.status, rejection_reason: r.rejection_reason, uploaded_at: r.uploaded_at,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InvoiceDispute {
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

impl From<sq::InvoiceDisputeRow> for InvoiceDispute {
    fn from(r: sq::InvoiceDisputeRow) -> Self {
        InvoiceDispute {
            id: r.id, client_id: r.client_id, invoice_id: r.invoice_id, portal_user_id: r.portal_user_id,
            reason: r.reason, status: r.status, resolution: r.resolution, resolved_by: r.resolved_by,
            resolved_at: r.resolved_at, raised_at: r.raised_at,
        }
    }
}

/// A change that could not be sent (e.g. a shared document whose metadata cannot be removed).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncIssue {
    pub entity_type: String,
    pub entity_id: String,
    pub label: Option<String>,
    pub matter_id: Option<String>,
    pub error: String,
    pub attempts: i64,
    pub updated_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigureSyncInput {
    pub server_url: String,
    /// PEM client certificate issued for this desktop. Omit to keep the stored one.
    pub client_cert_pem: Option<String>,
    /// PEM (PKCS#8) private key for the certificate. Omit to keep the stored one.
    pub client_key_pem: Option<String>,
    /// PEM CA that signed the sync server's certificate (pinned). Omit to keep the stored one.
    pub server_ca_pem: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InvitePortalUserInput {
    pub client_id: String,
    pub full_name: String,
    pub email: String,
    pub phone: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RequestDocumentInput {
    pub matter_id: String,
    pub title: String,
    pub body: Option<String>,
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// Session or error. With `roles`, the session's role must be one of them.
async fn require(state: &AppState, roles: &[&str], action: &str) -> Result<SessionData, String> {
    let session = state.session.lock().await.clone().ok_or("Not signed in")?;
    if !roles.is_empty() && !roles.contains(&session.role.as_str()) {
        return Err(format!("Your role cannot {action}"));
    }
    Ok(session)
}

const SHARERS: &[&str] = &["Partner", "Associate", "Admin"];
const ADMINS: &[&str] = &["Partner", "Admin"];

/// Clone the pool out of the mutex so no lock is held across network I/O.
async fn pool(state: &AppState) -> SqlitePool {
    state.db.lock().await.clone()
}

fn err(e: anyhow::Error) -> String {
    format!("{e:#}")
}

async fn status(state: &AppState) -> Result<SyncStatus, String> {
    let pool = pool(state).await;
    let s = sq::get_state(&pool).await.map_err(err)?;
    let pending = sq::count_outbox(&pool).await.map_err(err)?;
    Ok(SyncStatus {
        last_synced_at: s.last_pushed_at.clone().max(s.last_pulled_at.clone()),
        is_syncing: state.sync.is_syncing(),
        pending_changes: pending.clamp(0, u32::MAX as i64) as u32,
        is_enabled: s.is_enabled == 1,
        server_configured: s.server_url.is_some() && sync_engine::load_tls(&state.keychain).is_some(),
        server_url: s.server_url,
        last_error: s.last_error,
    })
}

/// Push now in the background, best effort (the outbox keeps the work if it fails).
fn push_soon(state: &AppState, pool: SqlitePool) {
    let (keychain, runtime) = (state.keychain.clone(), state.sync.clone());
    let (vault_dir, vault_key) = (state.vault_dir.clone(), state.vault_key.clone());
    tauri::async_runtime::spawn(async move {
        let Ok(Some(transport)) = sync_engine::configured_transport(&pool, &keychain).await else { return };
        let engine = Engine { pool: &pool, vault_dir: &vault_dir, vault_key: &vault_key, transport: &transport };
        if let Err(e) = sync_engine::run(&runtime, &engine, true, false).await {
            log::warn!("sync: immediate push failed (will retry): {e:#}");
        }
    });
}

fn normalise_email(email: &str) -> Result<String, String> {
    let e = email.trim().to_lowercase();
    let ok = e.len() <= 254
        && !e.chars().any(char::is_whitespace)
        && matches!(e.split_once('@'), Some((l, d)) if !l.is_empty() && d.contains('.') && !d.starts_with('.') && !d.ends_with('.'));
    if ok { Ok(e) } else { Err("Enter a valid email address".into()) }
}

// ---------------------------------------------------------------------------
// Status / control
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn sync_status(state: tauri::State<'_, AppState>) -> Result<SyncStatus, String> {
    require(&state, &[], "view sync status").await?;
    status(&state).await
}

/// Manual push + pull. Runs to completion (the invoke is async, so the UI stays live).
#[tauri::command]
pub async fn trigger_sync(state: tauri::State<'_, AppState>) -> Result<SyncStatus, String> {
    require(&state, &[], "sync").await?;
    let pool = pool(&state).await;
    let transport = sync_engine::configured_transport(&pool, &state.keychain).await.map_err(err)?
        .ok_or("Client portal sync is turned off")?;
    let engine = Engine { pool: &pool, vault_dir: &state.vault_dir, vault_key: &state.vault_key, transport: &transport };
    if let Err(e) = sync_engine::run(&state.sync, &engine, true, true).await {
        // The error is also recorded in sync_state.last_error by the engine.
        log::warn!("sync: manual run failed: {e:#}");
    }
    status(&state).await
}

/// Server URL + mTLS material. PEMs go to the OS keychain, never SQLite.
#[tauri::command]
pub async fn configure_sync(input: ConfigureSyncInput, state: tauri::State<'_, AppState>) -> Result<SyncStatus, String> {
    require(&state, ADMINS, "configure client portal sync").await?;
    let url = input.server_url.trim().trim_end_matches('/').to_string();
    validate_server_url(&url).map_err(err)?;
    for (name, pem, marker) in [
        (sync_engine::SECRET_CLIENT_CERT, &input.client_cert_pem, "CERTIFICATE"),
        (sync_engine::SECRET_CLIENT_KEY, &input.client_key_pem, "PRIVATE KEY"),
        (sync_engine::SECRET_SERVER_CA, &input.server_ca_pem, "CERTIFICATE"),
    ] {
        if let Some(pem) = pem {
            if !pem.contains(&format!("-----BEGIN {marker}-----")) {
                return Err(format!("{name}: expected a PEM block 'BEGIN {marker}'"));
            }
            state.keychain.store_secret(name, pem.trim()).map_err(|e| format!("Could not store {name} in the keychain: {e}"))?;
        }
    }
    // Fail now rather than on the first background tick.
    if let Some(tls) = sync_engine::load_tls(&state.keychain) {
        sync_engine::transport::HttpTransport::new(&url, &tls).map_err(err)?;
    }
    sq::set_server_url(&pool(&state).await, Some(&url)).await.map_err(err)?;
    status(&state).await
}

#[tauri::command]
pub async fn set_sync_enabled(enabled: bool, state: tauri::State<'_, AppState>) -> Result<SyncStatus, String> {
    require(&state, ADMINS, "turn client portal sync on or off").await?;
    if enabled && sync_engine::load_tls(&state.keychain).is_none() {
        return Err("Configure the sync server and its certificates first".into());
    }
    let pool = pool(&state).await;
    sq::set_enabled(&pool, enabled).await.map_err(err)?;
    if enabled {
        push_soon(&state, pool);
    }
    status(&state).await
}

/// Queued changes that have failed, worst first — so a refused document is never silent.
#[tauri::command]
pub async fn list_sync_issues(state: tauri::State<'_, AppState>) -> Result<Vec<SyncIssue>, String> {
    require(&state, &[], "view sync issues").await?;
    let rows = sq::outbox_issues(&pool(&state).await, 100).await.map_err(err)?;
    Ok(rows.into_iter().map(|r| SyncIssue {
        entity_type: r.entity_type, entity_id: r.entity_id, label: r.label, matter_id: r.matter_id,
        error: r.last_error, attempts: r.attempts, updated_at: r.updated_at,
    }).collect())
}

// ---------------------------------------------------------------------------
// Portal users
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn invite_portal_user(input: InvitePortalUserInput, state: tauri::State<'_, AppState>) -> Result<PortalUser, String> {
    let session = require(&state, SHARERS, "invite portal users").await?;
    let email = normalise_email(&input.email)?;
    let full_name = input.full_name.trim();
    if full_name.is_empty() {
        return Err("Name is required".into());
    }
    let pool = pool(&state).await;
    if !pq::client_exists(&pool, &input.client_id).await.map_err(err)? {
        return Err("Client not found".into());
    }
    if let Some(existing) = pq::get_by_email(&pool, &email).await.map_err(err)? {
        return Err(if existing.client_id == input.client_id {
            "This person already has portal access for this client".into()
        } else {
            // One person, one client (spec §8.1): do not reveal which client.
            "This email is already in use by another portal account".into()
        });
    }
    let phone = input.phone.as_deref().map(str::trim).filter(|p| !p.is_empty());
    let id = uuid::Uuid::new_v4().to_string();
    let row = pq::create(&pool, &id, &input.client_id, full_name, &email, phone, &session.user_id)
        .await.map_err(err)?;
    push_soon(&state, pool);
    Ok(row.into())
}

#[tauri::command]
pub async fn list_portal_users(client_id: String, state: tauri::State<'_, AppState>) -> Result<Vec<PortalUser>, String> {
    require(&state, &[], "view portal users").await?;
    let rows = pq::list_for_client(&pool(&state).await, &client_id).await.map_err(err)?;
    Ok(rows.into_iter().map(Into::into).collect())
}

/// Revoke access. Pushed immediately: the mirror drops the user (and, if it was
/// the client's last active user, all of the client's data).
#[tauri::command]
pub async fn revoke_portal_user(id: String, state: tauri::State<'_, AppState>) -> Result<PortalUser, String> {
    require(&state, SHARERS, "revoke portal access").await?;
    let pool = pool(&state).await;
    let row = pq::set_status(&pool, &id, "Revoked").await.map_err(err)?.ok_or("Portal user not found")?;
    push_soon(&state, pool);
    Ok(row.into())
}

// ---------------------------------------------------------------------------
// Visibility
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn share_document(document_id: String, state: tauri::State<'_, AppState>) -> Result<DocumentMeta, String> {
    require(&state, SHARERS, "share documents with clients").await?;
    let row = docq::set_shared(&pool(&state).await, &document_id, true).await.map_err(err)?
        .ok_or("Document not found")?;
    Ok(row.into())
}

#[tauri::command]
pub async fn unshare_document(document_id: String, state: tauri::State<'_, AppState>) -> Result<DocumentMeta, String> {
    require(&state, SHARERS, "unshare documents").await?;
    let pool = pool(&state).await;
    let row = docq::set_shared(&pool, &document_id, false).await.map_err(err)?.ok_or("Document not found")?;
    // Withdrawal should not wait five minutes.
    push_soon(&state, pool);
    Ok(row.into())
}

#[tauri::command]
pub async fn set_deadline_client_visible(id: String, visible: bool, state: tauri::State<'_, AppState>) -> Result<Deadline, String> {
    require(&state, SHARERS, "change deadline visibility").await?;
    dq::set_client_visible(&pool(&state).await, &id, visible).await.map_err(err)?
        .ok_or_else(|| "Deadline not found".into())
}

/// Ask the client for a document; appears in the portal's upload area.
#[tauri::command]
pub async fn request_document(input: RequestDocumentInput, state: tauri::State<'_, AppState>) -> Result<(), String> {
    let session = require(&state, &[], "request documents").await?;
    let title = input.title.trim();
    if title.is_empty() {
        return Err("Say what document is needed".into());
    }
    let pool = pool(&state).await;
    let matter = mq::get_by_id(&pool, &input.matter_id).await.map_err(err)?.ok_or("Matter not found")?;
    let body = input.body.as_deref().map(str::trim).filter(|b| !b.is_empty());
    sq::create_notification(&pool, &uuid::Uuid::new_v4().to_string(), &matter.client_id, "DocumentRequested",
                            title, body, Some(&matter.id), Some(&session.user_id))
        .await.map_err(err)?;
    Ok(())
}

// ---------------------------------------------------------------------------
// Inbound: uploads and disputes
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_pending_uploads(state: tauri::State<'_, AppState>) -> Result<Vec<ClientUpload>, String> {
    require(&state, &[], "view client uploads").await?;
    let rows = sq::list_pending_uploads(&pool(&state).await).await.map_err(err)?;
    Ok(rows.into_iter().map(Into::into).collect())
}

/// Download, verify, clean and vault a client's upload into a matter of the same client.
#[tauri::command]
pub async fn ingest_client_upload(id: String, matter_id: String, state: tauri::State<'_, AppState>) -> Result<DocumentMeta, String> {
    require(&state, &[], "accept client uploads").await?;
    let pool = pool(&state).await;
    let transport = sync_engine::configured_transport(&pool, &state.keychain).await.map_err(err)?
        .ok_or("Client portal sync is turned off")?;
    let engine = Engine { pool: &pool, vault_dir: &state.vault_dir, vault_key: &state.vault_key, transport: &transport };
    let row = engine.ingest_upload(&id, &matter_id).await.map_err(err)?;
    Ok(row.into())
}

#[tauri::command]
pub async fn reject_client_upload(id: String, reason: String, state: tauri::State<'_, AppState>) -> Result<(), String> {
    require(&state, &[], "reject client uploads").await?;
    let reason = reason.trim();
    if reason.is_empty() {
        return Err("Give the client a reason".into());
    }
    let pool = pool(&state).await;
    let transport = sync_engine::configured_transport(&pool, &state.keychain).await.map_err(err)?
        .ok_or("Client portal sync is turned off")?;
    let engine = Engine { pool: &pool, vault_dir: &state.vault_dir, vault_key: &state.vault_key, transport: &transport };
    engine.reject_upload(&id, reason).await.map_err(err)
}

#[tauri::command]
pub async fn list_invoice_disputes(status: Option<String>, state: tauri::State<'_, AppState>) -> Result<Vec<InvoiceDispute>, String> {
    require(&state, &[], "view invoice disputes").await?;
    let rows = sq::list_disputes(&pool(&state).await, status.as_deref()).await.map_err(err)?;
    Ok(rows.into_iter().map(Into::into).collect())
}

#[tauri::command]
pub async fn resolve_invoice_dispute(id: String, resolution: String, state: tauri::State<'_, AppState>) -> Result<(), String> {
    let session = require(&state, SHARERS, "resolve invoice disputes").await?;
    let resolution = resolution.trim();
    if resolution.is_empty() {
        return Err("Record how the dispute was resolved".into());
    }
    if !sq::resolve_dispute(&pool(&state).await, &id, resolution, &session.user_id).await.map_err(err)? {
        return Err("Dispute not found or already resolved".into());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::normalise_email;

    #[test]
    fn emails_are_normalised_and_checked() {
        assert_eq!(normalise_email("  Director@Acme.Example ").unwrap(), "director@acme.example");
        for bad in ["", "no-at.example", "@acme.example", "a@nodot", "a b@acme.example", "a@.example", "a@acme."] {
            assert!(normalise_email(bad).is_err(), "{bad:?} accepted");
        }
    }
}
