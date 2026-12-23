import { useEffect, useState, type FormEvent } from "react";

import { toApiError } from "../../api/transport";
import type {
  SyncTargetInfo,
  SyncTargetPatch,
  VaultSummary,
} from "../../api/types";
import { Badge } from "../../components/ui/Badge";
import { Button } from "../../components/ui/Button";
import { Dialog } from "../../components/ui/Dialog";
import { Field } from "../../components/ui/Field";
import { PlusIcon, RefreshIcon, TrashIcon } from "../../components/ui/Icons";
import { useI18n } from "../../i18n";
import { useSyncStore } from "../../stores/sync";
import { useUiStore } from "../../stores/ui";
import { formatDate } from "../../utils/format";

type BackendKind = "webdav" | "ftp" | "sftp";
type DirectionKind = "bidirectional" | "upload" | "download";

interface TargetFormState {
  name: string;
  backend: BackendKind;
  url: string;
  allowInsecureHttp: boolean;
  host: string;
  port: string;
  root: string;
  username: string;
  secret: string;
  direction: DirectionKind;
  deleteRemoteMissingLocal: boolean;
  deleteLocalMissingRemote: boolean;
  autoSync: boolean;
  enabled: boolean;
  interval: string;
  exclude: string;
  runAfterSave: boolean;
}

function formForTarget(target?: SyncTargetInfo | null): TargetFormState {
  const config = (target?.config ?? {}) as Record<string, unknown>;
  const backend: BackendKind =
    target?.backend === "ftp" || target?.backend === "sftp" ? target.backend : "webdav";
  const defaultPort = backend === "ftp" ? "21" : backend === "sftp" ? "22" : "";
  return {
    name: target?.name ?? "",
    backend,
    url: typeof config.url === "string" ? config.url : "",
    allowInsecureHttp: config.allow_insecure_http === true,
    host: typeof config.host === "string" ? config.host : "",
    port:
      config.port !== undefined && config.port !== null
        ? String(config.port)
        : defaultPort,
    root: target?.root ?? "/filebox/backup",
    username: typeof config.username === "string" ? config.username : "",
    secret: "",
    direction:
      target?.direction === "upload" || target?.direction === "download"
        ? target.direction
        : "bidirectional",
    deleteRemoteMissingLocal: target?.delete_remote_missing_local ?? false,
    deleteLocalMissingRemote: target?.delete_local_missing_remote ?? false,
    autoSync: target?.auto_sync ?? true,
    enabled: target?.enabled ?? true,
    interval: String(target?.interval_secs ?? 300),
    exclude: (target?.exclude ?? []).join("\n"),
    runAfterSave: !target,
  };
}

function targetServer(target: SyncTargetInfo): string {
  const config = (target.config ?? {}) as Record<string, unknown>;
  if (typeof config.url === "string" && config.url) {
    return config.url;
  }
  if (typeof config.host === "string" && config.host) {
    const port = config.port ? `:${String(config.port)}` : "";
    return `${target.backend}://${config.host}${port}`;
  }
  return "";
}

function isHttpUrl(value: string): boolean {
  return /^http:\/\//i.test(value.trim());
}

function isLoopbackHost(hostname: string): boolean {
  const host = hostname.replace(/^\[|\]$/g, "").toLowerCase();
  return host === "localhost" || host === "::1" || /^127(?:\.\d{1,3}){3}$/.test(host);
}

function parseExclude(text: string): string[] {
  return text
    .split(/[\n,]+/)
    .map((item) => item.trim())
    .filter(Boolean);
}

function phaseLabel(t: (key: never) => string, phase: string | null | undefined): string {
  if (!phase) return "";
  return t(`sync.phase.${phase}` as never);
}

