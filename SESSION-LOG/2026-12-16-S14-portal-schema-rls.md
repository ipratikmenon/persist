# Session S14 — M5 Step 2: portal sync schema + RLS

**Date:** 2026-12-16
**Session #:** S14
**Phase:** Phase 2 — Billing & Client Portal
**Module:** Module 5 — Client Portal & Sync
**Step:** Step 2 of 5 (Schema)
**Duration:** ~1 session (continued from S13)
**Model used:** Claude Code (no Deep Analysis)
**Commit:** `[p2/m5] feat: portal sync schema, mirror schema and RLS (Step 2)`

---

## 🎯 Goal

Build the M5 schema on both sides (desktop SQLite + PostgreSQL mirror) and pass the
acceptance gate `test_rls_blocks_cross_client_read` before any portal endpoint exists.

---

## 📋 Starting State

- M5 spec written (S12), awaiting approval. **Approved by the user at the start of this session** —
  all four flagged points accepted as written (statutory deadlines visible by default; no
  messaging/online payment/multi-client users; no time entries to clients; sync off by default).
- B07 closed in S13. Keel `cargo test`: 79 passed, 1 ignored.
- `server/` contained only CLAUDE.md + SERVER-RULES.md.

---

## 🔧 Actions Taken

### 1. Desktop migration `0009_portal_sync.sql`
- `deadlines.is_client_visible INTEGER NOT NULL DEFAULT 0 CHECK (0,1)` + backfill `= 1 WHERE event_type = 'Statutory'`.
- `portal_users` (lower-case email CHECK, UNIQUE email firm-wide, status enum, FK invited_by → users).
- `sync_outbox` (entity_type enum incl. `Client`; no value exists for time entries/notes/users; op Upsert|Delete).
- `client_uploads` (CHECK Ingested ⇒ document_id, Rejected ⇒ reason; sha256; portal_user_id).
- `sync_state` singleton (`CHECK id = 1`), row inserted, **is_enabled = 0**, CHECK cannot enable without server_url, `pull_cursor`.

### 2. Statutory-visible default in Keel
`db/queries/deadlines.rs::create` binds `is_client_visible` via new `client_visible_by_default(event_type)`.
Hand-built test table in that file gained the column.

### 3. Desktop migration tests (`db/mod.rs`)
`portal_sync_backfills_deadline_visibility` (applies 0001–0008, seeds, then 0009),
`new_statutory_deadlines_default_client_visible`, `sync_state_is_a_disabled_singleton`,
`portal_user_email_is_unique_and_normalised`, `outbox_and_upload_constraints_hold`; table list extended.

### 4. Server crate scaffold
`server/Cargo.toml` (sqlx postgres + migrate), `src/lib.rs` exporting `MIGRATOR`. Routes are Step 3b.
`.gitignore` += `server/target/`.

### 5. `server/migrations/0001_mirror.sql`
Spec §7 tables verbatim plus: lower-case email CHECK, `invoices_public.status <> 'Draft'`,
notification kind enum, upload MIME enum + 25 MB CHECK, `CHECK (status <> 'Ingested' OR scan_status = 'Clean')`,
OTP attempts ≤ 5, and three tables the spec lacked: `inbound.portal_refresh_tokens`,
`inbound.portal_logins`, `inbound.portal_preferences`. Per-client indexes.

### 6. `server/migrations/0002_rls.sql`
- Roles created if missing (cluster-wide): `portal_reader`, `portal_writer`, `upload_scanner`, `sync_writer`, `portal_auth`.
- `REVOKE ALL … FROM PUBLIC`; ENABLE + FORCE RLS on every table in both schemas (loop).
- Context helpers `mirror.ctx_client_id()` / `ctx_portal_user_id()` → NULL when unset/empty.
- Policies per role (`TO …`): reader SELECT own client; portal_users only self; writer inserts own-client,
  as-self, Pending/Pending, matter/invoice must be RLS-visible; `read_at` only mirror write; scanner sets
  `scan_status` on pending only; sync_writer full mirror + inbound SELECT/ack, **no inbound INSERT**.
