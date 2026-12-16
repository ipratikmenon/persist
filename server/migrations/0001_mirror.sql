-- Migration 0001: mirror + inbound schemas
-- Phase 2 Module 5 Step 2 — see specs/module-05-portal.md §7
-- Never edit this file. Create new migrations for all changes.
--
-- mirror.*  — a PROJECTION of desktop SQLite. Written only by the sync server
--             (role sync_writer). Desktop always wins: rows are overwritten on
--             every push, never merged. No column here may hold privileged data.
-- inbound.* — client-authored items (uploads, disputes) and portal auth state.
--             The desktop PULLS these and may refuse them. Nothing here is firm truth.
--
-- Every client-scoped table carries client_id, denormalised where needed, so
-- the RLS policies in 0002 never need a join.

CREATE SCHEMA IF NOT EXISTS mirror;
CREATE SCHEMA IF NOT EXISTS inbound;

-- ---------------------------------------------------------------------------
-- mirror.*
-- ---------------------------------------------------------------------------

CREATE TABLE mirror.clients (
    id            TEXT PRIMARY KEY,
    name          TEXT NOT NULL,
    -- clients.notes, gstin, pan are NOT mirrored.
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE mirror.portal_users (
    id            TEXT PRIMARY KEY,
    client_id     TEXT NOT NULL REFERENCES mirror.clients(id) ON DELETE CASCADE,
    full_name     TEXT NOT NULL,
    email         TEXT NOT NULL UNIQUE CHECK (email = lower(email)),
    phone         TEXT,
    status        TEXT NOT NULL DEFAULT 'Invited'
                      CHECK (status IN ('Invited','Active','Suspended','Revoked')),
    last_login_at TIMESTAMPTZ,
    updated_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_portal_users_client ON mirror.portal_users(client_id);

CREATE TABLE mirror.matters_public (
    id                    TEXT PRIMARY KEY,
    client_id             TEXT NOT NULL REFERENCES mirror.clients(id) ON DELETE CASCADE,
    title                 TEXT NOT NULL,
    matter_type           TEXT NOT NULL,
    status                TEXT NOT NULL,
    opened_date           DATE NOT NULL,
    forum                 TEXT,
    jurisdiction          TEXT NOT NULL DEFAULT 'India',
    client_notes          TEXT,          -- the client-facing note, never internal_notes
    responsible_attorney  TEXT,          -- display name only, never a user id
    next_deadline_date    DATE,
    next_deadline_event   TEXT,
    updated_at            TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_matters_public_client ON mirror.matters_public(client_id);

CREATE TABLE mirror.deadlines_public (
    id              TEXT PRIMARY KEY,
    client_id       TEXT NOT NULL REFERENCES mirror.clients(id) ON DELETE CASCADE,
    matter_id       TEXT NOT NULL REFERENCES mirror.matters_public(id) ON DELETE CASCADE,
    docketing_event TEXT NOT NULL,
    due_date        DATE NOT NULL,
    status          TEXT NOT NULL,
    -- deadlines.notes NEVER syncs (it holds strategy).
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_deadlines_public_client ON mirror.deadlines_public(client_id, due_date);

CREATE TABLE mirror.ip_assets_public (
    id                  TEXT PRIMARY KEY,
    client_id           TEXT NOT NULL REFERENCES mirror.clients(id) ON DELETE CASCADE,
    matter_id           TEXT NOT NULL REFERENCES mirror.matters_public(id) ON DELETE CASCADE,
    asset_type          TEXT NOT NULL,
    title               TEXT NOT NULL,
    application_number  TEXT,
    registration_number TEXT,
    filing_date         DATE,
    registration_date   DATE,
    expiry_date         DATE,
    status              TEXT NOT NULL,
    classes             JSONB NOT NULL DEFAULT '[]',
    jurisdiction        TEXT NOT NULL DEFAULT 'India',
    updated_at          TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_ip_assets_public_client ON mirror.ip_assets_public(client_id);

CREATE TABLE mirror.documents_shared (
    id              TEXT PRIMARY KEY,
    client_id       TEXT NOT NULL REFERENCES mirror.clients(id) ON DELETE CASCADE,
    matter_id       TEXT NOT NULL REFERENCES mirror.matters_public(id) ON DELETE CASCADE,
    filename        TEXT NOT NULL,
    category        TEXT NOT NULL,
    mime_type       TEXT NOT NULL,
    file_size_bytes BIGINT NOT NULL CHECK (file_size_bytes >= 0),
    version         INTEGER NOT NULL DEFAULT 1,
    description     TEXT,
    object_key      TEXT NOT NULL,   -- object storage key; never a public URL, never sent to a browser
    sha256          TEXT NOT NULL,   -- integrity check on download
    shared_at       TIMESTAMPTZ NOT NULL DEFAULT now(),
    updated_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_documents_shared_client ON mirror.documents_shared(client_id, matter_id);

CREATE TABLE mirror.invoices_public (
    id             TEXT PRIMARY KEY,
    client_id      TEXT NOT NULL REFERENCES mirror.clients(id) ON DELETE CASCADE,
    status         TEXT NOT NULL CHECK (status <> 'Draft'),   -- drafts never sync (spec §15.7)
    invoice_date   DATE NOT NULL,
    due_date       DATE,
    subtotal       NUMERIC(14,2) NOT NULL DEFAULT 0,
    cgst_amount    NUMERIC(14,2) NOT NULL DEFAULT 0,
    sgst_amount    NUMERIC(14,2) NOT NULL DEFAULT 0,
    igst_amount    NUMERIC(14,2) NOT NULL DEFAULT 0,
    total_with_tax NUMERIC(14,2) NOT NULL DEFAULT 0,
    amount_paid    NUMERIC(14,2) NOT NULL DEFAULT 0,
    notes          TEXT,
    pdf_object_key TEXT,
    updated_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_invoices_public_client ON mirror.invoices_public(client_id);

CREATE TABLE mirror.payments_public (
    id           TEXT PRIMARY KEY,
    client_id    TEXT NOT NULL REFERENCES mirror.clients(id) ON DELETE CASCADE,
    invoice_id   TEXT NOT NULL REFERENCES mirror.invoices_public(id) ON DELETE CASCADE,
    amount       NUMERIC(14,2) NOT NULL,
    payment_date DATE NOT NULL,
    method       TEXT NOT NULL,
    reference    TEXT,
    updated_at   TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_payments_public_client ON mirror.payments_public(client_id, invoice_id);

CREATE TABLE mirror.client_notifications (
    id         TEXT PRIMARY KEY,
    client_id  TEXT NOT NULL REFERENCES mirror.clients(id) ON DELETE CASCADE,
    kind       TEXT NOT NULL CHECK (kind IN ('DocumentShared','DeadlineUpcoming','InvoiceIssued',
                                             'PaymentRecorded','DocumentRequested')),
    title      TEXT NOT NULL,
    body       TEXT,
    matter_id  TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    read_at    TIMESTAMPTZ          -- the ONLY mirror column the portal may write (0002)
);
CREATE INDEX idx_client_notifications_client ON mirror.client_notifications(client_id, created_at DESC);

-- ---------------------------------------------------------------------------
-- inbound.* — client-authored, untrusted until the desktop ingests it
-- ---------------------------------------------------------------------------

CREATE TABLE inbound.client_uploads (
    id               TEXT PRIMARY KEY,
    client_id        TEXT NOT NULL,
    portal_user_id   TEXT NOT NULL,
    matter_id        TEXT,
    filename         TEXT NOT NULL,
    mime_type        TEXT NOT NULL CHECK (mime_type IN ('application/pdf',
                         'application/vnd.openxmlformats-officedocument.wordprocessingml.document',
                         'image/jpeg','image/png','image/tiff')),
    file_size_bytes  BIGINT NOT NULL CHECK (file_size_bytes > 0 AND file_size_bytes <= 26214400), -- 25 MB
    object_key       TEXT NOT NULL,       -- quarantine bucket
    sha256           TEXT NOT NULL,
    scan_status      TEXT NOT NULL DEFAULT 'Pending'
                         CHECK (scan_status IN ('Pending','Clean','Infected','Failed')),
    status           TEXT NOT NULL DEFAULT 'Pending'
                         CHECK (status IN ('Pending','Ingested','Rejected')),
    uploaded_at      TIMESTAMPTZ NOT NULL DEFAULT now(),
    -- Only a clean scan can ever be ingested (spec §9.2).
    CHECK (status <> 'Ingested' OR scan_status = 'Clean')
);
CREATE INDEX idx_client_uploads_client ON inbound.client_uploads(client_id);
CREATE INDEX idx_client_uploads_status ON inbound.client_uploads(status, uploaded_at);

CREATE TABLE inbound.invoice_disputes (
    id             TEXT PRIMARY KEY,
    client_id      TEXT NOT NULL,
    portal_user_id TEXT NOT NULL,
    invoice_id     TEXT NOT NULL,
    reason         TEXT NOT NULL CHECK (length(reason) BETWEEN 1 AND 4000),
    status         TEXT NOT NULL DEFAULT 'Pending' CHECK (status IN ('Pending','Ingested')),
    raised_at      TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_invoice_disputes_client ON inbound.invoice_disputes(client_id);
CREATE INDEX idx_invoice_disputes_status ON inbound.invoice_disputes(status, raised_at);

CREATE TABLE inbound.otp_challenges (
    id            TEXT PRIMARY KEY,
    email         TEXT NOT NULL,
    code_hash     TEXT NOT NULL,       -- bcrypt; never the plaintext code
    expires_at    TIMESTAMPTZ NOT NULL,
    attempts      INTEGER NOT NULL DEFAULT 0 CHECK (attempts BETWEEN 0 AND 5),
    consumed_at   TIMESTAMPTZ,
    created_at    TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_otp_challenges_email ON inbound.otp_challenges(email, created_at DESC);

-- Added in Step 2 (spec gap): rotating refresh tokens (spec §10). Hash only.
CREATE TABLE inbound.portal_refresh_tokens (
    id             TEXT PRIMARY KEY,
    portal_user_id TEXT NOT NULL,
    client_id      TEXT NOT NULL,
    token_hash     TEXT NOT NULL UNIQUE,  -- sha256 of the opaque token; never the token
    expires_at     TIMESTAMPTZ NOT NULL,
    revoked_at     TIMESTAMPTZ,
    replaced_by    TEXT,                  -- rotation chain; reuse of a rotated token revokes the chain
    created_at     TIMESTAMPTZ NOT NULL DEFAULT now()
);
CREATE INDEX idx_refresh_tokens_user ON inbound.portal_refresh_tokens(portal_user_id);

-- Added in Step 2 (spec gap): login events, pulled by the desktop to fill
-- portal_users.last_login_at and give the firm an access history.
CREATE TABLE inbound.portal_logins (
    id             TEXT PRIMARY KEY,
    portal_user_id TEXT NOT NULL,
    client_id      TEXT NOT NULL,
    logged_in_at   TIMESTAMPTZ NOT NULL DEFAULT now(),
    status         TEXT NOT NULL DEFAULT 'Pending' CHECK (status IN ('Pending','Ingested'))
);
CREATE INDEX idx_portal_logins_status ON inbound.portal_logins(status, logged_in_at);

-- Added in Step 2 (spec gap): PATCH /profile updates notification preferences only.
-- Client-authored, so it lives in inbound, not mirror (the desktop would overwrite it).
CREATE TABLE inbound.portal_preferences (
    portal_user_id   TEXT PRIMARY KEY,
    client_id        TEXT NOT NULL,
    email_notify     BOOLEAN NOT NULL DEFAULT true,
    sms_notify       BOOLEAN NOT NULL DEFAULT false,
    updated_at       TIMESTAMPTZ NOT NULL DEFAULT now()
);
