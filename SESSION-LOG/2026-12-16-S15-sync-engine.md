# Session S15 — M5 Step 3a: Keel sync engine

**Date:** 2026-12-16
**Session #:** S15
**Phase:** Phase 2 — Billing & Client Portal
**Module:** Module 5 — Client Portal & Sync
**Step:** Step 3a of 5 (Keel)
**Duration:** ~1 long session (continued from S14, across a context compaction)
**Model used:** Claude Code (no Deep Analysis)
**Commit:** `[p2/m5] feat: Keel sync engine (Step 3a)`

---

## 🎯 Goal

User: "Start Step 3a". Build the desktop half of client portal sync (spec §17 Step 3a):
- allow-list projection with tests proving denied fields never serialise;
- outbox drain, push/pull, backoff;
- `db/queries/sync.rs` + `portal_users.rs`;
- the §11 commands;
- `is_client_visible` exposed on `Deadline` and in `ipc-types.ts`;
- refuse `CleanOutcome::Unchanged` when sharing.

Gate: `cargo test` green; projection tests prove no denied field escapes.

---

## 📋 Starting State

- Step 2 done (S14): `0009_portal_sync.sql`, server mirror schema + RLS, gate green.
- `commands/sync.rs` was a stub returning a fake `SyncStatus` (serialised snake_case, while
  `ipc-types.ts` expected camelCase — a latent mismatch).
- `clean_metadata()` real since S13.
- Keel: 84 passed, 1 ignored.

---

## 🔧 Actions Taken

### 1. Migration `0010_sync_outbox_triggers.sql`
- Design choice: outbox rows come from **SQLite triggers**, not per-command enqueues, so no
  current or future write path can skip the outbox.
- 25 triggers across 9 tables, all gated on `sync_state.is_enabled = 1`.
- `UPDATE OF` lists only mirrored columns, so internal notes, rates and the 15-minute urgency
  refresh enqueue nothing.
- Deadline writes also enqueue their Matter (next-deadline summary). Payment writes also enqueue
  their Invoice. Portal-user writes also enqueue their Client.
- Documents fire only when shared before or after the write; invoices only when non-Draft
  before or after.
- New tables:
  - `portal_notifications` (DocumentRequested etc.);
  - `invoice_disputes` (pulled from inbound);
  - `sync_mirror_index` (what the server holds, as acked — gates tombstones).
- `client_uploads` gains `mime_type` and `scan_status`.

### 2. Query layer
- `db/queries/sync.rs` has four parts.
- **Source structs:** with explicit column lists. `DocumentSrc` carries `vault_path` for reading
  the vault, but it is never projected.
- **Outbox and state:** outbox helpers, plus sync_state. `set_enabled(true)` enqueues a Client
  snapshot per portal-enabled client in the same transaction.
- **Inbound:**
  - upload recording validates the portal user and matter belong to the client;
  - disputes are recorded only for the client's own invoice;
  - logins only ever advance `last_login_at`.
- **Mirror index and notifications:** mirror-index maintenance and notification creation.
- `db/queries/portal_users.rs`: create, get, get_by_email, list_for_client, set_status,
  client_exists.
- `queries/deadlines.rs`: `is_client_visible` in row and SELECTs + `set_client_visible`.
- `queries/documents.rs`: `set_shared`.

### 3. `services/sync_engine/`
- `wire.rs` — the single network contract:
  - EntityType in FK order, `Record` (tagged), `PushItem`;
  - pull/ack shapes;
  - server obligations in the header.
- `projection.rs`:
  - one `project_*` per entity;
  - money rounded to paise as strings, timestamps RFC 3339 UTC;
  - hidden deadlines, unshared docs, draft invoices and their payments project to `None`.
