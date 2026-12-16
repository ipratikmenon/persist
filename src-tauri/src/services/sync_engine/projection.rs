// Allow-list projection — the ONLY place desktop rows become portal-visible
// payloads (spec module-05 §5.1). Reviewers: treat any change here as
// security-relevant.
//
// Rules:
//   * Every output field is named explicitly. Nothing is copied wholesale.
//   * Visibility decisions live here too: a projection returns None when the
//     row must not be in the mirror (hidden deadline, unshared document, draft
//     invoice, payment on a draft). The engine turns None into a tombstone.
//   * Never project: internal_notes, clients.notes/gstin/pan, deadlines.notes,
//     time entries, rates, tags, matter_parties, user ids, vault_path, pdf_doc_id.
//
// The tests at the bottom fill EVERY column of every source table with a
// canary, run the real queries + projections, and assert that only allow-listed
// canaries appear. They enumerate columns from the live schema, so a column
// added in a future migration is covered without anyone editing the test.

use super::wire::*;
use crate::db::queries::sync::*;

/// Round to paise and format as a two-decimal string.
pub fn money(value: f64) -> Money {
    let paise = (value * 100.0).round() as i64;
    let sign = if paise < 0 { "-" } else { "" };
    let abs = paise.unsigned_abs();
    Money(format!("{sign}{}.{:02}", abs / 100, abs % 100))
}

/// SQLite `datetime('now')` text ("YYYY-MM-DD HH:MM:SS", UTC) → RFC 3339.
pub fn utc_timestamp(sqlite: &str) -> String {
    match chrono::NaiveDateTime::parse_from_str(sqlite, "%Y-%m-%d %H:%M:%S") {
        Ok(dt) => dt.and_utc().to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
        Err(_) => sqlite.to_string(),
    }
}

pub fn project_client(c: &ClientSrc) -> ClientPublic {
    ClientPublic { id: c.id.clone(), name: c.name.clone() }
}

pub fn project_portal_user(u: &PortalUserSrc) -> PortalUserPublic {
    PortalUserPublic {
        id: u.id.clone(),
        client_id: u.client_id.clone(),
        full_name: u.full_name.clone(),
        email: u.email.clone(),
        phone: u.phone.clone(),
        status: u.status.clone(),
        last_login_at: u.last_login_at.as_deref().map(utc_timestamp),
    }
}

pub fn project_matter(m: &MatterSrc) -> MatterPublic {
    MatterPublic {
        id: m.id.clone(),
        client_id: m.client_id.clone(),
        title: m.title.clone(),
        matter_type: m.matter_type.clone(),
        status: m.status.clone(),
        opened_date: m.opened_date.clone(),
        forum: m.forum.clone(),
        jurisdiction: m.jurisdiction.clone(),
        client_notes: m.client_notes.clone(),
        responsible_attorney: m.responsible_attorney.clone(),
        next_deadline_date: m.next_deadline_date.clone(),
        next_deadline_event: m.next_deadline_event.clone(),
    }
}

/// None unless the attorney has made the deadline client-visible.
pub fn project_deadline(d: &DeadlineSrc) -> Option<DeadlinePublic> {
    if d.is_client_visible != 1 {
        return None;
    }
    Some(DeadlinePublic {
        id: d.id.clone(),
        client_id: d.client_id.clone(),
        matter_id: d.matter_id.clone(),
        docketing_event: d.docketing_event.clone(),
        due_date: d.due_date.clone(),
        status: d.status.clone(),
    })
}

pub fn project_ip_asset(a: &IpAssetSrc) -> IpAssetPublic {
    // classes is a JSON array of class numbers; anything else becomes [].
    let classes = match serde_json::from_str::<serde_json::Value>(&a.classes) {
        Ok(v @ serde_json::Value::Array(_)) if v.as_array().unwrap().iter().all(|c| c.is_number()) => v,
        _ => serde_json::Value::Array(vec![]),
    };
    IpAssetPublic {
        id: a.id.clone(),
        client_id: a.client_id.clone(),
        matter_id: a.matter_id.clone(),
        asset_type: a.asset_type.clone(),
        title: a.title.clone(),
        application_number: a.application_number.clone(),
        registration_number: a.registration_number.clone(),
        filing_date: a.filing_date.clone(),
        registration_date: a.registration_date.clone(),
        expiry_date: a.expiry_date.clone(),
        status: a.status.clone(),
        classes,
        jurisdiction: a.jurisdiction.clone(),
    }
}