- `mirror.portal_login_lookup(email)` SECURITY DEFINER, owned by `portal_auth`, pinned search_path.

### 7. `server/tests/rls.rs` — 10 tests
Throwaway DB per test, migrations run as a **non-superuser owner** role, seeded via the real write
paths (mirror as sync_writer, inbound as portal_writer). Gate + structural + context-leak + owner-bound +
write-rule + scanner/ingest + login-lookup + draft-refusal tests. Fails (not skips) without `PERSIST_TEST_PG_URL`.

### 8. Mutation check
Temporarily replaced `deadlines_public`'s policy with `USING (client_id IS NOT NULL)` → gate failed with
"portal_reader read another client's row from mirror.deadlines_public". Restored from backup; re-run green.

### 9. Docs
`src-tauri/src/db/SCHEMA.md` (0009), new `server/SCHEMA.md`, spec status → Approved + new §8.1
"Step 2 amendments", PROGRESS.md.

---

## 💻 Commands Run

```bash
pg_ctlcluster 16 main start
su postgres -c "psql -c \"ALTER USER postgres PASSWORD 'postgres';\""
cd src-tauri && cargo test                               # 84 passed, 1 ignored
cd server && PERSIST_TEST_PG_URL=postgres://postgres:postgres@localhost:5432/postgres cargo test   # 10/10
```

First server run: all 10 failed in seed — sync_writer had (correctly) no INSERT on inbound.*; seed changed to
use portal_writer. Then an `ORDER BY 1 COLLATE "C"` typed as integer literal; fixed with an expression.

---

## 📁 Files Created
- `src-tauri/src/db/migrations/0009_portal_sync.sql`
- `server/Cargo.toml`, `server/Cargo.lock`, `server/src/lib.rs`
- `server/migrations/0001_mirror.sql`, `server/migrations/0002_rls.sql`
- `server/tests/rls.rs`, `server/SCHEMA.md`
- `SESSION-LOG/2026-12-16-S14-portal-schema-rls.md`

## 📝 Files Modified
- `src-tauri/src/db/mod.rs`, `src-tauri/src/db/queries/deadlines.rs`, `src-tauri/src/db/SCHEMA.md`
- `specs/module-05-portal.md`, `PROGRESS.md`, `.gitignore`

---

## ✅ Tasks Completed
- M5 Step 1 approval recorded
- M5 Step 2: desktop migration, mirror schema, RLS + roles — **gate passes**

## ❌ Tasks NOT Completed (and why)
- `is_client_visible` not yet on the `Deadline` IPC type / Deck — belongs with Step 3a commands
  (`set_deadline_client_visible`).
- `pnpm build` not run — no Deck changes.

## 🐛 Bugs Found
- None new. B08 (from S13) still open.

## 🤔 Decisions Made
See PROGRESS.md decision log (Dec 2026 rows): spec approved as written; non-superuser migration owner;
definer-function login lookup; separate sync_writer/upload_scanner roles; gate fails without PG.

## ⚠️ Warnings / Watch Out
- Hetzner deploy must create login roles and GRANT the NOLOGIN group roles to them; the migration role
  needs CREATEROLE (for the group roles) and must not be a superuser.
- `inbound.otp_challenges` / `portal_refresh_tokens` are intentionally not client-scoped — Step 3c must
  look them up by email / token hash only.
- The FastAPI middleware must use `set_config(..., true)` (transaction-local) — a session-level `SET`
  would leak across pooled connections.

## 📌 Next Session
M5 Step 3a — Keel sync engine: allow-list `projection.rs` with tests proving denied fields never serialise,
outbox drain/push/pull/backoff, `db/queries/{sync,portal_users}.rs`, 15 `commands/sync.rs` commands,
`is_client_visible` on `Deadline` + `ipc-types.ts`; refuse `CleanOutcome::Unchanged` when sharing.
