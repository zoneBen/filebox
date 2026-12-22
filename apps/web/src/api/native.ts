import { invoke } from "@tauri-apps/api/core";
import { open as openDialog, save as saveDialog } from "@tauri-apps/plugin-dialog";

import { isTauriRuntime } from "./ipc";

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

export async function openLocalPath(path: string): Promise<void> {
  if (!isTauriRuntime()) {
    return;
  }
  await invoke("open_path", { path });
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
