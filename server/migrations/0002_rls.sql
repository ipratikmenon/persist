-- Migration 0002: roles, grants, row-level security
-- Phase 2 Module 5 Step 2 — see specs/module-05-portal.md §8
-- Never edit this file. Create new migrations for all changes.
--
-- RLS is THE guarantee that one client can never read another client's rows.
-- The portal API also filters by client_id, but that is the second lock.
--
-- Roles (NOLOGIN groups; deploy grants membership to real login roles):
--   portal_reader  — FastAPI reads. SELECT only, own client's rows only.
--   portal_writer  — FastAPI writes. INSERT into inbound.* for own client,
--                    UPDATE mirror.client_notifications.read_at, auth state.
--   upload_scanner — ClamAV worker. May only set inbound.client_uploads.scan_status.
--   sync_writer    — Axum sync server. Writes mirror.*, reads/acks inbound.*.
--   portal_auth    — owns the login lookup function; nobody logs in as it.
--
-- Client context comes from the verified JWT, set per transaction:
--   SET LOCAL app.current_client_id = '<cid>';
--   SET LOCAL app.current_portal_user_id = '<sub>';
-- SET LOCAL ends with the transaction, so a pooled connection cannot carry one
-- client's context into the next request. Unset or empty → no rows, ever.
--
-- Every mirror.* and inbound.* table has ENABLE + FORCE ROW LEVEL SECURITY, so
-- the table owner (the migration role) is bound by policy too. Each policy
-- names its role (TO ...) — a role with no policy sees nothing.

-- ---------------------------------------------------------------------------
-- Roles (cluster-wide; created only if missing so every database can migrate)
-- ---------------------------------------------------------------------------
DO $$
DECLARE r TEXT;
BEGIN
    FOREACH r IN ARRAY ARRAY['portal_reader','portal_writer','upload_scanner','sync_writer','portal_auth'] LOOP
        IF NOT EXISTS (SELECT 1 FROM pg_roles WHERE rolname = r) THEN
            EXECUTE format('CREATE ROLE %I NOLOGIN NOINHERIT', r);
        END IF;
    END LOOP;
END $$;

-- Nobody gets anything by default.
REVOKE ALL ON SCHEMA mirror, inbound FROM PUBLIC;
REVOKE ALL ON ALL TABLES IN SCHEMA mirror, inbound FROM PUBLIC;
GRANT USAGE ON SCHEMA mirror, inbound TO portal_reader, portal_writer, upload_scanner, sync_writer, portal_auth;

-- ---------------------------------------------------------------------------
-- Context helpers. NULL (never '') when unset, so `x = ctx()` is never true.
-- ---------------------------------------------------------------------------
CREATE FUNCTION mirror.ctx_client_id() RETURNS TEXT
    LANGUAGE sql STABLE PARALLEL SAFE
    AS $$ SELECT NULLIF(current_setting('app.current_client_id', true), '') $$;

CREATE FUNCTION mirror.ctx_portal_user_id() RETURNS TEXT
    LANGUAGE sql STABLE PARALLEL SAFE
    AS $$ SELECT NULLIF(current_setting('app.current_portal_user_id', true), '') $$;

REVOKE ALL ON FUNCTION mirror.ctx_client_id(), mirror.ctx_portal_user_id() FROM PUBLIC;
GRANT EXECUTE ON FUNCTION mirror.ctx_client_id(), mirror.ctx_portal_user_id()
    TO portal_reader, portal_writer, upload_scanner, sync_writer, portal_auth;

-- ---------------------------------------------------------------------------
-- RLS on every table, both schemas
-- ---------------------------------------------------------------------------
DO $$
DECLARE t RECORD;
BEGIN
    FOR t IN SELECT schemaname, tablename FROM pg_tables WHERE schemaname IN ('mirror','inbound') LOOP
        EXECUTE format('ALTER TABLE %I.%I ENABLE ROW LEVEL SECURITY', t.schemaname, t.tablename);
        EXECUTE format('ALTER TABLE %I.%I FORCE ROW LEVEL SECURITY', t.schemaname, t.tablename);
    END LOOP;
END $$;

-- ---------------------------------------------------------------------------
-- sync_writer: the only writer of mirror.*; reads inbound.* and acks it.
-- ---------------------------------------------------------------------------
GRANT SELECT, INSERT, UPDATE, DELETE ON ALL TABLES IN SCHEMA mirror TO sync_writer;
GRANT SELECT ON ALL TABLES IN SCHEMA inbound TO sync_writer;
GRANT UPDATE (status) ON inbound.client_uploads, inbound.invoice_disputes, inbound.portal_logins TO sync_writer;

