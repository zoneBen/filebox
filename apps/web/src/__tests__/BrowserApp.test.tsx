import { beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import App from "../App";
import { ApiError, setTransport, type Transport } from "../api/transport";
import { useAuthStore, initialAuthState } from "../stores/auth";
import { useConnectionStore, initialConnectionState } from "../stores/connection";
import { useConfigStore, initialConfigState } from "../stores/config";
import { useUiStore, initialUiState } from "../stores/ui";
import { useVaultsStore, initialVaultsState } from "../stores/vaults";
import { createFakeDaemon } from "../test/fakeTransport";

function createBrowserDaemon(token = "web-token") {
  const daemon = createFakeDaemon();
  let authenticated = false;
  const disconnect = vi.fn();
  const transport: Transport = {
    kind: "http",
    async call<T = unknown>(method: string, params?: unknown): Promise<T> {
      if (method === "auth.login") {
        const candidate = (params as { token?: string } | undefined)?.token;
        if (candidate !== token) {
          throw new ApiError("UNAUTHENTICATED", "invalid web token");
        }
        authenticated = true;
        return { expires_in_secs: 43200 } as T;
      }
      if (method === "auth.logout") {
        authenticated = false;
        return {} as T;
      }
      if (!authenticated) {
        throw new ApiError("UNAUTHENTICATED", "authentication required");
      }
      return daemon.transport.call<T>(method, params);
    },
    subscribe: (handler) => daemon.transport.subscribe(handler),
    onConnection: (handler) => daemon.transport.onConnection?.(handler) ?? (() => undefined),
    disconnect,
  };
  return { transport, state: daemon.state, disconnect };
}

beforeEach(() => {
  localStorage.clear();
  window.history.replaceState({}, "", "/#/");
  useUiStore.setState({ ...initialUiState, language: "en-US", theme: "light", toasts: [] });
  useAuthStore.setState({ ...initialAuthState });
  useConnectionStore.setState({ ...initialConnectionState });
  useConfigStore.setState({ ...initialConfigState });
  useVaultsStore.setState({ ...initialVaultsState });
  document.documentElement.dataset.theme = "light";
});

describe("FileBox browser Web UI", () => {
  it("logs in with the web token, shows the app and signs out", async () => {
    const { transport, disconnect } = createBrowserDaemon();
    setTransport(transport);
    const user = userEvent.setup();
    render(<App />);

    expect(
      await screen.findByRole("heading", { name: "Sign in to the local Web UI" }),
    ).toBeInTheDocument();

    await user.type(screen.getByLabelText("Web token"), "wrong-token");
    await user.click(screen.getByRole("button", { name: "Sign in" }));
    expect(
      await screen.findByText("Your session is missing, expired, or the web token is incorrect."),
    ).toBeInTheDocument();

    await user.clear(screen.getByLabelText("Web token"));
    await user.type(screen.getByLabelText("Web token"), "web-token");
    await user.click(screen.getByRole("button", { name: "Sign in" }));

    expect(
      await screen.findByRole("heading", { name: "Welcome to FileBox" }),
    ).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sign out" })).toBeInTheDocument();
    expect(useAuthStore.getState().status).toBe("authenticated");

    await user.click(screen.getByRole("button", { name: "Sign out" }));
    await waitFor(() => expect(useAuthStore.getState().status).toBe("unauthenticated"));
    expect(
      await screen.findByRole("heading", { name: "Sign in to the local Web UI" }),
    ).toBeInTheDocument();
    expect(disconnect).toHaveBeenCalled();
  });

  it("auto signs in from ?token= in the login URL", async () => {
    window.history.replaceState({}, "", "/?token=web-token#/");
    const { transport } = createBrowserDaemon();
    setTransport(transport);
    render(<App />);
    expect(
      await screen.findByRole("heading", { name: "Welcome to FileBox" }),
    ).toBeInTheDocument();
    expect(window.location.search).toBe("");
  });

  it("uploads a .fbkey file for import and allows a blank web export path", async () => {
    const { transport, state } = createBrowserDaemon();
    setTransport(transport);
    const user = userEvent.setup();
    render(<App />);

    await screen.findByRole("heading", { name: "Sign in to the local Web UI" });
    await user.type(screen.getByLabelText("Web token"), "web-token");
    await user.click(screen.getByRole("button", { name: "Sign in" }));
    await screen.findByRole("heading", { name: "Welcome to FileBox" });

    await user.click(screen.getByRole("tab", { name: /Import recovery key/ }));
    const keyContent = JSON.stringify({ filebox_key: 1, vault_id: "v1" });
    const keyFile = new File([keyContent], "backup.fbkey", {
      type: "application/json",
    });
    Object.defineProperty(keyFile, "text", { value: async () => keyContent });
    await user.upload(screen.getByLabelText("Recovery key file"), keyFile);
    expect(await screen.findByText(/backup\.fbkey/)).toBeInTheDocument();

    await user.type(screen.getByLabelText(/^Storage directory/), "/srv/imported");
    await user.type(screen.getByLabelText(/^Name/), "Restored");
    await user.type(screen.getByLabelText("New password"), "new-password-123");
    await user.type(screen.getByLabelText("Confirm password"), "new-password-123");
    await user.click(screen.getByRole("button", { name: "Open" }));

    expect(await screen.findByRole("heading", { name: "Restored" })).toBeInTheDocument();
    const importCall = state.calls.find((call) => call.method === "vault.import");
    expect(importCall?.params).toMatchObject({
      name: "Restored",
      storage_path: "/srv/imported",
      key_file_path: "",
      key_content: keyContent,
    });

    await user.click(screen.getByRole("tab", { name: "Security" }));
    await user.click(screen.getByRole("button", { name: "Export recovery key" }));
    const exportDialog = await screen.findByRole("dialog");
    await user.type(
      within(exportDialog).getByLabelText("Recovery passphrase"),
      "recovery-pass-1",
    );
    await user.type(
      within(exportDialog).getByLabelText("Confirm recovery passphrase"),
      "recovery-pass-1",
    );
    expect(
      within(exportDialog).queryByRole("button", { name: "Browse…" }),
    ).not.toBeInTheDocument();
    await user.click(within(exportDialog).getByRole("button", { name: "Export recovery key" }));
    expect(
      (await screen.findAllByText("Recovery key exported")).length,
    ).toBeGreaterThan(0);
    const exportCall = state.calls.find((call) => call.method === "key.export");
    expect(exportCall?.params).toMatchObject({
      vault_id: "imported-1",
      out_path: "",
      protection: "passphrase",
    });
  });
});
