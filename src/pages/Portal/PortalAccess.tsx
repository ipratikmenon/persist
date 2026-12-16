/**
 * PortalAccess — who can sign in to the portal for each client.
 *
 * A client appears in the portal only while at least one of its people has
 * access: inviting the first person publishes the client's visible data;
 * revoking the last one removes it from the server (spec module-05 §11.1).
 */
import { useCallback, useEffect, useState } from 'react';
import { AnimatePresence, motion, useReducedMotion } from 'motion/react';
import type { Client, PortalUser, PortalUserStatus } from '@/lib/ipc-types';
import { keel } from '@/lib/tauri';
import { canShareWithClients, errorMessage, formatDateTime, normaliseEmail, relativeTime } from '@/lib/portal';
import { useAuthStore } from '@/stores/auth';
import { useSyncStore } from '@/stores/sync';
import { colors, fonts, fontSizes, spacing } from '@/design-system/tokens';
import { stagger, transition } from '@/design-system/motion';
import { PortalDrawer } from '@/components/portal/PortalDrawer';
import { ErrorNote } from '@/components/portal/ErrorNote';
import {
  bodyTextStyle, buttonStyle, cardStyle, chipStyle, emptyStateStyle, inputStyle, labelStyle, metaTextStyle,
} from '@/components/portal/styles';

const STATUS_COLORS: Record<PortalUserStatus, string> = {
  Invited:   colors.accentPrimary,
  Active:    colors.statusClear,
  Suspended: colors.statusWarning,
  Revoked:   colors.textTertiary,
};

const listVariants = { hidden: {}, visible: { transition: stagger.normal } };
const rowVariants = { hidden: { opacity: 0, y: 6 }, visible: { opacity: 1, y: 0, transition: transition.fast } };

export function PortalAccess() {
  const shouldReduce = useReducedMotion();
  const role = useAuthStore(s => s.session?.role);
  const syncEnabled = useSyncStore(s => s.status.isEnabled);
  const refreshSync = useSyncStore(s => s.refresh);
  const canManage = canShareWithClients(role);

  const [clients, setClients] = useState<Client[]>([]);
  const [clientId, setClientId] = useState('');
  const [users, setUsers] = useState<PortalUser[]>([]);
  const [loadingUsers, setLoadingUsers] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [inviteOpen, setInviteOpen] = useState(false);
  const [revoking, setRevoking] = useState<string | null>(null);

  useEffect(() => {
    keel.clients.list()
      .then(list => {
        const active = list.filter(c => c.isActive).sort((a, b) => a.name.localeCompare(b.name));
        setClients(active);
        if (active.length > 0) setClientId(prev => prev || active[0].id);
      })
      .catch(err => setError(errorMessage(err)));
  }, []);

  const loadUsers = useCallback(async () => {
    if (!clientId) return;
    setLoadingUsers(true);
    setError(null);
    try {
      setUsers(await keel.portal.listUsers(clientId));
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setLoadingUsers(false);
    }
  }, [clientId]);

  useEffect(() => { void loadUsers(); }, [loadUsers]);

  const client = clients.find(c => c.id === clientId);
  const activeUsers = users.filter(u => u.status !== 'Revoked');

  const revoke = async (u: PortalUser) => {
    const last = activeUsers.length === 1;
    const question = `Revoke portal access for ${u.fullName} (${u.email})?` +
      (last
        ? `\n\nThey are the last person with access for ${client?.name ?? 'this client'}: the client's portal data will be removed from the server.`
        : '\n\nThey will no longer be able to sign in.');
    if (!window.confirm(question)) return;
    setRevoking(u.id);
    setError(null);
    try {
      const updated = await keel.portal.revokeUser(u.id);
      setUsers(prev => prev.map(x => x.id === updated.id ? updated : x));
      void refreshSync();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setRevoking(null);
    }
  };

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: spacing[4], maxWidth: 880 }}>
      <div style={{ display: 'flex', alignItems: 'flex-end', gap: spacing[4] }}>
        <div style={{ flex: 1, maxWidth: 360 }}>
          <label style={labelStyle} htmlFor="access-client">Client</label>
          <select id="access-client" value={clientId} onChange={e => setClientId(e.target.value)} style={inputStyle}>
            {clients.length === 0 && <option value="">No clients yet</option>}
            {clients.map(c => <option key={c.id} value={c.id}>{c.name}</option>)}
          </select>
        </div>
        {client && (
          <span style={chipStyle(activeUsers.length > 0 ? colors.statusClear : colors.textTertiary)}>
            {activeUsers.length > 0 ? 'In portal' : 'Not in portal'}
          </span>
        )}
        <span style={{ flex: 1 }} />
        {canManage && client && (
          <button type="button" onClick={() => setInviteOpen(true)} style={buttonStyle('primary')}>+ Invite person</button>
        )}
      </div>

      {!syncEnabled && (
        <p style={metaTextStyle}>Portal sync is off — invitations and revocations take effect on the server once it is turned on.</p>
      )}

      <ErrorNote message={error} />

      {loadingUsers ? (
        <p style={metaTextStyle}>Loading…</p>
      ) : client && users.length === 0 ? (
        <div style={emptyStateStyle}>
          Nobody at {client.name} has portal access.
          {canManage && <><br />Invite a person to give this client a portal.</>}
        </div>
      ) : (
        <motion.div key={clientId} variants={listVariants} initial="hidden" animate="visible" style={{ display: 'flex', flexDirection: 'column', gap: spacing[2] }}>
          {users.map(u => {
            const revoked = u.status === 'Revoked';
            return (
              <motion.div key={u.id} layout variants={shouldReduce ? undefined : rowVariants}
                style={{ ...cardStyle, padding: `${spacing[3]} ${spacing[4]}`, display: 'flex', alignItems: 'center', gap: spacing[4], opacity: revoked ? 0.6 : 1 }}>
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div style={{ fontFamily: fonts.ui, fontSize: fontSizes.cardTitle, fontWeight: 500, color: colors.textPrimary }}>{u.fullName}</div>
                  <div style={{ ...metaTextStyle, display: 'flex', gap: spacing[2], flexWrap: 'wrap', marginTop: 2 }}>
                    <span style={{ fontFamily: fonts.mono }}>{u.email}</span>
                    {u.phone && <><span>·</span><span>{u.phone}</span></>}
                    <span>·</span>
                    <span title={formatDateTime(u.lastLoginAt)}>
                      {u.lastLoginAt ? `Last signed in ${relativeTime(u.lastLoginAt)}` : `Invited ${relativeTime(u.invitedAt) ?? ''}`}
                    </span>
                  </div>
                </div>
                <AnimatePresence mode="wait">
                  <motion.span key={u.status} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition.fast}
                    style={chipStyle(STATUS_COLORS[u.status])}>
                    {u.status}
                  </motion.span>
                </AnimatePresence>
                {canManage && !revoked && (
                  <button type="button" onClick={() => revoke(u)} disabled={revoking === u.id} style={buttonStyle('danger', revoking === u.id, true)}>
                    {revoking === u.id ? '…' : 'Revoke'}
                  </button>
                )}
              </motion.div>
            );
          })}
        </motion.div>
      )}

      {client && (
        <InviteDrawer
          open={inviteOpen}
          client={client}
          isFirst={activeUsers.length === 0}
          onClose={() => setInviteOpen(false)}
          onInvited={u => { setUsers(prev => [...prev, u]); void refreshSync(); }}
        />
      )}
    </div>
  );
}

