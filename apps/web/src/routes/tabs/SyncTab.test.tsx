import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { ApiError, setTransport, type Transport } from "../../api/transport";
import type {
  SyncAccountInfo,
  SyncStatusInfo,
  SyncTargetInfo,
  VaultSummary,
} from "../../api/types";
import { I18nProvider } from "../../i18n";
import { useSyncStore, initialSyncState } from "../../stores/sync";
import { useUiStore, initialUiState } from "../../stores/ui";
import { SyncTab } from "./SyncTab";

const vault: VaultSummary = {
  id: "vault-1",
  name: "Work",
  storage_path: "/vaults/work",
  created_at: "2026-12-22T08:00:00Z",
  locked: false,
  mounts: [],
};

function statusFor(id: string, overrides: Partial<SyncStatusInfo> = {}): SyncStatusInfo {
  return {
    target_id: id,
    vault_id: "vault-1",
    state: "idle",
    phase: null,
    progress: null,
    result: null,
    error: null,
    last_sync_at: null,
    next_planned_at: null,
    paused: false,
    running: false,
    ...overrides,
  };
}

function createSyncFake(
  initialAccounts: SyncAccountInfo[] = [],
  initialTargets: SyncTargetInfo[] = [],
) {
  let accounts = initialAccounts;
  let targets = initialTargets;
  const calls: Array<{ method: string; params: unknown }> = [];
  const accountsWithCounts = () =>
    accounts.map((account) => ({
      ...account,
      target_count: targets.filter((target) => target.account_id === account.id).length,
    }));
  const transport: Transport = {
    kind: "tauri",
    async call<T = unknown>(method: string, params?: unknown): Promise<T> {
      calls.push({ method, params });
      const p = (params ?? {}) as Record<string, unknown>;
      switch (method) {
        case "sync.accounts.list":
          return accountsWithCounts() as T;
        case "sync.account.add": {
          const src = (p.config ?? {}) as Record<string, unknown>;
          const account: SyncAccountInfo = {
            id: `account-${accounts.length + 1}`,
            name: String(p.name),
            backend: String(p.backend),
            config: src,
            has_secret: true,
            target_count: 0,
          };
          accounts = [...accounts, account];
          return account as T;
        }
        case "sync.account.update": {
          const id = String(p.account_id);
          const patch = (p.patch ?? {}) as Record<string, unknown>;
          accounts = accounts.map((account) =>
            account.id === id
              ? {
                  ...account,
                  ...(patch.name ? { name: String(patch.name) } : {}),
                  ...(patch.backend ? { backend: String(patch.backend) } : {}),
                  ...(patch.config
                    ? { config: patch.config as Record<string, unknown> }
                    : {}),
                }
              : account,
          );
          return accountsWithCounts().find((account) => account.id === id) as T;
        }
        case "sync.account.remove": {
          const id = String(p.account_id);
          if (targets.some((target) => target.account_id === id)) {
            throw new ApiError("SYNC_ACCOUNT_IN_USE", "account in use");
          }
          accounts = accounts.filter((account) => account.id !== id);
          return {} as T;
        }
        case "sync.account.test":
          return { ok: true, latency_ms: 5 } as T;
        case "sync.targets.list":
          return targets as T;
        case "sync.target.add": {
          const id = `sync-${targets.length + 1}`;
          const account =
            accounts.find((item) => item.id === String(p.account_id)) ?? accounts[0];
          const options = (p.options ?? {}) as Record<string, unknown>;
          const target: SyncTargetInfo = {
            id,
            vault_id: String(p.vault_id),
            name: String(p.name),
            account_id: String(p.account_id ?? account?.id ?? ""),
            account_name: account?.name ?? "",
            backend: account?.backend ?? String(p.backend ?? "webdav"),
            root: String(p.root ?? ""),
            enabled: Boolean(options.enabled ?? true),
            auto_sync: Boolean(options.auto_sync ?? true),
            interval_secs: Number(options.interval_secs ?? 300),
            conflict_policy: "keep_both",
            direction: (options.direction as SyncTargetInfo["direction"]) ?? "bidirectional",
            delete_remote_missing_local: Boolean(options.delete_remote_missing_local),
            delete_local_missing_remote: Boolean(options.delete_local_missing_remote),
            daily_upload_limit_bytes: Number(options.daily_upload_limit_bytes ?? 0),
            exclude: (options.exclude as string[] | undefined) ?? [],
            config: account?.config ?? {},
            has_secret: true,
            status: statusFor(id),
          };
          targets = [...targets, target];
          return target as T;
        }
        case "sync.target.update": {
          const id = String(p.target_id);
          const patch = (p.patch ?? {}) as Record<string, unknown>;
          targets = targets.map((target) => {
            if (target.id !== id) return target;
            const account =
              accounts.find((item) => item.id === String(patch.account_id ?? target.account_id)) ??
              accounts.find((item) => item.id === target.account_id);
            return {
              ...target,
              ...patch,
              id,
              account_name: account?.name ?? target.account_name,
              backend: account?.backend ?? target.backend,
              config: account?.config ?? target.config,
            } as SyncTargetInfo;
          });
          return targets.find((target) => target.id === id) as T;
        }
        case "sync.target.remove":
          targets = targets.filter((target) => target.id !== String(p.target_id));
          return {} as T;
        case "sync.target.test":
          return { ok: true, latency_ms: 12 } as T;
        case "sync.run": {
          const id = String(p.target_id);
          targets = targets.map((target) =>
            target.id === id
              ? {
                  ...target,
                  status: { ...target.status, state: "running", running: true, phase: "executing" },
                }
              : target,
          );
          return { started: true } as T;
        }
        case "sync.pause": {
          const id = String(p.target_id);
          targets = targets.map((target) =>
            target.id === id
              ? { ...target, status: { ...target.status, paused: true } }
              : target,
          );
          return {} as T;
        }
        case "sync.resume": {
          const id = String(p.target_id);
          targets = targets.map((target) =>
            target.id === id
              ? { ...target, status: { ...target.status, paused: false } }
              : target,
          );
          return {} as T;
        }
        case "sync.conflicts.list":
          return [
            {
              id: 1,
              rel_path: "docs/report.txt",
              conflict_path: "docs/report.conflict-nas-20261222-101112.txt",
              detected_at: "2026-12-22T10:11:12Z",
              resolved_at: null,
              local_kept: true,
            },
          ] as T;
        default:
          throw new Error(`unexpected method ${method}`);
      }
    },
    subscribe: () => () => undefined,
  };
  return { transport, calls };
}

