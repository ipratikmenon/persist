import { useEffect, type ReactNode } from 'react';
import { AnimatePresence, motion, useReducedMotion } from 'motion/react';
import { colors, fonts, fontSizes, shadows, spacing } from '@/design-system/tokens';
import { panelVariants } from '@/design-system/motion';

interface PortalDrawerProps {
  open: boolean;
  title: string;
  subtitle?: string;
  onClose: () => void;
  children: ReactNode;
  /** Action buttons pinned to the bottom of the drawer. */
  footer?: ReactNode;
}

/** Right-hand drawer used by every client-portal form. Escape or backdrop click closes it. */
export function PortalDrawer({ open, title, subtitle, onClose, children, footer }: PortalDrawerProps) {
  const shouldReduce = useReducedMotion();

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => { if (e.key === 'Escape') onClose(); };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [open, onClose]);

  return (
    <AnimatePresence>
      {open && (
        <>
          <motion.div
            key="backdrop"
            initial={{ opacity: 0 }}
            animate={{ opacity: 1 }}
            exit={{ opacity: 0 }}
            onClick={onClose}
            style={{ position: 'fixed', inset: 0, background: `${colors.textPrimary}59`, zIndex: 40 }}
          />
          <motion.aside
            key="drawer"
            role="dialog"
            aria-modal="true"
            aria-label={title}
            variants={shouldReduce ? {} : panelVariants.right}
            initial="hidden"
            animate="visible"
            exit="exit"
            style={{
              position: 'fixed', top: 0, right: 0, bottom: 0,
              width: 440,
              background: colors.bgPrimary,
              borderLeft: `0.5px solid ${colors.border}`,
              boxShadow: shadows.modal,
              zIndex: 50,
              display: 'flex',
              flexDirection: 'column',
              overflow: 'hidden',
            }}
          >
            <div style={{
              padding: `${spacing[6]} ${spacing[6]} ${spacing[5]}`,
              borderBottom: `0.5px solid ${colors.border}`,
              display: 'flex', alignItems: 'flex-start', justifyContent: 'space-between', gap: spacing[4],
            }}>
              <div style={{ minWidth: 0 }}>
                <h2 style={{ fontFamily: fonts.display, fontSize: fontSizes.displaySm, fontWeight: 500, color: colors.textPrimary, margin: 0 }}>
                  {title}
                </h2>
                {subtitle && (
                  <p style={{ fontFamily: fonts.ui, fontSize: fontSizes.label, color: colors.textTertiary, margin: `${spacing[1]} 0 0`, overflowWrap: 'anywhere' }}>
                    {subtitle}
                  </p>
                )}
              </div>
              <button
                type="button"
                onClick={onClose}
                aria-label="Close"
                style={{ background: 'none', border: 'none', cursor: 'pointer', color: colors.textTertiary, fontSize: fontSizes.displaySm, lineHeight: 1, padding: 0 }}
              >
                ×
              </button>
            </div>
            <div style={{ flex: 1, overflowY: 'auto', padding: spacing[6], display: 'flex', flexDirection: 'column', gap: spacing[4] }}>
              {children}
            </div>
            {footer && (
              <div style={{ padding: `${spacing[4]} ${spacing[6]}`, borderTop: `0.5px solid ${colors.border}`, display: 'flex', gap: spacing[3], justifyContent: 'flex-end' }}>
                {footer}
              </div>
            )}
          </motion.aside>
        </>
      )}
    </AnimatePresence>
  );
}
