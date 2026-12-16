//! Persist sync server (M5 Step 3b builds the Axum routes).
//!
//! Step 2 ships only the PostgreSQL schema: `migrations/0001_mirror.sql`
//! (mirror + inbound schemas) and `migrations/0002_rls.sql` (roles, grants,
//! row-level security). See `server/SCHEMA.md` and specs/module-05-portal.md §7–8.

/// The mirror database migrations, embedded at compile time.
/// Run as the database owner role — never as a superuser in production, so
/// FORCE ROW LEVEL SECURITY binds the owner too.
pub static MIGRATOR: sqlx::migrate::Migrator = sqlx::migrate!("./migrations");
