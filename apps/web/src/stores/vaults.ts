import { create } from "zustand";

import { getTransport } from "../api/transport";
import type {
  ApiError,
} from "../api/transport";
import type {
  KdfParams,
  MountInfo,
  MountParams,
  VaultSummary,
  VaultUnlockResult,
  VaultUsageResult,
} from "../api/types";
import { handleApiError } from "./errors";

export interface VaultsState {
  vaults: VaultSummary[];
  mounts: MountInfo[];
  usageByVault: Record<string, VaultUsageResult>;
  loading: boolean;
  initialized: boolean;
  error: ApiError | null;
  refresh: () => Promise<void>;
  createVault: (input: {
    name: string;
    storage_path: string;
    password: string;
    kdf?: KdfParams | null;
  }) => Promise<VaultSummary>;
  registerVault: (input: { name: string; storage_path: string }) => Promise<VaultSummary>;
  importVault: (input: {
    name: string;
    storage_path: string;
    key_file_path?: string;
    key_content?: string | null;
    key_passphrase?: string | null;
    new_password: string;
    kdf?: KdfParams | null;
  }) => Promise<VaultSummary>;
  unlockVault: (vaultId: string, password: string, remember?: boolean) => Promise<void>;
  lockVault: (vaultId: string) => Promise<void>;
  removeVault: (vaultId: string, deleteData?: boolean) => Promise<void>;
  mountVault: (input: {
    vaultId: string;
    mountPoint: string;
    readOnly: boolean;
    allowOther: boolean;
  }) => Promise<MountInfo>;
  unmountVault: (mountId: string) => Promise<void>;
  loadUsage: (vaultId: string) => Promise<void>;
}

export const initialVaultsState = {
  vaults: [] as VaultSummary[],
  mounts: [] as MountInfo[],
  usageByVault: {} as Record<string, VaultUsageResult>,
  loading: false,
  initialized: false,
  error: null as ApiError | null,
};

export const useVaultsStore = create<VaultsState>((set, get) => ({
  ...initialVaultsState,
  refresh: async () => {
    if (!get().initialized) {
      set({ loading: true });
    }
    try {
      const transport = getTransport();
      const [vaults, mounts] = await Promise.all([
        transport.call<VaultSummary[]>("vault.list"),
        transport.call<MountInfo[]>("mount.list"),
      ]);
      set({
        vaults,
        mounts,
        loading: false,
        initialized: true,
        error: null,
      });
    } catch (error) {
      const apiError = handleApiError(error);
      set({ loading: false, initialized: true, error: apiError });
    }
  },
  createVault: async (input) => {
    try {
      const summary = await getTransport().call<VaultSummary>("vault.create", input);
      await get().refresh();
      return summary;
    } catch (error) {
      throw handleApiError(error);
    }
  },
  registerVault: async (input) => {
    try {
      const summary = await getTransport().call<VaultSummary>("vault.register", input);
      await get().refresh();
      return summary;
    } catch (error) {
      throw handleApiError(error);
    }
  },
  importVault: async (input) => {
    try {
      const summary = await getTransport().call<VaultSummary>("vault.import", input);
      await get().refresh();
      return summary;
    } catch (error) {
      throw handleApiError(error);
    }
  },
  unlockVault: async (vaultId, password, remember = false) => {
    try {
      await getTransport().call<VaultUnlockResult>("vault.unlock", {
        vault_id: vaultId,
        password,
        remember,
      });
      await get().refresh();
    } catch (error) {
      throw handleApiError(error);
    }
  },
  lockVault: async (vaultId) => {
    try {
      await getTransport().call("vault.lock", { vault_id: vaultId });
      await get().refresh();
    } catch (error) {
      throw handleApiError(error);
    }
  },
  removeVault: async (vaultId, deleteData = false) => {
    try {
      await getTransport().call("vault.remove", {
        vault_id: vaultId,
        delete_data: deleteData,
      });
      await get().refresh();
    } catch (error) {
      throw handleApiError(error);
    }
  },
  mountVault: async ({ vaultId, mountPoint, readOnly, allowOther }) => {
    try {
      const params: MountParams = {
        vault_id: vaultId,
        mount_point: mountPoint,
        read_only: readOnly,
        allow_other: allowOther,
      };
      const info = await getTransport().call<MountInfo>("mount.mount", params);
      await get().refresh();
      return info;
    } catch (error) {
      throw handleApiError(error);
    }
  },
  unmountVault: async (mountId) => {
    try {
      await getTransport().call("mount.unmount", { mount_id: mountId });
      await get().refresh();
    } catch (error) {
      throw handleApiError(error);
    }
  },
  loadUsage: async (vaultId) => {
    try {
      const usage = await getTransport().call<VaultUsageResult>("vault.usage", {
        vault_id: vaultId,
      });
      set((state) => ({
        usageByVault: { ...state.usageByVault, [vaultId]: usage },
      }));
    } catch {
      // Usage is informational; keep the rest of the vault UI usable.
    }
  },
}));
