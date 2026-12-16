import { useEffect } from 'react';
import { useNavigate } from 'react-router';
import { motion, useReducedMotion } from 'motion/react';
import { friendlySyncError, syncHealth, syncSummary, type SyncHealth } from '@/lib/portal';
import { useSyncStore } from '@/stores/sync';
import { colors, fonts, fontSizes, spacing } from '@/design-system/tokens';
import { transition } from '@/design-system/motion';

/** How often the sidebar re-reads sync status and inbox counts. */
const REFRESH_INTERVAL_MS = 60 * 1000;

const HEALTH_COLORS: Record<SyncHealth, string> = {
  unconfigured: colors.textTertiary,
  off:          colors.textTertiary,
  syncing:      colors.accentPrimary,
  error:        colors.statusUrgent,
  pending:      colors.statusWarning,
  synced:       colors.statusClear,
};

/** Sidebar line showing client-portal sync health. Also keeps the inbox counts fresh. */
export function SyncIndicator() {
  const navigate = useNavigate();
  const shouldReduce = useReducedMotion();
  const status = useSyncStore(s => s.status);
  const refresh = useSyncStore(s => s.refresh);

  useEffect(() => {
    void refresh();
    const timer = window.setInterval(() => { void refresh(); }, REFRESH_INTERVAL_MS);
    const onFocus = () => { void refresh(); };
    window.addEventListener('focus', onFocus);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener('focus', onFocus);
    };
  }, [refresh]);

  const health = syncHealth(status);
  const color = HEALTH_COLORS[health];

  return (
    <motion.button
      type="button"
      onClick={() => navigate('/portal')}
      whileHover={!shouldReduce ? { x: 2 } : undefined}
      transition={transition.fast}
      title={status.lastError ? friendlySyncError(status.lastError) : syncSummary(status)}
      style={{
        width: '100%',
        display: 'flex', alignItems: 'center', gap: spacing[2],
        padding: `${spacing[2]} 20px`,
        background: 'transparent', border: 'none', cursor: 'pointer', textAlign: 'left',
        borderTop: `0.5px solid ${colors.border}`,
      }}
    >
      <motion.span
        aria-hidden
        animate={health === 'syncing' && !shouldReduce ? { opacity: [1, 0.3, 1] } : { opacity: 1 }}
        transition={health === 'syncing' ? { ...transition.slow, repeat: Infinity } : transition.fast}
        style={{ width: 7, height: 7, borderRadius: '50%', background: color, flexShrink: 0 }}
      />
      <span style={{ fontFamily: fonts.ui, fontSize: fontSizes.label, color: health === 'error' ? color : colors.textTertiary, overflow: 'hidden', textOverflow: 'ellipsis', whiteSpace: 'nowrap' }}>
        {syncSummary(status)}
      </span>
    </motion.button>
  );
}
