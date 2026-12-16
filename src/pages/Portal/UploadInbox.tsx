/**
 * UploadInbox — documents clients uploaded through the portal.
 *
 * Nothing a client uploads reaches the vault until an attorney accepts it here.
 * Accepting downloads the file, checks it against the fingerprint recorded at
 * upload, removes its metadata, and encrypts it into the chosen matter
 * (commands/sync.rs::ingest_client_upload). Rejecting tells the client why.
 */
import { useCallback, useEffect, useState } from 'react';
import { useNavigate } from 'react-router';
import { AnimatePresence, motion, useReducedMotion } from 'motion/react';
import type { ClientUpload, MatterSummary } from '@/lib/ipc-types';
import { keel } from '@/lib/tauri';
import { errorMessage, formatDateTime, relativeTime } from '@/lib/portal';
import { useSyncStore } from '@/stores/sync';
import { colors, fonts, fontSizes, spacing } from '@/design-system/tokens';
import { stagger, transition } from '@/design-system/motion';
import { PortalDrawer } from '@/components/portal/PortalDrawer';
import { ErrorNote } from '@/components/portal/ErrorNote';
import {
  bodyTextStyle, buttonStyle, cardStyle, chipStyle, emptyStateStyle, inputStyle, labelStyle, metaTextStyle,
} from '@/components/portal/styles';

const listVariants = { hidden: {}, visible: { transition: stagger.normal } };
const rowVariants = {
  hidden:  { opacity: 0, y: 6 },
  visible: { opacity: 1, y: 0, transition: transition.fast },
  exit:    { opacity: 0, x: 12, transition: transition.fast },
};

