import { useState, type FormEvent } from "react";

import { toApiError } from "../../api/transport";
import type { SyncAccountInfo, SyncBackendKind } from "../../api/types";
import { useI18n, type MessageKey } from "../../i18n";
import { useSyncStore } from "../../stores/sync";
import { useUiStore } from "../../stores/ui";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Field } from "../ui/Field";

export interface AccountFormState {
  name: string;
  backend: SyncBackendKind;
  url: string;
  allowInsecureHttp: boolean;
  host: string;
  port: string;
  username: string;
  secret: string;
}

export interface AccountPayload {
  name: string;
  backend: SyncBackendKind;
  config: Record<string, unknown>;
  secrets?: Record<string, unknown>;
}

export function isHttpUrl(value: string): boolean {
  return /^http:\/\//i.test(value.trim());
}

export function isLoopbackHost(hostname: string): boolean {
  const host = hostname.replace(/^\[|\]$/g, "").toLowerCase();
  return host === "localhost" || host === "::1" || /^127(?:\.\d{1,3}){3}$/.test(host);
}

export function accountFormFor(account?: SyncAccountInfo | null): AccountFormState {
  const config = (account?.config ?? {}) as Record<string, unknown>;
  const backend: SyncBackendKind =
    account?.backend === "ftp" || account?.backend === "sftp" ? account.backend : "webdav";
  const defaultPort = backend === "ftp" ? "21" : backend === "sftp" ? "22" : "";
  return {
    name: account?.name ?? "",
    backend,
    url: typeof config.url === "string" ? config.url : "",
    allowInsecureHttp: config.allow_insecure_http === true,
    host: typeof config.host === "string" ? config.host : "",
    port:
      config.port !== undefined && config.port !== null
        ? String(config.port)
        : defaultPort,
    username: typeof config.username === "string" ? config.username : "",
    secret: "",
  };
}

export function accountEndpoint(account: SyncAccountInfo): string {
  const config = (account.config ?? {}) as Record<string, unknown>;
  if (typeof config.url === "string" && config.url) {
    return config.url;
  }
  if (typeof config.host === "string" && config.host) {
    const port = config.port ? `:${String(config.port)}` : "";
    return `${account.backend}://${config.host}${port}`;
  }
  return "";
}

export function accountFormError(
  form: AccountFormState,
  editing: boolean,
): MessageKey | null {
  if (!form.name.trim()) {
    return "fields.nameRequired";
  }
  const username = form.username.trim();
  if (form.backend === "webdav") {
    const url = form.url.trim();
    if (!url) {
      return "fields.urlRequired";
    }
    let parsed: URL;
    try {
      parsed = new URL(url);
    } catch {
      return "fields.urlInvalid";
    }
    if (parsed.protocol !== "https:" && parsed.protocol !== "http:") {
      return "fields.urlInvalid";
    }
    if (
      parsed.protocol === "http:" &&
      !form.allowInsecureHttp &&
      !isLoopbackHost(parsed.hostname)
    ) {
      return "fields.httpsRequired";
    }
    if (!editing && username && !form.secret.trim()) {
      return "fields.passwordRequired";
    }
  } else {
    if (!form.host.trim()) {
      return "fields.hostRequired";
    }
    const port = Number.parseInt(form.port, 10);
    if (!Number.isFinite(port) || port <= 0 || port > 65535) {
      return "fields.portInvalid";
    }
    if (form.backend === "sftp") {
      if (!username) {
        return "fields.usernameRequired";
      }
      if (!editing && !form.secret.trim()) {
        return "fields.passwordRequired";
      }
    }
  }
  return null;
}

export function accountPayloadFor(
  form: AccountFormState,
  editing: boolean,
): AccountPayload {
  const name = form.name.trim();
  const username = form.username.trim();
  let config: Record<string, unknown>;
  if (form.backend === "webdav") {
    config = {
      url: form.url.trim(),
      allow_insecure_http: form.allowInsecureHttp,
    };
    if (username) {
      config.username = username;
    }
  } else {
    config = {
      host: form.host.trim(),
      port: Number.parseInt(form.port, 10),
    };
    if (username) {
      config.username = username;
    }
  }
  let secrets: Record<string, unknown> | undefined;
  if (form.secret.trim()) {
    secrets = { password: form.secret };
  } else if (!editing && form.backend === "ftp") {
    secrets = { password: "" };
  } else if (!editing && form.backend === "webdav") {
    secrets = {};
  }
  return { name, backend: form.backend, config, secrets };
}

interface AccountFieldsProps {
  form: AccountFormState;
  update: <K extends keyof AccountFormState>(
    key: K,
    value: AccountFormState[K],
  ) => void;
  idPrefix: string;
  editing: boolean;
}

