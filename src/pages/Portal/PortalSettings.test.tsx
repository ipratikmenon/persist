import { beforeEach, describe, expect, it, vi } from 'vitest';
import { act, render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { MemoryRouter } from 'react-router';
import type { Session, SyncStatus, UserRole } from '@/lib/ipc-types';
import { useAuthStore } from '@/stores/auth';
import { useSyncStore } from '@/stores/sync';
import { PortalSettings } from './PortalSettings';

const keelMock = vi.hoisted(() => ({
  portal: { unshareDocument: vi.fn(), listPendingUploads: vi.fn(), listDisputes: vi.fn() },
  sync: { status: vi.fn(), trigger: vi.fn(), configure: vi.fn(), setEnabled: vi.fn(), listIssues: vi.fn() },
}));
vi.mock('@/lib/tauri', () => ({ keel: keelMock }));

const offStatus: SyncStatus = {
  lastSyncedAt: null, isSyncing: false, pendingChanges: 0, isEnabled: false,
  serverConfigured: false, serverUrl: null, lastError: null,
};

const CERT = '-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----';
const KEY = '-----BEGIN PRIVATE KEY-----\nMIIE\n-----END PRIVATE KEY-----';

function setup(role: UserRole, status: SyncStatus = offStatus) {
  useAuthStore.getState().setSession({
    sessionId: 's', userId: 'u', name: 'Kajal Thakur', role, email: 'x@firm.in', expiresAt: '2099-01-01 00:00:00',
  } as Session);
  useSyncStore.setState({ status, pendingUploads: 0, openDisputes: 0 });
  keelMock.sync.status.mockResolvedValue(status);
  render(<MemoryRouter><PortalSettings /></MemoryRouter>);
}

/** Let the on-mount issue-list request settle. */
async function settle() {
  await act(async () => {});
}

beforeEach(() => {
  vi.clearAllMocks();
  keelMock.sync.listIssues.mockResolvedValue([]);
  keelMock.portal.listPendingUploads.mockResolvedValue([]);
  keelMock.portal.listDisputes.mockResolvedValue([]);
});

describe('PortalSettings', () => {
  it('hides the connection form and the master switch from associates', async () => {
    setup('Associate');
    await settle();
    expect(screen.queryByLabelText('Sync server address')).toBeNull();
    expect(screen.queryByRole('button', { name: /Turn sync/ })).toBeNull();
    expect(screen.getByText(/Only a Partner can change/)).toBeTruthy();
  });

  it('cannot turn sync on before the connection is set up', async () => {
    setup('Partner');
    await settle();
    expect((screen.getByRole('button', { name: 'Turn sync on' }) as HTMLButtonElement).disabled).toBe(true);
  });

  it('refuses a plain http address without calling Keel', async () => {
    setup('Partner');
    await userEvent.type(screen.getByLabelText('Sync server address'), 'http://sync.example.in');
    await userEvent.click(screen.getByRole('button', { name: 'Save connection' }));
    expect(screen.getByRole('alert').textContent).toMatch(/https:\/\//);
    expect(keelMock.sync.configure).not.toHaveBeenCalled();
  });

  it('refuses a key that is not a PKCS#8 PEM block', async () => {
    setup('Partner');
    await userEvent.type(screen.getByLabelText('Sync server address'), 'https://sync.example.in');
    await userEvent.click(screen.getByLabelText('Desktop certificate'));
    await userEvent.paste(CERT);
    await userEvent.click(screen.getByLabelText('Desktop private key'));
    await userEvent.paste('-----BEGIN RSA PRIVATE KEY-----\nx\n-----END RSA PRIVATE KEY-----');
    await userEvent.click(screen.getByLabelText('Server CA certificate'));
    await userEvent.paste(CERT);
    await userEvent.click(screen.getByRole('button', { name: 'Save connection' }));
    expect(screen.getByRole('alert').textContent).toMatch(/BEGIN PRIVATE KEY/);
    expect(keelMock.sync.configure).not.toHaveBeenCalled();
  });

  it('sends the connection to Keel and clears the pasted key afterwards', async () => {
    setup('Partner');
    keelMock.sync.configure.mockResolvedValue({ ...offStatus, serverConfigured: true, serverUrl: 'https://sync.example.in' });
    await userEvent.type(screen.getByLabelText('Sync server address'), 'https://sync.example.in');
    await userEvent.click(screen.getByLabelText('Desktop certificate'));
    await userEvent.paste(CERT);
    await userEvent.click(screen.getByLabelText('Desktop private key'));
    await userEvent.paste(KEY);
    await userEvent.click(screen.getByLabelText('Server CA certificate'));
    await userEvent.paste(CERT);
    await userEvent.click(screen.getByRole('button', { name: 'Save connection' }));
    expect(keelMock.sync.configure).toHaveBeenCalledWith({
      serverUrl: 'https://sync.example.in', clientCertPem: CERT, clientKeyPem: KEY, serverCaPem: CERT,
    });
    expect(await screen.findByText('Saved')).toBeTruthy();
    expect((screen.getByLabelText('Desktop private key') as HTMLTextAreaElement).value).toBe('');
  });

  it('lists a refused document with an unshare action', async () => {
    keelMock.sync.listIssues.mockResolvedValue([{
      entityType: 'Document', entityId: 'doc-legacy', label: 'old-opinion.doc', matterId: 'P&P-2026-TM-0042',
      error: 'Document doc-legacy: refusing to share: metadata cannot be removed (unrecognised format)',
      attempts: 3, updatedAt: '2026-12-16 10:00:00',
    }]);
    setup('Associate', { ...offStatus, isEnabled: true, serverConfigured: true, serverUrl: 'https://s.example.in', pendingChanges: 1 });
    expect(await screen.findByText('old-opinion.doc')).toBeTruthy();
    expect(screen.getByText(/metadata can't be removed/)).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Unshare' })).toBeTruthy();
  });
});
