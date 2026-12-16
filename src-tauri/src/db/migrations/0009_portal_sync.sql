-- Migration 0009: Client Portal & Sync — desktop side
-- Phase 2 Module 5 Step 2 — see specs/module-05-portal.md §6
-- Never edit this file. Create new migrations for all changes.
--
-- Desktop SQLite stays the single source of truth. These tables only record
-- (a) what the client may see, (b) who may log in to the portal, and (c) what
-- still has to be pushed to / pulled from the sync server.

-- ---------------------------------------------------------------------------
-- deadlines.is_client_visible
-- Statutory deadlines default to visible (a client must not be surprised by a
-- deadline they are legally affected by). Procedural/Custom stay private.
-- Keel applies the same rule at creation (db/queries/deadlines.rs::create);
-- an attorney can override either way. deadlines.notes NEVER syncs.
-- ---------------------------------------------------------------------------
ALTER TABLE deadlines ADD COLUMN is_client_visible INTEGER NOT NULL DEFAULT 0
    CHECK (is_client_visible IN (0, 1));

UPDATE deadlines SET is_client_visible = 1 WHERE event_type = 'Statutory';

-- ---------------------------------------------------------------------------
-- portal_users — portal identities, owned by the desktop, projected to the mirror.
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS portal_users (
    id            TEXT PRIMARY KEY,                 -- UUID
    client_id     TEXT NOT NULL REFERENCES clients(id) ON DELETE CASCADE,
    full_name     TEXT NOT NULL,
    email         TEXT NOT NULL,                    -- OTP destination; stored lower-cased
    phone         TEXT,                             -- optional SMS OTP destination
    status        TEXT NOT NULL DEFAULT 'Invited'
                      CHECK (status IN ('Invited','Active','Suspended','Revoked')),
    invited_by    TEXT NOT NULL REFERENCES users(id),
    invited_at    DATETIME NOT NULL DEFAULT (datetime('now')),
    last_login_at DATETIME,                         -- reported back by inbound sync
    created_at    DATETIME NOT NULL DEFAULT (datetime('now')),
    updated_at    DATETIME NOT NULL DEFAULT (datetime('now')),
    CHECK (email = lower(email) AND email LIKE '%_@_%')
);

-- One email → one portal identity across the whole firm (spec §15.14).
CREATE UNIQUE INDEX IF NOT EXISTS idx_portal_users_email  ON portal_users(email);
CREATE INDEX        IF NOT EXISTS idx_portal_users_client ON portal_users(client_id);

-- ---------------------------------------------------------------------------
-- sync_outbox — every write to a syncable entity enqueues a row here.
-- Drained in created_at order; cleared only on server ack; never dropped.
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS sync_outbox (
    id          TEXT PRIMARY KEY,                   -- UUID
    entity_type TEXT NOT NULL
                    CHECK (entity_type IN ('Client','Matter','Deadline','IpAsset','Document',
                                           'Invoice','Payment','PortalUser','Notification')),
    entity_id   TEXT NOT NULL,
    op          TEXT NOT NULL CHECK (op IN ('Upsert','Delete')),
    attempts    INTEGER NOT NULL DEFAULT 0 CHECK (attempts >= 0),
    last_error  TEXT,
    created_at  DATETIME NOT NULL DEFAULT (datetime('now')),
    updated_at  DATETIME NOT NULL DEFAULT (datetime('now'))
);

CREATE INDEX IF NOT EXISTS idx_sync_outbox_created ON sync_outbox(created_at);
CREATE INDEX IF NOT EXISTS idx_sync_outbox_entity  ON sync_outbox(entity_type, entity_id);

-- ---------------------------------------------------------------------------
-- client_uploads — local audit copy of the inbound upload queue.
-- A row appears when the desktop pulls an upload; it is ingested or rejected here.
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS client_uploads (
    id               TEXT PRIMARY KEY,              -- same id as inbound.client_uploads
    client_id        TEXT NOT NULL REFERENCES clients(id),
    portal_user_id   TEXT REFERENCES portal_users(id) ON DELETE SET NULL,
    matter_id        TEXT REFERENCES matters(id),
    document_id      TEXT REFERENCES documents(id),
    filename         TEXT NOT NULL,                 -- as supplied by the client (untrusted)
    sha256           TEXT NOT NULL,
    status           TEXT NOT NULL DEFAULT 'Pending'
                         CHECK (status IN ('Pending','Ingested','Rejected')),
    rejection_reason TEXT,
    uploaded_at      DATETIME NOT NULL,             -- portal-side timestamp
    ingested_at      DATETIME,
    created_at       DATETIME NOT NULL DEFAULT (datetime('now')),
    updated_at       DATETIME NOT NULL DEFAULT (datetime('now')),
    CHECK (status <> 'Ingested' OR document_id IS NOT NULL),
    CHECK (status <> 'Rejected' OR rejection_reason IS NOT NULL)
);

CREATE INDEX IF NOT EXISTS idx_client_uploads_status ON client_uploads(status);
CREATE INDEX IF NOT EXISTS idx_client_uploads_client ON client_uploads(client_id);

-- ---------------------------------------------------------------------------
-- sync_state — single-row bookkeeping. Sync is OFF by default (spec §15.9):
-- a firm with no server keeps working exactly as before.
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS sync_state (
    id             INTEGER PRIMARY KEY DEFAULT 1 CHECK (id = 1),
    is_enabled     INTEGER NOT NULL DEFAULT 0 CHECK (is_enabled IN (0, 1)),
    server_url     TEXT,
    last_pushed_at DATETIME,
    last_pulled_at DATETIME,
    pull_cursor    TEXT,                            -- opaque cursor from GET /sync/pull
    last_error     TEXT,
    created_at     DATETIME NOT NULL DEFAULT (datetime('now')),
    updated_at     DATETIME NOT NULL DEFAULT (datetime('now')),
    CHECK (is_enabled = 0 OR server_url IS NOT NULL)
);

INSERT OR IGNORE INTO sync_state (id) VALUES (1);
