import { AnimatePresence, motion, useReducedMotion } from 'motion/react';
import { transition } from '@/design-system/motion';
import { errorBoxStyle } from './styles';

interface ErrorNoteProps {
  message: string | null;
}

/** Inline error box that fades in and out. */
export function ErrorNote({ message }: ErrorNoteProps) {
  const shouldReduce = useReducedMotion();
  return (
    <AnimatePresence>
      {message && (
        <motion.div
          role="alert"
          initial={shouldReduce ? false : { opacity: 0, y: -4 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0 }}
          transition={transition.fast}
          style={errorBoxStyle}
        >
          {message}
        </motion.div>
      )}
    </AnimatePresence>
  );
}
