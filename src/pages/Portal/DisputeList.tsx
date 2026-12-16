/**
 * DisputeList — invoice queries clients raised in the portal.
 *
 * The client's reason is their own words: shown as plain text, never interpreted.
 * Resolving records what the firm did; it is an internal record (the portal is
 * not told automatically), so the attorney still replies through the usual channel.
 */
import { useCallback, useEffect, useState } from 'react';
import { AnimatePresence, motion, useReducedMotion } from 'motion/react';
import type { InvoiceDispute, InvoiceDisputeStatus } from '@/lib/ipc-types';
import { keel } from '@/lib/tauri';
import { canShareWithClients, errorMessage, formatDateTime, relativeTime } from '@/lib/portal';
import { useAuthStore } from '@/stores/auth';
import { useSyncStore } from '@/stores/sync';
import { colors, fonts, fontSizes, radius, spacing } from '@/design-system/tokens';
import { stagger, transition } from '@/design-system/motion';
import { PortalDrawer } from '@/components/portal/PortalDrawer';
import { ErrorNote } from '@/components/portal/ErrorNote';
import {
  bodyTextStyle, buttonStyle, cardStyle, chipStyle, emptyStateStyle, inputStyle, labelStyle, metaTextStyle,
} from '@/components/portal/styles';

type Filter = InvoiceDisputeStatus | 'All';
const FILTERS: Filter[] = ['Open', 'Resolved', 'All'];

const listVariants = { hidden: {}, visible: { transition: stagger.normal } };
const rowVariants = { hidden: { opacity: 0, y: 6 }, visible: { opacity: 1, y: 0, transition: transition.fast } };

export function DisputeList() {
  const shouldReduce = useReducedMotion();
  const role = useAuthStore(s => s.session?.role);
  const refreshSync = useSyncStore(s => s.refresh);
  const canResolve = canShareWithClients(role);

  const [filter, setFilter] = useState<Filter>('Open');
  const [disputes, setDisputes] = useState<InvoiceDispute[]>([]);
  const [clientNames, setClientNames] = useState<Record<string, string>>({});
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [resolving, setResolving] = useState<InvoiceDispute | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [list, clients] = await Promise.all([
        keel.portal.listDisputes(filter === 'All' ? undefined : filter),
        keel.clients.list(),
      ]);
      setDisputes(list);
      setClientNames(Object.fromEntries(clients.map(c => [c.id, c.name])));
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setLoading(false);
    }
  }, [filter]);

  useEffect(() => { void load(); }, [load]);

  return (
    <div style={{ display: 'flex', flexDirection: 'column', gap: spacing[4], maxWidth: 880 }}>
      <div style={{ display: 'flex', gap: spacing[2] }}>
        {FILTERS.map(f => {
          const active = f === filter;
          return (
            <button
              key={f}
              type="button"
              onClick={() => setFilter(f)}
              aria-pressed={active}
              style={{
                padding: '4px 12px',
                borderRadius: 20,
                border: active ? `1px solid ${colors.accentPrimary}` : `0.5px solid ${colors.border}`,
                background: active ? `${colors.accentPrimary}1A` : 'transparent',
                color: active ? colors.accentPrimary : colors.textSecondary,
                fontSize: fontSizes.label, fontFamily: fonts.ui, fontWeight: active ? 500 : 400,
                cursor: 'pointer',
              }}
            >
              {f}
            </button>
          );
        })}
      </div>

      <ErrorNote message={error} />

      {loading ? (
        <p style={metaTextStyle}>Loading disputes…</p>
      ) : disputes.length === 0 ? (
        <div style={emptyStateStyle}>
          {filter === 'Open' ? 'No open disputes.' : 'No disputes to show.'}
        </div>
      ) : (
        <motion.div key={filter} variants={listVariants} initial="hidden" animate="visible" style={{ display: 'flex', flexDirection: 'column', gap: spacing[3] }}>
          {disputes.map(d => (
            <motion.div key={d.id} variants={shouldReduce ? undefined : rowVariants} style={{ ...cardStyle, display: 'flex', flexDirection: 'column', gap: spacing[2] }}>
              <div style={{ display: 'flex', alignItems: 'center', gap: spacing[3] }}>
                <span style={{ fontFamily: fonts.ui, fontSize: fontSizes.cardTitle, fontWeight: 500, color: colors.textPrimary }}>
                  {clientNames[d.clientId] ?? d.clientId}
                </span>
                <span style={{ fontFamily: fonts.mono, fontSize: fontSizes.mono, color: colors.textSecondary }}>{d.invoiceId}</span>
                <span style={{ flex: 1 }} />
                <AnimatePresence mode="wait">
                  <motion.span key={d.status} initial={{ opacity: 0 }} animate={{ opacity: 1 }} exit={{ opacity: 0 }} transition={transition.fast}
                    style={chipStyle(d.status === 'Open' ? colors.statusWarning : colors.statusClear)}>
                    {d.status}
                  </motion.span>
                </AnimatePresence>
              </div>
              <div style={metaTextStyle} title={formatDateTime(d.raisedAt)}>Raised {relativeTime(d.raisedAt) ?? d.raisedAt}</div>
              <blockquote style={{
                margin: 0, padding: `${spacing[2]} ${spacing[3]}`,
                borderLeft: `2px solid ${colors.border}`, background: colors.bgSecondary, borderRadius: radius.chip,
                ...bodyTextStyle, color: colors.textPrimary, whiteSpace: 'pre-wrap', overflowWrap: 'anywhere',
              }}>
                {d.reason}
              </blockquote>
              {d.status === 'Resolved' ? (
                <div style={{ ...bodyTextStyle, whiteSpace: 'pre-wrap' }}>
                  <span style={{ ...labelStyle, display: 'inline', marginRight: spacing[2] }}>Resolution</span>
                  {d.resolution}
                  <div style={metaTextStyle}>{formatDateTime(d.resolvedAt)}</div>
                </div>
              ) : canResolve && (
                <div style={{ display: 'flex', justifyContent: 'flex-end' }}>
                  <button type="button" onClick={() => setResolving(d)} style={buttonStyle('secondary', false, true)}>Resolve…</button>
                </div>
              )}
            </motion.div>
          ))}
        </motion.div>
      )}

      <ResolveDrawer
        dispute={resolving}
        onClose={() => setResolving(null)}
        onResolved={() => { void load(); void refreshSync(); }}
      />
    </div>
  );
}