DO $$
DECLARE t RECORD;
BEGIN
    FOR t IN SELECT schemaname, tablename FROM pg_tables WHERE schemaname IN ('mirror','inbound') LOOP
        EXECUTE format('CREATE POLICY sync_all ON %I.%I FOR ALL TO sync_writer USING (true) WITH CHECK (true)',
                       t.schemaname, t.tablename);
    END LOOP;
END $$;

-- ---------------------------------------------------------------------------
-- portal_reader: SELECT on mirror.* + client-readable inbound.*, own client only.
-- ---------------------------------------------------------------------------
GRANT SELECT ON ALL TABLES IN SCHEMA mirror TO portal_reader;
GRANT SELECT ON inbound.client_uploads, inbound.invoice_disputes, inbound.portal_preferences TO portal_reader;

-- portal_writer needs to SEE the rows its writes reference (an upload's matter,
-- a dispute's invoice, the notification it marks read) — same isolation.
GRANT SELECT ON mirror.matters_public, mirror.invoices_public, mirror.client_notifications TO portal_writer;

CREATE POLICY client_isolation ON mirror.clients
    FOR SELECT TO portal_reader USING (id = mirror.ctx_client_id());

-- A portal user sees only themselves, not colleagues or other clients' users.
CREATE POLICY client_isolation ON mirror.portal_users
    FOR SELECT TO portal_reader
    USING (client_id = mirror.ctx_client_id() AND id = mirror.ctx_portal_user_id());

DO $$
DECLARE t TEXT;
BEGIN
    FOREACH t IN ARRAY ARRAY['deadlines_public','ip_assets_public','documents_shared','payments_public'] LOOP
        EXECUTE format('CREATE POLICY client_isolation ON mirror.%I FOR SELECT TO portal_reader
                        USING (client_id = mirror.ctx_client_id())', t);
    END LOOP;
    FOREACH t IN ARRAY ARRAY['matters_public','invoices_public','client_notifications'] LOOP
        EXECUTE format('CREATE POLICY client_isolation ON mirror.%I FOR SELECT TO portal_reader, portal_writer
                        USING (client_id = mirror.ctx_client_id())', t);
    END LOOP;
END $$;

-- ---------------------------------------------------------------------------
-- portal_writer: the only mirror write is marking a notification read.
-- ---------------------------------------------------------------------------
GRANT UPDATE (read_at) ON mirror.client_notifications TO portal_writer;
CREATE POLICY mark_read ON mirror.client_notifications
    FOR UPDATE TO portal_writer
    USING (client_id = mirror.ctx_client_id())
    WITH CHECK (client_id = mirror.ctx_client_id());

-- Uploads: own client, as the authenticated user, always arriving unscanned and
-- pending, and only against one of the client's own matters.
GRANT SELECT, INSERT ON inbound.client_uploads TO portal_writer;
CREATE POLICY client_isolation ON inbound.client_uploads
    FOR SELECT TO portal_reader, portal_writer
    USING (client_id = mirror.ctx_client_id());
CREATE POLICY client_insert ON inbound.client_uploads
    FOR INSERT TO portal_writer
    WITH CHECK (
        client_id = mirror.ctx_client_id()
        AND portal_user_id = mirror.ctx_portal_user_id()
        AND scan_status = 'Pending'
        AND status = 'Pending'
        AND (matter_id IS NULL
             OR EXISTS (SELECT 1 FROM mirror.matters_public m WHERE m.id = matter_id))
    );

-- Disputes: only against the client's own (RLS-visible) invoices.
GRANT SELECT, INSERT ON inbound.invoice_disputes TO portal_writer;
CREATE POLICY client_isolation ON inbound.invoice_disputes
    FOR SELECT TO portal_reader, portal_writer
    USING (client_id = mirror.ctx_client_id());
CREATE POLICY client_insert ON inbound.invoice_disputes
    FOR INSERT TO portal_writer
    WITH CHECK (
        client_id = mirror.ctx_client_id()
        AND portal_user_id = mirror.ctx_portal_user_id()
        AND status = 'Pending'
        AND EXISTS (SELECT 1 FROM mirror.invoices_public i WHERE i.id = invoice_id)
    );

-- Notification preferences: the user's own row only.
GRANT SELECT, INSERT, UPDATE (email_notify, sms_notify, updated_at) ON inbound.portal_preferences TO portal_writer;
CREATE POLICY own_row ON inbound.portal_preferences
    FOR SELECT TO portal_reader, portal_writer
    USING (client_id = mirror.ctx_client_id() AND portal_user_id = mirror.ctx_portal_user_id());
CREATE POLICY own_row_insert ON inbound.portal_preferences
    FOR INSERT TO portal_writer
    WITH CHECK (client_id = mirror.ctx_client_id() AND portal_user_id = mirror.ctx_portal_user_id());
CREATE POLICY own_row_update ON inbound.portal_preferences
    FOR UPDATE TO portal_writer
    USING (client_id = mirror.ctx_client_id() AND portal_user_id = mirror.ctx_portal_user_id())
    WITH CHECK (client_id = mirror.ctx_client_id() AND portal_user_id = mirror.ctx_portal_user_id());

-- Login events: written once a session is established, as that user.
GRANT INSERT ON inbound.portal_logins TO portal_writer;
CREATE POLICY own_login ON inbound.portal_logins
    FOR INSERT TO portal_writer
    WITH CHECK (client_id = mirror.ctx_client_id()
                AND portal_user_id = mirror.ctx_portal_user_id()
                AND status = 'Pending');

-- Pre-authentication state. There is no client context yet (the user is
-- proving who they are), so these are not client-scoped; they hold only hashes.
GRANT SELECT, INSERT, UPDATE (attempts, consumed_at) ON inbound.otp_challenges TO portal_writer;
CREATE POLICY auth_flow ON inbound.otp_challenges
    FOR ALL TO portal_writer USING (true) WITH CHECK (true);
GRANT SELECT, INSERT, UPDATE (revoked_at, replaced_by) ON inbound.portal_refresh_tokens TO portal_writer;
CREATE POLICY auth_flow ON inbound.portal_refresh_tokens
    FOR ALL TO portal_writer USING (true) WITH CHECK (true);

-- ---------------------------------------------------------------------------
-- upload_scanner: may record a scan verdict on a pending upload. Nothing else.
-- ---------------------------------------------------------------------------
GRANT SELECT, UPDATE (scan_status) ON inbound.client_uploads TO upload_scanner;
CREATE POLICY scan_pending ON inbound.client_uploads
    FOR SELECT TO upload_scanner USING (status = 'Pending');
CREATE POLICY scan_verdict ON inbound.client_uploads
    FOR UPDATE TO upload_scanner
    USING (status = 'Pending' AND scan_status = 'Pending')
    WITH CHECK (status = 'Pending');

-- ---------------------------------------------------------------------------
-- Login lookup. OTP login must find a portal user by email BEFORE any client
-- context exists, which RLS (correctly) forbids portal_reader/writer from doing.
-- This SECURITY DEFINER function, owned by portal_auth, returns the three
-- fields login needs for one exact email — never a list, never other columns.
-- ---------------------------------------------------------------------------
GRANT SELECT (id, client_id, email, status) ON mirror.portal_users TO portal_auth;
CREATE POLICY login_lookup ON mirror.portal_users
    FOR SELECT TO portal_auth USING (true);

CREATE FUNCTION mirror.portal_login_lookup(p_email TEXT)
    RETURNS TABLE (portal_user_id TEXT, client_id TEXT, status TEXT)
    LANGUAGE sql STABLE SECURITY DEFINER
    SET search_path = pg_catalog, pg_temp
    AS $$
        SELECT u.id, u.client_id, u.status
        FROM mirror.portal_users u
        WHERE u.email = lower(btrim(p_email))
    $$;

REVOKE ALL ON FUNCTION mirror.portal_login_lookup(TEXT) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION mirror.portal_login_lookup(TEXT) TO portal_reader, portal_writer;

-- Transfer ownership to portal_auth. A non-superuser migration role needs to be
-- able to SET ROLE portal_auth and portal_auth needs CREATE on the schema at the
-- moment of transfer; both are granted only for this statement.
DO $$
BEGIN
    IF NOT pg_has_role(current_user, 'portal_auth', 'SET') THEN
        EXECUTE format('GRANT portal_auth TO %I WITH SET TRUE, INHERIT FALSE', current_user);
    END IF;
END $$;
GRANT CREATE ON SCHEMA mirror TO portal_auth;
ALTER FUNCTION mirror.portal_login_lookup(TEXT) OWNER TO portal_auth;
REVOKE CREATE ON SCHEMA mirror FROM portal_auth;