/// Is this document eligible to be shared at all? (Checked before any bytes are read.)
pub fn document_is_shared(d: &DocumentSrc) -> bool {
    d.is_shared_with_client == 1
}

/// None unless shared. `object_key`/`sha256` describe the CLEANED bytes already
/// uploaded; the vault path never appears.
pub fn project_document(d: &DocumentSrc, object_key: &str, sha256: &str) -> Option<DocumentPublic> {
    if !document_is_shared(d) {
        return None;
    }
    Some(DocumentPublic {
        id: d.id.clone(),
        client_id: d.client_id.clone(),
        matter_id: d.matter_id.clone(),
        filename: d.filename.clone(),
        category: d.category.clone(),
        mime_type: d.mime_type.clone(),
        file_size_bytes: d.file_size_bytes,
        version: d.version,
        description: d.description.clone(),
        object_key: object_key.to_string(),
        sha256: sha256.to_string(),
        shared_at: utc_timestamp(&d.created_at),
    })
}

/// Drafts never sync (spec §15.7).
pub fn invoice_is_issued(i: &InvoiceSrc) -> bool {
    i.status != "Draft"
}

pub fn project_invoice(i: &InvoiceSrc, pdf_object_key: Option<&str>) -> Option<InvoicePublic> {
    if !invoice_is_issued(i) {
        return None;
    }
    Some(InvoicePublic {
        id: i.id.clone(),
        client_id: i.client_id.clone(),
        status: i.status.clone(),
        invoice_date: i.invoice_date.clone(),
        due_date: i.due_date.clone(),
        subtotal: money(i.subtotal),
        cgst_amount: money(i.cgst_amount),
        sgst_amount: money(i.sgst_amount),
        igst_amount: money(i.igst_amount),
        total_with_tax: money(i.total_with_tax),
        amount_paid: money(i.amount_paid),
        notes: i.notes.clone(),
        pdf_object_key: pdf_object_key.map(str::to_string),
    })
}

pub fn project_payment(p: &PaymentSrc) -> Option<PaymentPublic> {
    if p.invoice_status == "Draft" {
        return None;
    }
    Some(PaymentPublic {
        id: p.id.clone(),
        client_id: p.client_id.clone(),
        invoice_id: p.invoice_id.clone(),
        amount: money(p.amount),
        payment_date: p.payment_date.clone(),
        method: p.method.clone(),
        reference: p.reference.clone(),
    })
}

pub fn project_notification(n: &NotificationSrc) -> NotificationPublic {
    NotificationPublic {
        id: n.id.clone(),
        client_id: n.client_id.clone(),
        kind: n.kind.clone(),
        title: n.title.clone(),
        body: n.body.clone(),
        matter_id: n.matter_id.clone(),
        created_at: utc_timestamp(&n.created_at),
    }
}

