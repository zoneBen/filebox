import { toApiError, type ApiError } from "../api/transport";
import { useAuthStore } from "./auth";
import { useConnectionStore } from "./connection";

const TRANSPORT_ERROR_KINDS = new Set([
  "DAEMON_UNAVAILABLE",
  "DAEMON_NOT_CONNECTED",
  "DAEMON_DISCONNECTED",
]);

export function handleApiError(error: unknown): ApiError {
  const apiError = toApiError(error);
  if (apiError.kind === "UNAUTHENTICATED") {
    useAuthStore.getState().markUnauthenticated();
  } else if (TRANSPORT_ERROR_KINDS.has(apiError.kind)) {
    useConnectionStore.getState().markDisconnected(apiError.message);
  }
  return apiError;
}
