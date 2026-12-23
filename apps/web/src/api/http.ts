import { ApiError, type DaemonEvent, type Transport } from "./transport";
import type { ConnectionStatus } from "./types";

export interface HttpRequestSpec {
  method: "GET" | "POST" | "PATCH" | "DELETE";
  path: string;
  body?: unknown;
}

function enc(value: unknown): string {
  return encodeURIComponent(String(value ?? ""));
}

/**
 * Table-driven mapping from daemon RPC method names to the M4.5 HTTP API.
 * Exported for unit tests.
 */
export function httpRequestFor(method: string, rawParams: unknown): HttpRequestSpec | null {
  const params = (rawParams ?? {}) as Record<string, unknown>;
  switch (method) {
    case "auth.login":
      return { method: "POST", path: "/api/auth/login", body: params };
    case "auth.logout":
      return { method: "POST", path: "/api/auth/logout", body: {} };
    case "system.ping":
      return { method: "GET", path: "/api/system/ping" };
    case "system.app_info":
      return { method: "GET", path: "/api/system/app-info" };
    case "system.shutdown":
      return { method: "POST", path: "/api/system/shutdown", body: {} };
    case "vault.list":
      return { method: "GET", path: "/api/vaults" };
    case "vault.create":
      return { method: "POST", path: "/api/vaults", body: params };
    case "vault.register":
      return { method: "POST", path: "/api/vaults/register", body: params };
    case "vault.import":
      return { method: "POST", path: "/api/vaults/import", body: params };
    case "vault.unlock":
      return {
        method: "POST",
        path: `/api/vaults/${enc(params.vault_id)}/unlock`,
        body: { password: params.password, remember: Boolean(params.remember) },
      };
    case "vault.lock":
      return { method: "POST", path: `/api/vaults/${enc(params.vault_id)}/lock`, body: {} };
    case "vault.remove":
      return {
        method: "DELETE",
        path: `/api/vaults/${enc(params.vault_id)}${params.delete_data ? "?delete_data=true" : ""}`,
      };
    case "vault.status":
      return { method: "GET", path: `/api/vaults/${enc(params.vault_id)}` };
    case "vault.usage":
      return { method: "GET", path: `/api/vaults/${enc(params.vault_id)}/usage` };
    case "mount.mount":
      return { method: "POST", path: "/api/mounts", body: params };
    case "mount.unmount":
      return { method: "DELETE", path: `/api/mounts/${enc(params.mount_id)}` };
    case "mount.list":
      return { method: "GET", path: "/api/mounts" };
    case "mount.candidates":
      return {
        method: "GET",
        path: `/api/mounts/candidates?vault_id=${enc(params.vault_id)}`,
      };
    case "key.export":
      return {
        method: "POST",
        path: `/api/vaults/${enc(params.vault_id)}/key/export`,
        body: {
          out_path: params.out_path,
          protection: params.protection,
          passphrase: params.passphrase ?? null,
          confirm_insecure: Boolean(params.confirm_insecure),
        },
      };
    case "key.change_password":
      return {
        method: "POST",
        path: `/api/vaults/${enc(params.vault_id)}/key/change-password`,
        body: {
          old_password: params.old_password,
          new_password: params.new_password,
        },
      };
    case "config.get":
      return { method: "GET", path: "/api/config" };
    case "config.update":
      return { method: "PATCH", path: "/api/config", body: params };
    case "events.subscribe":
      return { method: "POST", path: "/api/events/subscribe", body: params };
    case "sync.accounts.list":
      return { method: "GET", path: "/api/sync/accounts" };
    case "sync.account.add":
      return { method: "POST", path: "/api/sync/accounts", body: params };
    case "sync.account.update":
      return {
        method: "PATCH",
        path: `/api/sync/accounts/${enc(params.account_id)}`,
        body: params.patch ?? {},
      };
    case "sync.account.remove":
      return {
        method: "DELETE",
        path: `/api/sync/accounts/${enc(params.account_id)}`,
      };
    case "sync.account.test":
      return {
        method: "POST",
        path: `/api/sync/accounts/${enc(params.account_id)}/test`,
        body: {},
      };
    case "sync.targets.list": {
      const vaultId = typeof params.vault_id === "string" && params.vault_id
        ? `?vault_id=${enc(params.vault_id)}`
        : "";
      return { method: "GET", path: `/api/sync/targets${vaultId}` };
    }
    case "sync.target.add":
      return { method: "POST", path: "/api/sync/targets", body: params };
    case "sync.target.update":
      return {
        method: "PATCH",
        path: `/api/sync/targets/${enc(params.target_id)}`,
        body: params.patch ?? {},
      };
    case "sync.target.remove":
      return {
        method: "DELETE",
        path: `/api/sync/targets/${enc(params.target_id)}${params.delete_state_db ? "?delete_state_db=true" : ""}`,
      };
    case "sync.target.test":
      return {
        method: "POST",
        path: `/api/sync/targets/${enc(params.target_id)}/test`,
        body: {},
      };
    case "sync.run":
      return {
        method: "POST",
        path: `/api/sync/targets/${enc(params.target_id)}/run`,
        body: {},
      };
    case "sync.pause":
      return {
        method: "POST",
        path: `/api/sync/targets/${enc(params.target_id)}/pause`,
        body: {},
      };
    case "sync.resume":
      return {
        method: "POST",
        path: `/api/sync/targets/${enc(params.target_id)}/resume`,
        body: {},
      };
    case "sync.status":
      return {
        method: "GET",
        path: `/api/sync/targets/${enc(params.target_id)}/status`,
      };
    case "sync.conflicts.list":
      return {
        method: "GET",
        path: `/api/sync/targets/${enc(params.target_id)}/conflicts`,
      };
    default:
      return null;
  }
}

