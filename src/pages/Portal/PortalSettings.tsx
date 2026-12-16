/**
 * PortalSettings — sync status, items that could not be sent, and (Partner/Admin)
 * the connection to the sync server.
 *
 * Certificates are sent once to Keel, which keeps them in the OS keychain
 * (commands/sync.rs::configure_sync). Deck never stores or re-reads them.
 */
import { useEffect, useState } from 'react';
import { useNavigate } from 'react-router';
import { AnimatePresence, motion, useReducedMotion } from 'motion/react';
import type { SyncIssue } from '@/lib/ipc-types';
import { keel } from '@/lib/tauri';
import {
  canAdministerSync, canShareWithClients, errorMessage, formatDateTime, friendlySyncError, looksLikePem, relativeTime,
  syncHealth, syncSummary, type PemKind,
} from '@/lib/portal';
import { useAuthStore } from '@/stores/auth';
import { useSyncStore } from '@/stores/sync';
import { colors, fonts, fontSizes, spacing } from '@/design-system/tokens';
import { transition } from '@/design-system/motion';
import { ErrorNote } from '@/components/portal/ErrorNote';
import {
  bodyTextStyle, buttonStyle, chipStyle, inputStyle, labelStyle, metaTextStyle, monoAreaStyle,
  sectionStyle, sectionTitleStyle,
} from '@/components/portal/styles';

export function PortalSettings() {
  const role = useAuthStore(s => s.session?.role);
  const isAdmin = canAdministerSync(role);

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: spacing[6], maxWidth: 720 }}>
      <StatusSection />
      <IssuesSection />
      {isAdmin
        ? <ConnectionSection />
        : <p style={metaTextStyle}>Only a Partner can change the sync server connection or turn sync on or off.</p>}
    </div>
  );
}

// ---------------------------------------------------------------------------
// Status
// ---------------------------------------------------------------------------

function StatusSection() {
  const role = useAuthStore(s => s.session?.role);
  const status = useSyncStore(s => s.status);
  const setStatus = useSyncStore(s => s.setStatus);
  const refresh = useSyncStore(s => s.refresh);
  const [busy, setBusy] = useState<'sync' | 'toggle' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const health = syncHealth(status);
  const isAdmin = canAdministerSync(role);

  const syncNow = async () => {
    setBusy('sync');
    setError(null);
    try {
      setStatus(await keel.sync.trigger());
      void refresh();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(null);
    }
  };

  const toggle = async () => {
    const turningOn = !status.isEnabled;
    const question = turningOn
      ? 'Turn client portal sync on?\n\nEvery client with portal access will have their visible matters, deadlines, shared documents and issued invoices sent to the portal server now.'
      : 'Turn client portal sync off?\n\nChanges stop reaching the portal and client uploads stop arriving. Clients still see what was last synced. Revoke access on the Access tab to remove a client.';
    if (!window.confirm(question)) return;
    setBusy('toggle');
    setError(null);
    try {
      setStatus(await keel.sync.setEnabled(turningOn));
      void refresh();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(null);
    }
  };

  const healthColor = {
    unconfigured: colors.textTertiary, off: colors.textTertiary, syncing: colors.accentPrimary,
    error: colors.statusUrgent, pending: colors.statusWarning, synced: colors.statusClear,
  }[health];

  return (
    <section style={sectionStyle}>
      <div style={{ display: 'flex', alignItems: 'center', gap: spacing[3] }}>
        <h3 style={sectionTitleStyle}>Status</h3>
        <AnimatePresence mode="wait">
          <motion.span key={health} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition.fast}
            style={chipStyle(healthColor)}>
            {syncSummary(status)}
          </motion.span>
        </AnimatePresence>
      </div>

      <dl style={{ display: 'grid', gridTemplateColumns: '160px 1fr', rowGap: spacing[2], margin: 0 }}>
        <Term>Sync</Term><Detail>{status.isEnabled ? 'On' : 'Off'}</Detail>
        <Term>Server</Term><Detail mono>{status.serverUrl ?? 'Not set'}</Detail>
        <Term>Certificates</Term><Detail>{status.serverConfigured ? 'Stored in the keychain' : 'Not installed'}</Detail>
        <Term>Last synced</Term>
        <Detail>{status.lastSyncedAt ? `${relativeTime(status.lastSyncedAt)} · ${formatDateTime(status.lastSyncedAt)}` : 'Never'}</Detail>
        <Term>Waiting to send</Term><Detail>{status.pendingChanges}</Detail>
      </dl>

      {status.lastError && (
        <div style={{ ...bodyTextStyle, color: colors.statusUrgent, overflowWrap: 'anywhere' }}>
          <span style={{ ...labelStyle, display: 'inline', marginRight: spacing[2], color: colors.statusUrgent }}>Last error</span>
          {friendlySyncError(status.lastError)}
        </div>
      )}

      <ErrorNote message={error} />

      <div style={{ display: 'flex', gap: spacing[3] }}>
        <button type="button" onClick={syncNow} disabled={!status.isEnabled || busy !== null}
          title={status.isEnabled ? 'Send waiting changes and fetch uploads now' : 'Sync is off'}
          style={buttonStyle('secondary', !status.isEnabled || busy !== null)}>
          {busy === 'sync' ? 'Syncing…' : 'Sync now'}
        </button>
        {isAdmin && (
          <button type="button" onClick={toggle}
            disabled={busy !== null || (!status.isEnabled && !status.serverConfigured)}
            title={!status.isEnabled && !status.serverConfigured ? 'Set up the connection below first' : undefined}
            style={status.isEnabled
              ? buttonStyle('danger', busy !== null)
              : buttonStyle('primary', busy !== null || !status.serverConfigured)}>
            {busy === 'toggle' ? '…' : status.isEnabled ? 'Turn sync off' : 'Turn sync on'}
          </button>
        )}
      </div>
    </section>
  );
}

