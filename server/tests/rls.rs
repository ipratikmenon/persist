//! Row-level security tests for the mirror database — M5 Step 2 acceptance gate.
//!
//! `test_rls_blocks_cross_client_read` is the gate named in
//! specs/module-05-portal.md §8: no portal endpoint may be written until it passes.
//!
//! These run against a real PostgreSQL. Set `PERSIST_TEST_PG_URL` to a
//! superuser URL (used only to create a throwaway database and a non-superuser
//! migration role), e.g.
//!
//!     PERSIST_TEST_PG_URL=postgres://postgres:postgres@localhost:5432/postgres cargo test
//!
//! Migrations run as that NON-superuser owner role, as on Hetzner Managed
//! PostgreSQL. A superuser bypasses RLS and would hide exactly the bugs this
//! file exists to catch. Without the variable the tests FAIL — a security gate
//! must never pass by being skipped.

use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use sqlx::{Executor, PgPool, Row};
use std::str::FromStr;
use std::sync::OnceLock;

const MIGRATOR_ROLE: &str = "persist_test_migrator";
const MIGRATOR_PASSWORD: &str = "persist_test_migrator";

/// Every table the migrations create. A new table must be added here — and
/// thereby to the gate — before the suite passes again.
const ALL_TABLES: &[&str] = &[
    "inbound.client_uploads",
    "inbound.invoice_disputes",
    "inbound.otp_challenges",
    "inbound.portal_logins",
    "inbound.portal_preferences",
    "inbound.portal_refresh_tokens",
    "mirror.client_notifications",
    "mirror.clients",
    "mirror.deadlines_public",
    "mirror.documents_shared",
    "mirror.invoices_public",
    "mirror.ip_assets_public",
    "mirror.matters_public",
    "mirror.payments_public",
    "mirror.portal_users",
];

/// Pre-authentication tables: deliberately NOT client-scoped (there is no client
/// context while a user is still proving who they are). They hold only hashes
/// and are readable by portal_writer alone.
const AUTH_FLOW_TABLES: &[&str] = &["inbound.otp_challenges", "inbound.portal_refresh_tokens"];

const CLIENTS: &[&str] = &["c1", "c2"];

// ---------------------------------------------------------------------------
// Harness
// ---------------------------------------------------------------------------

struct TestDb {
    admin: PgPool,      // superuser, `postgres` database — create/drop only
    db: PgPool,         // superuser in the test database — SET ROLE to act as a role
    owner: PgPool,      // the migration (owner) role in the test database
    name: String,
}

fn admin_options() -> PgConnectOptions {
    let url = std::env::var("PERSIST_TEST_PG_URL").expect(
        "PERSIST_TEST_PG_URL is not set. The RLS gate needs a real PostgreSQL; \
         see the header of server/tests/rls.rs",
    );
    PgConnectOptions::from_str(&url).expect("PERSIST_TEST_PG_URL must be a postgres:// URL")
}

/// Roles are cluster-wide; serialise database setup so concurrent tests do not
/// race on CREATE ROLE.
fn setup_lock() -> &'static tokio::sync::Mutex<()> {
    static LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| tokio::sync::Mutex::new(()))
}

async fn setup() -> TestDb {
    let _guard = setup_lock().lock().await;
    let opts = admin_options();
    let admin = PgPoolOptions::new().max_connections(2).connect_with(opts.clone()).await
        .expect("connect to PERSIST_TEST_PG_URL");

    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = $1)")
        .bind(MIGRATOR_ROLE).fetch_one(&admin).await.unwrap();
    if !exists {
        admin.execute(format!(
            "CREATE ROLE {MIGRATOR_ROLE} LOGIN PASSWORD '{MIGRATOR_PASSWORD}' NOSUPERUSER CREATEDB CREATEROLE"
        ).as_str()).await.unwrap();
    }

    let name = format!("persist_rls_{}", uuid::Uuid::new_v4().simple());
    admin.execute(format!("CREATE DATABASE {name} OWNER {MIGRATOR_ROLE}").as_str()).await.unwrap();

    let owner = PgPoolOptions::new().max_connections(2)
        .connect_with(opts.clone().database(&name).username(MIGRATOR_ROLE).password(MIGRATOR_PASSWORD))
        .await.expect("connect as migration role");
    persist_sync_server::MIGRATOR.run(&owner).await
        .expect("migrations must apply as a non-superuser owner");

    let db = PgPoolOptions::new().max_connections(4).connect_with(opts.database(&name)).await.unwrap();
    let t = TestDb { admin, db, owner, name };
    seed(&t).await;
    t
}