interface ResolveDrawerProps {
  dispute: InvoiceDispute | null;
  onClose: () => void;
  onResolved: () => void;
}

function ResolveDrawer({ dispute, onClose, onResolved }: ResolveDrawerProps) {
  const [resolution, setResolution] = useState('');
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => { if (dispute) { setResolution(''); setError(null); } }, [dispute]);

  const submit = async () => {
    if (!dispute) return;
    if (!resolution.trim()) { setError('Record how the dispute was resolved.'); return; }
    setSaving(true);
    setError(null);
    try {
      await keel.portal.resolveDispute(dispute.id, resolution.trim());
      onResolved();
      onClose();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <PortalDrawer
      open={dispute !== null}
      title="Resolve dispute"
      subtitle={dispute ? `Invoice ${dispute.invoiceId}` : undefined}
      onClose={onClose}
      footer={<>
        <button type="button" onClick={onClose} style={buttonStyle('quiet')}>Cancel</button>
        <button type="button" onClick={submit} disabled={saving} style={buttonStyle('primary', saving)}>
          {saving ? 'Saving…' : 'Mark resolved'}
        </button>
      </>}
    >
      <p style={bodyTextStyle}>
        This is the firm's record of what was done. The client is not told automatically —
        let them know through your usual channel.
      </p>
      <div>
        <label style={labelStyle} htmlFor="dispute-resolution">Resolution</label>
        <textarea id="dispute-resolution" value={resolution} onChange={e => setResolution(e.target.value)} maxLength={2000}
          placeholder="e.g. GST corrected; revised invoice P&P-INV-0042 issued 18 Dec"
          style={{ ...inputStyle, minHeight: 110, resize: 'vertical' }} autoFocus />
      </div>
      <ErrorNote message={error} />
    </PortalDrawer>
  );
}
