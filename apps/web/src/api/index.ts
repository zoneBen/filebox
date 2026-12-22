import { createHttpTransport } from "./http";
import { createTauriTransport, isTauriRuntime } from "./ipc";
import {
  getTransport,
  registerDefaultTransportFactory,
  type Transport,
} from "./transport";

export * from "./transport";
export * from "./types";
export { createHttpTransport, httpRequestFor } from "./http";
export { createTauriTransport, isTauriRuntime, normalizeTauriError } from "./ipc";
export * from "./native";

export function initDefaultTransport(): Transport {
  registerDefaultTransportFactory(() =>
    isTauriRuntime() ? createTauriTransport() : createHttpTransport(),
  );
  return getTransport();
}
