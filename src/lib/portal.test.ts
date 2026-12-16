import { describe, expect, it } from 'vitest';
import type { SyncStatus } from './ipc-types';
import {
  canAdministerSync, canShareWithClients, errorMessage, friendlySyncError, looksLikePem, normaliseEmail, relativeTime,
  syncHealth, syncSummary,
} from './portal';

const base: SyncStatus = {
  lastSyncedAt: null, isSyncing: false, pendingChanges: 0, isEnabled: false,
  serverConfigured: false, serverUrl: null, lastError: null,
};

describe('roles mirror Keel (commands/sync.rs)', () => {
  it('lets partners, associates and admins share; paralegals cannot', () => {
    expect(canShareWithClients('Partner')).toBe(true);
    expect(canShareWithClients('Associate')).toBe(true);
    expect(canShareWithClients('Admin')).toBe(true);
    expect(canShareWithClients('Paralegal')).toBe(false);
    expect(canShareWithClients(undefined)).toBe(false);
  });
  it('keeps the sync connection to partners and admins', () => {
    expect(canAdministerSync('Partner')).toBe(true);
    expect(canAdministerSync('Admin')).toBe(true);
    expect(canAdministerSync('Associate')).toBe(false);
    expect(canAdministerSync(null)).toBe(false);
  });
});

describe('normaliseEmail', () => {
  it('lower-cases and trims like Keel', () => {
    expect(normaliseEmail('  Director@Acme.Example ')).toBe('director@acme.example');
  });
  it.each(['', 'no-at.example', '@acme.example', 'a@nodot', 'a b@acme.example', 'a@.example', 'a@acme.', 'a@b@c.in'])(
    'rejects %j', bad => { expect(normaliseEmail(bad)).toBeNull(); },
  );
});

describe('looksLikePem', () => {
  const cert = '-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----';
  it('needs both markers of the right kind', () => {
    expect(looksLikePem(cert, 'CERTIFICATE')).toBe(true);
    expect(looksLikePem(cert, 'PRIVATE KEY')).toBe(false);
    expect(looksLikePem('-----BEGIN CERTIFICATE-----\nMIIB', 'CERTIFICATE')).toBe(false);
    expect(looksLikePem('-----BEGIN RSA PRIVATE KEY-----\nx\n-----END RSA PRIVATE KEY-----', 'PRIVATE KEY')).toBe(false);
  });
});

describe('relativeTime treats Keel datetimes as UTC (B06)', () => {
  const now = Date.parse('2026-12-16T12:00:00Z');
  it('formats recent times', () => {
    expect(relativeTime('2026-12-16 11:59:30', now)).toBe('just now');
    expect(relativeTime('2026-12-16 11:48:00', now)).toBe('12 min ago');
    expect(relativeTime('2026-12-16 09:00:00', now)).toBe('3 h ago');
    expect(relativeTime('2026-12-15T12:00:00Z', now)).toBe('1 day ago');
  });
  it('returns null for missing values', () => {
    expect(relativeTime(null, now)).toBeNull();
    expect(relativeTime('not a date', now)).toBeNull();
  });
});

describe('sync health', () => {
  it('distinguishes not set up from switched off', () => {
    expect(syncHealth(base)).toBe('unconfigured');
    expect(syncHealth({ ...base, serverConfigured: true })).toBe('off');
    expect(syncSummary(base)).toBe('Portal not set up');
  });
  it('puts errors ahead of a waiting queue', () => {
    const on = { ...base, isEnabled: true, serverConfigured: true };
    expect(syncHealth({ ...on, pendingChanges: 3, lastError: 'HTTP 503' })).toBe('error');
    expect(syncSummary({ ...on, pendingChanges: 1 })).toBe('1 change waiting');
    expect(syncSummary({ ...on, isSyncing: true })).toBe('Syncing…');
    expect(syncSummary({ ...on, lastSyncedAt: '2026-12-16 11:48:00' }, Date.parse('2026-12-16T12:00:00Z'))).toBe('Synced 12 min ago');
  });
});

describe('errorMessage', () => {
  it('passes Keel string errors through', () => {
    expect(errorMessage('Your role cannot share documents with clients')).toBe('Your role cannot share documents with clients');
    expect(errorMessage(new Error('boom'))).toBe('boom');
    expect(errorMessage({})).toBe('Something went wrong');
  });
});

describe('friendlySyncError', () => {
  it('drops internal ids and explains refusals', () => {
    const msg = friendlySyncError('Document 3f2a9c: refusing to share: metadata cannot be removed (unrecognised format)');
    expect(msg).not.toContain('3f2a9c');
    expect(msg).toMatch(/convert it to PDF/);
  });
  it('explains server and network failures', () => {
    expect(friendlySyncError('push failed: HTTP 503 Service Unavailable')).toMatch(/unavailable \(HTTP 503\)/);
    expect(friendlySyncError('error sending request for url (https://sync.example.in/sync/push)')).toMatch(/Cannot reach/);
  });
  it('passes anything else through', () => {
    expect(friendlySyncError('sync is enabled but no server URL is set')).toBe('sync is enabled but no server URL is set');
  });
});
