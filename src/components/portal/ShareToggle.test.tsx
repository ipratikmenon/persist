import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { DocumentMeta, Session, UserRole } from '@/lib/ipc-types';
import { useAuthStore } from '@/stores/auth';
import { useSyncStore } from '@/stores/sync';
import { ShareToggle } from './ShareToggle';

const keelMock = vi.hoisted(() => ({
  portal: { shareDocument: vi.fn(), unshareDocument: vi.fn(), listPendingUploads: vi.fn(), listDisputes: vi.fn() },
  sync: { status: vi.fn(), listIssues: vi.fn() },
}));
vi.mock('@/lib/tauri', () => ({ keel: keelMock }));

const doc: DocumentMeta = {
  id: 'doc-1', matterId: 'P&P-2026-TM-0042', filename: 'certificate.pdf', category: 'Certificate',
  mimeType: 'application/pdf', fileSizeBytes: 1024, version: 1, uploadedBy: 'user-slm',
  isSharedWithClient: false, description: null, createdAt: '2026-12-16 10:00:00', updatedAt: '2026-12-16 10:00:00',
} as DocumentMeta;

function signIn(role: UserRole) {
  useAuthStore.getState().setSession({
    sessionId: 's', userId: 'u', name: 'Sree Lakshmi Menon', role, email: 'x@firm.in', expiresAt: '2099-01-01 00:00:00',
  } as Session);
}

beforeEach(() => {
  vi.clearAllMocks();
  keelMock.sync.status.mockRejectedValue('offline');
  keelMock.sync.listIssues.mockResolvedValue([]);
  useSyncStore.setState({ issues: [] });
  keelMock.portal.listPendingUploads.mockResolvedValue([]);
  keelMock.portal.listDisputes.mockResolvedValue([]);
});

describe('ShareToggle', () => {
  it('shows paralegals the state but no control', () => {
    signIn('Paralegal');
    const { rerender } = render(<ShareToggle doc={doc} onChange={vi.fn()} />);
    expect(screen.queryByRole('button')).toBeNull();
    rerender(<ShareToggle doc={{ ...doc, isSharedWithClient: true }} onChange={vi.fn()} />);
    expect(screen.getByText('Shared')).toBeTruthy();
    expect(screen.queryByRole('button')).toBeNull();
  });

  it('asks before sharing and does nothing if the attorney cancels', async () => {
    signIn('Associate');
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false);
    render(<ShareToggle doc={doc} onChange={vi.fn()} />);
    await userEvent.click(screen.getByRole('button', { name: 'Share' }));
    expect(confirm).toHaveBeenCalledOnce();
    expect(confirm.mock.calls[0][0]).toMatch(/metadata removed/);
    expect(keelMock.portal.shareDocument).not.toHaveBeenCalled();
  });

  it('shares after confirmation and reports the new state', async () => {
    signIn('Partner');
    vi.spyOn(window, 'confirm').mockReturnValue(true);
    keelMock.portal.shareDocument.mockResolvedValue({ ...doc, isSharedWithClient: true });
    const onChange = vi.fn();
    render(<ShareToggle doc={doc} onChange={onChange} />);
    await userEvent.click(screen.getByRole('button', { name: 'Share' }));
    expect(keelMock.portal.shareDocument).toHaveBeenCalledWith('doc-1');
    expect(onChange).toHaveBeenCalledWith(expect.objectContaining({ isSharedWithClient: true }));
  });

  it('unshares a shared document', async () => {
    signIn('Partner');
    vi.spyOn(window, 'confirm').mockReturnValue(true);
    keelMock.portal.unshareDocument.mockResolvedValue(doc);
    render(<ShareToggle doc={{ ...doc, isSharedWithClient: true }} onChange={vi.fn()} />);
    await userEvent.click(screen.getByRole('button', { name: /Shared/ }));
    expect(keelMock.portal.unshareDocument).toHaveBeenCalledWith('doc-1');
  });

  it('never shows a refused document as "Shared"', () => {
    signIn('Partner');
    useSyncStore.setState({ issues: [{
      entityType: 'Document', entityId: 'doc-1', label: 'certificate.pdf', matterId: null,
      error: 'Document doc-1: refusing to share: metadata cannot be removed (unrecognised format)',
      attempts: 2, updatedAt: '2026-12-16 10:00:00',
    }] });
    render(<ShareToggle doc={{ ...doc, isSharedWithClient: true }} onChange={vi.fn()} />);
    const button = screen.getByRole('button');
    expect(button.textContent).toContain('Not sent');
    expect(button.getAttribute('title')).toMatch(/convert it to PDF/);
    expect(button.getAttribute('title')).not.toContain('doc-1');
  });

  it('shows Keel\'s refusal', async () => {
    signIn('Partner');
    vi.spyOn(window, 'confirm').mockReturnValue(true);
    keelMock.portal.shareDocument.mockRejectedValue('Your role cannot share documents with clients');
    const onChange = vi.fn();
    render(<ShareToggle doc={doc} onChange={onChange} />);
    await userEvent.click(screen.getByRole('button', { name: 'Share' }));
    expect((await screen.findByRole('alert')).textContent).toContain('cannot share');
    expect(onChange).not.toHaveBeenCalled();
  });
});
