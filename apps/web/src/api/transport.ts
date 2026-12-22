import type { ConnectionStatus } from "./types";

export interface DaemonEvent {
  method: string;
  params: Record<string, unknown>;
}

export interface Transport {
  readonly kind: "tauri" | "http";
  call<T = unknown>(method: string, params?: unknown): Promise<T>;
  subscribe(handler: (event: DaemonEvent) => void): () => void;
  onConnection?(handler: (status: ConnectionStatus) => void): () => void;
  /** Close any background connection (used on logout/session loss). */
  disconnect?(): void;
}

export class ApiError extends Error {
  readonly kind: string;
  readonly code?: number;

  constructor(kind: string, message: string, code?: number) {
    super(message);
    this.name = "ApiError";
    this.kind = kind;
    this.code = code;
  }
}

export function toApiError(error: unknown): ApiError {
  if (error instanceof ApiError) {
    return error;
  }
  if (typeof error === "string") {
    return new ApiError("UNKNOWN", error);
  }
  if (error && typeof error === "object") {
    const value = error as Record<string, unknown>;
    const kind = typeof value.kind === "string" ? value.kind : "UNKNOWN";
    const message =
      typeof value.message === "string"
        ? value.message
        : error instanceof Error
          ? error.message
          : "Unexpected error";
    const code = typeof value.code === "number" ? value.code : undefined;
    return new ApiError(kind, message, code);
  }
  return new ApiError("UNKNOWN", "Unexpected error");
}

let activeTransport: Transport | null = null;
let defaultTransportFactory: (() => Transport) | null = null;

export function registerDefaultTransportFactory(factory: () => Transport): void {
  defaultTransportFactory = factory;
}

export function getTransport(): Transport {
  if (!activeTransport) {
    if (!defaultTransportFactory) {
      throw new Error("No transport configured");
    }
    activeTransport = defaultTransportFactory();
  }
  return activeTransport;
}

export function setTransport(transport: Transport | null): void {
  activeTransport = transport;
}

/** True when the active transport is the browser HTTP API (filebox-web). */
export function isWebHost(): boolean {
  try {
    return getTransport().kind === "http";
  } catch {
    return false;
  }
}
