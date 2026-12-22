import { beforeEach, describe, expect, it, vi } from "vitest";

import { ApiError, setTransport, type Transport } from "../api/transport";
import { useConnectionStore, initialConnectionState } from "./connection";
import { useUiStore, initialUiState } from "./ui";
import { useVaultsStore, initialVaultsState } from "./vaults";
import { createFakeDaemon } from "../test/fakeTransport";

beforeEach(() => {
  useVaultsStore.setState({ ...initialVaultsState });
  useConnectionStore.setState({ ...initialConnectionState });
  useUiStore.setState({ ...initialUiState, toasts: [] });
  localStorage.clear();
});

describe("vaults store", () => {
  it("refreshes vaults and mounts", async () => {
    const { transport, state } = createFakeDaemon();
    state.vaults.push({
      id: "v1",
      name: "Work",
      storage_path: "D:\\Vaults\\work",
      created_at: "2026-12-22T08:00:00Z",
      locked: true,
      mounts: [],
    });
    setTransport(transport);

    await useVaultsStore.getState().refresh();
    const store = useVaultsStore.getState();
    expect(store.initialized).toBe(true);
    expect(store.error).toBeNull();
    expect(store.vaults).toHaveLength(1);
    expect(store.vaults[0].name).toBe("Work");
    expect(state.calls.map((c) => c.method)).toEqual(["vault.list", "mount.list"]);
  });

  it("creates, unlocks, mounts, unmounts, locks and removes a vault", async () => {
    const { transport, state } = createFakeDaemon();
    setTransport(transport);
    const store = () => useVaultsStore.getState();

    const created = await store().createVault({
      name: "Personal",
      storage_path: "D:\\Vaults\\personal",
      password: "pw",
    });
    expect(created.id).toBe("vault-1");
    expect(store().vaults).toHaveLength(1);

    await store().lockVault(created.id);
    expect(store().vaults[0].locked).toBe(true);

    await expect(store().unlockVault(created.id, "wrong")).rejects.toMatchObject({
      kind: "INVALID_PASSWORD",
    });
    await store().unlockVault(created.id, "secret");
    expect(store().vaults[0].locked).toBe(false);

    const mount = await store().mountVault({
      vaultId: created.id,
      mountPoint: "Z:",
      readOnly: true,
      allowOther: false,
    });
    expect(mount.mount_point).toBe("Z:");
    expect(store().vaults[0].mounts).toHaveLength(1);

    await expect(store().lockVault(created.id)).rejects.toMatchObject({ kind: "VAULT_MOUNTED" });
    await store().unmountVault(mount.mount_id);
    expect(store().vaults[0].mounts).toHaveLength(0);
    state.calls.length = 0;

    await store().lockVault(created.id);
    await store().removeVault(created.id);
    expect(store().vaults).toHaveLength(0);
    expect(state.calls.some((c) => c.method === "vault.remove")).toBe(true);
  });

  it("marks the connection disconnected on transport failures", async () => {
    const failing: Transport = {
      kind: "tauri",
      call: vi.fn().mockRejectedValue(new ApiError("DAEMON_UNAVAILABLE", "daemon down")),
      subscribe: () => () => undefined,
    };
    setTransport(failing);
    await useVaultsStore.getState().refresh();
    expect(useVaultsStore.getState().error?.kind).toBe("DAEMON_UNAVAILABLE");
    expect(useConnectionStore.getState().status).toBe("disconnected");
    expect(useConnectionStore.getState().error).toContain("daemon down");
  });
});
