import { beforeEach, describe, expect, it, vi } from 'vitest';
import { render, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { Client, PortalUser, Session, UserRole } from '@/lib/ipc-types';
import { useAuthStore } from '@/stores/auth';
import { PortalAccess } from './PortalAccess';

const keelMock = vi.hoisted(() => ({
  clients: { list: vi.fn() },
  portal: { listUsers: vi.fn(), inviteUser: vi.fn(), revokeUser: vi.fn(), listPendingUploads: vi.fn(), listDisputes: vi.fn() },
  sync: { status: vi.fn(), listIssues: vi.fn() },
}));
vi.mock('@/lib/tauri', () => ({ keel: keelMock }));

const acme = { id: 'c1', name: 'Acme Corp', clientType: 'Company', email: null, phone: null, address: null,
  gstin: null, pan: null, isActive: true, createdAt: '', updatedAt: '' } as Client;

const director: PortalUser = {
  id: 'pu1', clientId: 'c1', fullName: 'Asha Director', email: 'asha@acme.example', phone: null,
  status: 'Active', invitedBy: 'u', invitedAt: '2026-12-01 10:00:00', lastLoginAt: null,
};

function signIn(role: UserRole) {
  useAuthStore.getState().setSession({
    sessionId: 's', userId: 'u', name: 'Sree Lakshmi Menon', role, email: 'x@firm.in', expiresAt: '2099-01-01 00:00:00',
  } as Session);
}

beforeEach(() => {
  vi.clearAllMocks();
  keelMock.clients.list.mockResolvedValue([acme]);
  keelMock.sync.status.mockRejectedValue('offline');
  keelMock.sync.listIssues.mockResolvedValue([]);
  keelMock.portal.listPendingUploads.mockResolvedValue([]);
  keelMock.portal.listDisputes.mockResolvedValue([]);
});

describe('PortalAccess', () => {
  it('warns that the first invitation publishes the client', async () => {
    signIn('Partner');
    keelMock.portal.listUsers.mockResolvedValue([]);
    render(<PortalAccess />);
    await userEvent.click(await screen.findByRole('button', { name: '+ Invite person' }));
    expect(screen.getByText(/This publishes Acme Corp to the portal/)).toBeTruthy();
    expect(screen.getByText(/never leave the firm/)).toBeTruthy();
  });

  it('does not send an invalid email to Keel', async () => {
    signIn('Associate');
    keelMock.portal.listUsers.mockResolvedValue([]);
    render(<PortalAccess />);
    await userEvent.click(await screen.findByRole('button', { name: '+ Invite person' }));
    await userEvent.type(screen.getByLabelText('Full name'), 'Asha Director');
    await userEvent.type(screen.getByLabelText('Email'), 'asha@acme');
    await userEvent.click(screen.getByRole('button', { name: 'Invite' }));
    expect(screen.getByRole('alert').textContent).toMatch(/valid email/);
    expect(keelMock.portal.inviteUser).not.toHaveBeenCalled();
  });

  it('invites with a normalised email', async () => {
    signIn('Associate');
    keelMock.portal.listUsers.mockResolvedValue([]);
    keelMock.portal.inviteUser.mockResolvedValue({ ...director, status: 'Invited' });
    render(<PortalAccess />);
    await userEvent.click(await screen.findByRole('button', { name: '+ Invite person' }));
    await userEvent.type(screen.getByLabelText('Full name'), 'Asha Director');
    await userEvent.type(screen.getByLabelText('Email'), '  Asha@Acme.Example ');
    await userEvent.click(screen.getByRole('button', { name: 'Invite' }));
    expect(keelMock.portal.inviteUser).toHaveBeenCalledWith({
      clientId: 'c1', fullName: 'Asha Director', email: 'asha@acme.example', phone: undefined,
    });
    expect(await screen.findByText('asha@acme.example')).toBeTruthy();
  });

  it('warns when revoking the last person with access', async () => {
    signIn('Partner');
    keelMock.portal.listUsers.mockResolvedValue([director]);
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(false);
    render(<PortalAccess />);
    await userEvent.click(await screen.findByRole('button', { name: 'Revoke' }));
    expect(confirm.mock.calls[0][0]).toMatch(/last person with access/);
    expect(keelMock.portal.revokeUser).not.toHaveBeenCalled();
  });

  it('is read-only for paralegals', async () => {
    signIn('Paralegal');
    keelMock.portal.listUsers.mockResolvedValue([director]);
    render(<PortalAccess />);
    expect(await screen.findByText('Asha Director')).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'Revoke' })).toBeNull();
    expect(screen.queryByRole('button', { name: '+ Invite person' })).toBeNull();
  });
});