function Term({ children }: { children: React.ReactNode }) {
  return <dt style={{ ...metaTextStyle, alignSelf: 'center' }}>{children}</dt>;
}

function Detail({ children, mono }: { children: React.ReactNode; mono?: boolean }) {
  return (
    <dd style={{ margin: 0, fontFamily: mono ? fonts.mono : fonts.ui, fontSize: mono ? fontSizes.mono : fontSizes.body, color: colors.textPrimary, overflowWrap: 'anywhere' }}>
      {children}
    </dd>
  );
}

// ---------------------------------------------------------------------------
// Items that could not be sent
// ---------------------------------------------------------------------------

const ENTITY_LABELS: Record<SyncIssue['entityType'], string> = {
  Client: 'Client', PortalUser: 'Portal user', Matter: 'Matter', Deadline: 'Deadline', IpAsset: 'IP asset',
  Document: 'Document', Invoice: 'Invoice', Payment: 'Payment', Notification: 'Notification',
};

function IssuesSection() {
  const navigate = useNavigate();
  const shouldReduce = useReducedMotion();
  const role = useAuthStore(s => s.session?.role);
  const issues = useSyncStore(s => s.issues);
  const refresh = useSyncStore(s => s.refresh);
  const [error, setError] = useState<string | null>(null);
  const [unsharing, setUnsharing] = useState<string | null>(null);

  // The sidebar refreshes the store every minute; also refresh on opening this tab.
  useEffect(() => { void refresh(); }, [refresh]);

  const unshare = async (issue: SyncIssue) => {
    if (!window.confirm(`Stop sharing "${issue.label ?? issue.entityId}"?\n\nTo share it after all, convert it to PDF (or .docx) and upload that copy.`)) return;
    setUnsharing(issue.entityId);
    try {
      await keel.portal.unshareDocument(issue.entityId);
      await keel.sync.trigger().catch(() => undefined);
      await refresh();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setUnsharing(null);
    }
  };

  if (issues.length === 0 && !error) return null;

  return (
    <section style={{ ...sectionStyle, borderColor: colors.statusWarning }}>
      <h3 style={sectionTitleStyle}>Not sent ({issues.length})</h3>
      <p style={bodyTextStyle}>
        These changes are still queued and are retried automatically. A document whose metadata cannot be
        removed (for example an old <span style={{ fontFamily: fonts.mono }}>.doc</span>) is never sent — unshare it,
        convert it to PDF and share the PDF instead.
      </p>
      <ErrorNote message={error} />
      <div style={{ display: 'flex', flexDirection: 'column', gap: spacing[2] }}>
        <AnimatePresence mode="popLayout">
          {issues.map(issue => (
            <motion.div key={`${issue.entityType}:${issue.entityId}`} layout
              initial={shouldReduce ? false : { opacity: 0, y: 4 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }}
              transition={transition.fast}
              style={{ display: 'flex', alignItems: 'flex-start', gap: spacing[3], padding: `${spacing[2]} 0`, borderTop: `0.5px solid ${colors.border}` }}>
              <span style={chipStyle(colors.textSecondary)}>{ENTITY_LABELS[issue.entityType] ?? issue.entityType}</span>
              <div style={{ flex: 1, minWidth: 0 }}>
                <div style={{ fontFamily: fonts.ui, fontSize: fontSizes.body, color: colors.textPrimary, overflowWrap: 'anywhere' }}>
                  {issue.label ?? <span style={{ fontFamily: fonts.mono, fontSize: fontSizes.mono }}>{issue.entityId}</span>}
                </div>
                <div style={{ ...metaTextStyle, color: colors.statusUrgent, overflowWrap: 'anywhere' }} title={issue.error}>{friendlySyncError(issue.error)}</div>
                <div style={metaTextStyle}>
                  {issue.attempts} attempt{issue.attempts === 1 ? '' : 's'} · last {relativeTime(issue.updatedAt) ?? issue.updatedAt}
                </div>
              </div>
              <div style={{ display: 'flex', gap: spacing[2], flexShrink: 0 }}>
                {issue.matterId && (
                  <button type="button" onClick={() => navigate(`/matters/${issue.matterId}`)} style={buttonStyle('quiet', false, true)}>Open matter</button>
                )}
                {issue.entityType === 'Document' && issue.label !== null && canShareWithClients(role) && (
                  <button type="button" onClick={() => unshare(issue)} disabled={unsharing === issue.entityId}
                    style={buttonStyle('danger', unsharing === issue.entityId, true)}>
                    {unsharing === issue.entityId ? '…' : 'Unshare'}
                  </button>
                )}
              </div>
            </motion.div>
          ))}
        </AnimatePresence>
      </div>
    </section>
  );
}

