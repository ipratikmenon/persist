// Vitest setup (referenced by vite.config.ts → test.setupFiles).
import { afterEach } from 'vitest';
import { cleanup } from '@testing-library/react';

afterEach(() => {
  cleanup();
});