function TargetWizard({
  vaultId,
  target,
  onClose,
}: {
  vaultId: string;
  target: SyncTargetInfo | null;
  onClose: () => void;
}) {
  const { t, errorText } = useI18n();
  const addToast = useUiStore((state) => state.addToast);
  const addTarget = useSyncStore((state) => state.addTarget);
  const updateTarget = useSyncStore((state) => state.updateTarget);
  const runTarget = useSyncStore((state) => state.runTarget);
  const [form, setForm] = useState<TargetFormState>(() => formForTarget(target));
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const editing = Boolean(target);

  const update = <K extends keyof TargetFormState>(key: K, value: TargetFormState[K]) => {
    setForm((current) => ({ ...current, [key]: value }));
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setError(null);
    const name = form.name.trim();
    const url = form.url.trim();
    const host = form.host.trim();
    const port = Number.parseInt(form.port, 10);
    const interval = Number.parseInt(form.interval, 10);
    if (!name) return setError(t("fields.nameRequired"));
    if (form.backend === "webdav") {
      if (!url) return setError(t("fields.urlRequired"));
      let parsedUrl: URL;
      try {
        parsedUrl = new URL(url);
      } catch {
        return setError(t("fields.urlInvalid"));
      }
      if (parsedUrl.protocol !== "https:" && parsedUrl.protocol !== "http:") {
        return setError(t("fields.urlInvalid"));
      }
      if (
        parsedUrl.protocol === "http:" &&
        !form.allowInsecureHttp &&
        !isLoopbackHost(parsedUrl.hostname)
      ) {
        return setError(t("fields.httpsRequired"));
      }
    } else {
      if (!host) return setError(t("fields.hostRequired"));
      if (!Number.isFinite(port) || port <= 0 || port > 65535) {
        return setError(t("fields.portInvalid"));
      }
    }
    if (!Number.isFinite(interval) || interval < 0) {
      return setError(t("fields.intervalInvalid"));
    }
    const username = form.username.trim();
    if (form.backend === "sftp" && !username) {
      return setError(t("fields.usernameRequired"));
    }
    if (!editing) {
      if (form.backend === "sftp" && !form.secret.trim()) {
        return setError(t("fields.passwordRequired"));
      }
      if (form.backend === "webdav" && username && !form.secret.trim()) {
        return setError(t("fields.passwordRequired"));
      }
    }
    const existingConfig = (target?.config as Record<string, unknown>) ?? {};
    let config: Record<string, unknown>;
    if (form.backend === "webdav") {
      config = {
        ...existingConfig,
        url,
        allow_insecure_http: form.allowInsecureHttp,
      };
      if (username) config.username = username;
      else delete config.username;
      delete config.host;
      delete config.port;
    } else {
      config = {
        ...existingConfig,
        host,
        port,
        ...(username ? { username } : {}),
      };
      if (!username) delete config.username;
      delete config.url;
      delete config.allow_insecure_http;
    }
    let secrets: Record<string, unknown> | null = null;
    if (form.secret.trim()) {
      secrets = { password: form.secret };
    } else if (!editing && form.backend === "ftp") {
      secrets = { password: "" };
    } else if (!editing && form.backend === "webdav") {
      secrets = {};
    }
    const options = {
      enabled: form.enabled,
      auto_sync: form.autoSync,
      interval_secs: interval,
      conflict_policy: "keep_both",
      direction: form.direction,
      delete_remote_missing_local: form.deleteRemoteMissingLocal,
      delete_local_missing_remote: form.deleteLocalMissingRemote,
      exclude: parseExclude(form.exclude),
    };
    setSaving(true);
    try {
      let info: SyncTargetInfo;
      if (editing && target) {
        const patch: SyncTargetPatch = {
          name,
          backend: form.backend,
          root: form.root.trim(),
          config,
          ...options,
          ...(secrets ? { secrets } : {}),
        };
        info = await updateTarget(vaultId, target.id, patch);
      } else {
        info = await addTarget({
          vault_id: vaultId,
          name,
          backend: form.backend,
          root: form.root.trim(),
          config,
          secrets: secrets ?? {},
          options,
        });
      }
      addToast({ level: "success", title: t("sync.saved"), message: name });
      if (form.runAfterSave) {
        void runTarget(info.id).catch(() => undefined);
      }
      setForm((current) => ({ ...current, secret: "" }));
      onClose();
    } catch (err) {
      const apiError = toApiError(err);
      const localized = errorText(apiError.kind, apiError.message);
      const detail = apiError.message.trim();
      const showDetail =
        (apiError.kind === "INVALID_PARAMS" ||
          apiError.kind === "INVALID_ARGUMENT" ||
          apiError.kind === "SYNC_CONFIG_ERROR") &&
        detail.length > 0 &&
        !localized.includes(detail);
      setError(showDetail ? `${localized} (${detail})` : localized);
    } finally {
      setSaving(false);
    }
  };

  return (
    <Dialog
      open
      title={editing ? t("sync.editTitle") : t("sync.addTitle")}
      onClose={onClose}
      wide
    >
      <form className="form-stack" onSubmit={(event) => void submit(event)} noValidate>
        <div className="form-grid">
          <Field label={t("fields.name")} htmlFor="sync-name">
            <input
              id="sync-name"
              className="input"
              value={form.name}
              onChange={(event) => update("name", event.target.value)}
              placeholder={t("fields.namePlaceholder")}
            />
          </Field>
          <Field label={t("sync.fields.backend")} htmlFor="sync-backend">
            <select
              id="sync-backend"
              className="select"
              value={form.backend}
              onChange={(event) => {
                const backend = event.target.value as BackendKind;
                update("backend", backend);
                if (backend !== "webdav" && form.backend !== backend) {
                  update("port", backend === "ftp" ? "21" : "22");
                }
              }}
            >
              <option value="webdav">WebDAV</option>
              <option value="ftp">FTP</option>
              <option value="sftp">SFTP</option>
            </select>
          </Field>
          {form.backend === "webdav" ? (
            <Field label={t("sync.fields.url")} htmlFor="sync-url">
              <input
                id="sync-url"
                className="input"
                value={form.url}
                onChange={(event) => {
                  const url = event.target.value;
                  setForm((current) => {
                    const wasHttp = isHttpUrl(current.url);
                    const isHttp = isHttpUrl(url);
                    return {
                      ...current,
                      url,
                      allowInsecureHttp:
                        isHttp && !wasHttp
                          ? true
                          : !isHttp && wasHttp
                            ? false
                            : current.allowInsecureHttp,
                    };
                  });
                }}
                placeholder="https://nas.example.com/dav"
              />
            </Field>
          ) : (
            <>
              <Field label={t("sync.fields.host")} htmlFor="sync-host">
                <input
                  id="sync-host"
                  className="input"
                  value={form.host}
                  onChange={(event) => update("host", event.target.value)}
                  placeholder={
                    form.backend === "ftp"
                      ? "ftp.example.com"
                      : "sftp.example.com"
                  }
                />
              </Field>
              <Field label={t("sync.fields.port")} htmlFor="sync-port">
                <input
                  id="sync-port"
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
          <Field
            label={t("sync.fields.root")}
            htmlFor="sync-root"
            hint={t("sync.fields.rootHint")}
          >
            <input
              id="sync-root"
              className="input"
              value={form.root}
              onChange={(event) => update("root", event.target.value)}
              placeholder="/filebox/backup"
            />
          </Field>
          <Field label={t("sync.fields.username")} htmlFor="sync-username">
            <input
              id="sync-username"
              className="input"
              autoComplete="off"
              value={form.username}
              onChange={(event) => update("username", event.target.value)}
              placeholder={form.backend === "ftp" ? "anonymous" : undefined}
            />
          </Field>
          <Field
            label={t("fields.password")}
            htmlFor="sync-secret"
            hint={editing ? t("sync.fields.secretKeepHint") : undefined}
          >
            <input
              id="sync-secret"
              className="input"
              type="password"
              autoComplete="new-password"
              value={form.secret}
              onChange={(event) => update("secret", event.target.value)}
              placeholder={editing ? t("sync.fields.secretKeepPlaceholder") : undefined}
            />
          </Field>
          <Field
            label={t("sync.fields.direction")}
            htmlFor="sync-direction"
            hint={t(`sync.direction.${form.direction}Hint`)}
          >
            <select
              id="sync-direction"
              className="select"
              value={form.direction}
              onChange={(event) =>
                update("direction", event.target.value as DirectionKind)
              }
            >
              <option value="bidirectional">{t("sync.direction.bidirectional")}</option>
              <option value="upload">{t("sync.direction.upload")}</option>
              <option value="download">{t("sync.direction.download")}</option>
            </select>
          </Field>
          <Field label={t("sync.fields.interval")} htmlFor="sync-interval">
            <input
              id="sync-interval"
              className="input"
              type="number"
              min={0}
              value={form.interval}
              onChange={(event) => update("interval", event.target.value)}
            />
          </Field>
        </div>
        {form.backend === "webdav" ? (
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={form.allowInsecureHttp}
              onChange={(event) => update("allowInsecureHttp", event.target.checked)}
            />
            <span>{t("sync.fields.allowInsecureHttp")}</span>
          </label>
        ) : null}
        <Field label={t("sync.fields.exclude")} htmlFor="sync-exclude" hint={t("sync.fields.excludeHint")}>
          <textarea
            id="sync-exclude"
            className="input textarea"
            rows={2}
            value={form.exclude}
            onChange={(event) => update("exclude", event.target.value)}
            placeholder="**/Thumbs.db&#10;**/.DS_Store"
          />
        </Field>
        <div className="row wrap gap-md">
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={form.enabled}
              onChange={(event) => update("enabled", event.target.checked)}
            />
            <span>{t("sync.fields.enabled")}</span>
          </label>
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={form.autoSync}
              onChange={(event) => update("autoSync", event.target.checked)}
            />
            <span>{t("sync.fields.autoSync")}</span>
          </label>
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={form.runAfterSave}
              onChange={(event) => update("runAfterSave", event.target.checked)}
            />
            <span>{t("sync.fields.runAfterSave")}</span>
          </label>
        </div>
        {form.direction === "upload" ? (
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={form.deleteRemoteMissingLocal}
              onChange={(event) =>
                update("deleteRemoteMissingLocal", event.target.checked)
              }
            />
            <span>{t("sync.fields.deleteRemoteMissingLocal")}</span>
          </label>
        ) : null}
        {form.direction === "download" ? (
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={form.deleteLocalMissingRemote}
              onChange={(event) =>
                update("deleteLocalMissingRemote", event.target.checked)
              }
            />
            <span>{t("sync.fields.deleteLocalMissingRemote")}</span>
          </label>
        ) : null}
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
            {saving ? t("common.saving") : editing ? t("common.save") : t("sync.addSubmit")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

export function SyncTab({ vault }: { vault: VaultSummary }) {
  const { t, errorText, language } = useI18n();
  const addToast = useUiStore((state) => state.addToast);
  const targetsByVault = useSyncStore((state) => state.targetsByVault);
  const conflictsByTarget = useSyncStore((state) => state.conflictsByTarget);
  const vaultError = useSyncStore((state) => state.errors[vault.id]);
  const refresh = useSyncStore((state) => state.refresh);
  const removeTarget = useSyncStore((state) => state.removeTarget);
  const testTarget = useSyncStore((state) => state.testTarget);
  const runTarget = useSyncStore((state) => state.runTarget);
  const pauseTarget = useSyncStore((state) => state.pauseTarget);
  const resumeTarget = useSyncStore((state) => state.resumeTarget);
  const loadConflicts = useSyncStore((state) => state.loadConflicts);

  const targets = targetsByVault[vault.id] ?? [];
  const [wizard, setWizard] = useState<{ target: SyncTargetInfo | null } | null>(null);
  const [deleteTarget, setDeleteTarget] = useState<SyncTargetInfo | null>(null);
  const [deleteStateDb, setDeleteStateDb] = useState(false);
  const [busy, setBusy] = useState<Record<string, string | null>>({});
  const [expanded, setExpanded] = useState<Record<string, boolean>>({});

  useEffect(() => {
    let active = true;
    const load = () => {
      if (active) void refresh(vault.id);
    };
    load();
    const timer = setInterval(load, 1500);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [vault.id, refresh]);

  const setBusyFor = (id: string, action: string | null) => {
    setBusy((current) => ({ ...current, [id]: action }));
  };

  const reportError = (error: unknown) => {
    const apiError = toApiError(error);
    addToast({
      level: "error",
      title: t("common.error"),
      message: errorText(apiError.kind, apiError.message),
    });
  };

  const run = async (target: SyncTargetInfo) => {
    setBusyFor(target.id, "run");
    try {
      await runTarget(target.id);
    } catch (error) {
      reportError(error);
    } finally {
      setBusyFor(target.id, null);
    }
  };

  const togglePause = async (target: SyncTargetInfo) => {
    setBusyFor(target.id, "pause");
    try {
      if (target.status.paused) await resumeTarget(target.id);
      else await pauseTarget(target.id);
    } catch (error) {
      reportError(error);
    } finally {
      setBusyFor(target.id, null);
    }
  };

  const test = async (target: SyncTargetInfo) => {
    setBusyFor(target.id, "test");
    try {
      const result = await testTarget(target.id);
      if (result.ok) {
        addToast({
          level: "success",
          title: t("sync.testOk"),
          message: t("sync.testOkDetail", { ms: result.latency_ms }),
        });
      } else {
        addToast({
          level: "error",
          title: t("sync.testFailed"),
          message: result.message ?? t("errors.UNKNOWN"),
        });
      }
    } catch (error) {
      reportError(error);
    } finally {
      setBusyFor(target.id, null);
    }
  };

  const toggleConflicts = async (target: SyncTargetInfo) => {
    const next = !expanded[target.id];
    setExpanded((current) => ({ ...current, [target.id]: next }));
    if (next) {
      setBusyFor(target.id, "conflicts");
      try {
        await loadConflicts(target.id);
      } catch (error) {
        reportError(error);
      } finally {
        setBusyFor(target.id, null);
      }
    }
  };

  const confirmDelete = async () => {
    if (!deleteTarget) return;
    const target = deleteTarget;
    setBusyFor(target.id, "delete");
    try {
      await removeTarget(target.id, deleteStateDb);
      addToast({ level: "success", title: t("sync.removed"), message: target.name });
      setDeleteTarget(null);
    } catch (error) {
      reportError(error);
    } finally {
      setBusyFor(target.id, null);
    }
  };

  return (
    <div className="section-stack">
      <section className="panel">
        <div className="panel-header">
          <div>
            <h2 className="panel-title">{t("detail.sync.title")}</h2>
            <p className="panel-subtitle">{t("detail.sync.subtitle")}</p>
          </div>
          <Button variant="primary" onClick={() => setWizard({ target: null })}>
            <PlusIcon size={15} />
            {t("sync.addTarget")}
          </Button>
        </div>
        {vaultError ? (
          <div className="form-error" role="alert">
            {errorText(vaultError.kind, vaultError.message)}
          </div>
        ) : null}
        {targets.length === 0 ? (
          <div className="empty-state">
            <strong>{t("sync.emptyTitle")}</strong>
            <p>{t("sync.emptyHint")}</p>
          </div>
        ) : (
          <div className="sync-target-list">
            {targets.map((target) => {
              const status = target.status;
              const tone = status.paused
                ? "warning"
                : status.state === "error"
                  ? "danger"
                  : status.running || status.state === "running" || status.state === "queued"
                    ? "info"
                    : "neutral";
              const label = status.paused
                ? t("sync.status.paused")
                : t(`sync.status.${status.state}` as never);
              const progress = status.progress;
              const percent =
                progress && progress.total > 0
                  ? Math.min(100, Math.round((progress.done / progress.total) * 100))
                  : 0;
              const targetBusy = busy[target.id] ?? null;
              const url = targetServer(target);
              const directionKey =
                target.direction === "upload" || target.direction === "download"
                  ? target.direction
                  : "bidirectional";
              return (
                <article className="sync-card" key={target.id}>
                  <div className="sync-card-head">
                    <div>
                      <div className="sync-card-title">
                        <strong>{target.name}</strong>
                        <Badge tone="neutral">{target.backend.toUpperCase()}</Badge>
                        <Badge tone="info">{t(`sync.directionShort.${directionKey}` as never)}</Badge>
                        <Badge tone={tone}>{label}</Badge>
                        {target.enabled ? null : <Badge tone="warning">{t("sync.disabled")}</Badge>}
                      </div>
                      <div className="sync-card-meta">
                        <span className="mono">{url || "—"}</span>
                        <span className="mono">{target.root || "/"}</span>
                        {status.last_sync_at ? (
                          <span>{t("sync.lastSync", { date: formatDate(status.last_sync_at, language) })}</span>
                        ) : (
                          <span>{t("sync.neverSynced")}</span>
                        )}
                      </div>
                    </div>
                    <div className="vault-actions sync-actions">
                      <Button
                        variant="primary"
                        size="sm"
                        loading={targetBusy === "run"}
                        disabled={Boolean(targetBusy) || status.running}
                        onClick={() => void run(target)}
                      >
                        <RefreshIcon size={14} />
                        {status.running ? t("sync.running") : t("sync.runNow")}
                      </Button>
                      <Button
                        variant="secondary"
                        size="sm"
                        loading={targetBusy === "pause"}
                        disabled={Boolean(targetBusy)}
                        onClick={() => void togglePause(target)}
                      >
                        {status.paused ? t("sync.resume") : t("sync.pause")}
                      </Button>
                      <Button
                        variant="secondary"
                        size="sm"
                        loading={targetBusy === "test"}
                        disabled={Boolean(targetBusy)}
                        onClick={() => void test(target)}
                      >
                        {t("sync.test")}
                      </Button>
                      <Button
                        variant="ghost"
                        size="sm"
                        disabled={Boolean(targetBusy)}
                        onClick={() => setWizard({ target })}
                      >
                        {t("sync.edit")}
                      </Button>
                      <Button
                        variant="danger-ghost"
                        size="sm"
                        disabled={Boolean(targetBusy)}
                        onClick={() => {
                          setDeleteStateDb(false);
                          setDeleteTarget(target);
                        }}
                      >
                        <TrashIcon size={14} />
                        {t("common.delete")}
                      </Button>
                    </div>
                  </div>

                  {status.running ? (
                    <div className="sync-progress" aria-live="polite">
                      <div className="sync-progress-head">
                        <span>{phaseLabel(t as never, status.phase)}</span>
                        {progress ? (
                          <span className="mono">
                            {progress.done} / {progress.total}
                          </span>
                        ) : null}
                      </div>
                      <div
                        className="progress-track"
                        role="progressbar"
                        aria-valuemin={0}
                        aria-valuemax={100}
                        aria-valuenow={percent}
                      >
                        <div className="progress-bar" style={{ width: `${percent}%` }} />
                      </div>
                      {progress?.current ? (
                        <div className="sync-progress-current mono">{progress.current}</div>
                      ) : null}
                    </div>
                  ) : null}

                  {status.error ? (
                    <div className="form-error mt-sm" role="alert">
                      {status.error}
                    </div>
                  ) : null}

                  {status.result ? (
                    <div className="sync-summary">
                      <span>{t("sync.summary.uploaded")}: {status.result.uploaded}</span>
                      <span>{t("sync.summary.downloaded")}: {status.result.downloaded}</span>
                      <span>{t("sync.summary.deleted")}: {status.result.deleted}</span>
                      <span>{t("sync.summary.conflicts")}: {status.result.conflicts}</span>
                      <span>{t("sync.summary.errors")}: {status.result.errors}</span>
                    </div>
                  ) : null}

                  <div className="sync-conflicts-toggle">
                    <Button
                      variant="ghost"
                      size="sm"
                      loading={targetBusy === "conflicts"}
                      onClick={() => void toggleConflicts(target)}
                    >
                      {expanded[target.id] ? t("sync.conflicts.hide") : t("sync.conflicts.show")}
                    </Button>
                  </div>
                  {expanded[target.id] ? (
                    <div className="sync-conflicts-list">
                      {(conflictsByTarget[target.id] ?? []).length === 0 ? (
                        <p className="muted">{t("sync.conflicts.empty")}</p>
                      ) : (
                        (conflictsByTarget[target.id] ?? []).map((conflict) => (
                          <div className="sync-conflict-row" key={conflict.id}>
                            <div>
                              <div className="mono">{conflict.rel_path}</div>
                              <div className="muted small">
                                {t("sync.conflicts.copy")}: <span className="mono">{conflict.conflict_path}</span>
                              </div>
                            </div>
                            <div className="sync-conflict-meta">
                              <Badge tone={conflict.local_kept ? "success" : "warning"}>
                                {conflict.local_kept
                                  ? t("sync.conflicts.keptLocal")
                                  : t("sync.conflicts.keptRemote")}
                              </Badge>
                              <span className="muted small">{formatDate(conflict.detected_at, language)}</span>
                            </div>
                          </div>
                        ))
                      )}
                    </div>
                  ) : null}
                </article>
              );
            })}
          </div>
        )}
      </section>

      {wizard ? (
        <TargetWizard vaultId={vault.id} target={wizard.target} onClose={() => setWizard(null)} />
      ) : null}

      <Dialog
        open={Boolean(deleteTarget)}
        title={t("sync.deleteTitle")}
        onClose={() => setDeleteTarget(null)}
      >
        <div className="form-stack">
          <p>{t("sync.deleteBody", { name: deleteTarget?.name ?? "" })}</p>
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={deleteStateDb}
              onChange={(event) => setDeleteStateDb(event.target.checked)}
            />
            <span>{t("sync.deleteState")}</span>
          </label>
          <div className="dialog-footer" style={{ padding: "8px 0 0", borderTop: "none" }}>
            <Button variant="ghost" onClick={() => setDeleteTarget(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="danger"
              loading={Boolean(deleteTarget && busy[deleteTarget.id] === "delete")}
              onClick={() => void confirmDelete()}
            >
              {t("common.remove")}
            </Button>
          </div>
        </div>
      </Dialog>
    </div>
  );
}