export function AccountFields({ form, update, idPrefix, editing }: AccountFieldsProps) {
  const { t } = useI18n();
  return (
    <div className="form-grid">
      <Field label={t("sync.accounts.name")} htmlFor={`${idPrefix}-name`}>
        <input
          id={`${idPrefix}-name`}
          className="input"
          value={form.name}
          onChange={(event) => update("name", event.target.value)}
          placeholder={t("sync.accounts.namePlaceholder")}
        />
      </Field>
      <Field label={t("sync.fields.backend")} htmlFor={`${idPrefix}-backend`}>
        <select
          id={`${idPrefix}-backend`}
          className="select"
          value={form.backend}
          onChange={(event) => {
            const backend = event.target.value as SyncBackendKind;
            if (backend !== form.backend) {
              update("backend", backend);
              if (backend !== "webdav") {
                update("port", backend === "ftp" ? "21" : "22");
              }
            }
          }}
        >
          <option value="webdav">WebDAV</option>
          <option value="ftp">FTP</option>
          <option value="sftp">SFTP</option>
        </select>
      </Field>
      {form.backend === "webdav" ? (
        <Field label={t("sync.fields.url")} htmlFor={`${idPrefix}-url`}>
          <input
            id={`${idPrefix}-url`}
            className="input"
            value={form.url}
            onChange={(event) => {
              const url = event.target.value;
              const wasHttp = isHttpUrl(form.url);
              const isHttp = isHttpUrl(url);
              update("url", url);
              if (isHttp && !wasHttp) {
                update("allowInsecureHttp", true);
              } else if (!isHttp && wasHttp) {
                update("allowInsecureHttp", false);
              }
            }}
            placeholder="https://nas.example.com/dav"
          />
        </Field>
      ) : (
        <>
          <Field label={t("sync.fields.host")} htmlFor={`${idPrefix}-host`}>
            <input
              id={`${idPrefix}-host`}
              className="input"
              value={form.host}
              onChange={(event) => update("host", event.target.value)}
              placeholder={
                form.backend === "ftp" ? "ftp.example.com" : "sftp.example.com"
              }
            />
          </Field>
          <Field label={t("sync.fields.port")} htmlFor={`${idPrefix}-port`}>
            <input
              id={`${idPrefix}-port`}
              className="input"
              type="number"
              min={1}
              max={65535}
              value={form.port}
              onChange={(event) => update("port", event.target.value)}
            />
          </Field>
        </>
      )}
      <Field label={t("sync.fields.username")} htmlFor={`${idPrefix}-username`}>
        <input
          id={`${idPrefix}-username`}
          className="input"
          autoComplete="off"
          value={form.username}
          onChange={(event) => update("username", event.target.value)}
          placeholder={form.backend === "ftp" ? "anonymous" : undefined}
        />
      </Field>
      <Field
        label={t("fields.password")}
        htmlFor={`${idPrefix}-secret`}
        hint={editing ? t("sync.fields.secretKeepHint") : undefined}
      >
        <input
          id={`${idPrefix}-secret`}
          className="input"
          type="password"
          autoComplete="new-password"
          value={form.secret}
          onChange={(event) => update("secret", event.target.value)}
          placeholder={editing ? t("sync.fields.secretKeepPlaceholder") : undefined}
        />
      </Field>
      {form.backend === "webdav" ? (
        <label className="checkbox-row" style={{ gridColumn: "1 / -1" }}>
          <input
            type="checkbox"
            checked={form.allowInsecureHttp}
            onChange={(event) => update("allowInsecureHttp", event.target.checked)}
          />
          <span>{t("sync.fields.allowInsecureHttp")}</span>
        </label>
      ) : null}
    </div>
  );
}

interface SyncAccountDialogProps {
  account: SyncAccountInfo | null;
  onClose: () => void;
}

export function SyncAccountDialog({ account, onClose }: SyncAccountDialogProps) {
  const { t, errorText } = useI18n();
  const addToast = useUiStore((state) => state.addToast);
  const addAccount = useSyncStore((state) => state.addAccount);
  const updateAccount = useSyncStore((state) => state.updateAccount);
  const editing = Boolean(account);
  const [form, setForm] = useState<AccountFormState>(() => accountFormFor(account));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  const update = <K extends keyof AccountFormState>(
    key: K,
    value: AccountFormState[K],
  ) => setForm((current) => ({ ...current, [key]: value }));

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setError(null);
    const validation = accountFormError(form, editing);
    if (validation) {
      setError(t(validation));
      return;
    }
    const payload = accountPayloadFor(form, editing);
    setSaving(true);
    try {
      if (account) {
        await updateAccount(account.id, {
          name: payload.name,
          backend: payload.backend,
          config: payload.config,
          ...(payload.secrets ? { secrets: payload.secrets } : {}),
        });
      } else {
        await addAccount({
          name: payload.name,
          backend: payload.backend,
          config: payload.config,
          secrets: payload.secrets ?? {},
        });
      }
      addToast({
        level: "success",
        title: t("sync.accounts.saved"),
        message: payload.name,
      });
      onClose();
    } catch (err) {
      const apiError = toApiError(err);
      const localized = errorText(apiError.kind, apiError.message);
      const detail = apiError.message.trim();
      setError(
        detail && !localized.includes(detail)
          ? `${localized} (${detail})`
          : localized,
      );
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog
      open
      title={editing ? t("sync.accounts.editTitle") : t("sync.accounts.addTitle")}
      onClose={onClose}
      wide
    >
      <form className="form-stack" onSubmit={(event) => void submit(event)} noValidate>
        <AccountFields form={form} update={update} idPrefix="account" editing={editing} />
        {error ? (
          <div className="form-error" role="alert">
            {error}
          </div>
        ) : null}
        <div className="dialog-footer" style={{ padding: "8px 0 0", borderTop: "none" }}>
          <Button variant="ghost" onClick={onClose} disabled={saving}>
            {t("common.cancel")}
          </Button>
          <Button type="submit" variant="primary" loading={saving}>
            {saving ? t("common.saving") : t("common.save")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
