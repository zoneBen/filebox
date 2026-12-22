import { invoke } from "@tauri-apps/api/core";
import { listen } from "@tauri-apps/api/event";

import { ApiError, toApiError, type DaemonEvent, type Transport } from "./transport";
import type { ConnectionStatus } from "./types";

export function isTauriRuntime(): boolean {
  if (typeof window === "undefined") {
    return false;
  }
  const candidate = window as unknown as {
    __TAURI_INTERNALS__?: unknown;
    __TAURI__?: unknown;
  };
  return Boolean(candidate.__TAURI_INTERNALS__ || candidate.__TAURI__);
}

export function normalizeTauriError(error: unknown): ApiError {
  if (error instanceof ApiError) {
    return error;
  }
  if (typeof error === "string") {
    try {
      const parsed: unknown = JSON.parse(error);
      if (parsed && typeof parsed === "object") {
        return toApiError(parsed);
      }
    } catch {
      // Fall through to plain string error.
    }
  }
  return toApiError(error);
}

interface TauriEventPayload {
  method: string;
  params?: unknown;
}

export function createTauriTransport(): Transport {
  return {
    kind: "tauri",
    async call<T = unknown>(method: string, params?: unknown): Promise<T> {
      try {
        const result = await invoke<unknown>("rpc_call", {
          method,
          params: params ?? null,
        });
        return result as T;
      } catch (error) {
        throw normalizeTauriError(error);
      }
    },
    subscribe(handler: (event: DaemonEvent) => void): () => void {
      let disposed = false;
      const unlistenPromise = listen<TauriEventPayload>("filebox://event", (event) => {
        if (disposed) {
          return;
        }
        const payload = event.payload;
        handler({
          method: payload.method,
          params:
            payload.params && typeof payload.params === "object"
              ? (payload.params as Record<string, unknown>)
              : {},
        });
      }).catch(() => undefined);
      return () => {
        disposed = true;
        void unlistenPromise.then((unlisten) => unlisten?.());
      };
    },
    onConnection(handler: (status: ConnectionStatus) => void): () => void {
      let disposed = false;
      const unlistenPromise = listen<ConnectionStatus>("filebox://connection", (event) => {
        if (!disposed) {
          handler(event.payload);
        }
      }).catch(() => undefined);
      return () => {
        disposed = true;
        void unlistenPromise.then((unlisten) => unlisten?.());
      };
    },
  };
}