export function UploadInbox() {
  const navigate = useNavigate();
  const shouldReduce = useReducedMotion();
  const syncEnabled = useSyncStore(s => s.status.isEnabled);
  const refreshSync = useSyncStore(s => s.refresh);

  const [uploads, setUploads] = useState<ClientUpload[]>([]);
  const [clientNames, setClientNames] = useState<Record<string, string>>({});
  const [matterTitles, setMatterTitles] = useState<Record<string, string>>({});
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState<string | null>(null);
  const [accepting, setAccepting] = useState<ClientUpload | null>(null);
  const [rejecting, setRejecting] = useState<ClientUpload | null>(null);
  const [done, setDone] = useState<{ filename: string; matterId: string; matterTitle: string } | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setLoadError(null);
    try {
      const [list, clients, matters] = await Promise.all([
        keel.portal.listPendingUploads(),
        keel.clients.list(),
        keel.matters.list({}),
      ]);
      setUploads(list);
      setClientNames(Object.fromEntries(clients.map(c => [c.id, c.name])));
      setMatterTitles(Object.fromEntries(matters.map(m => [m.id, m.title])));
    } catch (err) {
      setLoadError(errorMessage(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => { void load(); }, [load]);

  const removeRow = (id: string) => {
    setUploads(prev => prev.filter(u => u.id !== id));
    void refreshSync();
  };

  if (loading) return <p style={metaTextStyle}>Loading uploads…</p>;

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: spacing[4], maxWidth: 880 }}>
      {!syncEnabled && (
        <p style={{ ...bodyTextStyle, ...cardStyle, padding: spacing[4], boxShadow: 'none' }}>
          Portal sync is off. New uploads arrive only while it is on, and accepting or rejecting
          a file needs the connection — see the <strong>Sync</strong> tab.
        </p>
      )}
      <ErrorNote message={loadError} />

      <AnimatePresence>
        {done && (
          <motion.div
            initial={shouldReduce ? false : { opacity: 0, y: -4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0 }}
            transition={transition.fast}
            role="status"
            style={{ ...cardStyle, padding: spacing[4], boxShadow: 'none', borderColor: colors.statusClear, display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: spacing[4] }}
          >
            <span style={{ ...bodyTextStyle, color: colors.statusClear }}>
              “{done.filename}” is now in the vault under {done.matterTitle}.
            </span>
            <span style={{ display: 'flex', gap: spacing[2] }}>
              <button type="button" onClick={() => navigate(`/matters/${done.matterId}`)} style={buttonStyle('secondary', false, true)}>Open matter</button>
              <button type="button" onClick={() => setDone(null)} style={buttonStyle('quiet', false, true)}>Dismiss</button>
            </span>
          </motion.div>
        )}
      </AnimatePresence>

      {uploads.length === 0 ? (
        <div style={emptyStateStyle}>
          <div style={{ fontFamily: fonts.display, fontSize: fontSizes.displaySm, color: colors.textTertiary, marginBottom: spacing[2] }}>
            Inbox is empty
          </div>
          Documents clients upload through the portal wait here until you accept them.
        </div>
      ) : (
        <motion.div variants={listVariants} initial="hidden" animate="visible" style={{ display: 'flex', flexDirection: 'column', gap: spacing[2] }}>
          <AnimatePresence mode="popLayout">
            {uploads.map(u => (
              <motion.div
                key={u.id}
                layout
                variants={shouldReduce ? undefined : rowVariants}
                exit="exit"
                style={{ ...cardStyle, padding: `${spacing[3]} ${spacing[4]}`, display: 'flex', alignItems: 'center', gap: spacing[4] }}
              >
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div style={{ fontFamily: fonts.ui, fontSize: fontSizes.cardTitle, fontWeight: 500, color: colors.textPrimary, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }} title={u.filename}>
                    {u.filename}
                  </div>
                  <div style={{ ...metaTextStyle, display: 'flex', gap: spacing[2], flexWrap: 'wrap', marginTop: 2 }}>
                    <span>{clientNames[u.clientId] ?? u.clientId}</span>
                    <span>·</span>
                    <span>{u.matterId ? (matterTitles[u.matterId] ?? u.matterId) : 'No matter given'}</span>
                    <span>·</span>
                    <span title={formatDateTime(u.uploadedAt)}>{relativeTime(u.uploadedAt) ?? u.uploadedAt}</span>
                  </div>
                </div>
                {u.scanStatus === 'Clean' && <span style={chipStyle(colors.statusClear)} title="Virus scan passed on the portal server">Scanned</span>}
                <div style={{ display: 'flex', gap: spacing[2], flexShrink: 0 }}>
                  <button type="button" onClick={() => setAccepting(u)} style={buttonStyle('secondary', false, true)}>Accept…</button>
                  <button type="button" onClick={() => setRejecting(u)} style={buttonStyle('danger', false, true)}>Reject…</button>
                </div>
              </motion.div>
            ))}
          </AnimatePresence>
        </motion.div>
      )}

      <AcceptDrawer
        upload={accepting}
        clientName={accepting ? (clientNames[accepting.clientId] ?? accepting.clientId) : ''}
        onClose={() => setAccepting(null)}
        onAccepted={(u, matterId) => {
          removeRow(u.id);
          setDone({ filename: u.filename, matterId, matterTitle: matterTitles[matterId] ?? matterId });
        }}
      />
      <RejectDrawer
        upload={rejecting}
        onClose={() => setRejecting(null)}
        onRejected={u => removeRow(u.id)}
      />
    </div>
  );
}

// ---------------------------------------------------------------------------
// Accept
// ---------------------------------------------------------------------------

interface AcceptDrawerProps {
  upload: ClientUpload | null;
  clientName: string;
  onClose: () => void;
  onAccepted: (upload: ClientUpload, matterId: string) => void;
}

