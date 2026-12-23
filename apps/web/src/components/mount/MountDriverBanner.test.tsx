import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";

const { invokeMock } = vi.hoisted(() => ({ invokeMock: vi.fn() }));

vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeMock }));

import { I18nProvider } from "../../i18n";
import { initialUiState, useUiStore } from "../../stores/ui";
import { MountDriverBanner } from "./MountDriverBanner";

function renderBanner(props: { showWhenInstalled?: boolean } = {}) {
  return render(
    <I18nProvider>
      <MountDriverBanner {...props} />
    </I18nProvider>,
  );
}

beforeEach(() => {
  (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__ = {};
  useUiStore.setState({
    ...initialUiState,
    language: "en-US",
    theme: "light",
    toasts: [],
  });
  invokeMock.mockReset();
});

afterEach(() => {
  delete (window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__;
});

describe("MountDriverBanner", () => {
  it("reports an installed Dokan2 driver", async () => {
    invokeMock.mockResolvedValue({
      platform: "windows",
      installed: true,
      bundled: true,
    });
    renderBanner({ showWhenInstalled: true });
    expect(await screen.findByText("Dokan2 mount driver")).toBeInTheDocument();
    expect(
      screen.getByText("Dokan2 driver is installed. Vaults can be mounted as drive letters."),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Install Dokan2 driver" }),
    ).not.toBeInTheDocument();
  });

  it("installs the bundled driver when missing", async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === "mount_driver_status") {
        return { platform: "windows", installed: false, bundled: true };
      }
      if (command === "install_mount_driver") {
        return { installed: true, reboot_required: false };
      }
      throw new Error(`unexpected command: ${command}`);
    });
    const onStatusChange = vi.fn();
    const user = userEvent.setup();
    render(
      <I18nProvider>
        <MountDriverBanner onStatusChange={onStatusChange} />
      </I18nProvider>,
    );

    const installButton = await screen.findByRole("button", {
      name: "Install Dokan2 driver",
    });
    await user.click(installButton);

    expect(await screen.findByText("Dokan2 driver installed.")).toBeInTheDocument();
    await waitFor(() =>
      expect(invokeMock).toHaveBeenCalledWith("install_mount_driver"),
    );
    expect(onStatusChange).toHaveBeenLastCalledWith({
      platform: "windows",
      installed: true,
      bundled: true,
    });
  });

  it("shows a reboot notice and surfaces installation failures", async () => {
    invokeMock.mockImplementation(async (command: string) => {
      if (command === "mount_driver_status") {
        return { platform: "windows", installed: false, bundled: true };
      }
      if (command === "install_mount_driver") {
        return { installed: true, reboot_required: true };
      }
      throw new Error(`unexpected command: ${command}`);
    });
    const user = userEvent.setup();
    const { unmount } = renderBanner();
    await user.click(
      await screen.findByRole("button", { name: "Install Dokan2 driver" }),
    );
    expect(
      await screen.findByText("Dokan2 driver installed. Restart Windows to activate it."),
    ).toBeInTheDocument();
    unmount();

    invokeMock.mockImplementation(async (command: string) => {
      if (command === "mount_driver_status") {
        return { platform: "windows", installed: false, bundled: true };
      }
      if (command === "install_mount_driver") {
        throw new Error("UAC cancelled");
      }
      throw new Error(`unexpected command: ${command}`);
    });
    renderBanner();
    await user.click(
      await screen.findByRole("button", { name: "Install Dokan2 driver" }),
    );
    expect(
      await screen.findByText("Failed to install the Dokan2 driver: UAC cancelled"),
    ).toBeInTheDocument();
  });

  it("explains when the bundled installer is missing", async () => {
    invokeMock.mockResolvedValue({ platform: "windows", installed: false, bundled: false });
    renderBanner();
    expect(
      await screen.findByText(
        "The bundled Dokan2 installer is missing. Reinstall FileBox or install Dokan2 manually.",
      ),
    ).toBeInTheDocument();
    expect(
      screen.queryByRole("button", { name: "Install Dokan2 driver" }),
    ).not.toBeInTheDocument();
  });
});
