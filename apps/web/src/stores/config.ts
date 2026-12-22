import { create } from "zustand";

import { getTransport, type ApiError } from "../api/transport";
import type { AppInfoResult, ConfigGetResult, VaultConfigPatch } from "./configTypes";
import { handleApiError } from "./errors";

export interface ConfigState {
  config: ConfigGetResult | null;
  appInfo: AppInfoResult | null;
  loading: boolean;
  error: ApiError | null;
  load: () => Promise<void>;
  update: (patch: Partial<ConfigGetResult>) => Promise<ConfigGetResult>;
}

export const initialConfigState = {
  config: null as ConfigGetResult | null,
  appInfo: null as AppInfoResult | null,
  loading: false,
  error: null as ApiError | null,
};

export const useConfigStore = create<ConfigState>((set) => ({
  ...initialConfigState,
  load: async () => {
    set({ loading: true });
    try {
      const transport = getTransport();
      const [config, appInfo] = await Promise.all([
        transport.call<ConfigGetResult>("config.get"),
        transport.call<AppInfoResult>("system.app_info"),
      ]);
      set({ config, appInfo, loading: false, error: null });
    } catch (error) {
      const apiError = handleApiError(error);
      set({ loading: false, error: apiError });
    }
  },
  update: async (patch) => {
    try {
      const { version: _version, ...rest } = patch;
      const body: VaultConfigPatch = rest;
      const config = await getTransport().call<ConfigGetResult>("config.update", body);
      set({ config, error: null });
      return config;
    } catch (error) {
      throw handleApiError(error);
    }
  },
}));
