-- Migration 0010: sync outbox triggers + desktop-side portal tables
-- Phase 2 Module 5 Step 3a — see specs/module-05-portal.md §5.4, §11
-- Never edit this file. Create new migrations for all changes.
--
-- WHY TRIGGERS: spec §5.4 says *every* write to a syncable entity records an
-- outbox row. Doing that in each command would be forgotten the first time
-- someone adds a new write path. A trigger cannot be forgotten.
--
-- Triggers fire only while sync is enabled. Enabling sync enqueues a full
-- snapshot (see db/queries/sync.rs::set_enabled), so nothing written
-- while sync was off is lost.
--
-- UPDATE triggers list ONLY the columns the portal can see (`UPDATE OF ...`).
-- Editing internal_notes, urgency recalculation every 15 minutes, billing
-- rates — none of these enqueue anything, because none of them can change what
-- a client sees. The projection (services/sync_engine/projection.rs) is still
-- the only thing that decides what leaves the machine; the triggers only decide
-- *when* to look.
--
-- An Upsert is only a request to re-project. The engine re-reads the row and,
-- if it is no longer client-visible (deadline hidden, document unshared, invoice
-- back to Draft, client has no portal users), pushes a tombstone instead.

-- ---------------------------------------------------------------------------
-- portal_notifications — notifications the desktop generates for a client
-- (DocumentRequested from `request_document`; others from the sync engine).
-- Projected to mirror.client_notifications. read_at lives only on the server.
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS portal_notifications (
    id          TEXT PRIMARY KEY,
    client_id   TEXT NOT NULL REFERENCES clients(id) ON DELETE CASCADE,
    kind        TEXT NOT NULL CHECK (kind IN ('DocumentShared','DeadlineUpcoming','InvoiceIssued',
                                              'PaymentRecorded','DocumentRequested')),
    title       TEXT NOT NULL,
    body        TEXT,
    matter_id   TEXT REFERENCES matters(id) ON DELETE SET NULL,
    created_by  TEXT REFERENCES users(id),
    created_at  DATETIME NOT NULL DEFAULT (datetime('now')),
    updated_at  DATETIME NOT NULL DEFAULT (datetime('now'))
);
CREATE INDEX IF NOT EXISTS idx_portal_notifications_client ON portal_notifications(client_id, created_at DESC);

-- ---------------------------------------------------------------------------
-- invoice_disputes — client-raised invoice queries pulled from inbound.*
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS invoice_disputes (
    id              TEXT PRIMARY KEY,               -- same id as inbound.invoice_disputes
    client_id       TEXT NOT NULL REFERENCES clients(id),
    invoice_id      TEXT NOT NULL REFERENCES invoices(id),
    portal_user_id  TEXT REFERENCES portal_users(id) ON DELETE SET NULL,
    reason          TEXT NOT NULL,                  -- client-authored, untrusted text
    status          TEXT NOT NULL DEFAULT 'Open' CHECK (status IN ('Open','Resolved')),
    resolution      TEXT,
    resolved_by     TEXT REFERENCES users(id),
    resolved_at     DATETIME,
    raised_at       DATETIME NOT NULL,              -- portal-side timestamp
    created_at      DATETIME NOT NULL DEFAULT (datetime('now')),
    updated_at      DATETIME NOT NULL DEFAULT (datetime('now')),
    CHECK (status <> 'Resolved' OR resolution IS NOT NULL)
);
CREATE INDEX IF NOT EXISTS idx_invoice_disputes_status ON invoice_disputes(status, raised_at);

-- ---------------------------------------------------------------------------
-- client_uploads gains the detected MIME type and the scan verdict reported
-- by the server, so a refusal can be explained.
-- ---------------------------------------------------------------------------
ALTER TABLE client_uploads ADD COLUMN mime_type TEXT;
ALTER TABLE client_uploads ADD COLUMN scan_status TEXT;

-- ---------------------------------------------------------------------------
-- Triggers. Each inserts into sync_outbox when sync is enabled.
-- ---------------------------------------------------------------------------

-- clients: only the name is mirrored.
CREATE TRIGGER IF NOT EXISTS trg_sync_clients_upd AFTER UPDATE OF name ON clients
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Client', NEW.id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_clients_del AFTER DELETE ON clients
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Client', OLD.id, 'Delete');
END;

-- portal_users: a change can make a client portal-enabled (first invite) or
-- not (last user revoked), so the client is re-evaluated too.
CREATE TRIGGER IF NOT EXISTS trg_sync_portal_users_ins AFTER INSERT ON portal_users
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Client', NEW.client_id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_portal_users_upd
AFTER UPDATE OF full_name, email, phone, status, client_id ON portal_users
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'PortalUser', NEW.id, 'Upsert');
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Client', NEW.client_id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_portal_users_del AFTER DELETE ON portal_users
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'PortalUser', OLD.id, 'Delete');
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Client', OLD.client_id, 'Upsert');
END;