- `transport.rs`:
  - `SyncTransport` trait;
  - `HttpTransport` with mTLS (PKCS#8 identity), a pinned CA with built-in roots disabled,
    and https only;
  - URL validation; capped upload download.
- `mod.rs` — the `Engine`. Push:
  - coalesces the outbox and re-projects;
  - sends tombstones only for indexed ids;
  - a Client upsert means a full snapshot of that client's visible data;
  - orders items (upserts parents-first, deletes children-first);
  - uploads cleaned document bytes; `Unchanged` ⇒ "refusing to share", deferred per item;
  - on failure the outbox is kept and attempts and last_error are recorded;
  - on success the index is updated and the outbox cleared.
- Pull:
  - records uploads, disputes and logins;
  - auto-rejects infected or unknown-client uploads;
  - acks.
- Ingest: Pending + Clean, same-client matter, sha256 check, clean, allowed format, vault, ack.
- Background loop: push every 5 min with backoff (1→30 min), pull every 15. `SyncRuntime`
  serialises runs.
- `tests.rs` holds 14 tests against an in-memory fake server (listed below).
- `services/keychain.rs`:
  - generic `store_secret/load_secret/clear_secret` (0600 file fallback);
  - removed the dead `#[cfg(any())]` block.

### 4. Commands, wiring, Deck
- `commands/sync.rs`: 16 commands.
  - The spec's 15, plus `configure_sync` for the URL and PEMs, which go to the keychain.
  - Role checks follow spec §3/§11.
  - Unshare, revoke, invite and enable trigger an immediate best-effort push.
- `lib.rs`:
  - `AppState.sync: Arc<SyncRuntime>`;
  - the sync loop is spawned at setup;
  - 14 new commands registered.
- `Cargo.toml`: reqwest gains the `native-tls` feature (needed for `Identity::from_pkcs8_pem`).
- Deck:
  - `Deadline.isClientVisible`;
  - `SyncStatus` extended;
  - new types: PortalUser, ClientUpload, InvoiceDispute and inputs;
  - `keel.sync.configure/setEnabled`, `keel.portal.*`;
  - sync store defaults.

### 5. Verification
- Full Keel suite: **106 passed, 1 ignored**.
- Mutation check 1: projection ignores `is_client_visible` → 2 tests fail. The snapshot query
  also filters, so there are two layers.
- Mutation check 2: engine accepts `Unchanged` → the refusal test fails.
- Both mutations were reverted.
- `pnpm build` passes.

### 6. Docs
- SCHEMA.md: 0010 tables and trigger rules; `pull_cursor` marked unused.
- Spec §11.1 (Step 3a notes) and §12.1 (wire contract and server obligations).
- PROGRESS.md.

---

## 💻 Commands Run

```bash
cd src-tauri && cargo test sync          # iterate on engine + projection tests
cd src-tauri && cargo build              # command layer
cd src-tauri && cargo test               # 106 passed, 1 ignored
pnpm install --frozen-lockfile           # node_modules absent in fresh container
pnpm build                               # tsc + vite: PASS (472 modules)
pnpm test --run                          # "No test files found" — same on stashed tree (pre-existing)
```

---

## 📁 Files Created

- `src-tauri/src/db/migrations/0010_sync_outbox_triggers.sql`
- `src-tauri/src/db/queries/sync.rs`
- `src-tauri/src/db/queries/portal_users.rs`
- `src-tauri/src/services/sync_engine/mod.rs`
- `src-tauri/src/services/sync_engine/wire.rs`
- `src-tauri/src/services/sync_engine/projection.rs`
- `src-tauri/src/services/sync_engine/transport.rs`
- `src-tauri/src/services/sync_engine/tests.rs`
- `SESSION-LOG/2026-12-16-S15-sync-engine.md`

---

## 📝 Files Modified

- `src-tauri/Cargo.toml` — reqwest `native-tls`
- `src-tauri/src/lib.rs` — AppState.sync, loop start, command registration
- `src-tauri/src/commands/sync.rs` — stub replaced (16 commands)
- `src-tauri/src/commands/deadlines.rs` — `is_client_visible`
- `src-tauri/src/db/queries/{deadlines,documents,mod}.rs`
- `src-tauri/src/services/{mod,keychain}.rs`
- `src-tauri/src/db/SCHEMA.md`
- `src/lib/ipc-types.ts`, `src/lib/tauri.ts`, `src/stores/sync.ts`
- `specs/module-05-portal.md` — §11.1, §12.1, status line
- `PROGRESS.md`

---

## ✅ Tasks Completed

- [x] Allow-list projection + canary test (every non-allowlisted column of every table is
      filled with `CANARY_…`; none reaches any payload)
- [x] Outbox drain, push/pull, backoff, background loop
- [x] `db/queries/sync.rs`, `db/queries/portal_users.rs`
- [x] `commands/sync.rs` — 15 commands + `configure_sync`
- [x] `is_client_visible` on `Deadline` (Keel + Deck)
- [x] Engine refuses `CleanOutcome::Unchanged` (per item; mutation-checked)
- [x] Gate: `cargo test` green

Engine tests (14):
- portal-less client never reaches the server;
- first invite = full visible snapshot;
- objects are EXIF-cleaned;
- no secrets leak;
- hide/unshare/draft ⇒ tombstones;
- private edits don't enqueue;
- failed push keeps rows;
- legacy doc refused without blocking the batch;
- revoking the last user removes the client;
- disabled is silent and enabling snapshots;
- cannot enable without a URL;
- ordering;
- backoff;
- pull/ack;
- ingest (hash, cleaning, wrong client, no double ingest);
- filename sanitising.

---

## ❌ Tasks NOT Completed (and why)

- Desktop UI for M5 (sync settings, share toggles, upload inbox, disputes): not in Step 3a's
  scope. The commands and wrappers are ready.
- Automatic `DocumentShared / DeadlineUpcoming / InvoiceIssued / PaymentRecorded` notifications
  are deferred. A notification outlives an unshare and would keep showing the filename, which
  needs a design decision.
- WebSocket live channel: Step 3b.

---

## 🐛 Bugs Found

- The old `SyncStatus` stub serialised snake_case while the Deck read camelCase. Fixed:
  `rename_all = "camelCase"`.
- `validate_server_url` accepted `https://:pw@host` (empty username, password present).
  Fixed, with a test.
- No new blockers raised. B08 is still open.

---

## 🤔 Decisions Made

- Outbox by trigger, gated on `is_enabled`; enabling sync enqueues snapshots.
- A client is mirrored only while it has a non-Revoked portal user. `sync_mirror_index` gates
  tombstones, so ids of other clients never reach the server.
- Uncleanable documents are refused per item; the rest of the batch proceeds.
- mTLS material lives in the OS keychain; the CA is pinned.
- Pull without a cursor; the ack is idempotent.
- No payment tombstone when its invoice reverts to Draft: the mirror FK cascades it. A stale
  index row can only cause a harmless idempotent tombstone later.

---

## ⚠️ Warnings / Watch Out

- `wire.rs` is a protocol. Step 3b must implement exactly these shapes and the obligations in
  spec §12.1. Change both sides together, or move the shapes to a shared crate.
- `vault_key` is still the `[0u8;32]` placeholder from Phase 1. Encryption at rest is only as
  good as that key.
- The keychain file fallback stores the mTLS private key in a 0600 file when no OS keychain
  is available (Linux CI/containers).
- Fresh container: run `pnpm install` before `pnpm build`. Without it the global tsc 6 fails
  on `baseUrl`.

---

## 📌 Next Session

M5 **Step 3b — sync server** (`server/`, Axum): implement spec §12.1 against `wire.rs` (mTLS,
`sync_writer`, object storage). Gate: desktop `HttpTransport` pushes and pulls against a
local server.
