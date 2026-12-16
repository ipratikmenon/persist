import { create } from 'zustand';
import type { SyncIssue, SyncStatus } from '@/lib/ipc-types';
import { keel } from '@/lib/tauri';

interface SyncStore {
  status: SyncStatus;
  /** Client uploads waiting for an attorney (Portal → Inbox). */
  pendingUploads: number;
  /** Open invoice disputes (Portal → Disputes). */
  openDisputes: number;
  /** Queued changes that failed to send (e.g. a shared document that cannot be cleaned). */
  issues: SyncIssue[];
  setStatus: (status: SyncStatus) => void;
  /** Re-read status and inbox counts from Keel. Failures leave the last values in place. */
  refresh: () => Promise<void>;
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
  pendingUploads: 0,
  openDisputes: 0,
  issues: [],
  setStatus: (status) => set({ status }),
  refresh: async () => {
    const [status, uploads, disputes, issues] = await Promise.allSettled([
      keel.sync.status(),
      keel.portal.listPendingUploads(),
      keel.portal.listDisputes('Open'),
      keel.sync.listIssues(),
    ]);
    set((prev) => ({
      status:         status.status   === 'fulfilled' ? status.value          : prev.status,
      pendingUploads: uploads.status  === 'fulfilled' ? uploads.value.length  : prev.pendingUploads,
      openDisputes:   disputes.status === 'fulfilled' ? disputes.value.length : prev.openDisputes,
      issues:         issues.status   === 'fulfilled' ? issues.value          : prev.issues,
    }));
  },
}));
