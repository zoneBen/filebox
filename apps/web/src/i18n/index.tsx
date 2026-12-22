import { createContext, useContext, useMemo, type ReactNode } from "react";

import { useUiStore, type Language } from "../stores/ui";
import enUS from "./en-US";
import zhCN, { type MessageKey } from "./zh-CN";

const dictionaries: Record<Language, Record<MessageKey, string>> = {
  "zh-CN": zhCN,
  "en-US": enUS,
};

export interface I18nValue {
  language: Language;
  setLanguage: (language: Language) => void;
  t: (key: MessageKey, vars?: Record<string, string | number>) => string;
  errorText: (kind: string | undefined, fallback?: string) => string;
}

const I18nContext = createContext<I18nValue | null>(null);

function format(template: string, vars?: Record<string, string | number>): string {
  if (!vars) {
    return template;
  }
  return template.replace(/\{(\w+)\}/g, (match, name: string) => {
    const value = vars[name];
    return value === undefined ? match : String(value);
  });
}

export function I18nProvider({ children }: { children: ReactNode }) {
  const language = useUiStore((state) => state.language);
  const setLanguage = useUiStore((state) => state.setLanguage);

  const value = useMemo<I18nValue>(() => {
    const dictionary = dictionaries[language] ?? dictionaries["zh-CN"];
    const t = (key: MessageKey, vars?: Record<string, string | number>): string =>
      format(dictionary[key] ?? key, vars);
    const errorText = (kind: string | undefined, fallback?: string): string => {
      if (kind) {
        const key = `errors.${kind}` as MessageKey;
        if (key in dictionary) {
          return dictionary[key];
        }
      }
      return fallback ?? dictionary["errors.UNKNOWN"];
    };
    return { language, setLanguage, t, errorText };
  }, [language, setLanguage]);

  return <I18nContext.Provider value={value}>{children}</I18nContext.Provider>;
}

export function useI18n(): I18nValue {
  const value = useContext(I18nContext);
  if (!value) {
    throw new Error("useI18n must be used inside I18nProvider");
  }
  return value;
}

export { dictionaries };
export type { MessageKey };
