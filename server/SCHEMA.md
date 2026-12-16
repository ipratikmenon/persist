# Persist Sync Server — PostgreSQL Schema

Human-readable reference for the mirror database (Hetzner Managed PostgreSQL).
Update after every migration in `server/migrations/`. Never edit an applied migration.
Contract: `specs/module-05-portal.md` §5–§8.

---

## Migration History

| Migration | Description | Date |
|---|---|---|
| `0001_mirror.sql` | `mirror.*` projection tables + `inbound.*` client-authored/auth tables | Phase 2 M5 Step 2 (S14) |
| `0002_rls.sql` | Roles, grants, forced RLS on every table, login lookup function | Phase 2 M5 Step 2 (S14) |

Run migrations as the database **owner** role, never as a superuser — `FORCE ROW
LEVEL SECURITY` then binds the owner too (it reads zero rows; tested).

---

## Two schemas

| Schema | Holds | Written by | Truth? |
|---|---|---|---|
| `mirror` | Allow-listed projection of desktop SQLite | `sync_writer` only (+ `portal_writer` → `client_notifications.read_at`) | No — overwritten by every push. Desktop always wins |
| `inbound` | Client uploads, disputes, preferences, login events, OTP + refresh-token hashes | `portal_writer` (own client), `upload_scanner` (scan verdict) | No — desktop pulls, validates, may refuse |

No privileged column exists anywhere in `mirror.*`: no `internal_notes`,
`clients.notes`, time entries, rates, `deadlines.notes`, `matter_parties`, user
ids, vault paths. Money is `NUMERIC(14,2)`.

---

## `mirror.*` tables

| Table | Key columns | RLS (portal_reader) |
|---|---|---|
| `clients` | id, name | `id = ctx_client_id()` |
| `portal_users` | id, client_id, full_name, email (UNIQUE, lower-case), phone, status, last_login_at | `client_id = ctx AND id = ctx_portal_user_id()` — a user sees only themselves |
| `matters_public` | id, client_id, title, matter_type, status, opened_date, forum, jurisdiction, client_notes, responsible_attorney (name), next_deadline_* | `client_id = ctx` (also portal_writer) |
| `deadlines_public` | id, client_id, matter_id, docketing_event, due_date, status | `client_id = ctx` |
| `ip_assets_public` | id, client_id, matter_id, asset_type, title, application/registration numbers, dates, status, classes JSONB, jurisdiction | `client_id = ctx` |
| `documents_shared` | id, client_id, matter_id, filename, category, mime_type, file_size_bytes, version, description, object_key, sha256, shared_at | `client_id = ctx` |
| `invoices_public` | id, client_id, status (**CHECK ≠ 'Draft'**), dates, subtotal, cgst/sgst/igst, total_with_tax, amount_paid, notes, pdf_object_key | `client_id = ctx` (also portal_writer) |
| `payments_public` | id, client_id, invoice_id, amount, payment_date, method, reference | `client_id = ctx` |
| `client_notifications` | id, client_id, kind (enum), title, body, matter_id, created_at, read_at | `client_id = ctx` (also portal_writer); portal_writer may UPDATE `read_at` only |

All carry `updated_at TIMESTAMPTZ`. Children cascade from `clients` / `matters_public` / `invoices_public`.

## `inbound.*` tables

| Table | Purpose | Access |
|---|---|---|
| `client_uploads` | Quarantined client upload (≤25 MB; pdf/docx/jpeg/png/tiff MIME enum). `scan_status` Pending→Clean/Infected/Failed; `status` Pending→Ingested/Rejected. **CHECK: Ingested ⇒ Clean** | portal_writer INSERT (own client, as self, Pending/Pending, own matter or NULL); reader/writer SELECT own client; upload_scanner UPDATE `scan_status` while Pending; sync_writer UPDATE `status` |
| `invoice_disputes` | "Raise a query" on an invoice | portal_writer INSERT only against an RLS-visible (own) invoice; SELECT own client; sync_writer acks |
| `portal_preferences` | Notification preferences (PATCH /profile) | own user's row only |
| `portal_logins` | Login events → desktop `portal_users.last_login_at` | portal_writer INSERT as self; sync_writer reads/acks |
| `otp_challenges` | bcrypt code hash, 10-min expiry, ≤5 attempts | portal_writer only; **not client-scoped** (pre-auth) |
| `portal_refresh_tokens` | sha256 of rotating refresh token, rotation chain | portal_writer only; **not client-scoped** (pre-auth) |

`portal_preferences`, `portal_logins` and `portal_refresh_tokens` were added in Step 2 to fill gaps in spec §7 (see spec §7 note).

---

## Roles

All `NOLOGIN`; deployment grants membership to real login roles.

| Role | Used by | Can |
|---|---|---|
| `portal_reader` | FastAPI reads | SELECT mirror.* + client-readable inbound.*, own client only. No writes |
| `portal_writer` | FastAPI writes | Inbound inserts for own client; `read_at`; auth-flow tables |
| `upload_scanner` | ClamAV worker | `UPDATE (scan_status)` on pending uploads. Nothing else |
| `sync_writer` | Axum sync server | All of mirror.*; SELECT inbound.*; `UPDATE (status)` to ack. **Cannot insert into inbound** |
| `portal_auth` | Owner of `mirror.portal_login_lookup` | SELECT (id, client_id, email, status) of portal_users. Nobody logs in as it |

## Client context

Per request, inside the transaction, after JWT verification:

```sql
SELECT set_config('app.current_client_id',      $cid, true);  -- = SET LOCAL
SELECT set_config('app.current_portal_user_id', $sub, true);
```

`mirror.ctx_client_id()` / `mirror.ctx_portal_user_id()` return NULL when unset
or empty, so no policy can ever match. Transaction-local settings cannot leak
across pooled connections (tested).

## Login lookup

`mirror.portal_login_lookup(email) → (portal_user_id, client_id, status)` —
`SECURITY DEFINER`, owned by `portal_auth`, `search_path` pinned. OTP login
needs to resolve an email *before* a client context exists; this returns one
exact (trimmed, lower-cased) match and nothing else. EXECUTE: portal_reader,
portal_writer only.

---

## Tests (`server/tests/rls.rs`)

Run against real PostgreSQL; migrations applied as a non-superuser owner:

```bash
PERSIST_TEST_PG_URL=postgres://postgres:postgres@localhost:5432/postgres cargo test
```

Without `PERSIST_TEST_PG_URL` the suite **fails** — a security gate must never pass by being skipped.

| Test | Proves |
|---|---|
| `test_rls_blocks_cross_client_read` | **M5 gate.** Every table, both portal roles, unfiltered: no other client's row; own rows visible |
| `every_table_has_forced_rls` | Table list complete; RLS enabled + forced everywhere |
| `missing_or_empty_context_sees_nothing` | No / empty / unknown context → 0 rows |
| `context_does_not_leak_across_pooled_transactions` | SET LOCAL scope on one pooled connection |
| `owner_role_is_bound_by_rls` | FORCE binds the owner |
| `portal_reader_cannot_write` | Read role cannot mutate anything |
| `portal_writer_inserts_only_for_its_own_client` | Spoofed client/user, other client's matter/invoice, self-declared clean scan all rejected |
| `scan_verdict_and_ingest_rules` | Scanner scope; Ingested requires Clean |
| `login_lookup_is_narrow` | Case-insensitive exact match, 3 columns, restricted EXECUTE |
| `mirror_refuses_draft_invoices` | Drafts cannot enter the mirror |

The gate was mutation-checked in S14: a deliberately leaky policy on
`deadlines_public` makes it fail.
