import { useState } from 'react';
import type { Deadline } from '@/lib/ipc-types';
import { keel } from '@/lib/tauri';
import { canShareWithClients, errorMessage } from '@/lib/portal';
import { useAuthStore } from '@/stores/auth';
import { useSyncStore } from '@/stores/sync';
import { colors } from '@/design-system/tokens';
import { buttonStyle, chipStyle } from './styles';

interface ClientVisibleToggleProps {
  deadline: Deadline;
  onChange: (deadline: Deadline) => void;
}

/**
 * Whether the client sees this deadline (event + due date + status) in the portal.
 * Notes are never shown to the client, whatever this says.
 */
export function ClientVisibleToggle({ deadline, onChange }: ClientVisibleToggleProps) {
  const role = useAuthStore(s => s.session?.role);
  const refreshSync = useSyncStore(s => s.refresh);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!canShareWithClients(role)) {
    return deadline.isClientVisible
      ? <span style={chipStyle(colors.accentPrimary)} title="The client sees this deadline in the portal">Client sees</span>
      : null;
  }

  const toggle = async () => {
    setBusy(true);
    setError(null);
    try {
      const updated = await keel.portal.setDeadlineClientVisible(deadline.id, !deadline.isClientVisible);
      onChange(updated);
      void refreshSync();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      setBusy(false);
    }
  };

  const visible = deadline.isClientVisible;
  return (
    <button
      type="button"
      onClick={toggle}
      disabled={busy}
      aria-pressed={visible}
      title={error ?? (visible
        ? 'The client sees this deadline (event, date, status — never notes). Click to hide it.'
        : 'Internal only. Click to show this deadline to the client.')}
      style={{
        ...buttonStyle('quiet', busy, true),
        padding: '3px 10px',
        ...(visible ? { color: colors.accentPrimary, borderColor: colors.accentPrimary } : {}),
        ...(error ? { color: colors.statusUrgent, borderColor: colors.statusUrgent } : {}),
      }}
    >
      {busy ? '…' : visible ? 'Client sees' : 'Internal'}
    </button>
  );
}
