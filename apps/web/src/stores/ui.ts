import { create } from "zustand";

export type Theme = "system" | "light" | "dark";
export type Language = "zh-CN" | "en-US";

export interface Toast {
  id: string;
  level: "info" | "success" | "warning" | "error";
  title: string;
  message?: string;
}

export interface UiState {
  theme: Theme;
  language: Language;
  toasts: Toast[];
  setTheme: (theme: Theme) => void;
  setLanguage: (language: Language) => void;
  addToast: (toast: Omit<Toast, "id">) => string;
  dismissToast: (id: string) => void;
  clearToasts: () => void;
}

const THEME_KEY = "filebox.theme";
const LANGUAGE_KEY = "filebox.language";

function readStored(key: string): string | null {
  try {
    return typeof localStorage !== "undefined" ? localStorage.getItem(key) : null;
  } catch {
    return null;
  }
}

function writeStored(key: string, value: string): void {
  try {
    if (typeof localStorage !== "undefined") {
      localStorage.setItem(key, value);
    }
  } catch {
    // Ignore storage failures (private mode / tests).
  }
}

function readTheme(): Theme {
  const value = readStored(THEME_KEY);
  return value === "light" || value === "dark" || value === "system" ? value : "system";
}

function readLanguage(): Language {
  return readStored(LANGUAGE_KEY) === "en-US" ? "en-US" : "zh-CN";
}

export function resolveTheme(theme: Theme): "light" | "dark" {
  if (theme !== "system") {
    return theme;
  }
  if (typeof window !== "undefined" && typeof window.matchMedia === "function") {
    return window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
  }
  return "light";
}

export function applyTheme(theme: Theme): void {
  if (typeof document === "undefined") {
    return;
  }
  const resolved = resolveTheme(theme);
  document.documentElement.dataset.theme = resolved;
  document.documentElement.style.colorScheme = resolved;
}

let toastCounter = 0;

export const initialUiState = {
  theme: readTheme(),
  language: readLanguage(),
  toasts: [] as Toast[],
};

export const useUiStore = create<UiState>((set) => ({
  ...initialUiState,
  setTheme: (theme) => {
    writeStored(THEME_KEY, theme);
    applyTheme(theme);
    set({ theme });
  },
  setLanguage: (language) => {
    writeStored(LANGUAGE_KEY, language);
    if (typeof document !== "undefined") {
      document.documentElement.lang = language;
    }
    set({ language });
  },
  addToast: (toast) => {
    toastCounter += 1;
    const id = `toast-${Date.now()}-${toastCounter}`;
    set((state) => ({ toasts: [...state.toasts, { ...toast, id }] }));
    return id;
  },
  dismissToast: (id) => {
    set((state) => ({ toasts: state.toasts.filter((toast) => toast.id !== id) }));
  },
  clearToasts: () => set({ toasts: [] }),
}));

export function watchSystemTheme(): () => void {
  if (
    typeof window === "undefined" ||
    typeof window.matchMedia !== "function"
  ) {
    return () => undefined;
  }
  const media = window.matchMedia("(prefers-color-scheme: dark)");
  const listener = () => {
    const state = useUiStore.getState();
    if (state.theme === "system") {
      applyTheme("system");
    }
  };
  if (typeof media.addEventListener === "function") {
    media.addEventListener("change", listener);
    return () => media.removeEventListener("change", listener);
  }
  return () => undefined;
}
