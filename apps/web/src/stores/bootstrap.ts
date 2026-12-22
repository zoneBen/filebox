import { getTransport, toApiError } from "../api/transport";
import type {
  ConflictEventPayload,
  ConnectionStatus,
  SyncEventPayload,
  ToastEvent,
} from "../api/types";
import { useConfigStore } from "./config";
import { useConnectionStore } from "./connection";
import { useUiStore } from "./ui";
import { useSyncStore } from "./sync";
import { useVaultsStore } from "./vaults";

async function refreshAll(): Promise<void> {
  await Promise.all([
    useVaultsStore.getState().refresh(),
    useConfigStore.getState().load(),
  ]);
}

async function probeConnection(forceRefresh: boolean): Promise<void> {
  const wasConnected = useConnectionStore.getState().status === "connected";
  const ok = await useConnectionStore.getState().check();
  if (ok && (forceRefresh || !wasConnected)) {
    await refreshAll();
  }
}

/**
 * Subscribe to daemon events/connection changes and start polling until the
 * daemon becomes reachable. Returns a cleanup function.
 */
export function startAppSync(): () => void {
  const transport = getTransport();

  const unsubscribeEvents = transport.subscribe((event) => {
    switch (event.method) {
      case "event.vault":
      case "event.mount":
        void useVaultsStore.getState().refresh();
        break;
      case "event.sync": {
        const payload = event.params as unknown as SyncEventPayload;
        void useSyncStore.getState().refreshAllKnown();
        if (payload?.phase === "failed" && payload.error) {
          useUiStore.getState().addToast({
            level: "error",
            title: "Sync failed",
            message: payload.error,
          });
        }
        break;
      }
      case "event.conflict": {
        const payload = event.params as unknown as ConflictEventPayload;
        void useSyncStore.getState().refreshAllKnown();
        if (payload?.conflict_path) {
          useUiStore.getState().addToast({
            level: "warning",
            title: "Sync conflict",
            message: payload.conflict_path,
          });
        }
        break;
      }
      case "event.toast": {
        const toast = event.params as unknown as ToastEvent;
        const level = ["info", "success", "warning", "error"].includes(toast?.level)
          ? (toast.level as "info" | "success" | "warning" | "error")
          : "info";
        if (typeof toast?.title === "string") {
          useUiStore.getState().addToast({
            level,
            title: toast.title,
            message: typeof toast.message === "string" ? toast.message : undefined,
          });
        }
        break;
      }
      default:
        break;
    }
  });

  const unsubscribeConnection =
    transport.onConnection?.((status: ConnectionStatus) => {
      const wasConnected = useConnectionStore.getState().status === "connected";
      useConnectionStore.getState().applyStatus(status);
      if (status.connected && !wasConnected) {
        void refreshAll();
      }
    }) ?? (() => undefined);

  void probeConnection(true);

  const timer = setInterval(() => {
    if (useConnectionStore.getState().status !== "connected") {
      void probeConnection(false);
    }
  }, 1500);

  return () => {
    unsubscribeEvents();
    unsubscribeConnection();
    clearInterval(timer);
  };
}

export function isTransportError(error: unknown): boolean {
  const kind = toApiError(error).kind;
  return kind.startsWith("DAEMON_");
}
