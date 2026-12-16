// Portal user query layer — Phase 2 Module 5 Step 3a.
// Portal identities are owned by the desktop and projected to mirror.portal_users.

use sqlx::SqlitePool;

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct PortalUserRow {
    pub id: String,
    pub client_id: String,
    pub full_name: String,
    pub email: String,
    pub phone: Option<String>,
    pub status: String,
    pub invited_by: String,
    pub invited_at: String,
    pub last_login_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

const COLS: &str =
    "id, client_id, full_name, email, phone, status, invited_by, invited_at, last_login_at, created_at, updated_at";

pub async fn create(
    pool: &SqlitePool,
    id: &str,
    client_id: &str,
    full_name: &str,
    email: &str,
    phone: Option<&str>,
    invited_by: &str,
) -> anyhow::Result<PortalUserRow> {
    sqlx::query(
        "INSERT INTO portal_users (id, client_id, full_name, email, phone, invited_by)
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind(id).bind(client_id).bind(full_name).bind(email).bind(phone).bind(invited_by)
    .execute(pool).await?;
    get(pool, id).await?.ok_or_else(|| anyhow::anyhow!("portal user not found after insert"))
}

pub async fn get(pool: &SqlitePool, id: &str) -> anyhow::Result<Option<PortalUserRow>> {
    Ok(sqlx::query_as::<_, PortalUserRow>(&format!("SELECT {COLS} FROM portal_users WHERE id = ?"))
        .bind(id).fetch_optional(pool).await?)
}

pub async fn get_by_email(pool: &SqlitePool, email: &str) -> anyhow::Result<Option<PortalUserRow>> {
    Ok(sqlx::query_as::<_, PortalUserRow>(&format!("SELECT {COLS} FROM portal_users WHERE email = ?"))
        .bind(email).fetch_optional(pool).await?)
}

pub async fn list_for_client(pool: &SqlitePool, client_id: &str) -> anyhow::Result<Vec<PortalUserRow>> {
    Ok(sqlx::query_as::<_, PortalUserRow>(&format!(
        "SELECT {COLS} FROM portal_users WHERE client_id = ? ORDER BY full_name"))
        .bind(client_id).fetch_all(pool).await?)
}

pub async fn set_status(pool: &SqlitePool, id: &str, status: &str) -> anyhow::Result<Option<PortalUserRow>> {
    sqlx::query("UPDATE portal_users SET status = ?, updated_at = datetime('now') WHERE id = ?")
        .bind(status).bind(id).execute(pool).await?;
    get(pool, id).await
}

pub async fn client_exists(pool: &SqlitePool, client_id: &str) -> anyhow::Result<bool> {
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM clients WHERE id = ?")
        .bind(client_id).fetch_one(pool).await?;
    Ok(n > 0)
}