interface InviteDrawerProps {
  open: boolean;
  client: Client;
  /** No one at this client has access yet — inviting publishes the client. */
  isFirst: boolean;
  onClose: () => void;
  onInvited: (user: PortalUser) => void;
}

function InviteDrawer({ open, client, isFirst, onClose, onInvited }: InviteDrawerProps) {
  const [fullName, setFullName] = useState('');
  const [email, setEmail] = useState('');
  const [phone, setPhone] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (open) { setFullName(''); setEmail(client.email ?? ''); setPhone(client.phone ?? ''); setError(null); }
  }, [open, client]);

  const submit = async () => {
    if (!fullName.trim()) { setError('Enter the person\'s name.'); return; }
    const normalised = normaliseEmail(email);
    if (!normalised) { setError('Enter a valid email address — sign-in codes are sent there.'); return; }
    setSaving(true);
    setError(null);
    try {
      const user = await keel.portal.inviteUser({
        clientId: client.id,
        fullName: fullName.trim(),
        email: normalised,
        phone: phone.trim() || undefined,
      });
      onInvited(user);
      onClose();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <PortalDrawer
      open={open}
      title="Invite to the portal"
      subtitle={client.name}
      onClose={onClose}
      footer={<>
        <button type="button" onClick={onClose} style={buttonStyle('quiet')}>Cancel</button>
        <button type="button" onClick={submit} disabled={saving} style={buttonStyle('primary', saving)}>
          {saving ? 'Inviting…' : 'Invite'}
        </button>
      </>}
    >
      {isFirst && (
        <div style={{ ...cardStyle, boxShadow: 'none', padding: spacing[4], borderColor: colors.statusWarning, background: colors.bgSecondary }}>
          <p style={{ ...bodyTextStyle, color: colors.textPrimary }}>
            <strong>This publishes {client.name} to the portal.</strong> At the next sync the server receives the
            client's matters (title, type, status, forum, responsible attorney and the <em>client notes</em> field),
            the deadlines you have marked visible, shared documents (with metadata removed), issued invoices and payments.
          </p>
          <p style={{ ...metaTextStyle, marginTop: spacing[2] }}>
            Internal notes, deadline notes, time entries, rates, draft invoices and unshared documents never leave the firm.
          </p>
        </div>
      )}
      <div>
        <label style={labelStyle} htmlFor="invite-name">Full name</label>
        <input id="invite-name" value={fullName} onChange={e => setFullName(e.target.value)} maxLength={200} style={inputStyle} autoFocus />
      </div>
      <div>
        <label style={labelStyle} htmlFor="invite-email">Email</label>
        <input id="invite-email" type="email" value={email} onChange={e => setEmail(e.target.value)} maxLength={254} style={inputStyle} />
        <p style={{ ...metaTextStyle, marginTop: spacing[1] }}>
          They sign in with a one-time code sent here — there is no password. Persist does not send an
          invitation email; tell them the portal address yourself.
        </p>
      </div>
      <div>
        <label style={labelStyle} htmlFor="invite-phone">Mobile (optional)</label>
        <input id="invite-phone" type="tel" value={phone} onChange={e => setPhone(e.target.value)} maxLength={20} placeholder="+91" style={inputStyle} />
      </div>
      <ErrorNote message={error} />
    </PortalDrawer>
  );
}
