/**
 * PortalHome — the firm's side of the client portal (spec module-05).
 *
 * Tab 1: Inbox    — documents clients uploaded, waiting to be accepted or rejected
 * Tab 2: Disputes — invoice queries raised by clients
 * Tab 3: Access   — who can sign in to the portal, per client
 * Tab 4: Sync     — connection status, items that could not be sent, settings (Partner/Admin)
 *
 * Accessed via /portal?tab=inbox|disputes|access|sync
 */
import { useSearchParams } from 'react-router';
import { motion, useReducedMotion } from 'motion/react';
import { colors, fonts, fontSizes, spacing } from '@/design-system/tokens';
import { transition } from '@/design-system/motion';
import { useSyncStore } from '@/stores/sync';
import { UploadInbox } from './UploadInbox';
import { DisputeList } from './DisputeList';
import { PortalAccess } from './PortalAccess';
import { PortalSettings } from './PortalSettings';

const TABS = [
  { key: 'inbox',    label: 'Inbox' },
  { key: 'disputes', label: 'Disputes' },
  { key: 'access',   label: 'Access' },
  { key: 'sync',     label: 'Sync' },
] as const;

type TabKey = typeof TABS[number]['key'];

function isTab(value: string | null): value is TabKey {
  return TABS.some(t => t.key === value);
}

export default function PortalHome() {
  const shouldReduce = useReducedMotion();
  const [params, setParams] = useSearchParams();
  const pendingUploads = useSyncStore(s => s.pendingUploads);
  const openDisputes = useSyncStore(s => s.openDisputes);

  const raw = params.get('tab');
  const activeTab: TabKey = isTab(raw) ? raw : 'inbox';
  const badges: Partial<Record<TabKey, number>> = { inbox: pendingUploads, disputes: openDisputes };

  return (
    <div style={{ padding: `${spacing[6]} ${spacing[8]}`, height: '100%', display: 'flex', flexDirection: 'column', boxSizing: 'border-box' }}>
      <div style={{ marginBottom: spacing[6] }}>
        <h1 style={{ fontFamily: fonts.display, fontSize: fontSizes.displayLg, fontWeight: 600, color: colors.textPrimary, margin: 0, letterSpacing: '-0.02em' }}>
          Client Portal
        </h1>
        <p style={{ fontFamily: fonts.ui, fontSize: fontSizes.label, color: colors.textTertiary, margin: `${spacing[1]} 0 0`, letterSpacing: '0.06em', textTransform: 'uppercase' }}>
          Uploads, disputes, access &amp; sync
        </p>
      </div>

      <div role="tablist" style={{ display: 'flex', gap: spacing[1], borderBottom: `0.5px solid ${colors.border}`, marginBottom: spacing[5] }}>
        {TABS.map(tab => {
          const isActive = activeTab === tab.key;
          const badge = badges[tab.key] ?? 0;
          return (
            <motion.button
              key={tab.key}
              role="tab"
              aria-selected={isActive}
              onClick={() => setParams({ tab: tab.key }, { replace: true })}
              whileHover={!shouldReduce ? { y: -1 } : undefined}
              transition={transition.fast}
              style={{
                padding: `${spacing[3]} ${spacing[4]}`,
                background: 'transparent',
                border: 'none',
                borderBottom: `2px solid ${isActive ? colors.accentPrimary : 'transparent'}`,
                cursor: 'pointer',
                fontFamily: fonts.ui,
                fontSize: fontSizes.body,
                fontWeight: isActive ? 500 : 400,
                color: isActive ? colors.accentPrimary : colors.textSecondary,
                marginBottom: -0.5,
                display: 'flex', alignItems: 'center', gap: spacing[2],
              }}
            >
              {tab.label}
              {badge > 0 && (
                <span style={{ fontSize: 10, fontFamily: fonts.mono, background: colors.accentSecondary, color: colors.bgPrimary, borderRadius: 20, padding: '1px 6px' }}>
                  {badge}
                </span>
              )}
            </motion.button>
          );
        })}
      </div>

      <div style={{ flex: 1, overflow: 'auto' }}>
        {activeTab === 'inbox'    && <UploadInbox />}
        {activeTab === 'disputes' && <DisputeList />}
        {activeTab === 'access'   && <PortalAccess />}
        {activeTab === 'sync'     && <PortalSettings />}
      </div>
    </div>
  );
}