impl TestDb {
    async fn teardown(self) {
        self.db.close().await;
        self.owner.close().await;
        self.admin.execute(format!("DROP DATABASE {} WITH (FORCE)", self.name).as_str()).await.unwrap();
    }
}

/// Run `sql` in one transaction as `role`, with the given client/user context.
/// Returns the first column of every row as text, or the database error.
async fn as_role(
    pool: &PgPool,
    role: &str,
    client: Option<&str>,
    user: Option<&str>,
    sql: &str,
) -> Result<Vec<Option<String>>, sqlx::Error> {
    let mut tx = pool.begin().await?;
    tx.execute(format!("SET LOCAL ROLE {role}").as_str()).await?;
    if let Some(c) = client {
        sqlx::query("SELECT set_config('app.current_client_id', $1, true)").bind(c).execute(&mut *tx).await?;
    }
    if let Some(u) = user {
        sqlx::query("SELECT set_config('app.current_portal_user_id', $1, true)").bind(u).execute(&mut *tx).await?;
    }
    let rows = sqlx::query(sql).fetch_all(&mut *tx).await?;
    tx.commit().await?;
    Ok(rows.iter().map(|r| r.try_get::<Option<String>, _>(0).unwrap_or(None)).collect())
}

/// Execute a statement and return rows affected.
async fn exec_as(
    pool: &PgPool,
    role: &str,
    client: Option<&str>,
    user: Option<&str>,
    sql: &str,
) -> Result<u64, sqlx::Error> {
    let mut tx = pool.begin().await?;
    tx.execute(format!("SET LOCAL ROLE {role}").as_str()).await?;
    if let Some(c) = client {
        sqlx::query("SELECT set_config('app.current_client_id', $1, true)").bind(c).execute(&mut *tx).await?;
    }
    if let Some(u) = user {
        sqlx::query("SELECT set_config('app.current_portal_user_id', $1, true)").bind(u).execute(&mut *tx).await?;
    }
    let n = tx.execute(sql).await?.rows_affected();
    tx.commit().await?;
    Ok(n)
}

