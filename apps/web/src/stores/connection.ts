import { create } from "zustand";

import { getTransport, toApiError } from "../api/transport";
import type { ConnectionStatus, PingResult } from "../api/types";
import { useAuthStore } from "./auth";

export type ConnectionValue = "connecting" | "connected" | "disconnected";

export interface ConnectionState {
  status: ConnectionValue;
  error: string | null;
  endpoint?: string;
  check: () => Promise<boolean>;
  applyStatus: (status: ConnectionStatus) => void;
  markDisconnected: (error?: string) => void;
}

export const initialConnectionState = {
  status: "connecting" as ConnectionValue,
  error: null as string | null,
  endpoint: undefined as string | undefined,
};

export const useConnectionStore = create<ConnectionState>((set) => ({
  ...initialConnectionState,
  check: async () => {
    try {
      await getTransport().call<PingResult>("system.ping");
      set({ status: "connected", error: null });
      return true;
    } catch (error) {
      const apiError = toApiError(error);
      if (apiError.kind === "UNAUTHENTICATED") {
        useAuthStore.getState().markUnauthenticated();
      }
      set({ status: "disconnected", error: apiError.message });
      return false;
    }
  },
  applyStatus: (status) => {
    set({
      status: status.connected ? "connected" : "disconnected",
      error: status.connected ? null : (status.error ?? null),
      endpoint: status.endpoint ?? undefined,
    });
  },
  markDisconnected: (error) => {
    set((state) => ({
      status: "disconnected",
      error: error ?? state.error ?? null,
    }));
  },
}));