-- matters
CREATE TRIGGER IF NOT EXISTS trg_sync_matters_ins AFTER INSERT ON matters
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Matter', NEW.id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_matters_upd
AFTER UPDATE OF client_id, title, matter_type, status, opened_date, forum, jurisdiction,
                client_notes, responsible_partner_id ON matters
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Matter', NEW.id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_matters_del AFTER DELETE ON matters
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Matter', OLD.id, 'Delete');
END;

-- deadlines: the matter's "next deadline" summary depends on them too.
CREATE TRIGGER IF NOT EXISTS trg_sync_deadlines_ins AFTER INSERT ON deadlines
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Deadline', NEW.id, 'Upsert');
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Matter', NEW.matter_id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_deadlines_upd
AFTER UPDATE OF matter_id, docketing_event, due_date, status, is_client_visible ON deadlines
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Deadline', NEW.id, 'Upsert');
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Matter', NEW.matter_id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_deadlines_del AFTER DELETE ON deadlines
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Deadline', OLD.id, 'Delete');
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Matter', OLD.matter_id, 'Upsert');
END;

-- ip_assets
CREATE TRIGGER IF NOT EXISTS trg_sync_ip_assets_ins AFTER INSERT ON ip_assets
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'IpAsset', NEW.id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_ip_assets_upd
AFTER UPDATE OF matter_id, asset_type, title, application_number, registration_number,
                filing_date, registration_date, expiry_date, status, classes, jurisdiction ON ip_assets
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'IpAsset', NEW.id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_ip_assets_del AFTER DELETE ON ip_assets
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'IpAsset', OLD.id, 'Delete');
END;

-- documents
CREATE TRIGGER IF NOT EXISTS trg_sync_documents_ins AFTER INSERT ON documents
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1 AND NEW.is_shared_with_client = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Document', NEW.id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_documents_upd
AFTER UPDATE OF matter_id, filename, category, mime_type, file_size_bytes, version, description,
                is_shared_with_client, vault_path ON documents
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
     AND (NEW.is_shared_with_client = 1 OR OLD.is_shared_with_client = 1)
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Document', NEW.id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_documents_del AFTER DELETE ON documents
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1 AND OLD.is_shared_with_client = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Document', OLD.id, 'Delete');
END;

-- invoices
CREATE TRIGGER IF NOT EXISTS trg_sync_invoices_ins AFTER INSERT ON invoices
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1 AND NEW.status <> 'Draft'
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Invoice', NEW.id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_invoices_upd
AFTER UPDATE OF client_id, status, invoice_date, due_date, subtotal, cgst_amount, sgst_amount,
                igst_amount, total_with_tax, amount_paid, notes, pdf_doc_id ON invoices
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
     AND (NEW.status <> 'Draft' OR OLD.status <> 'Draft')
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Invoice', NEW.id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_invoices_del AFTER DELETE ON invoices
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Invoice', OLD.id, 'Delete');
END;

-- payments (also refresh the parent invoice's amount_paid)
CREATE TRIGGER IF NOT EXISTS trg_sync_payments_ins AFTER INSERT ON payments
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Payment', NEW.id, 'Upsert');
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Invoice', NEW.invoice_id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_payments_upd
AFTER UPDATE OF invoice_id, amount, payment_date, method, reference ON payments
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Payment', NEW.id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_payments_del AFTER DELETE ON payments
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Payment', OLD.id, 'Delete');
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Invoice', OLD.invoice_id, 'Upsert');
END;

-- notifications are immutable once created
CREATE TRIGGER IF NOT EXISTS trg_sync_notifications_ins AFTER INSERT ON portal_notifications
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Notification', NEW.id, 'Upsert');
END;

CREATE TRIGGER IF NOT EXISTS trg_sync_notifications_del AFTER DELETE ON portal_notifications
WHEN (SELECT is_enabled FROM sync_state WHERE id = 1) = 1
BEGIN
    INSERT INTO sync_outbox (id, entity_type, entity_id, op)
    VALUES (lower(hex(randomblob(16))), 'Notification', OLD.id, 'Delete');
END;

-- ---------------------------------------------------------------------------
-- sync_mirror_index — what the server currently holds, as acknowledged.
-- Tombstones are sent ONLY for entities listed here, so editing data of a
-- client who has no portal never sends even an id to the server. Removed on
-- acknowledged delete; a client tombstone clears all of that client's rows
-- (the mirror cascades).
-- ---------------------------------------------------------------------------
CREATE TABLE IF NOT EXISTS sync_mirror_index (
    entity_type TEXT NOT NULL,
    entity_id   TEXT NOT NULL,
    client_id   TEXT NOT NULL,
    pushed_at   DATETIME NOT NULL DEFAULT (datetime('now')),
    PRIMARY KEY (entity_type, entity_id)
);
CREATE INDEX IF NOT EXISTS idx_sync_mirror_index_client ON sync_mirror_index(client_id);