// ---------------------------------------------------------------------------
// Tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::SqlitePool;

    #[test]
    fn money_rounds_to_paise_without_float_noise() {
        assert_eq!(money(11800.0).0, "11800.00");
        assert_eq!(money(0.1 + 0.2).0, "0.30");
        assert_eq!(money(1234.005).0, "1234.01");
        assert_eq!(money(99.999).0, "100.00");
        assert_eq!(money(-5.5).0, "-5.50");
        assert_eq!(money(0.0).0, "0.00");
    }

    #[test]
    fn timestamps_become_rfc3339_utc() {
        assert_eq!(utc_timestamp("2026-12-16 09:30:00"), "2026-12-16T09:30:00Z");
    }

    // ---- The leak test -----------------------------------------------------

    /// Columns allowed to reach a payload, per source table. A canary placed in
    /// any OTHER column must never appear in any serialised payload.
    /// Join-derived values (client_id via matters, users.name) are covered by
    /// the tables they come from.
    const ALLOWED: &[(&str, &[&str])] = &[
        ("clients", &["id", "name"]),
        ("portal_users", &["id", "client_id", "full_name", "email", "phone", "status", "last_login_at"]),
        ("matters", &["id", "client_id", "title", "matter_type", "status", "opened_date", "forum",
                      "jurisdiction", "client_notes"]),
        ("users", &["name"]),
        ("deadlines", &["id", "matter_id", "docketing_event", "due_date", "status"]),
        ("ip_assets", &["id", "matter_id", "asset_type", "title", "application_number", "registration_number",
                        "filing_date", "registration_date", "expiry_date", "status", "classes", "jurisdiction"]),
        ("documents", &["id", "matter_id", "filename", "category", "mime_type", "file_size_bytes", "version",
                        "description", "created_at"]),
        ("invoices", &["id", "client_id", "status", "invoice_date", "due_date", "subtotal", "cgst_amount",
                       "sgst_amount", "igst_amount", "total_with_tax", "amount_paid", "notes"]),
        ("payments", &["id", "invoice_id", "amount", "payment_date", "method", "reference"]),
        ("portal_notifications", &["id", "client_id", "kind", "title", "body", "matter_id", "created_at"]),
    ];

    /// Tables whose rows must never contribute a single byte to a payload.
    const NEVER: &[&str] = &["time_entries", "invoice_line_items", "firm_settings", "sessions", "matter_parties"];

    async fn migrated() -> SqlitePool {
        let pool = SqlitePool::connect("sqlite::memory:").await.unwrap();
        sqlx::migrate!("src/db/migrations").run(&pool).await.unwrap();
        pool
    }

    /// Seed one valid row per table, then overwrite every TEXT column that is
    /// not allow-listed (and not needed for joins) with `CANARY_<table>_<col>`.
    /// Columns whose CHECK constraint rejects the canary keep their enum value —
    /// an enum value cannot carry privileged content.
    async fn seed_with_canaries(pool: &SqlitePool) {
        for sql in [
            "INSERT INTO users (id, name, email, role, password_hash) VALUES ('u1', 'Sree Lakshmi Menon', 'slm@firm.in', 'Partner', 'HASH')",
            "INSERT INTO clients (id, name) VALUES ('c1', 'Acme Corp')",
            "INSERT INTO matters (id, client_id, title, matter_type, opened_date, responsible_partner_id)
             VALUES ('M-1', 'c1', 'PETALVEDA mark', 'Trademark', '2026-01-01', 'u1')",
            "INSERT INTO matter_parties (id, matter_id, user_id, role) VALUES ('mp1', 'M-1', 'u1', 'Partner')",
            "INSERT INTO deadlines (id, matter_id, docketing_event, event_type, due_date, is_client_visible)
             VALUES ('d1', 'M-1', 'Renewal', 'Statutory', '2027-01-01', 1)",
            "INSERT INTO ip_assets (id, matter_id, asset_type, title, classes) VALUES ('a1', 'M-1', 'Trademark', 'PETALVEDA', '[3,5]')",
            "INSERT INTO documents (id, matter_id, filename, vault_path, is_shared_with_client)
             VALUES ('doc1', 'M-1', 'filing.pdf', 'M-1/doc1.enc', 1)",
            "INSERT INTO invoices (id, client_id, status, invoice_date, created_by, total_with_tax)
             VALUES ('INV-1', 'c1', 'Sent', '2026-02-01', 'u1', 11800.004)",
            "INSERT INTO time_entries (id, matter_id, user_id, date, hours, rate_per_hour, description, invoice_id)
             VALUES ('t1', 'M-1', 'u1', '2026-01-15', 2.0, 9000, 'drafted', 'INV-1')",
            "INSERT INTO invoice_line_items (id, invoice_id, time_entry_id, description, hours, rate, amount)
             VALUES ('li1', 'INV-1', 't1', 'drafted', 2.0, 9000, 18000)",
            "INSERT INTO payments (id, invoice_id, amount, payment_date, recorded_by) VALUES ('p1', 'INV-1', 5000, '2026-02-10', 'u1')",
            "INSERT INTO portal_users (id, client_id, full_name, email, invited_by) VALUES ('pu1', 'c1', 'Director', 'dir@acme.in', 'u1')",
            "INSERT INTO portal_notifications (id, client_id, kind, title) VALUES ('n1', 'c1', 'InvoiceIssued', 'Invoice issued')",
        ] {
            sqlx::query(sql).execute(pool).await.unwrap_or_else(|e| panic!("seed failed: {e}\n{sql}"));
        }

        // Keys that joins and filters depend on keep their real values.
        let keep = ["id", "client_id", "matter_id", "invoice_id", "user_id", "responsible_partner_id",
                    "is_client_visible", "is_shared_with_client", "status", "vault_path", "time_entry_id"];

        let tables: Vec<String> = sqlx::query_scalar(
            "SELECT name FROM sqlite_master WHERE type = 'table' AND name NOT LIKE 'sqlite_%' AND name NOT LIKE '_sqlx%'",
        ).fetch_all(pool).await.unwrap();

        for table in tables {
            let cols: Vec<(String, String)> = sqlx::query_as(&format!("SELECT name, type FROM pragma_table_info('{table}')"))
                .fetch_all(pool).await.unwrap();
            let allowed: &[&str] = ALLOWED.iter().find(|(t, _)| *t == table).map(|(_, c)| *c).unwrap_or(&[]);
            for (col, ty) in cols {
                if keep.contains(&col.as_str()) || allowed.contains(&col.as_str()) {
                    continue;
                }
                let ty = ty.to_ascii_uppercase();
                if ty.contains("INT") || ty.contains("REAL") {
                    continue; // numbers cannot carry a text canary
                }
                // Best effort: CHECK-constrained enums reject the canary and keep their value.
                let _ = sqlx::query(&format!("UPDATE {table} SET {col} = 'CANARY_{table}_{col}'"))
                    .execute(pool).await;
            }
        }

        // Make sure the canaries the spec cares most about are really in place.
        for (sql, what) in [
            ("SELECT internal_notes FROM matters", "matters.internal_notes"),
            ("SELECT notes FROM deadlines", "deadlines.notes"),
            ("SELECT notes FROM clients", "clients.notes"),
            ("SELECT gstin FROM clients", "clients.gstin"),
            ("SELECT tags FROM matters", "matters.tags"),
            ("SELECT description FROM time_entries", "time_entries.description"),
        ] {
            let v: Option<String> = sqlx::query_scalar(sql).fetch_one(pool).await.unwrap();
            assert!(v.unwrap_or_default().starts_with("CANARY_"), "canary missing in {what}");
        }
    }

    async fn all_payloads(pool: &SqlitePool) -> Vec<String> {
        let mut out = Vec::new();
        let ser = |r: Record| serde_json::to_string(&PushItem::Upsert { record: r }).unwrap();
        out.push(ser(Record::Client(project_client(&client_src(pool, "c1").await.unwrap().unwrap()))));
        out.push(ser(Record::PortalUser(project_portal_user(&portal_user_src(pool, "pu1").await.unwrap().unwrap()))));
        out.push(ser(Record::Matter(project_matter(&matter_src(pool, "M-1").await.unwrap().unwrap()))));
        out.push(ser(Record::Deadline(project_deadline(&deadline_src(pool, "d1").await.unwrap().unwrap()).unwrap())));
        out.push(ser(Record::IpAsset(project_ip_asset(&ip_asset_src(pool, "a1").await.unwrap().unwrap()))));
        let doc = document_src(pool, "doc1").await.unwrap().unwrap();
        out.push(ser(Record::Document(project_document(&doc, "obj-key", "abc123").unwrap())));
        let inv = invoice_src(pool, "INV-1").await.unwrap().unwrap();
        out.push(ser(Record::Invoice(project_invoice(&inv, Some("pdf-key")).unwrap())));
        out.push(ser(Record::Payment(project_payment(&payment_src(pool, "p1").await.unwrap().unwrap()).unwrap())));
        out.push(ser(Record::Notification(project_notification(&notification_src(pool, "n1").await.unwrap().unwrap()))));
        out
    }

    #[tokio::test]
    async fn denied_columns_never_reach_any_payload() {
        let pool = migrated().await;
        seed_with_canaries(&pool).await;
        let payloads = all_payloads(&pool).await;
        let all = payloads.join("\n");

        // Any canary in a payload is a leak: canaries were only written to
        // columns that are NOT allow-listed.
        if let Some(pos) = all.find("CANARY_") {
            let end = all[pos..].find('"').map(|e| pos + e).unwrap_or(all.len());
            panic!("denied column leaked into a payload: {}\n\n{all}", &all[pos..end]);
        }
        for secret in ["M-1/doc1.enc", "HASH", "slm@firm.in", "\"u1\"", "9000", "18000", "drafted"] {
            assert!(!all.contains(secret), "{secret:?} leaked:\n{all}");
        }
        for table in NEVER {
            assert!(!all.contains(&format!("CANARY_{table}")), "{table} leaked");
        }

        // Allow-listed content does arrive.
        for expected in ["Acme Corp", "PETALVEDA mark", "Sree Lakshmi Menon", "Renewal", "filing.pdf",
                         "\"11800.00\"", "\"5000.00\"", "Invoice issued", "dir@acme.in", "[3,5]"] {
            assert!(all.contains(expected), "{expected:?} missing:\n{all}");
        }
    }

    #[tokio::test]
    async fn visibility_rules_are_enforced_in_projection() {
        let pool = migrated().await;
        seed_with_canaries(&pool).await;

        sqlx::query("UPDATE deadlines SET is_client_visible = 0").execute(&pool).await.unwrap();
        assert!(project_deadline(&deadline_src(&pool, "d1").await.unwrap().unwrap()).is_none());

        sqlx::query("UPDATE documents SET is_shared_with_client = 0").execute(&pool).await.unwrap();
        assert!(project_document(&document_src(&pool, "doc1").await.unwrap().unwrap(), "k", "s").is_none());

        sqlx::query("UPDATE invoices SET status = 'Draft'").execute(&pool).await.unwrap();
        assert!(project_invoice(&invoice_src(&pool, "INV-1").await.unwrap().unwrap(), None).is_none());
        assert!(project_payment(&payment_src(&pool, "p1").await.unwrap().unwrap()).is_none(),
            "a payment on a draft invoice must not sync");
    }

    #[tokio::test]
    async fn next_deadline_summary_uses_only_visible_pending_deadlines() {
        let pool = migrated().await;
        seed_with_canaries(&pool).await;
        // An earlier but hidden deadline must not surface through the matter summary.
        sqlx::query("INSERT INTO deadlines (id, matter_id, docketing_event, due_date, is_client_visible, notes)
                     VALUES ('d0', 'M-1', 'Internal strategy review', '2026-06-01', 0, 'consider opposing')")
            .execute(&pool).await.unwrap();
        let m = project_matter(&matter_src(&pool, "M-1").await.unwrap().unwrap());
        assert_eq!(m.next_deadline_date.as_deref(), Some("2027-01-01"));
        assert_ne!(m.next_deadline_event.as_deref(), Some("Internal strategy review"));
    }

    #[test]
    fn malformed_classes_become_an_empty_array() {
        let mut a = IpAssetSrc {
            id: "a".into(), client_id: "c".into(), matter_id: "m".into(), asset_type: "Trademark".into(),
            title: "T".into(), application_number: None, registration_number: None, filing_date: None,
            registration_date: None, expiry_date: None, status: "Pending".into(),
            classes: "[\"see internal memo\"]".into(), jurisdiction: "India".into(),
        };
        assert_eq!(project_ip_asset(&a).classes, serde_json::json!([]));
        a.classes = "[9, 42]".into();
        assert_eq!(project_ip_asset(&a).classes, serde_json::json!([9, 42]));
    }
}
