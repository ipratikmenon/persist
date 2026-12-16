// Shared inline styles for the client portal UI. Values come from design tokens only.
import type { CSSProperties } from 'react';
import { colors, fonts, fontSizes, radius, shadows, spacing } from '@/design-system/tokens';

export type ButtonVariant = 'primary' | 'secondary' | 'danger' | 'quiet';

export function buttonStyle(variant: ButtonVariant, disabled = false, small = false): CSSProperties {
  const base: CSSProperties = {
    padding: small ? '4px 12px' : `${spacing[2]} ${spacing[5]}`,
    borderRadius: radius.button,
    fontFamily: fonts.ui,
    fontSize: small ? fontSizes.label : fontSizes.body,
    fontWeight: 500,
    cursor: disabled ? 'not-allowed' : 'pointer',
    opacity: disabled ? 0.5 : 1,
    whiteSpace: 'nowrap',
  };
  switch (variant) {
    case 'primary':
      return { ...base, border: 'none', background: colors.accentPrimary, color: colors.bgPrimary };
    case 'secondary':
      return { ...base, border: `0.5px solid ${colors.accentPrimary}`, background: 'transparent', color: colors.accentPrimary };
    case 'danger':
      return { ...base, border: `0.5px solid ${colors.statusUrgent}`, background: 'transparent', color: colors.statusUrgent };
    case 'quiet':
      return { ...base, border: `0.5px solid ${colors.border}`, background: 'transparent', color: colors.textSecondary, fontWeight: 400 };
  }
}

export const inputStyle: CSSProperties = {
  width: '100%',
  padding: `${spacing[2]} ${spacing[3]}`,
  borderRadius: radius.input,
  border: `0.5px solid ${colors.border}`,
  background: colors.bgPrimary,
  color: colors.textPrimary,
  fontFamily: fonts.ui,
  fontSize: fontSizes.body,
  outline: 'none',
  boxSizing: 'border-box',
};

export const monoAreaStyle: CSSProperties = {
  ...inputStyle,
  fontFamily: fonts.mono,
  fontSize: fontSizes.mono,
  minHeight: 88,
  resize: 'vertical',
};

export const labelStyle: CSSProperties = {
  display: 'block',
  fontSize: 11,
  fontWeight: 500,
  color: colors.textTertiary,
  fontFamily: fonts.ui,
  textTransform: 'uppercase',
  letterSpacing: '0.06em',
  marginBottom: spacing[1],
};

export const cardStyle: CSSProperties = {
  background: colors.bgPrimary,
  border: `0.5px solid ${colors.border}`,
  borderRadius: radius.card,
  boxShadow: shadows.card,
  padding: spacing[5],
};

export const sectionStyle: CSSProperties = {
  background: colors.bgSecondary,
  border: `0.5px solid ${colors.border}`,
  borderRadius: radius.card,
  padding: spacing[5],
  display: 'flex',
  flexDirection: 'column',
  gap: spacing[3],
};

export const sectionTitleStyle: CSSProperties = {
  fontFamily: fonts.display,
  fontSize: fontSizes.cardTitle,
  fontWeight: 600,
  color: colors.textPrimary,
  margin: 0,
};

export const bodyTextStyle: CSSProperties = {
  fontFamily: fonts.ui,
  fontSize: fontSizes.body,
  color: colors.textSecondary,
  margin: 0,
  lineHeight: 1.5,
};

export const metaTextStyle: CSSProperties = {
  fontFamily: fonts.ui,
  fontSize: fontSizes.label,
  color: colors.textTertiary,
  margin: 0,
};

export const errorBoxStyle: CSSProperties = {
  padding: `${spacing[3]} ${spacing[4]}`,
  background: `${colors.statusUrgent}0F`,
  border: `0.5px solid ${colors.statusUrgent}40`,
  borderRadius: radius.card,
  fontSize: fontSizes.label,
  color: colors.statusUrgent,
  fontFamily: fonts.ui,
  lineHeight: 1.5,
};

export function chipStyle(color: string): CSSProperties {
  return {
    fontSize: 10,
    fontFamily: fonts.mono,
    color,
    background: `${color}15`,
    padding: '2px 7px',
    borderRadius: radius.chip,
    letterSpacing: '0.04em',
    textTransform: 'uppercase',
    whiteSpace: 'nowrap',
  };
}

export const emptyStateStyle: CSSProperties = {
  textAlign: 'center',
  padding: `${spacing[10]} 0`,
  color: colors.textTertiary,
  fontFamily: fonts.ui,
  fontSize: fontSizes.body,
};