/// Seed two clients with a row in every table through the real write paths:
/// mirror.* as sync_writer, inbound.* as portal_writer in the client's context.
async fn seed(t: &TestDb) {
    for c in CLIENTS {
        let sql = format!(r#"
            INSERT INTO mirror.clients (id, name) VALUES ('{c}', 'Client {c}');
            INSERT INTO mirror.portal_users (id, client_id, full_name, email, status)
                VALUES ('pu-{c}', '{c}', 'User {c}', 'user@{c}.example', 'Active');
            INSERT INTO mirror.matters_public (id, client_id, title, matter_type, status, opened_date)
                VALUES ('m-{c}', '{c}', 'Matter {c}', 'Trademark', 'Active', '2026-01-01');
            INSERT INTO mirror.deadlines_public (id, client_id, matter_id, docketing_event, due_date, status)
                VALUES ('d-{c}', '{c}', 'm-{c}', 'Renewal', '2027-01-01', 'Pending');
            INSERT INTO mirror.ip_assets_public (id, client_id, matter_id, asset_type, title, status)
                VALUES ('ip-{c}', '{c}', 'm-{c}', 'Trademark', 'MARK {c}', 'Registered');
            INSERT INTO mirror.documents_shared (id, client_id, matter_id, filename, category, mime_type,
                                                file_size_bytes, object_key, sha256)
                VALUES ('doc-{c}', '{c}', 'm-{c}', 'filing.pdf', 'Filing', 'application/pdf', 10, 'obj-{c}', 'sha');
            INSERT INTO mirror.invoices_public (id, client_id, status, invoice_date, total_with_tax)
                VALUES ('inv-{c}', '{c}', 'Sent', '2026-01-01', 11800.00);
            INSERT INTO mirror.payments_public (id, client_id, invoice_id, amount, payment_date, method)
                VALUES ('pay-{c}', '{c}', 'inv-{c}', 5000.00, '2026-01-10', 'NEFT');
            INSERT INTO mirror.client_notifications (id, client_id, kind, title)
                VALUES ('n-{c}', '{c}', 'InvoiceIssued', 'Invoice issued');
        "#);
        let inbound = format!(r#"
            INSERT INTO inbound.client_uploads (id, client_id, portal_user_id, matter_id, filename, mime_type,
                                               file_size_bytes, object_key, sha256)
                VALUES ('up-{c}', '{c}', 'pu-{c}', 'm-{c}', 'scan.pdf', 'application/pdf', 10, 'q-{c}', 'sha');
            INSERT INTO inbound.invoice_disputes (id, client_id, portal_user_id, invoice_id, reason)
                VALUES ('dis-{c}', '{c}', 'pu-{c}', 'inv-{c}', 'GST rate looks wrong');
            INSERT INTO inbound.portal_preferences (portal_user_id, client_id) VALUES ('pu-{c}', '{c}');
            INSERT INTO inbound.portal_logins (id, portal_user_id, client_id) VALUES ('login-{c}', 'pu-{c}', '{c}');
            INSERT INTO inbound.otp_challenges (id, email, code_hash, expires_at)
                VALUES ('otp-{c}', 'user@{c}.example', 'bcrypt-hash', now() + interval '10 minutes');
            INSERT INTO inbound.portal_refresh_tokens (id, portal_user_id, client_id, token_hash, expires_at)
                VALUES ('rt-{c}', 'pu-{c}', '{c}', 'hash-{c}', now() + interval '7 days');
        "#);
        let mut tx = t.db.begin().await.unwrap();
        tx.execute("SET LOCAL ROLE sync_writer").await.unwrap();
        tx.execute(sql.as_str()).await.expect("sync_writer seeds the mirror");
        tx.commit().await.unwrap();

        // Client-authored rows arrive the real way: portal_writer, in that client's context.
        let mut tx = t.db.begin().await.unwrap();
        tx.execute("SET LOCAL ROLE portal_writer").await.unwrap();
        sqlx::query("SELECT set_config('app.current_client_id', $1, true), set_config('app.current_portal_user_id', $2, true)")
            .bind(c).bind(format!("pu-{c}")).execute(&mut *tx).await.unwrap();
        tx.execute(inbound.as_str()).await.expect("portal_writer seeds inbound");
        tx.commit().await.unwrap();
    }
}

fn client_column(table: &str) -> &'static str {
    if table == "mirror.clients" { "id" } else { "client_id" }
}

async fn can_select(t: &TestDb, role: &str, table: &str) -> bool {
    sqlx::query_scalar("SELECT has_table_privilege($1, $2, 'SELECT')")
        .bind(role).bind(table).fetch_one(&t.db).await.unwrap()
}

// ---------------------------------------------------------------------------
// The gate
// ---------------------------------------------------------------------------

/// Seed two clients; as each portal role, with client c1's context, query every
/// table UNFILTERED. No row of c2 may come back. Every client-scoped table must
/// also return c1's own rows, so a policy that hides everything cannot pass.
#[tokio::test]
async fn test_rls_blocks_cross_client_read() {
    let t = setup().await;

    for role in ["portal_reader", "portal_writer"] {
        for table in ALL_TABLES {
            let col = client_column(table);
            let result = as_role(&t.db, role, Some("c1"), Some("pu-c1"),
                &format!("SELECT {col}::text FROM {table}")).await;

            if !can_select(&t, role, table).await {
                assert!(result.is_err(), "{role} has no SELECT grant on {table}, yet the query succeeded");
                continue;
            }
            if AUTH_FLOW_TABLES.contains(table) {
                assert_eq!(role, "portal_writer", "{table} must be readable by portal_writer only");
                continue;
            }
            let rows = result.unwrap_or_else(|e| panic!("{role} SELECT on {table}: {e}"));
            assert!(!rows.is_empty(), "{role} sees none of its own rows in {table} — policy too strict or seed missing");
            for client in &rows {
                assert_eq!(client.as_deref(), Some("c1"), "{role} read another client's row from {table}");
            }
        }
    }

    // And from the other side: c2's context never yields c1.
    for table in ALL_TABLES {
        if AUTH_FLOW_TABLES.contains(table) || !can_select(&t, "portal_reader", table).await {
            continue;
        }
        let col = client_column(table);
        let rows = as_role(&t.db, "portal_reader", Some("c2"), Some("pu-c2"),
            &format!("SELECT {col}::text FROM {table}")).await.unwrap();
        assert!(rows.iter().all(|c| c.as_deref() == Some("c2")), "c2 context leaked {table}");
    }

    t.teardown().await;
}

/// Structural guarantees the gate relies on: the table list is complete, and
/// every table has RLS enabled AND forced (so the owner is bound too).
#[tokio::test]
async fn every_table_has_forced_rls() {
    let t = setup().await;
    let rows = sqlx::query(
        "SELECT n.nspname || '.' || c.relname, c.relrowsecurity, c.relforcerowsecurity
         FROM pg_class c JOIN pg_namespace n ON n.oid = c.relnamespace
         WHERE n.nspname IN ('mirror','inbound') AND c.relkind = 'r'
         ORDER BY (n.nspname || '.' || c.relname) COLLATE \"C\"",
    ).fetch_all(&t.db).await.unwrap();

    let names: Vec<String> = rows.iter().map(|r| r.get(0)).collect();
    assert_eq!(names, ALL_TABLES, "table set changed — add the new table to ALL_TABLES and the gate");
    for r in &rows {
        let (name, enabled, forced): (String, bool, bool) = (r.get(0), r.get(1), r.get(2));
        assert!(enabled && forced, "{name}: RLS enabled={enabled} forced={forced}");
    }
    t.teardown().await;
}

/// No context, empty context, or an unknown client: zero rows everywhere.
#[tokio::test]
async fn missing_or_empty_context_sees_nothing() {
    let t = setup().await;
    for table in ALL_TABLES {
        if AUTH_FLOW_TABLES.contains(table) || !can_select(&t, "portal_reader", table).await {
            continue;
        }
        let col = client_column(table);
        let sql = format!("SELECT {col}::text FROM {table}");
        for (client, user) in [(None, None), (Some(""), Some("")), (Some("c-unknown"), Some("pu-c1"))] {
            let rows = as_role(&t.db, "portal_reader", client, user, &sql).await.unwrap();
            assert!(rows.is_empty(), "{table} returned {} rows with context {client:?}", rows.len());
        }
    }
    t.teardown().await;
}

/// SET LOCAL ends with the transaction: a pooled connection must not carry
/// client c1's context into the next request.
#[tokio::test]
async fn context_does_not_leak_across_pooled_transactions() {
    let t = setup().await;
    let single = PgPoolOptions::new().max_connections(1)
        .connect_with(admin_options().database(&t.name)).await.unwrap();

    let first = as_role(&single, "portal_reader", Some("c1"), Some("pu-c1"),
        "SELECT id FROM mirror.matters_public").await.unwrap();
    assert_eq!(first.len(), 1);

    let next = as_role(&single, "portal_reader", None, None,
        "SELECT id FROM mirror.matters_public").await.unwrap();
    assert!(next.is_empty(), "client context survived into the next transaction on the same connection");

    single.close().await;
    t.teardown().await;
}

/// FORCE ROW LEVEL SECURITY binds the table owner: the migration role reads nothing.
#[tokio::test]
async fn owner_role_is_bound_by_rls() {
    let t = setup().await;
    let n: i64 = sqlx::query_scalar("SELECT count(*) FROM mirror.matters_public")
        .fetch_one(&t.owner).await.unwrap();
    assert_eq!(n, 0, "owner bypassed RLS");
    t.teardown().await;
}

// ---------------------------------------------------------------------------
// Writes
// ---------------------------------------------------------------------------

/// The portal read role is structurally incapable of mutating the mirror.
#[tokio::test]
async fn portal_reader_cannot_write() {
    let t = setup().await;
    for sql in [
        "INSERT INTO mirror.clients (id, name) VALUES ('c9', 'x')",
        "UPDATE mirror.matters_public SET title = 'x'",
        "DELETE FROM mirror.documents_shared",
        "UPDATE mirror.client_notifications SET read_at = now()",
        "INSERT INTO inbound.invoice_disputes (id, client_id, portal_user_id, invoice_id, reason)
         VALUES ('x', 'c1', 'pu-c1', 'inv-c1', 'x')",
    ] {
        assert!(exec_as(&t.db, "portal_reader", Some("c1"), Some("pu-c1"), sql).await.is_err(), "{sql}");
    }
    t.teardown().await;
}

#[tokio::test]
async fn portal_writer_inserts_only_for_its_own_client() {
    let t = setup().await;
    let w = |sql: &'static str| exec_as(&t.db, "portal_writer", Some("c1"), Some("pu-c1"), sql);

    let upload = |id: &str, client: &str, user: &str, matter: &str, scan: &str| format!(
        "INSERT INTO inbound.client_uploads (id, client_id, portal_user_id, matter_id, filename, mime_type,
                                             file_size_bytes, object_key, sha256, scan_status)
         VALUES ('{id}', '{client}', '{user}', {matter}, 'f.pdf', 'application/pdf', 10, 'q', 'sha', '{scan}')");
    let ins = |sql: String| { let db = t.db.clone(); async move {
        exec_as(&db, "portal_writer", Some("c1"), Some("pu-c1"), &sql).await } };

    ins(upload("ok-1", "c1", "pu-c1", "'m-c1'", "Pending")).await.expect("own upload to own matter");
    ins(upload("ok-2", "c1", "pu-c1", "NULL", "Pending")).await.expect("own upload, no matter");
    assert!(ins(upload("x-1", "c2", "pu-c1", "NULL", "Pending")).await.is_err(), "upload for another client");
    assert!(ins(upload("x-2", "c1", "pu-c2", "NULL", "Pending")).await.is_err(), "spoofed portal user");
    assert!(ins(upload("x-3", "c1", "pu-c1", "'m-c2'", "Pending")).await.is_err(), "another client's matter");
    assert!(ins(upload("x-4", "c1", "pu-c1", "NULL", "Clean")).await.is_err(), "self-declared clean scan");

    w("INSERT INTO inbound.invoice_disputes (id, client_id, portal_user_id, invoice_id, reason)
       VALUES ('dis-ok', 'c1', 'pu-c1', 'inv-c1', 'Please check')").await.expect("dispute own invoice");
    assert!(w("INSERT INTO inbound.invoice_disputes (id, client_id, portal_user_id, invoice_id, reason)
               VALUES ('dis-x', 'c1', 'pu-c1', 'inv-c2', 'probe')").await.is_err(),
        "dispute against another client's invoice");

    // Notifications: own row can be marked read; another client's is invisible; no other column writable.
    assert_eq!(w("UPDATE mirror.client_notifications SET read_at = now() WHERE id = 'n-c1'").await.unwrap(), 1);
    assert_eq!(w("UPDATE mirror.client_notifications SET read_at = now() WHERE id = 'n-c2'").await.unwrap(), 0);
    assert!(w("UPDATE mirror.client_notifications SET title = 'x' WHERE id = 'n-c1'").await.is_err());
    assert!(w("UPDATE mirror.matters_public SET title = 'x'").await.is_err());

    // Preferences: own row only.
    assert_eq!(w("UPDATE inbound.portal_preferences SET sms_notify = true").await.unwrap(), 1);
    assert!(w("INSERT INTO inbound.portal_preferences (portal_user_id, client_id) VALUES ('pu-new', 'c2')").await.is_err());

    // Login event as self only.
    w("INSERT INTO inbound.portal_logins (id, portal_user_id, client_id) VALUES ('l-ok', 'pu-c1', 'c1')").await
        .expect("own login");
    assert!(w("INSERT INTO inbound.portal_logins (id, portal_user_id, client_id) VALUES ('l-x', 'pu-c2', 'c2')")
        .await.is_err());

    // c2's data is untouched.
    let c2_read: Vec<Option<String>> = sqlx::query_scalar(
        "SELECT read_at::text FROM mirror.client_notifications WHERE id = 'n-c2'")
        .fetch_all(&t.db).await.unwrap();
    assert_eq!(c2_read, vec![None]);
    t.teardown().await;
}

/// The scanner can record a verdict and nothing else; only a clean scan can be ingested.
#[tokio::test]
async fn scan_verdict_and_ingest_rules() {
    let t = setup().await;
    assert_eq!(exec_as(&t.db, "upload_scanner", None, None,
        "UPDATE inbound.client_uploads SET scan_status = 'Infected' WHERE id = 'up-c2'").await.unwrap(), 1);
    assert!(exec_as(&t.db, "upload_scanner", None, None,
        "UPDATE inbound.client_uploads SET status = 'Ingested' WHERE id = 'up-c1'").await.is_err());
    assert!(exec_as(&t.db, "upload_scanner", None, None,
        "DELETE FROM inbound.client_uploads").await.is_err());

    // sync_writer acks: an unscanned or infected upload can never be marked Ingested.
    assert!(exec_as(&t.db, "sync_writer", None, None,
        "UPDATE inbound.client_uploads SET status = 'Ingested' WHERE id = 'up-c1'").await.is_err());
    assert!(exec_as(&t.db, "sync_writer", None, None,
        "UPDATE inbound.client_uploads SET status = 'Ingested' WHERE id = 'up-c2'").await.is_err());
    exec_as(&t.db, "upload_scanner", None, None,
        "UPDATE inbound.client_uploads SET scan_status = 'Clean' WHERE id = 'up-c1'").await.unwrap();
    assert_eq!(exec_as(&t.db, "sync_writer", None, None,
        "UPDATE inbound.client_uploads SET status = 'Ingested' WHERE id = 'up-c1'").await.unwrap(), 1);
    // Once ingested, the scanner can no longer touch it.
    assert_eq!(exec_as(&t.db, "upload_scanner", None, None,
        "UPDATE inbound.client_uploads SET scan_status = 'Pending' WHERE id = 'up-c1'").await.unwrap(), 0);
    t.teardown().await;
}

/// OTP login resolves an email to (portal_user_id, client_id, status) without a
/// client context — through the narrow definer function, not the table.
#[tokio::test]
async fn login_lookup_is_narrow() {
    let t = setup().await;
    let rows = as_role(&t.db, "portal_writer", None, None,
        "SELECT client_id FROM mirror.portal_login_lookup('  USER@c1.Example ')").await.unwrap();
    assert_eq!(rows, vec![Some("c1".to_string())]);

    let unknown = as_role(&t.db, "portal_writer", None, None,
        "SELECT client_id FROM mirror.portal_login_lookup('nobody@x.example')").await.unwrap();
    assert!(unknown.is_empty());

    // The function exposes exactly three columns.
    let cols: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM information_schema.parameters
         WHERE specific_schema = 'mirror' AND specific_name LIKE 'portal_login_lookup%' AND parameter_mode = 'OUT'")
        .fetch_one(&t.db).await.unwrap();
    assert_eq!(cols, 3);

    // Without context the table itself is still sealed.
    let direct = as_role(&t.db, "portal_reader", None, None, "SELECT email FROM mirror.portal_users").await.unwrap();
    assert!(direct.is_empty());
    // Nobody but the portal roles may call it.
    assert!(as_role(&t.db, "upload_scanner", None, None,
        "SELECT client_id FROM mirror.portal_login_lookup('user@c1.example')").await.is_err());
    t.teardown().await;
}

/// Drafts never sync — the mirror itself refuses them (spec §15.7).
#[tokio::test]
async fn mirror_refuses_draft_invoices() {
    let t = setup().await;
    assert!(exec_as(&t.db, "sync_writer", None, None,
        "INSERT INTO mirror.invoices_public (id, client_id, status, invoice_date) VALUES ('d', 'c1', 'Draft', '2026-01-01')")
        .await.is_err());
    t.teardown().await;
}
