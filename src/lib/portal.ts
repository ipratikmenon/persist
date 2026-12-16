// Client portal helpers shared by the portal pages and the share/visibility toggles.
//
// Permission checks here only decide what Deck SHOWS. Keel re-checks every role
// in commands/sync.rs and is authoritative (spec module-05 §3, §11.1).

import type { SyncStatus, UserRole } from './ipc-types';
import { parseKeelDateTime } from './dates';

/** Share/unshare documents, deadline visibility, invite/revoke, resolve disputes. */
export function canShareWithClients(role: UserRole | null | undefined): boolean {
  return role === 'Partner' || role === 'Associate' || role === 'Admin';
}

/** Configure the sync server and turn sync on or off. */
export function canAdministerSync(role: UserRole | null | undefined): boolean {
  return role === 'Partner' || role === 'Admin';
}

/** Keel returns command errors as plain strings; be tolerant of Error objects too. */
export function errorMessage(err: unknown): string {
  if (typeof err === 'string') return err;
  if (err instanceof Error) return err.message;
  return 'Something went wrong';
}

/** Same rule Keel applies (commands/sync.rs::normalise_email) — for instant feedback only. */
export function normaliseEmail(email: string): string | null {
  const e = email.trim().toLowerCase();
  if (e.length === 0 || e.length > 254 || /\s/.test(e)) return null;
  const at = e.indexOf('@');
  if (at <= 0 || at !== e.lastIndexOf('@')) return null;
  const domain = e.slice(at + 1);
  if (!domain.includes('.') || domain.startsWith('.') || domain.endsWith('.')) return null;
  return e;
}

export type PemKind = 'CERTIFICATE' | 'PRIVATE KEY';

/** True when the text contains a complete PEM block of the given kind. */
export function looksLikePem(text: string, kind: PemKind): boolean {
  return text.includes(`-----BEGIN ${kind}-----`) && text.includes(`-----END ${kind}-----`);
}

/** "just now", "12 min ago", "3 h ago", "2 days ago", then a date. Keel times are UTC. */
export function relativeTime(value: string | null | undefined, now: number = Date.now()): string | null {
  const date = parseKeelDateTime(value);
  if (!date) return null;
  const secs = Math.round((now - date.getTime()) / 1000);
  if (secs < 60) return 'just now';
  const mins = Math.floor(secs / 60);
  if (mins < 60) return `${mins} min ago`;
  const hours = Math.floor(mins / 60);
  if (hours < 24) return `${hours} h ago`;
  const days = Math.floor(hours / 24);
  if (days < 7) return `${days} day${days === 1 ? '' : 's'} ago`;
  return date.toLocaleDateString('en-IN', { day: 'numeric', month: 'short', year: 'numeric' });
}

/** Local date+time for a Keel or portal timestamp. */
export function formatDateTime(value: string | null | undefined): string {
  const date = parseKeelDateTime(value);
  if (!date) return '—';
  return date.toLocaleString('en-IN', { day: 'numeric', month: 'short', year: 'numeric', hour: '2-digit', minute: '2-digit' });
}

const ENTITY_PREFIX = /^(?:Client|PortalUser|Matter|Deadline|IpAsset|Document|Invoice|Payment|Notification) \S+: /;

/**
 * Plain-language version of a sync engine error. Drops the internal
 * "<Entity> <id>: " prefix and explains the refusals attorneys can act on.
 */
export function friendlySyncError(error: string): string {
  const e = error.replace(ENTITY_PREFIX, '');
  if (e.includes('refusing to share')) {
    return "Not sent: metadata can't be removed from this file type. Unshare it, convert it to PDF and share the PDF.";
  }
  if (/client certificate is missing/.test(e)) return 'The desktop certificate is missing — set up the connection again.';
  if (/HTTP 5\d\d/.test(e)) return `The portal server is unavailable (${e.match(/HTTP 5\d\d/)?.[0]}). Changes are kept and retried.`;
  if (/error sending request|connect|dns|timed out|timeout/i.test(e)) return 'Cannot reach the portal server. Changes are kept and retried.';
  return e;
}

export type SyncHealth = 'unconfigured' | 'off' | 'syncing' | 'error' | 'pending' | 'synced';

export function syncHealth(s: SyncStatus): SyncHealth {
  if (!s.isEnabled) return s.serverConfigured ? 'off' : 'unconfigured';
  if (s.isSyncing) return 'syncing';
  if (s.lastError) return 'error';
  if (s.pendingChanges > 0) return 'pending';
  return 'synced';
}

/** One line for the sidebar and the settings header. */
export function syncSummary(s: SyncStatus, now: number = Date.now()): string {
  switch (syncHealth(s)) {
    case 'unconfigured': return 'Portal not set up';
    case 'off':          return 'Portal sync off';
    case 'syncing':      return 'Syncing…';
    case 'error':        return 'Sync problem';
    case 'pending':      return `${s.pendingChanges} change${s.pendingChanges === 1 ? '' : 's'} waiting`;
    case 'synced': {
      const when = relativeTime(s.lastSyncedAt, now);
      return when ? `Synced ${when}` : 'Sync on';
    }
  }
}
