import { beforeEach, describe, expect, it } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

import { setTransport } from "../../api/transport";
import type { VaultSummary } from "../../api/types";
import { I18nProvider } from "../../i18n";
import { initialUiState, useUiStore } from "../../stores/ui";
import { createFakeDaemon } from "../../test/fakeTransport";
import { ExportKeyWizard } from "./ExportKeyWizard";

const vault: VaultSummary = {
  id: "v1",
  name: "Work",
  storage_path: "D:\\vault",
  created_at: "2026-12-22T08:00:00Z",
  locked: false,
  mounts: [],
};

beforeEach(() => {
  localStorage.clear();
  useUiStore.setState({ ...initialUiState, language: "en-US", theme: "light", toasts: [] });
});

describe("ExportKeyWizard", () => {
  it("requires a passphrase and confirmation in protected mode", async () => {
    const { transport } = createFakeDaemon();
    setTransport(transport);
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <ExportKeyWizard vault={vault} />
      </I18nProvider>,
    );

    await user.type(screen.getByLabelText("Output file"), "D:\\recovery.fbkey");
    await user.click(screen.getByRole("button", { name: "Export recovery key" }));
    expect(await screen.findByText("Please enter a recovery passphrase")).toBeInTheDocument();

    await user.type(screen.getByLabelText("Recovery passphrase"), "long-enough-pass");
    await user.type(screen.getByLabelText("Confirm recovery passphrase"), "different-pass");
    await user.click(screen.getByRole("button", { name: "Export recovery key" }));
    expect(await screen.findByText("Recovery passphrases do not match")).toBeInTheDocument();
  });

  it("requires explicit risk acknowledgement for unprotected export", async () => {
    const { transport, state } = createFakeDaemon();
    setTransport(transport);
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <ExportKeyWizard vault={vault} />
      </I18nProvider>,
    );

    await user.click(screen.getByRole("radio", { name: /No passphrase/ }));
    await user.type(screen.getByLabelText("Output file"), "D:\\recovery.fbkey");
    await user.click(screen.getByRole("button", { name: "Export recovery key" }));
    expect(await screen.findByRole("alert")).toHaveTextContent(
      /I understand an unprotected recovery key/,
    );

    await user.click(screen.getByRole("checkbox"));
    await user.click(screen.getByRole("button", { name: "Export recovery key" }));
    expect(await screen.findByText("Recovery key exported")).toBeInTheDocument();
    expect(screen.getByText("checksum-abc")).toBeInTheDocument();
    await waitFor(() => {
      const call = state.calls.find((item) => item.method === "key.export");
      expect(call?.params).toMatchObject({
        vault_id: "v1",
        out_path: "D:\\recovery.fbkey",
        protection: "none",
        confirm_insecure: true,
      });
    });
  });
});