const webdavAccount: SyncAccountInfo = {
  id: "account-1",
  name: "Home NAS",
  backend: "webdav",
  config: { url: "https://nas.example.com/dav", username: "alice" },
  has_secret: true,
  target_count: 0,
};

beforeEach(() => {
  localStorage.clear();
  useUiStore.setState({ ...initialUiState, language: "en-US", theme: "light", toasts: [] });
  useSyncStore.setState({ ...initialSyncState });
});

describe("SyncTab", () => {
  it("adds a shared account and a target with a daily upload limit", async () => {
    const { transport, calls } = createSyncFake();
    setTransport(transport);
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <SyncTab vault={vault} />
      </I18nProvider>,
    );
    expect(await screen.findByText("No sync target configured")).toBeInTheDocument();

    // Create the reusable account from the accounts panel.
    await user.click(screen.getByRole("button", { name: "Add sync account" }));
    await user.type(screen.getByLabelText("Account name"), "My NAS");
    await user.type(screen.getByLabelText("Remote URL"), "https://nas.example.com/dav");
    await user.type(screen.getByLabelText("Username"), "alice");
    await user.type(screen.getByLabelText("Password"), "secret-pass");
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByText("My NAS")).toBeInTheDocument();
    const accountCall = calls.find((call) => call.method === "sync.account.add");
    expect(accountCall?.params).toMatchObject({
      name: "My NAS",
      backend: "webdav",
      config: { url: "https://nas.example.com/dav", username: "alice" },
      secrets: { password: "secret-pass" },
    });

    await user.click(screen.getByRole("button", { name: "Add sync target" }));
    await user.type(screen.getByLabelText("Name"), "Work backup");
    await user.selectOptions(screen.getByLabelText("Sync account"), "account-1");
    await user.clear(screen.getByLabelText("Daily upload limit"));
    await user.type(screen.getByLabelText("Daily upload limit"), "2");
    await user.selectOptions(screen.getByLabelText("Unit"), "GB");
    await user.click(screen.getByRole("button", { name: "Save & sync" }));

    expect(await screen.findByText("Work backup")).toBeInTheDocument();
    const addCall = calls.find((call) => call.method === "sync.target.add");
    expect(addCall?.params).toMatchObject({
      vault_id: "vault-1",
      name: "Work backup",
      account_id: "account-1",
      root: "/filebox/backup",
      options: {
        enabled: true,
        auto_sync: true,
        interval_secs: 300,
        conflict_policy: "keep_both",
        direction: "bidirectional",
        delete_remote_missing_local: false,
        delete_local_missing_remote: false,
        daily_upload_limit_bytes: 2 * 1024 * 1024 * 1024,
      },
    });
    expect(addCall?.params).not.toHaveProperty("secrets");
    await waitFor(() =>
      expect(calls.some((call) => call.method === "sync.run")).toBe(true),
    );
  });

  it("creates a new account inline while adding the first target", async () => {
    const { transport, calls } = createSyncFake();
    setTransport(transport);
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <SyncTab vault={vault} />
      </I18nProvider>,
    );
    await screen.findByText("No sync target configured");
    await user.click(screen.getByRole("button", { name: "Add sync target" }));
    await user.type(screen.getByLabelText("Name"), "Inline target");
    await user.type(screen.getByLabelText("Account name"), "Inline NAS");
    await user.type(screen.getByLabelText("Remote URL"), "http://nas.example.com:300/dav");
    expect(
      screen.getByLabelText("Allow plain HTTP connection (insecure; trusted networks only)"),
    ).toBeChecked();
    await user.type(screen.getByLabelText("Username"), "alice");
    await user.type(screen.getByLabelText("Password"), "secret-pass");
    await user.click(screen.getByRole("button", { name: "Save & sync" }));

    expect(await screen.findByText("Inline target")).toBeInTheDocument();
    const accountIndex = calls.findIndex((call) => call.method === "sync.account.add");
    const targetIndex = calls.findIndex((call) => call.method === "sync.target.add");
    expect(accountIndex).toBeGreaterThanOrEqual(0);
    expect(targetIndex).toBeGreaterThan(accountIndex);
    expect(calls[accountIndex].params).toMatchObject({
      name: "Inline NAS",
      backend: "webdav",
      config: {
        url: "http://nas.example.com:300/dav",
        username: "alice",
        allow_insecure_http: true,
      },
    });
    expect(calls[targetIndex].params).toMatchObject({
      name: "Inline target",
      account_id: "account-1",
      options: { daily_upload_limit_bytes: 0 },
    });
  });

  it("configures an FTP target that shares an existing account with direction options", async () => {
    const ftpAccount: SyncAccountInfo = {
      id: "account-ftp",
      name: "FTP Backup",
      backend: "ftp",
      config: { host: "ftp.example.com", port: 21, username: "backup" },
      has_secret: true,
      target_count: 0,
    };
    const { transport, calls } = createSyncFake([ftpAccount]);
    setTransport(transport);
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <SyncTab vault={vault} />
      </I18nProvider>,
    );
    await screen.findByText("No sync target configured");
    await user.click(screen.getByRole("button", { name: "Add sync target" }));
    expect(screen.getByLabelText("Sync account")).toHaveValue("account-ftp");
    await user.type(screen.getByLabelText("Name"), "FTP target");
    await user.selectOptions(screen.getByLabelText("Sync direction"), "upload");
    await user.click(
      screen.getByLabelText(
        "Also delete files on the remote when missing locally (off by default: keep remote files)",
      ),
    );
    await user.click(screen.getByRole("button", { name: "Save & sync" }));
    expect(await screen.findByText("FTP target")).toBeInTheDocument();
    const addCall = calls.find((call) => call.method === "sync.target.add");
    expect(addCall?.params).toMatchObject({
      name: "FTP target",
      account_id: "account-ftp",
      options: {
        direction: "upload",
        delete_remote_missing_local: true,
        delete_local_missing_remote: false,
      },
    });
  });

  it("shows deferred uploads and quota usage from the last sync summary", async () => {
    const target: SyncTargetInfo = {
      id: "sync-1",
      vault_id: "vault-1",
      name: "Quota target",
      account_id: "account-1",
      account_name: "Home NAS",
      backend: "webdav",
      root: "/filebox/backup",
      enabled: true,
      auto_sync: true,
      interval_secs: 300,
      conflict_policy: "keep_both",
      direction: "bidirectional",
      delete_remote_missing_local: false,
      delete_local_missing_remote: false,
      daily_upload_limit_bytes: 2 * 1024 * 1024 * 1024,
      exclude: [],
      config: { url: "https://nas.example.com/dav", username: "alice" },
      has_secret: true,
      status: statusFor("sync-1", {
        result: {
          uploaded: 2,
          downloaded: 1,
          deleted: 0,
          conflicts: 0,
          errors: 0,
          deferred: 3,
          uploaded_bytes: 4096,
          quota_used_bytes: 2 * 1024 * 1024 * 1024,
          scanned_local: 3,
          scanned_remote: 4,
          started_at: "2026-12-22T10:00:00Z",
          finished_at: "2026-12-22T10:00:02Z",
        },
        last_sync_at: "2026-12-22T10:00:02Z",
      }),
    };
    const { transport } = createSyncFake([webdavAccount], [target]);
    setTransport(transport);
    render(
      <I18nProvider>
        <SyncTab vault={vault} />
      </I18nProvider>,
    );
    expect(await screen.findByText("Quota target")).toBeInTheDocument();
    expect(screen.getByText(/Deferred: 3/)).toBeInTheDocument();
    expect(
      screen.getByText("Uploaded today: 2 GB / 2 GB"),
    ).toBeInTheDocument();
    expect(
      screen.getByText(
        "Daily upload quota reached. 3 upload(s) deferred and will resume after the quota resets.",
      ),
    ).toBeInTheDocument();
  });

  it("tests connection, runs, pauses and shows conflicts for an existing target", async () => {
    const target: SyncTargetInfo = {
      id: "sync-1",
      vault_id: "vault-1",
      name: "Existing NAS",
      account_id: "account-1",
      account_name: "Home NAS",
      backend: "webdav",
      root: "/filebox/backup",
      enabled: true,
      auto_sync: true,
      interval_secs: 300,
      conflict_policy: "keep_both",
      direction: "bidirectional",
      delete_remote_missing_local: false,
      delete_local_missing_remote: false,
      daily_upload_limit_bytes: 0,
      exclude: [],
      config: { url: "https://nas.example.com/dav", username: "alice" },
      has_secret: true,
      status: statusFor("sync-1", {
        result: {
          uploaded: 2,
          downloaded: 1,
          deleted: 0,
          conflicts: 1,
          errors: 0,
          deferred: 0,
          uploaded_bytes: 100,
          quota_used_bytes: 100,
          scanned_local: 3,
          scanned_remote: 4,
          started_at: "2026-12-22T10:00:00Z",
          finished_at: "2026-12-22T10:00:02Z",
        },
        last_sync_at: "2026-12-22T10:00:02Z",
      }),
    };
    const { transport, calls } = createSyncFake([webdavAccount], [target]);
    setTransport(transport);
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <SyncTab vault={vault} />
      </I18nProvider>,
    );
    expect(await screen.findByText("Existing NAS")).toBeInTheDocument();
    expect(screen.getAllByText(/Uploaded: 2/).length).toBeGreaterThan(0);

    const testButtons = screen.getAllByRole("button", { name: "Test connection" });
    await user.click(testButtons[testButtons.length - 1]);
    await waitFor(() =>
      expect(calls.some((call) => call.method === "sync.target.test")).toBe(true),
    );

    await user.click(screen.getByRole("button", { name: "Pause" }));
    await waitFor(() =>
      expect(calls.some((call) => call.method === "sync.pause")).toBe(true),
    );

    await user.click(screen.getByRole("button", { name: "Sync now" }));
    await waitFor(() =>
      expect(calls.some((call) => call.method === "sync.run")).toBe(true),
    );

    await user.click(screen.getByRole("button", { name: "Show conflicts" }));
    expect(await screen.findByText("docs/report.txt")).toBeInTheDocument();
    expect(
      screen.getByText(/docs\/report\.conflict-nas-20261222-101112\.txt/),
    ).toBeInTheDocument();
    expect(calls.some((call) => call.method === "sync.conflicts.list")).toBe(true);
  });
});
