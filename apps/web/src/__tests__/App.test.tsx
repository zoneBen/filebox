import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import App from "../App";
import { setTransport } from "../api/transport";
import type { VaultSummary } from "../api/types";
import { useConnectionStore, initialConnectionState } from "../stores/connection";
import { useConfigStore, initialConfigState } from "../stores/config";
import { useUiStore, initialUiState } from "../stores/ui";
import { useVaultsStore, initialVaultsState } from "../stores/vaults";
import { createFakeDaemon } from "../test/fakeTransport";

const lockedVault: VaultSummary = {
  id: "v1",
  name: "Personal",
  storage_path: "D:\\Vaults\\personal",
  created_at: "2026-12-22T08:00:00Z",
  locked: true,
  mounts: [],
};

beforeEach(() => {
  localStorage.clear();
  window.location.hash = "#/";
  useUiStore.setState({ ...initialUiState, language: "en-US", theme: "light", toasts: [] });
  useConnectionStore.setState({ ...initialConnectionState });
  useConfigStore.setState({ ...initialConfigState });
  useVaultsStore.setState({ ...initialVaultsState });
  document.documentElement.dataset.theme = "light";
});

describe("FileBox desktop UI flows", () => {
  it("creates a vault from onboarding and exports a protected recovery key", async () => {
    const { transport, state } = createFakeDaemon();
    setTransport(transport);
    const user = userEvent.setup();
    render(<App />);

    expect(
      await screen.findByRole("heading", { name: "Welcome to FileBox" }),
    ).toBeInTheDocument();

    await user.type(screen.getByLabelText("Name"), "Work");
    await user.type(screen.getByLabelText("Storage directory"), "D:\\Vaults\\work");
    await user.type(screen.getByLabelText("Password"), "supersecret");
    await user.type(screen.getByLabelText("Confirm password"), "supersecret");
    await user.click(screen.getByRole("button", { name: "Create" }));

    expect(await screen.findByText("Vault created")).toBeInTheDocument();
    expect(state.vaults).toHaveLength(1);
    expect(state.vaults[0].name).toBe("Work");

    await user.click(screen.getByRole("button", { name: "Export recovery key now" }));
    const dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("Recovery passphrase"), "recovery-pass-1");
    await user.type(
      within(dialog).getByLabelText("Confirm recovery passphrase"),
      "recovery-pass-1",
    );
    await user.type(within(dialog).getByLabelText("Output file"), "D:\\recovery.fbkey");
    await user.click(within(dialog).getByRole("button", { name: "Export recovery key" }));

    expect(await within(dialog).findByText("Recovery key exported")).toBeInTheDocument();
    const exportCall = state.calls.find((call) => call.method === "key.export");
    expect(exportCall?.params).toMatchObject({
      vault_id: "vault-1",
      out_path: "D:\\recovery.fbkey",
      protection: "passphrase",
      passphrase: "recovery-pass-1",
      confirm_insecure: false,
    });

    await user.click(within(dialog).getByRole("button", { name: "Close" }));
    await user.click(screen.getByRole("button", { name: "Later, go to vault" }));
    expect(await screen.findByRole("heading", { name: "Work" })).toBeInTheDocument();
  });

  it("unlocks, mounts, shows details, unmounts and locks a vault", async () => {
    const { transport, state } = createFakeDaemon([lockedVault]);
    setTransport(transport);
    const user = userEvent.setup();
    render(<App />);

    expect(await screen.findByText("Personal")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Unlock" }));
    let dialog = await screen.findByRole("dialog");
    await user.type(within(dialog).getByLabelText("Password"), "wrong-pass");
    await user.click(within(dialog).getByRole("button", { name: "Unlock" }));
    expect(await within(dialog).findByText(/Wrong password/)).toBeInTheDocument();

    await user.clear(within(dialog).getByLabelText("Password"));
    await user.type(within(dialog).getByLabelText("Password"), "secret");
    await user.click(within(dialog).getByRole("button", { name: "Unlock" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(state.vaults[0].locked).toBe(false);
    expect(await screen.findByText("Unlocked")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Mount" }));
    dialog = await screen.findByRole("dialog");
    const mountSelect = await within(dialog).findByRole("combobox", {
      name: "Mount point",
    });
    await user.selectOptions(mountSelect, "Z:");
    await user.click(within(dialog).getByRole("button", { name: "Mount" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).not.toBeInTheDocument());
    expect(state.vaults[0].mounts).toHaveLength(1);
    expect(state.vaults[0].mounts[0].mount_point).toBe("Z:");
    expect(await screen.findByText(/Mounted · Z:/)).toBeInTheDocument();

    await user.click(screen.getByRole("link", { name: "Details" }));
    expect(await screen.findByRole("heading", { name: "Personal" })).toBeInTheDocument();
    await user.click(screen.getByRole("tab", { name: "Mount" }));
    expect(await screen.findByText("Z:")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Unmount" }));
    expect(await screen.findByText("Nothing mounted yet")).toBeInTheDocument();
    expect(state.vaults[0].mounts).toHaveLength(0);

    await user.click(screen.getByRole("tab", { name: "Security" }));
    await user.click(screen.getByRole("button", { name: "Lock vault" }));
    await waitFor(() => expect(state.vaults[0].locked).toBe(true));
  });

  it("switches theme and language and saves daemon defaults in settings", async () => {
    const { transport, state } = createFakeDaemon();
    setTransport(transport);
    const user = userEvent.setup();
    render(<App />);

    await user.click(screen.getByRole("link", { name: "Settings" }));
    expect(await screen.findByRole("heading", { name: "Settings" })).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Dark" }));
    expect(document.documentElement.dataset.theme).toBe("dark");

    await user.selectOptions(screen.getByLabelText("Language"), "zh-CN");
    expect(await screen.findByRole("heading", { name: "设置" })).toBeInTheDocument();

    const logLevel = screen.getByLabelText("日志级别");
    await user.selectOptions(logLevel, "debug");
    const trustMachine = screen.getByLabelText("信任本机（开机自动解锁并挂载上次的盘符）");
    expect(trustMachine).not.toBeChecked();
    await user.click(trustMachine);
    await user.click(screen.getByRole("button", { name: "保存配置" }));
    expect(await screen.findByText("配置已保存")).toBeInTheDocument();
    expect(state.config.log_level).toBe("debug");
    expect(state.config.language).toBe("zh-CN");
    expect(state.config.trust_this_machine).toBe(true);
    const lastUpdate = state.calls.filter((call) => call.method === "config.update").pop();
    expect(lastUpdate?.params).toMatchObject({ trust_this_machine: true });
  });
});
