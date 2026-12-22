import { create } from "zustand";

import { getTransport, type ApiError } from "../api/transport";
import type {
  ConflictRecordInfo,
  SyncTargetAddInput,
  SyncTargetInfo,
  SyncTargetPatch,
  SyncTargetTestResult,
} from "../api/types";
import { handleApiError } from "./errors";

export interface SyncStoreState {
  targetsByVault: Record<string, SyncTargetInfo[]>;
  conflictsByTarget: Record<string, ConflictRecordInfo[]>;
  errors: Record<string, ApiError>;
  refresh: (vaultId: string) => Promise<void>;
  refreshAllKnown: () => Promise<void>;
  addTarget: (input: SyncTargetAddInput) => Promise<SyncTargetInfo>;
  updateTarget: (
    vaultId: string,
    targetId: string,
    patch: SyncTargetPatch,
  ) => Promise<SyncTargetInfo>;
  removeTarget: (targetId: string, deleteStateDb?: boolean) => Promise<void>;
  testTarget: (targetId: string) => Promise<SyncTargetTestResult>;
  runTarget: (targetId: string) => Promise<void>;
  pauseTarget: (targetId: string) => Promise<void>;
  resumeTarget: (targetId: string) => Promise<void>;
  loadConflicts: (targetId: string) => Promise<void>;
}

export const initialSyncState = {
  targetsByVault: {} as Record<string, SyncTargetInfo[]>,
  conflictsByTarget: {} as Record<string, ConflictRecordInfo[]>,
  errors: {} as Record<string, ApiError>,
};

function withoutKey<T>(record: Record<string, T>, key: string): Record<string, T> {
  const next = { ...record };
  delete next[key];
  return next;
}

export const useSyncStore = create<SyncStoreState>((set, get) => ({
  ...initialSyncState,
  refresh: async (vaultId) => {
    try {
      const targets = await getTransport().call<SyncTargetInfo[]>("sync.targets.list", {
        vault_id: vaultId,
      });
      set((state) => ({
        targetsByVault: { ...state.targetsByVault, [vaultId]: targets },
        errors: withoutKey(state.errors, vaultId),
      }));
    } catch (error) {
      const apiError = handleApiError(error);
      set((state) => ({
        errors: { ...state.errors, [vaultId]: apiError },
      }));
    }
  },
  refreshAllKnown: async () => {
    const vaultIds = Object.keys(get().targetsByVault);
    await Promise.all(vaultIds.map((vaultId) => get().refresh(vaultId)));
  },
  addTarget: async (input) => {
    const info = await getTransport().call<SyncTargetInfo>("sync.target.add", input);
    await get().refresh(input.vault_id);
    return info;
  },
  updateTarget: async (vaultId, targetId, patch) => {
    const info = await getTransport().call<SyncTargetInfo>("sync.target.update", {
      target_id: targetId,
      patch,
    });
    await get().refresh(vaultId);
    return info;
  },
  removeTarget: async (targetId, deleteStateDb = false) => {
    await getTransport().call("sync.target.remove", {
      target_id: targetId,
      delete_state_db: deleteStateDb,
    });
    await get().refreshAllKnown();
    set((state) => ({ conflictsByTarget: withoutKey(state.conflictsByTarget, targetId) }));
  },
  testTarget: async (targetId) =>
    getTransport().call<SyncTargetTestResult>("sync.target.test", { target_id: targetId }),
  runTarget: async (targetId) => {
    await getTransport().call("sync.run", { target_id: targetId });
    await get().refreshAllKnown();
  },
  pauseTarget: async (targetId) => {
    await getTransport().call("sync.pause", { target_id: targetId });
    await get().refreshAllKnown();
  },
  resumeTarget: async (targetId) => {
    await getTransport().call("sync.resume", { target_id: targetId });
    await get().refreshAllKnown();
  },
  loadConflicts: async (targetId) => {
    const conflicts = await getTransport().call<ConflictRecordInfo[]>(
      "sync.conflicts.list",
      { target_id: targetId },
    );
    set((state) => ({
      conflictsByTarget: { ...state.conflictsByTarget, [targetId]: conflicts },
    }));
  },
}));