// ---------------------------------------------------------------------------
// Connection (Partner/Admin)
// ---------------------------------------------------------------------------

interface PemField {
  key: 'clientCertPem' | 'clientKeyPem' | 'serverCaPem';
  label: string;
  kind: PemKind;
  help: string;
}

const PEM_FIELDS: PemField[] = [
  { key: 'clientCertPem', label: 'Desktop certificate', kind: 'CERTIFICATE', help: 'Issued for this desktop by the sync server administrator.' },
  { key: 'clientKeyPem',  label: 'Desktop private key', kind: 'PRIVATE KEY', help: 'PKCS#8 PEM (BEGIN PRIVATE KEY). Keep it secret — it is stored only in the OS keychain.' },
  { key: 'serverCaPem',   label: 'Server CA certificate', kind: 'CERTIFICATE', help: 'The only authority trusted for the sync server. Public CAs are not trusted.' },
];

function ConnectionSection() {
  const status = useSyncStore(s => s.status);
  const setStatus = useSyncStore(s => s.setStatus);
  const [serverUrl, setServerUrl] = useState(status.serverUrl ?? '');
  const [pems, setPems] = useState<Record<PemField['key'], string>>({ clientCertPem: '', clientKeyPem: '', serverCaPem: '' });
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => { setServerUrl(prev => prev || status.serverUrl || ''); }, [status.serverUrl]);

  const save = async () => {
    setError(null);
    setSaved(false);
    const url = serverUrl.trim();
    if (!url.toLowerCase().startsWith('https://')) { setError('The server address must start with https://'); return; }
    for (const f of PEM_FIELDS) {
      const value = pems[f.key].trim();
      if (!value && !status.serverConfigured) { setError(`Paste the ${f.label.toLowerCase()}.`); return; }
      if (value && !looksLikePem(value, f.kind)) {
        setError(`${f.label}: expected a PEM block starting "-----BEGIN ${f.kind}-----".`);
        return;
      }
    }
    setSaving(true);
    try {
      const next = await keel.sync.configure({
        serverUrl: url,
        clientCertPem: pems.clientCertPem.trim() || undefined,
        clientKeyPem:  pems.clientKeyPem.trim()  || undefined,
        serverCaPem:   pems.serverCaPem.trim()   || undefined,
      });
      setStatus(next);
      // The key has gone to the keychain — do not keep a copy in memory.
      setPems({ clientCertPem: '', clientKeyPem: '', serverCaPem: '' });
      setSaved(true);
      window.setTimeout(() => setSaved(false), 2500);
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <section style={sectionStyle}>
      <h3 style={sectionTitleStyle}>Connection</h3>
      <p style={bodyTextStyle}>
        The desktop talks to the portal's sync server over mutually-authenticated TLS.
        {status.serverConfigured && ' Certificates are stored — leave a field empty to keep the stored one.'}
      </p>
      <div>
        <label style={labelStyle} htmlFor="sync-url">Sync server address</label>
        <input id="sync-url" value={serverUrl} onChange={e => setServerUrl(e.target.value)} placeholder="https://sync.example.in"
          spellCheck={false} autoComplete="off" style={{ ...inputStyle, fontFamily: fonts.mono }} />
      </div>
      {PEM_FIELDS.map(f => (
        <div key={f.key}>
          <label style={labelStyle} htmlFor={`sync-${f.key}`}>{f.label}</label>
          <textarea id={`sync-${f.key}`} value={pems[f.key]}
            onChange={e => setPems(prev => ({ ...prev, [f.key]: e.target.value }))}
            placeholder={status.serverConfigured ? 'Stored — paste a new one to replace it' : `-----BEGIN ${f.kind}-----`}
            spellCheck={false} autoComplete="off" style={monoAreaStyle} />
          <p style={{ ...metaTextStyle, marginTop: spacing[1] }}>{f.help}</p>
        </div>
      ))}
      <ErrorNote message={error} />
      <div style={{ display: 'flex', alignItems: 'center', gap: spacing[3] }}>
        <button type="button" onClick={save} disabled={saving} style={buttonStyle('primary', saving)}>
          {saving ? 'Saving…' : 'Save connection'}
        </button>
        <AnimatePresence>
          {saved && (
            <motion.span role="status" initial={{ opacity: 0, x: -8 }} animate={{ opacity: 1, x: 0 }} exit={{ opacity: 0 }} transition={transition.fast}
              style={{ fontFamily: fonts.ui, fontSize: fontSizes.label, color: colors.statusClear, fontWeight: 500 }}>
              Saved
            </motion.span>
          )}
        </AnimatePresence>
      </div>
    </section>
  );
}
