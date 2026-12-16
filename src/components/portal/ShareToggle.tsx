import { useState } from 'react';
import { motion, useReducedMotion } from 'motion/react';
import type { DocumentMeta } from '@/lib/ipc-types';
import { keel } from '@/lib/tauri';
import { canShareWithClients, errorMessage, friendlySyncError } from '@/lib/portal';
import { useAuthStore } from '@/stores/auth';
import { useSyncStore } from '@/stores/sync';
import { colors, fonts, fontSizes } from '@/design-system/tokens';
import { transition } from '@/design-system/motion';
import { buttonStyle, chipStyle } from './styles';

interface ShareToggleProps {
  doc: DocumentMeta;
  onChange: (doc: DocumentMeta) => void;
}

/**
 * Share / unshare a document with the client portal.
 *
 * Roles that cannot share see only a "Shared" chip. Sharing asks first, because
 * it sends a (metadata-cleaned) copy outside the firm.
 */
export function ShareToggle({ doc, onChange }: ShareToggleProps) {
  const role = useAuthStore(s => s.session?.role);
  const refreshSync = useSyncStore(s => s.refresh);
  // A shared document the sync engine refused (cannot be cleaned) must not look "Shared".
  const notSent = useSyncStore(s => s.issues.find(i => i.entityType === 'Document' && i.entityId === doc.id));
  const refused = doc.isSharedWithClient && notSent !== undefined;
  const shouldReduce = useReducedMotion();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!canShareWithClients(role)) {
    if (refused) {
      return <span style={chipStyle(colors.statusUrgent)} title={friendlySyncError(notSent.error)}>Not sent</span>;
    }
    return doc.isSharedWithClient
      ? <span style={chipStyle(colors.statusClear)} title="Visible to the client in the portal">Shared</span>
      : null;
  }

  const toggle = async (e: React.MouseEvent) => {
    e.stopPropagation();
    const sharing = !doc.isSharedWithClient;
    const question = sharing
      ? `Share "${doc.filename}" with the client?\n\nA copy with its metadata removed (author, tracked changes, comments, photo location) will appear in their portal at the next sync. Old formats such as .doc cannot be cleaned and will be refused — convert them to PDF first.`
      : `Remove "${doc.filename}" from the client portal?\n\nThe client will no longer see or download it.`;
    if (!window.confirm(question)) return;
    setBusy(true);
    setError(null);
    try {
      const updated = sharing
        ? await keel.portal.shareDocument(doc.id)
        : await keel.portal.unshareDocument(doc.id);
      onChange(updated);
      void refreshSync();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  return (
    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
      <motion.button
        type="button"
        onClick={toggle}
        disabled={busy}
        whileHover={!shouldReduce && !busy ? { y: -1 } : undefined}
        transition={transition.fast}
        aria-pressed={doc.isSharedWithClient}
        title={refused
          ? `${friendlySyncError(notSent.error)} Click to unshare.`
          : doc.isSharedWithClient ? 'Shared with the client — click to remove from the portal' : 'Not shared — click to share with the client'}
        style={refused
          ? { ...buttonStyle('quiet', busy, true), color: colors.statusUrgent, borderColor: colors.statusUrgent }
          : doc.isSharedWithClient
            ? { ...buttonStyle('quiet', busy, true), color: colors.statusClear, borderColor: colors.statusClear }
            : buttonStyle('quiet', busy, true)}
      >
        {busy ? '…' : refused ? '⚠ Not sent' : doc.isSharedWithClient ? '● Shared' : 'Share'}
      </motion.button>
      {error && (
        <span role="alert" title={error} style={{ color: colors.statusUrgent, fontFamily: fonts.ui, fontSize: fontSizes.label, maxWidth: 220, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
          {error}
        </span>
      )}
    </span>
  );
}
