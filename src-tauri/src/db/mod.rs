pub mod queries;

// migrations/ directory is consumed by sqlx at runtime — not a Rust module.
// Run migrations with: cargo sqlx migrate run   (from src-tauri/)

// ---------------------------------------------------------------------------
// Migration tests
//
// The query-layer tests build their tables by hand, so they cannot catch a
// migration that is malformed or ordered wrongly. These apply the real
// migration set to an empty database — the same thing that happens on an
// attorney's machine at launch.
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use sqlx::SqlitePool;

    async fn migrated_pool() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("src/db/migrations")
            .run(&pool)
            .await
            .expect("migrations must apply cleanly to an empty database");
        pool
    }

    #[tokio::test]
    async fn all_migrations_apply_in_order() {
        let pool = migrated_pool().await;

        // Every table the app expects should exist afterwards.
        for table in [
            "sequences", "clients", "matters", "matter_parties", "deadlines",
            "documents", "users", "firm_settings", "time_entries", "invoices",
            "invoice_line_items", "payments", "sessions", "ip_assets",
            "portal_users", "sync_outbox", "client_uploads", "sync_state",
        ] {
            let found: Option<String> = sqlx::query_scalar(
                "SELECT name FROM sqlite_master WHERE type = 'table' AND name = ?",
            )
            .bind(table)
            .fetch_optional(&pool)
            .await
            .unwrap();

            assert_eq!(found.as_deref(), Some(table), "missing table: {table}");
        }
    }

    /// 0008 adds ip_asset_id to a table created back in 0003 — verify the
    /// ALTER actually landed, since a silent failure there would only surface
    /// as a runtime query error much later.
    #[tokio::test]
    async fn deadlines_gains_ip_asset_id_column() {
        let pool = migrated_pool().await;

        let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('deadlines')")
            .fetch_all(&pool)
            .await
            .unwrap();

        assert!(
            columns.iter().any(|c| c == "ip_asset_id"),
            "deadlines.ip_asset_id missing; columns were: {columns:?}"
        );
    }

    /// A deadline must be insertable both with and without an asset link.
    #[tokio::test]
    async fn migrated_schema_accepts_linked_and_unlinked_deadlines() {
        let pool = migrated_pool().await;

        sqlx::query("INSERT INTO clients (id, name) VALUES ('c1', 'Acme Corp')")
            .execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO matters (id, client_id, title, matter_type, opened_date)
             VALUES ('M-1', 'c1', 'Test', 'Trademark', date('now'))",
        )
        .execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO ip_assets (id, matter_id, asset_type, title)
             VALUES ('ip-1', 'M-1', 'Trademark', 'PETALVEDA')",
        )
        .execute(&pool).await.unwrap();

        sqlx::query(
            "INSERT INTO deadlines (id, matter_id, ip_asset_id, docketing_event, due_date)
             VALUES ('d-1', 'M-1', 'ip-1', 'Renewal', '2036-01-01')",
        )
        .execute(&pool).await.expect("asset-linked deadline should insert");

        sqlx::query(
            "INSERT INTO deadlines (id, matter_id, docketing_event, due_date)
             VALUES ('d-2', 'M-1', 'Client call', '2026-09-01')",
        )
        .execute(&pool).await.expect("matter-level deadline should insert");

        let linked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM deadlines WHERE ip_asset_id = 'ip-1'",
        )
        .fetch_one(&pool).await.unwrap();
        assert_eq!(linked, 1);
    }

    /// The ip_assets CHECK constraints must actually reject bad enum values.
    #[tokio::test]
    async fn ip_asset_check_constraints_hold() {
        let pool = migrated_pool().await;

        sqlx::query("INSERT INTO clients (id, name) VALUES ('c1', 'Acme Corp')")
            .execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO matters (id, client_id, title, matter_type, opened_date)
             VALUES ('M-1', 'c1', 'Test', 'Trademark', date('now'))",
        )
        .execute(&pool).await.unwrap();

        let bad_type = sqlx::query(
            "INSERT INTO ip_assets (id, matter_id, asset_type, title)
             VALUES ('bad-1', 'M-1', 'Hologram', 'X')",
        )
        .execute(&pool).await;
        assert!(bad_type.is_err(), "invalid asset_type must be rejected");

        let bad_status = sqlx::query(
            "INSERT INTO ip_assets (id, matter_id, asset_type, title, status)
             VALUES ('bad-2', 'M-1', 'Trademark', 'X', 'Vibing')",
        )
        .execute(&pool).await;
        assert!(bad_status.is_err(), "invalid status must be rejected");
    }

    // -----------------------------------------------------------------------
    // 0009 — portal sync (spec module-05 §6)
    // -----------------------------------------------------------------------

    async fn seed_client_matter_user(pool: &SqlitePool) {
        sqlx::query("INSERT INTO clients (id, name) VALUES ('c1', 'Acme Corp')")
            .execute(pool).await.unwrap();
        sqlx::query(
            "INSERT INTO matters (id, client_id, title, matter_type, opened_date)
             VALUES ('M-1', 'c1', 'Test', 'Trademark', date('now'))",
        )
        .execute(pool).await.unwrap();
        sqlx::query(
            "INSERT INTO users (id, email, name, role, password_hash)
             VALUES ('u1', 'slm@persistas.in', 'Sree Lakshmi Menon', 'Partner', 'x')",
        )
        .execute(pool).await.unwrap();
    }

    /// Existing deadlines are backfilled: Statutory → visible, everything else private.
    #[tokio::test]
    async fn portal_sync_backfills_deadline_visibility() {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        let full = sqlx::migrate!("src/db/migrations");
        let before_0009: Vec<_> = full.migrations.iter().filter(|m| m.version < 9).cloned().collect();
        let mut partial = sqlx::migrate!("src/db/migrations");
        partial.migrations = std::borrow::Cow::Owned(before_0009);
        partial.run(&pool).await.unwrap();

        sqlx::query("INSERT INTO clients (id, name) VALUES ('c1', 'Acme Corp')")
            .execute(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO matters (id, client_id, title, matter_type, opened_date)
             VALUES ('M-1', 'c1', 'Test', 'Trademark', date('now'))",
        )
        .execute(&pool).await.unwrap();
        for (id, event_type) in [("d-stat", "Statutory"), ("d-proc", "Procedural"), ("d-cust", "Custom")] {
            sqlx::query(
                "INSERT INTO deadlines (id, matter_id, docketing_event, event_type, due_date, notes)
                 VALUES (?, 'M-1', 'Event', ?, '2027-01-01', 'weak prior art, consider opposing')",
            )
            .bind(id).bind(event_type)
            .execute(&pool).await.unwrap();
        }

        full.run(&pool).await.expect("0009 applies on top of existing data");

        let visible: Vec<String> = sqlx::query_scalar(
            "SELECT id FROM deadlines WHERE is_client_visible = 1 ORDER BY id",
        )
        .fetch_all(&pool).await.unwrap();
        assert_eq!(visible, vec!["d-stat".to_string()]);
    }

    /// New deadlines get the same default through the query layer.
    #[tokio::test]
    async fn new_statutory_deadlines_default_client_visible() {
        use crate::commands::deadlines::CreateDeadlineInput;
        let pool = migrated_pool().await;
        seed_client_matter_user(&pool).await;

        for (id, event_type, expected) in [("n1", "Statutory", 1i64), ("n2", "Procedural", 0), ("n3", "Custom", 0)] {
            let input = CreateDeadlineInput {
                matter_id: "M-1".into(),
                ip_asset_id: None,
                docketing_event: "Event".into(),
                event_type: Some(event_type.into()),
                due_date: "2027-01-01".into(),
                notes: None,
            };
            crate::db::queries::deadlines::create(&pool, id, &input).await.unwrap();
            let visible: i64 = sqlx::query_scalar("SELECT is_client_visible FROM deadlines WHERE id = ?")
                .bind(id).fetch_one(&pool).await.unwrap();
            assert_eq!(visible, expected, "{event_type}");
        }
    }

    /// Sync is off by default, and the single bookkeeping row cannot be duplicated
    /// or enabled without a server URL.
    #[tokio::test]
    async fn sync_state_is_a_disabled_singleton() {
        let pool = migrated_pool().await;
        let (count, enabled): (i64, i64) =
            sqlx::query_as("SELECT COUNT(*), MAX(is_enabled) FROM sync_state")
                .fetch_one(&pool).await.unwrap();
        assert_eq!((count, enabled), (1, 0));

        assert!(sqlx::query("INSERT INTO sync_state (id) VALUES (2)").execute(&pool).await.is_err());
        assert!(sqlx::query("UPDATE sync_state SET is_enabled = 1").execute(&pool).await.is_err(),
            "enabling sync without a server URL must be rejected");
        sqlx::query("UPDATE sync_state SET is_enabled = 1, server_url = 'https://sync.example'")
            .execute(&pool).await.expect("enable with URL");
    }

    /// One email → one portal identity, across clients (spec §15.14).
    #[tokio::test]
    async fn portal_user_email_is_unique_and_normalised() {
        let pool = migrated_pool().await;
        seed_client_matter_user(&pool).await;
        sqlx::query("INSERT INTO clients (id, name) VALUES ('c2', 'Other Ltd')")
            .execute(&pool).await.unwrap();

        let insert = |id: &'static str, client: &'static str, email: &'static str| {
            sqlx::query(
                "INSERT INTO portal_users (id, client_id, full_name, email, invited_by)
                 VALUES (?, ?, 'Name', ?, 'u1')",
            )
            .bind(id).bind(client).bind(email)
            .execute(&pool)
        };
        insert("p1", "c1", "director@acme.in").await.expect("first identity");
        assert!(insert("p2", "c2", "director@acme.in").await.is_err(), "same email, second client");
        assert!(insert("p3", "c1", "Director@Acme.in").await.is_err(), "mixed case must be normalised by Keel");
        assert!(insert("p4", "c1", "not-an-email").await.is_err());

        let bad_status = sqlx::query("UPDATE portal_users SET status = 'Deleted' WHERE id = 'p1'")
            .execute(&pool).await;
        assert!(bad_status.is_err());
    }

    /// Outbox and upload enums, and upload state invariants.
    #[tokio::test]
    async fn outbox_and_upload_constraints_hold() {
        let pool = migrated_pool().await;
        seed_client_matter_user(&pool).await;

        sqlx::query("INSERT INTO sync_outbox (id, entity_type, entity_id, op) VALUES ('o1', 'Matter', 'M-1', 'Upsert')")
            .execute(&pool).await.expect("valid outbox row");
        assert!(sqlx::query("INSERT INTO sync_outbox (id, entity_type, entity_id, op) VALUES ('o2', 'TimeEntry', 't1', 'Upsert')")
            .execute(&pool).await.is_err(), "time entries are never a sync entity");
        assert!(sqlx::query("INSERT INTO sync_outbox (id, entity_type, entity_id, op) VALUES ('o3', 'Matter', 'M-1', 'Merge')")
            .execute(&pool).await.is_err());

        let upload = |id: &'static str, status: &'static str| {
            sqlx::query(
                "INSERT INTO client_uploads (id, client_id, filename, sha256, status, uploaded_at)
                 VALUES (?, 'c1', 'scan.pdf', 'abc', ?, datetime('now'))",
            )
            .bind(id).bind(status)
            .execute(&pool)
        };
        upload("up1", "Pending").await.expect("pending upload");
        assert!(upload("up2", "Ingested").await.is_err(), "ingested requires a document_id");
        assert!(upload("up3", "Rejected").await.is_err(), "rejected requires a reason");
    }
}
