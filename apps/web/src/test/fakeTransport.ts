import { ApiError, type DaemonEvent, type Transport } from "../api/transport";
import type {
  AppInfoResult,
  ConfigGetResult,
  MountInfo,
  VaultSummary,
} from "../api/types";

export interface FakeDaemonState {
  vaults: VaultSummary[];
  config: ConfigGetResult;
  appInfo: AppInfoResult;
  calls: Array<{ method: string; params: unknown }>;
  password: string;
  events: Array<(event: DaemonEvent) => void>;
}

export function createFakeDaemon(initialVaults: VaultSummary[] = []) {
  const state: FakeDaemonState = {
    vaults: initialVaults.map((vault) => ({ ...vault, mounts: [...vault.mounts] })),
    config: {
      version: 1,
      language: "zh-CN",
      log_level: "info",
      attr_ttl_ms: 1000,
      mount_default_uid: 1000,
      mount_default_gid: 1000,
      web_enabled: true,
      web_bind: "127.0.0.1",
      web_port: 24119,
      trust_this_machine: false,
    },
    appInfo: {
      version: "0.1.0",
      os: "windows",
      home: "C:\\FileBox",
      config_dir: "C:\\FileBox\\config",
      logs_dir: "C:\\FileBox\\logs",
      run_dir: "C:\\FileBox\\run",
      data_dir: "C:\\FileBox\\data",
      socket: "\\\\.\\pipe\\filebox-test",
    },
    calls: [],
    password: "secret",
    events: [],
  };

  const getVault = (id: string): VaultSummary => {
    const vault = state.vaults.find((item) => item.id === id);
    if (!vault) {
      throw new ApiError("NOT_FOUND", "vault not found");
    }
    return vault;
  };

  let mountCounter = 0;

  const transport: Transport = {
    kind: "tauri",
    async call<T = unknown>(method: string, params?: unknown): Promise<T> {
      state.calls.push({ method, params });
      const p = (params ?? {}) as Record<string, unknown>;
      switch (method) {
        case "system.ping":
          return { version: "0.1.0", pid: 4242, uptime_secs: 12 } as T;
        case "system.app_info":
          return state.appInfo as T;
        case "config.get":
          return { ...state.config } as T;
        case "config.update":
          state.config = { ...state.config, ...(p as Partial<ConfigGetResult>) };
          return { ...state.config } as T;
        case "vault.list":
          return state.vaults.map((vault) => ({
            ...vault,
            mounts: vault.mounts.map((mount) => ({ ...mount })),
          })) as T;
        case "mount.list":
          return state.vaults.flatMap((vault) => vault.mounts) as T;
        case "mount.candidates": {
          const vault = getVault(String(p.vault_id ?? ""));
          const saved = vault.last_mount_point ?? null;
          const candidates = [saved, "Z:", "Y:", "X:", "W:"].filter(
            (item, index, list): item is string =>
              Boolean(item) && list.indexOf(item) === index,
          );
          return {
            vault_id: vault.id,
            platform: "windows",
            saved_mount_point: saved,
            candidates,
          } as T;
        }
        case "vault.create": {
          if (state.vaults.some((vault) => vault.storage_path === p.storage_path)) {
            throw new ApiError("ALREADY_EXISTS", "already exists");
          }
          const summary: VaultSummary = {
            id: `vault-${state.vaults.length + 1}`,
            name: String(p.name ?? ""),
            storage_path: String(p.storage_path ?? ""),
            created_at: "2026-12-22T08:00:00Z",
            locked: false,
            mounts: [],
          };
          state.vaults.push(summary);
          return summary as T;
        }
        case "vault.register": {
          const summary: VaultSummary = {
            id: `registered-${state.vaults.length + 1}`,
            name: String(p.name ?? "Vault"),
            storage_path: String(p.storage_path ?? ""),
            created_at: "2026-12-22T08:00:00Z",
            locked: true,
            mounts: [],
          };
          state.vaults.push(summary);
          return summary as T;
        }
        case "vault.import": {
          const summary: VaultSummary = {
            id: `imported-${state.vaults.length + 1}`,
            name: String(p.name ?? "Imported"),
            storage_path: String(p.storage_path ?? ""),
            created_at: "2026-12-22T08:00:00Z",
            locked: false,
            mounts: [],
          };
          state.vaults.push(summary);
          return summary as T;
        }
        case "vault.unlock": {
          const vault = getVault(String(p.vault_id ?? ""));
          if (p.password !== state.password) {
            throw new ApiError("INVALID_PASSWORD", "invalid password");
          }
          vault.locked = false;
          return { mountable: true } as T;
        }
        case "vault.lock": {
          const vault = getVault(String(p.vault_id ?? ""));
          if (vault.mounts.length > 0) {
            throw new ApiError("VAULT_MOUNTED", "mounted");
          }
          vault.locked = true;
          return {} as T;
        }
        case "vault.remove": {
          const id = String(p.vault_id ?? "");
          state.vaults = state.vaults.filter((vault) => vault.id !== id);
          return {} as T;
        }
        case "vault.usage": {
          const vault = getVault(String(p.vault_id ?? ""));
          return {
            vault_id: vault.id,
            storage_path: vault.storage_path,
            total_bytes: 4096,
            file_count: 2,
          } as T;
        }
        case "mount.mount": {
          const vault = getVault(String(p.vault_id ?? ""));
          if (vault.locked) {
            throw new ApiError("VAULT_LOCKED", "locked");
          }
          mountCounter += 1;
          const info: MountInfo = {
            mount_id: `mount-${mountCounter}`,
            vault_id: vault.id,
            mount_point: String(p.mount_point ?? ""),
            read_only: Boolean(p.read_only),
            status: "mounted",
            started_at: "2026-12-22T08:00:00Z",
          };
          vault.mounts.push(info);
          vault.last_mount_point = info.mount_point;
          return info as T;
        }
        case "mount.unmount": {
          const id = String(p.mount_id ?? "");
          for (const vault of state.vaults) {
            vault.mounts = vault.mounts.filter((mount) => mount.mount_id !== id);
          }
          return {} as T;
        }
        case "key.export":
          return {
            path: String(p.out_path ?? ""),
            checksum: "checksum-abc",
          } as T;
        case "key.change_password": {
          const vault = getVault(String(p.vault_id ?? ""));
          void vault;
          if (p.old_password !== state.password) {
            throw new ApiError("INVALID_PASSWORD", "invalid password");
          }
          state.password = String(p.new_password ?? "");
          return {} as T;
        }
        case "events.subscribe":
          return {} as T;
        default:
          throw new ApiError("METHOD_NOT_FOUND", `unknown method: ${method}`);
      }
    },
    subscribe(handler) {
      state.events.push(handler);
      return () => {
        const index = state.events.indexOf(handler);
        if (index >= 0) state.events.splice(index, 1);
      };
    },
    onConnection(handler) {
      handler({ connected: true, error: null });
      return () => undefined;
    },
  };

  return { transport, state };
}