function AcceptDrawer({ upload, clientName, onClose, onAccepted }: AcceptDrawerProps) {
  const [matters, setMatters] = useState<MatterSummary[]>([]);
  const [matterId, setMatterId] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!upload) return;
    setError(null);
    setMatterId(upload.matterId ?? '');
    // Only this client's matters: Keel refuses any other, so don't offer them.
    keel.matters.list({ clientId: upload.clientId })
      .then(list => {
        setMatters(list);
        if (!upload.matterId && list.length === 1) setMatterId(list[0].id);
      })
      .catch(err => setError(errorMessage(err)));
  }, [upload]);

  const submit = async () => {
    if (!upload) return;
    if (!matterId) { setError('Choose the matter this document belongs to.'); return; }
    setSaving(true);
    setError(null);
    try {
      await keel.portal.ingestUpload(upload.id, matterId);
      onAccepted(upload, matterId);
      onClose();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <PortalDrawer
      open={upload !== null}
      title="Accept upload"
      subtitle={upload ? `${upload.filename} · ${clientName}` : undefined}
      onClose={onClose}
      footer={<>
        <button type="button" onClick={onClose} style={buttonStyle('quiet')}>Cancel</button>
        <button type="button" onClick={submit} disabled={saving} style={buttonStyle('primary', saving)}>
          {saving ? 'Checking & saving…' : 'Accept into vault'}
        </button>
      </>}
    >
      <p style={bodyTextStyle}>
        The file is downloaded from the portal, checked against the fingerprint taken when the client
        uploaded it, stripped of metadata and encrypted into the vault as <em>Correspondence</em>.
        It is not shared back with the client.
      </p>
      <div>
        <label style={labelStyle} htmlFor="accept-matter">Matter</label>
        <select id="accept-matter" value={matterId} onChange={e => setMatterId(e.target.value)} style={inputStyle}>
          <option value="">Choose a matter…</option>
          {matters.map(m => <option key={m.id} value={m.id}>{m.title} — {m.id}</option>)}
        </select>
        {upload?.matterId && (
          <p style={{ ...metaTextStyle, marginTop: spacing[1] }}>The client filed this under the selected matter.</p>
        )}
      </div>
      <p style={metaTextStyle}>Accepted formats: PDF, Word (.docx), Excel (.xlsx), PowerPoint (.pptx), JPEG, PNG, TIFF.</p>
      <ErrorNote message={error} />
    </PortalDrawer>
  );
}

// ---------------------------------------------------------------------------
// Reject
// ---------------------------------------------------------------------------

interface RejectDrawerProps {
  upload: ClientUpload | null;
  onClose: () => void;
  onRejected: (upload: ClientUpload) => void;
}

function RejectDrawer({ upload, onClose, onRejected }: RejectDrawerProps) {
  const [reason, setReason] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => { if (upload) { setReason(''); setError(null); } }, [upload]);

  const submit = async () => {
    if (!upload) return;
    if (!reason.trim()) { setError('Give the client a reason.'); return; }
    setSaving(true);
    setError(null);
    try {
      await keel.portal.rejectUpload(upload.id, reason.trim());
      onRejected(upload);
      onClose();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <PortalDrawer
      open={upload !== null}
      title="Reject upload"
      subtitle={upload?.filename}
      onClose={onClose}
      footer={<>
        <button type="button" onClick={onClose} style={buttonStyle('quiet')}>Cancel</button>
        <button type="button" onClick={submit} disabled={saving} style={buttonStyle('danger', saving)}>
          {saving ? 'Rejecting…' : 'Reject'}
        </button>
      </>}
    >
      <p style={bodyTextStyle}>
        The file is discarded and never enters the vault. The reason is recorded and sent to the portal
        with the rejection — write it as you would to the client.
      </p>
      <div>
        <label style={labelStyle} htmlFor="reject-reason">Reason</label>
        <textarea id="reject-reason" value={reason} onChange={e => setReason(e.target.value)} maxLength={500}
          placeholder="e.g. Unsigned copy — please upload the signed version"
          style={{ ...inputStyle, minHeight: 96, resize: 'vertical' }} autoFocus />
      </div>
      <ErrorNote message={error} />
    </PortalDrawer>
  );
}
