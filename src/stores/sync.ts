import { create } from 'zustand';
import type { SyncStatus } from '@/lib/ipc-types';

interface SyncStore {
  status: SyncStatus;
  setStatus: (status: SyncStatus) => void;
}

export const useSyncStore = create<SyncStore>((set) => ({
  status: {
    lastSyncedAt: null,
    isSyncing: false,
    pendingChanges: 0,
    isEnabled: false,
    serverConfigured: false,
    serverUrl: null,
    lastError: null,
  },
  setStatus: (status) => set({ status }),
}));