interface Envelope {
  ok?: boolean;
  data?: unknown;
  error?: { kind?: string; message?: string; code?: number };
}

function envelopeError(status: number, body: unknown): ApiError {
  if (body && typeof body === "object") {
    const error = (body as Envelope).error;
    if (error && typeof error === "object") {
      return new ApiError(
        typeof error.kind === "string" ? error.kind : "UNKNOWN",
        typeof error.message === "string" ? error.message : `HTTP ${status}`,
        typeof error.code === "number" ? error.code : undefined,
      );
    }
  }
  if (status === 401 || status === 403) {
    return new ApiError("UNAUTHENTICATED", "Authentication required");
  }
  return new ApiError("HTTP_ERROR", `Request failed with status ${status}`);
}

export function createHttpTransport(baseUrl = ""): Transport {
  let socket: WebSocket | null = null;
  let reconnectTimer: ReturnType<typeof setTimeout> | null = null;
  let reconnectDelay = 500;
  const eventHandlers = new Set<(event: DaemonEvent) => void>();
  const connectionHandlers = new Set<(status: ConnectionStatus) => void>();
  let disposed = false;

  function emitConnection(status: ConnectionStatus): void {
    for (const handler of connectionHandlers) {
      handler(status);
    }
  }

  function socketUrl(): string {
    if (baseUrl) {
      return `${baseUrl.replace(/^http/, "ws").replace(/\/$/, "")}/api/events`;
    }
    if (typeof window !== "undefined" && window.location) {
      const protocol = window.location.protocol === "https:" ? "wss" : "ws";
      return `${protocol}://${window.location.host}/api/events`;
    }
    return "ws://127.0.0.1/api/events";
  }

  function scheduleReconnect(): void {
    if (disposed || reconnectTimer) {
      return;
    }
    reconnectTimer = setTimeout(() => {
      reconnectTimer = null;
      connectSocket();
    }, reconnectDelay);
    reconnectDelay = Math.min(reconnectDelay * 2, 5000);
  }

  function connectSocket(): void {
    if (disposed || socket || typeof WebSocket === "undefined") {
      return;
    }
    try {
      const ws = new WebSocket(socketUrl());
      socket = ws;
      ws.onopen = () => {
        reconnectDelay = 500;
        emitConnection({ connected: true, endpoint: socketUrl(), error: null });
      };
      ws.onmessage = (message) => {
        try {
          const parsed: unknown = JSON.parse(String(message.data));
          if (parsed && typeof parsed === "object") {
            const value = parsed as { method?: unknown; params?: unknown };
            if (typeof value.method === "string") {
              const params =
                value.params && typeof value.params === "object"
                  ? (value.params as Record<string, unknown>)
                  : {};
              for (const handler of eventHandlers) {
                handler({ method: value.method, params });
              }
            }
          }
        } catch {
          // Ignore malformed event frames.
        }
      };
      ws.onclose = () => {
        if (socket === ws) {
          socket = null;
        }
        emitConnection({ connected: false, error: "event stream disconnected" });
        scheduleReconnect();
      };
      ws.onerror = () => {
        try {
          ws.close();
        } catch {
          // Ignore close errors.
        }
      };
    } catch (error) {
      emitConnection({
        connected: false,
        error: error instanceof Error ? error.message : "event stream failed",
      });
      scheduleReconnect();
    }
  }

  function ensureSocket(): void {
    if (!socket) {
      connectSocket();
    }
  }

  function closeSocket(): void {
    if (reconnectTimer) {
      clearTimeout(reconnectTimer);
      reconnectTimer = null;
    }
    reconnectDelay = 500;
    if (socket) {
      const ws = socket;
      socket = null;
      ws.onopen = null;
      ws.onmessage = null;
      ws.onclose = null;
      ws.onerror = null;
      try {
        ws.close();
      } catch {
        // Ignore close errors.
      }
    }
  }

  return {
    kind: "http",
    async call<T = unknown>(method: string, params?: unknown): Promise<T> {
      const spec = httpRequestFor(method, params);
      if (!spec) {
        throw new ApiError("METHOD_NOT_FOUND", `Unknown method: ${method}`, -32601);
      }
      const response = await fetch(`${baseUrl}${spec.path}`, {
        method: spec.method,
        credentials: "same-origin",
        headers: {
          "Content-Type": "application/json",
          "X-FileBox-Request": "1",
        },
        body: spec.body === undefined ? undefined : JSON.stringify(spec.body),
      });
      if (response.status === 204) {
        return undefined as T;
      }
      let body: unknown = null;
      const text = await response.text();
      if (text) {
        try {
          body = JSON.parse(text);
        } catch {
          throw new ApiError("INVALID_RESPONSE", "Server returned invalid JSON");
        }
      }
      if (!response.ok) {
        throw envelopeError(response.status, body);
      }
      if (body && typeof body === "object") {
        const envelope = body as Envelope;
        if (envelope.ok === false) {
          throw envelopeError(response.status, body);
        }
        if (envelope.ok === true) {
          return envelope.data as T;
        }
      }
      return body as T;
    },
    subscribe(handler: (event: DaemonEvent) => void): () => void {
      eventHandlers.add(handler);
      ensureSocket();
      return () => {
        eventHandlers.delete(handler);
      };
    },
    onConnection(handler: (status: ConnectionStatus) => void): () => void {
      connectionHandlers.add(handler);
      ensureSocket();
      return () => {
        connectionHandlers.delete(handler);
      };
    },
    disconnect(): void {
      closeSocket();
    },
  };
}
