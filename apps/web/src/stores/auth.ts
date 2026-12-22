import { create } from "zustand";

import { getTransport, toApiError } from "../api/transport";
import type { PingResult } from "../api/types";

export type AuthStatus = "unknown" | "authenticated" | "unauthenticated";

export interface AuthState {
  status: AuthStatus;
  initialized: boolean;
  error: string | null;
  check: () => Promise<boolean>;
  login: (token: string) => Promise<void>;
  logout: () => Promise<void>;
  markUnauthenticated: () => void;
}

export const initialAuthState = {
  status: "unknown" as AuthStatus,
  initialized: false,
  error: null as string | null,
};

export const useAuthStore = create<AuthState>((set) => ({
  ...initialAuthState,
  check: async () => {
    const transport = getTransport();
    if (transport.kind !== "http") {
      set({ status: "authenticated", initialized: true, error: null });
      return true;
    }
    try {
      await transport.call<PingResult>("system.ping");
      set({ status: "authenticated", initialized: true, error: null });
      return true;
    } catch (error) {
      const apiError = toApiError(error);
      if (apiError.kind === "UNAUTHENTICATED") {
        set({ status: "unauthenticated", initialized: true, error: null });
      } else {
        set({
          status: "unauthenticated",
          initialized: true,
          error: apiError.message,
        });
      }
      return false;
    }
  },
  login: async (token) => {
    const transport = getTransport();
    if (transport.kind !== "http") {
      set({ status: "authenticated", initialized: true, error: null });
      return;
    }
    await transport.call("auth.login", { token });
    set({ status: "authenticated", initialized: true, error: null });
  },
  logout: async () => {
    const transport = getTransport();
    if (transport.kind === "http") {
      try {
        await transport.call("auth.logout", {});
      } catch {
        // Local session state is cleared even if the request fails.
      }
      transport.disconnect?.();
    }
    set({ status: "unauthenticated", initialized: true, error: null });
  },
  markUnauthenticated: () => {
    const transport = getTransport();
    if (transport.kind === "http") {
      transport.disconnect?.();
    }
    set({ status: "unauthenticated", initialized: true, error: null });
  },
}));
