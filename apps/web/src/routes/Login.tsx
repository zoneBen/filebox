import { useEffect, useRef, useState, type FormEvent } from "react";

import { toApiError } from "../api/transport";
import { Button } from "../components/ui/Button";
import { Field } from "../components/ui/Field";
import { LockIcon, ShieldIcon } from "../components/ui/Icons";
import { useI18n } from "../i18n";
import { useAuthStore } from "../stores/auth";

function readUrlToken(): string | null {
  if (typeof window === "undefined") {
    return null;
  }
  const params = new URLSearchParams(window.location.search);
  const token = params.get("token");
  if (!token) {
    return null;
  }
  params.delete("token");
  const query = params.toString();
  const cleaned =
    window.location.pathname + (query ? `?${query}` : "") + window.location.hash;
  try {
    window.history.replaceState({}, "", cleaned);
  } catch {
    // Ignore history failures (sandboxed webviews / tests).
  }
  return token;
}

export function LoginPage({ initializing = false }: { initializing?: boolean }) {
  const { t, errorText } = useI18n();
  const login = useAuthStore((state) => state.login);
  const authError = useAuthStore((state) => state.error);
  const [token, setToken] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const autoAttempted = useRef(false);

  const submitToken = async (value: string) => {
    const trimmed = value.trim();
    if (!trimmed) {
      setError(t("fields.tokenRequired"));
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await login(trimmed);
      setToken("");
    } catch (err) {
      const apiError = toApiError(err);
      setError(errorText(apiError.kind, apiError.message));
    } finally {
      setSubmitting(false);
    }
  };

  useEffect(() => {
    if (initializing || autoAttempted.current) {
      return;
    }
    autoAttempted.current = true;
    const urlToken = readUrlToken();
    if (urlToken) {
      setToken(urlToken);
      void submitToken(urlToken);
    }
    // Only attempt auto-login once, after initial auth probing finishes.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [initializing]);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    await submitToken(token);
  };

  if (initializing) {
    return (
      <div className="login-shell">
        <div className="login-card panel" aria-busy="true">
          <div className="loading-block" aria-label={t("common.loading")}>
            <div className="skeleton" style={{ width: "62%" }} />
            <div className="skeleton" style={{ width: "88%" }} />
            <div className="skeleton" style={{ width: "44%" }} />
          </div>
        </div>
      </div>
    );
  }

  const shownError = error ?? authError;

  return (
    <div className="login-shell">
      <div className="login-card panel">
        <div className="login-brand">
          <span className="brand-mark" aria-hidden="true">
            <ShieldIcon size={22} />
          </span>
          <div>
            <div className="eyebrow">FILEBOX · LOCAL WEB UI</div>
            <h1 className="login-title">{t("login.title")}</h1>
          </div>
        </div>
        <p className="panel-subtitle">{t("login.subtitle")}</p>
        <form className="form-stack mt-md" onSubmit={(event) => void submit(event)} noValidate>
          <Field
            label={t("fields.webToken")}
            htmlFor="login-token"
            hint={t("fields.webTokenHint")}
            error={shownError ?? undefined}
          >
            <input
              id="login-token"
              className="input"
              type="password"
              autoComplete="off"
              autoFocus
              value={token}
              aria-invalid={Boolean(shownError)}
              onChange={(event) => setToken(event.target.value)}
              placeholder={t("fields.webTokenPlaceholder")}
            />
          </Field>
          <Button type="submit" variant="primary" loading={submitting} className="login-submit">
            <LockIcon size={16} />
            {submitting ? t("login.submitting") : t("login.submit")}
          </Button>
        </form>
        <div className="login-help">
          <div className="eyebrow">{t("login.helpTitle")}</div>
          <p className="muted">{t("login.helpBody")}</p>
        </div>
      </div>
    </div>
  );
}
