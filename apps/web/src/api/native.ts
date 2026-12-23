import { invoke } from "@tauri-apps/api/core";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";

import { isTauriRuntime } from "./ipc";

export interface MountDriverStatus {
  platform: string;
  installed: boolean;
  bundled: boolean;
}

export interface MountDriverInstallResult {
  installed: boolean;
  reboot_required: boolean;
}

/** Query Dokan2 status from the Tauri shell (null in browser/non-Tauri hosts). */
export async function getMountDriverStatus(): Promise<MountDriverStatus | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  try {
    return await invoke<MountDriverStatus>("mount_driver_status");
  } catch {
    return null;
  }
}

/** Install the bundled Dokan2 driver via a UAC prompt (Tauri desktop app). */
export async function installMountDriver(): Promise<MountDriverInstallResult> {
  if (!isTauriRuntime()) {
    throw new Error("Mount driver installation is only available in the desktop app");
  }
  return invoke<MountDriverInstallResult>("install_mount_driver");
}

export async function pickDirectory(title: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  try {
    const result = await openDialog({ directory: true, multiple: false, title });
    return typeof result === "string" ? result : null;
  } catch {
    return null;
  }
}

export async function pickKeyFile(title: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  try {
    const result = await openDialog({
      directory: false,
      multiple: false,
      title,
      filters: [{ name: "FileBox recovery key", extensions: ["fbkey"] }],
    });
    return typeof result === "string" ? result : null;
  } catch {
    return null;
  }
}

export async function pickSavePath(title: string, defaultPath?: string): Promise<string | null> {
  if (!isTauriRuntime()) {
    return null;
  }
  try {
    const result = await saveDialog({
      title,
      defaultPath,
      filters: [{ name: "FileBox recovery key", extensions: ["fbkey"] }],
    });
    return typeof result === "string" ? result : null;
  } catch {
    return null;
  }
}

export async function openLocalPath(path: string): Promise<boolean> {
  if (!isTauriRuntime()) {
    // Browser Web UI cannot open host folders; copying the host path is the
    // most useful fallback.
    return copyText(path);
  }
  try {
    await invoke("open_path", { path });
    return true;
  } catch {
    return false;
  }
}

export async function copyText(text: string): Promise<boolean> {
  try {
    if (typeof navigator !== "undefined" && navigator.clipboard?.writeText) {
      await navigator.clipboard.writeText(text);
      return true;
    }
  } catch {
    // Fall through to failure result.
  }
  return false;
}

export async function setTrayLanguage(language: string): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  try {
    await invoke("set_tray_language", { language });
  } catch {
    // Tray label update is best-effort; the UI language still applies.
  }
}
