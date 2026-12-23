import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { setTransport, type Transport } from "../../api/transport";
import type { SyncStatusInfo, SyncTargetInfo, VaultSummary } from "../../api/types";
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

function createSyncFake(initialTargets: SyncTargetInfo[] = []) {
  let targets = initialTargets;
  const calls: Array<{ method: string; params: unknown }> = [];
  const transport: Transport = {
    kind: "tauri",
    async call<T = unknown>(method: string, params?: unknown): Promise<T> {
      calls.push({ method, params });
      const p = (params ?? {}) as Record<string, unknown>;
      switch (method) {
        case "sync.targets.list":
          return targets as T;
        case "sync.target.add": {
          const id = `sync-${targets.length + 1}`;
          const target: SyncTargetInfo = {
            id,
            vault_id: String(p.vault_id),
            name: String(p.name),
            backend: String(p.backend),
            root: String(p.root ?? ""),
            enabled: true,
            auto_sync: true,
            interval_secs: 300,
            conflict_policy: "keep_both",
            direction: "bidirectional",
            delete_remote_missing_local: false,
            delete_local_missing_remote: false,
            exclude: [],
            config: (p.config ?? {}) as Record<string, unknown>,
            has_secret: true,
            status: statusFor(id),
          };
          targets = [...targets, target];
          return target as T;
        }
        case "sync.target.update": {
          const id = String(p.target_id);
          const patch = (p.patch ?? {}) as Record<string, unknown>;
          targets = targets.map((target) =>
            target.id === id ? { ...target, ...patch, id } : target,
          );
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

beforeEach(() => {
  localStorage.clear();
  useUiStore.setState({ ...initialUiState, language: "en-US", theme: "light", toasts: [] });
  useSyncStore.setState({ ...initialSyncState });
});

describe("SyncTab", () => {
  it("adds a target, saves credentials and starts syncing", async () => {
    const { transport, calls } = createSyncFake();
    setTransport(transport);
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <SyncTab vault={vault} />
      </I18nProvider>,
    );
    expect(await screen.findByText("No sync target configured")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Add sync target" }));
    await user.type(screen.getByLabelText("Name"), "My NAS");
    await user.type(screen.getByLabelText("Remote URL"), "https://nas.example.com/dav");
    await user.type(screen.getByLabelText("Username"), "alice");
    await user.type(screen.getByLabelText("Password"), "secret-pass");
    await user.click(screen.getByRole("button", { name: "Save & sync" }));

    expect(await screen.findByText("My NAS")).toBeInTheDocument();
    const addCall = calls.find((call) => call.method === "sync.target.add");
    expect(addCall?.params).toMatchObject({
      vault_id: "vault-1",
      name: "My NAS",
      backend: "webdav",
      root: "/filebox/backup",
      config: { url: "https://nas.example.com/dav", username: "alice" },
      secrets: { password: "secret-pass" },
      options: {
        enabled: true,
        auto_sync: true,
        interval_secs: 300,
        conflict_policy: "keep_both",
        direction: "bidirectional",
        delete_remote_missing_local: false,
        delete_local_missing_remote: false,
      },
    });
    await waitFor(() =>
      expect(calls.some((call) => call.method === "sync.run")).toBe(true),
    );
  });

  it("configures an FTP upload-only target with remote deletion opt-in", async () => {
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
    await user.type(screen.getByLabelText("Name"), "FTP Backup");
    await user.selectOptions(screen.getByLabelText("Backend"), "ftp");
    await user.type(screen.getByLabelText("Server host"), "ftp.example.com");
    await user.type(screen.getByLabelText("Username"), "backup");
    await user.type(screen.getByLabelText("Password"), "ftp-pass");
    await user.selectOptions(screen.getByLabelText("Sync direction"), "upload");
    await user.click(
      screen.getByLabelText(
        "Also delete files on the remote when missing locally (off by default: keep remote files)",
      ),
    );
    await user.click(screen.getByRole("button", { name: "Save & sync" }));
    expect(await screen.findByText("FTP Backup")).toBeInTheDocument();
    const addCall = calls.find((call) => call.method === "sync.target.add");
    expect(addCall?.params).toMatchObject({
      name: "FTP Backup",
      backend: "ftp",
      config: { host: "ftp.example.com", port: 21, username: "backup" },
      secrets: { password: "ftp-pass" },
      options: {
        direction: "upload",
        delete_remote_missing_local: true,
        delete_local_missing_remote: false,
      },
    });
  });

  it("allows plain HTTP WebDAV URLs by enabling allow_insecure_http", async () => {
    const { transport, calls } = createSyncFake();
    setTransport(transport);
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <SyncTab vault={vault} />
      </I18nProvider>,
    );
    expect(await screen.findByText("No sync target configured")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Add sync target" }));
    await user.type(screen.getByLabelText("Name"), "NAS HTTP");
    await user.type(screen.getByLabelText("Remote URL"), "http://nas.example.com:300/dav");
    expect(
      screen.getByLabelText("Allow plain HTTP connection (insecure; trusted networks only)"),
    ).toBeChecked();
    await user.type(screen.getByLabelText("Username"), "alice");
    await user.type(screen.getByLabelText("Password"), "secret-pass");
    await user.click(screen.getByRole("button", { name: "Save & sync" }));

    expect(await screen.findByText("NAS HTTP")).toBeInTheDocument();
    const addCall = calls.find((call) => call.method === "sync.target.add");
    expect(addCall?.params).toMatchObject({
      backend: "webdav",
      config: {
        url: "http://nas.example.com:300/dav",
        username: "alice",
        allow_insecure_http: true,
      },
    });
  });

  it("asks for the insecure HTTP option when it is unchecked", async () => {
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
    await user.type(screen.getByLabelText("Name"), "NAS HTTP");
    await user.type(screen.getByLabelText("Remote URL"), "http://nas.example.com:300/dav");
    await user.click(
      screen.getByLabelText("Allow plain HTTP connection (insecure; trusted networks only)"),
    );
    await user.type(screen.getByLabelText("Username"), "alice");
    await user.type(screen.getByLabelText("Password"), "secret-pass");
    await user.click(screen.getByRole("button", { name: "Save & sync" }));

    expect(
      await screen.findByText(
        'Plain http:// for non-loopback hosts requires "Allow plain HTTP connection"',
      ),
    ).toBeInTheDocument();
    expect(calls.some((call) => call.method === "sync.target.add")).toBe(false);
  });

  it("tests connection, runs, pauses and shows conflicts for an existing target", async () => {
    const target: SyncTargetInfo = {
      id: "sync-1",
      vault_id: "vault-1",
      name: "Existing NAS",
      backend: "webdav",
      root: "/filebox/backup",
      enabled: true,
      auto_sync: true,
      interval_secs: 300,
      conflict_policy: "keep_both",
      direction: "bidirectional",
      delete_remote_missing_local: false,
      delete_local_missing_remote: false,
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
          scanned_local: 3,
          scanned_remote: 4,
          started_at: "2026-12-22T10:00:00Z",
          finished_at: "2026-12-22T10:00:02Z",
        },
        last_sync_at: "2026-12-22T10:00:02Z",
      }),
    };
    const { transport, calls } = createSyncFake([target]);
    setTransport(transport);
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <SyncTab vault={vault} />
      </I18nProvider>,
    );
    expect(await screen.findByText("Existing NAS")).toBeInTheDocument();
    expect(screen.getAllByText(/Uploaded: 2/).length).toBeGreaterThan(0);

    await user.click(screen.getByRole("button", { name: "Test connection" }));
    await waitFor(() =>
      expect(useUiStore.getState().toasts.some((toast) => toast.title === "Connection OK")).toBe(true),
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
