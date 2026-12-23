import { useEffect, useState, type FormEvent } from "react";

import { toApiError } from "../../api/transport";
import type {
  SyncTargetAddInput,
  SyncTargetInfo,
  SyncTargetPatch,
  VaultSummary,
} from "../../api/types";
import {
  AccountFields,
  accountFormError,
  accountFormFor,
  accountPayloadFor,
  type AccountFormState,
} from "../../components/sync/SyncAccountDialog";
import { SyncAccountsPanel } from "../../components/sync/SyncAccountsPanel";
import { Badge } from "../../components/ui/Badge";
import { Button } from "../../components/ui/Button";
import { Dialog } from "../../components/ui/Dialog";
import { Field } from "../../components/ui/Field";
import { PlusIcon, RefreshIcon, TrashIcon } from "../../components/ui/Icons";
import { useI18n } from "../../i18n";
import { useSyncStore } from "../../stores/sync";
import { useUiStore } from "../../stores/ui";
import { formatBytes, formatDate } from "../../utils/format";

type DirectionKind = "bidirectional" | "upload" | "download";
type QuotaUnit = "MB" | "GB";

const NEW_ACCOUNT = "__new_account__";
const MIB = 1024 * 1024;
const GIB = 1024 * 1024 * 1024;

interface TargetFormState {
  name: string;
  accountId: string;
  root: string;
  direction: DirectionKind;
  deleteRemoteMissingLocal: boolean;
  deleteLocalMissingRemote: boolean;
  autoSync: boolean;
  enabled: boolean;
  interval: string;
  dailyUploadLimit: string;
  dailyUploadUnit: QuotaUnit;
  exclude: string;
  runAfterSave: boolean;
}

function quotaFields(bytes: number): { limit: string; unit: QuotaUnit } {
  if (!Number.isFinite(bytes) || bytes <= 0) {
    return { limit: "0", unit: "GB" };
  }
  if (bytes % GIB === 0) {
    return { limit: String(bytes / GIB), unit: "GB" };
  }
  if (bytes % MIB === 0) {
    return { limit: String(bytes / MIB), unit: "MB" };
  }
  const gb = bytes / GIB;
  return {
    limit: gb.toFixed(2).replace(/\.?0+$/, ""),
    unit: "GB",
  };
}

function parseQuota(limitText: string, unit: QuotaUnit): number | null {
  const value = Number.parseFloat(limitText);
  if (!Number.isFinite(value) || value < 0) {
    return null;
  }
  if (value === 0) {
    return 0;
  }
  return Math.round(value * (unit === "GB" ? GIB : MIB));
}

function formForTarget(
  target: SyncTargetInfo | null | undefined,
  accounts: { id: string }[],
): TargetFormState {
  const quota = quotaFields(target?.daily_upload_limit_bytes ?? 0);
  const fallbackAccount =
    accounts.length > 0 ? accounts[0].id : NEW_ACCOUNT;
  return {
    name: target?.name ?? "",
    accountId: target?.account_id || fallbackAccount,
    root: target?.root ?? "/filebox/backup",
    direction:
      target?.direction === "upload" || target?.direction === "download"
        ? target.direction
        : "bidirectional",
    deleteRemoteMissingLocal: target?.delete_remote_missing_local ?? false,
    deleteLocalMissingRemote: target?.delete_local_missing_remote ?? false,
    autoSync: target?.auto_sync ?? true,
    enabled: target?.enabled ?? true,
    interval: String(target?.interval_secs ?? 300),
    dailyUploadLimit: quota.limit,
    dailyUploadUnit: quota.unit,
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
  const accounts = useSyncStore((state) => state.accounts);
  const addAccount = useSyncStore((state) => state.addAccount);
  const addTarget = useSyncStore((state) => state.addTarget);
  const updateTarget = useSyncStore((state) => state.updateTarget);
  const runTarget = useSyncStore((state) => state.runTarget);
  const [form, setForm] = useState<TargetFormState>(() =>
    formForTarget(target, accounts),
  );
  const [newAccount, setNewAccount] = useState<AccountFormState>(() =>
    accountFormFor(null),
  );
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const editing = Boolean(target);
  const creatingAccount = form.accountId === NEW_ACCOUNT;

  const update = <K extends keyof TargetFormState>(key: K, value: TargetFormState[K]) => {
    setForm((current) => ({ ...current, [key]: value }));
  };

  const updateNewAccount = <K extends keyof AccountFormState>(
    key: K,
    value: AccountFormState[K],
  ) => {
    setNewAccount((current) => ({ ...current, [key]: value }));
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setError(null);
    const name = form.name.trim();
    const root = form.root.trim();
    const interval = Number.parseInt(form.interval, 10);
    if (!name) {
      setError(t("fields.nameRequired"));
      return;
    }
    if (!form.accountId) {
      setError(t("sync.accounts.required"));
      return;
    }
    if (creatingAccount) {
      const validation = accountFormError(newAccount, false);
      if (validation) {
        setError(t(validation));
        return;
      }
    } else if (!accounts.some((account) => account.id === form.accountId)) {
      setError(t("sync.accounts.required"));
      return;
    }
    if (!Number.isFinite(interval) || interval < 0) {
      setError(t("fields.intervalInvalid"));
      return;
    }
    const dailyLimit = parseQuota(form.dailyUploadLimit, form.dailyUploadUnit);
    if (dailyLimit === null) {
      setError(t("fields.quotaInvalid"));
      return;
    }
    const options = {
      enabled: form.enabled,
      auto_sync: form.autoSync,
      interval_secs: interval,
      conflict_policy: "keep_both",
      direction: form.direction,
      delete_remote_missing_local: form.deleteRemoteMissingLocal,
      delete_local_missing_remote: form.deleteLocalMissingRemote,
      daily_upload_limit_bytes: dailyLimit,
      exclude: parseExclude(form.exclude),
    };
    setSaving(true);
    try {
      let accountId = form.accountId;
      if (creatingAccount) {
        const payload = accountPayloadFor(newAccount, false);
        const created = await addAccount({
          name: payload.name,
          backend: payload.backend,
          config: payload.config,
          secrets: payload.secrets ?? {},
        });
        accountId = created.id;
        setForm((current) => ({ ...current, accountId: created.id }));
      }
      let info: SyncTargetInfo;
      if (editing && target) {
        const patch: SyncTargetPatch = {
          name,
          account_id: accountId,
          root,
          ...options,
        };
        info = await updateTarget(vaultId, target.id, patch);
      } else {
        const input: SyncTargetAddInput = {
          vault_id: vaultId,
          name,
          account_id: accountId,
          root,
          options,
        };
        info = await addTarget(input);
      }
      addToast({ level: "success", title: t("sync.saved"), message: name });
      if (form.runAfterSave) {
        void runTarget(info.id).catch(() => undefined);
      }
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
          <Field
            label={t("sync.accounts.select")}
            htmlFor="sync-account"
            hint={t("sync.accounts.selectHint")}
          >
            <select
              id="sync-account"
              className="select"
              value={form.accountId}
              onChange={(event) => update("accountId", event.target.value)}
            >
              {form.accountId !== NEW_ACCOUNT &&
              !accounts.some((account) => account.id === form.accountId) ? (
                <option value={form.accountId}>
                  {target?.account_name || form.accountId}
                </option>
              ) : null}
              {accounts.map((account) => (
                <option value={account.id} key={account.id}>
                  {account.name} ({account.backend.toUpperCase()})
                </option>
              ))}
              <option value={NEW_ACCOUNT}>{t("sync.accounts.newAccount")}</option>
            </select>
          </Field>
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
          <Field
            label={t("sync.fields.dailyUploadLimit")}
            htmlFor="sync-quota"
            hint={t("sync.fields.dailyUploadHint")}
          >
            <div className="row gap-sm">
              <input
                id="sync-quota"
                className="input"
                type="number"
                min={0}
                step="any"
                value={form.dailyUploadLimit}
                onChange={(event) => update("dailyUploadLimit", event.target.value)}
              />
              <select
                className="select"
                aria-label={t("sync.fields.dailyUploadUnit")}
                value={form.dailyUploadUnit}
                onChange={(event) =>
                  update("dailyUploadUnit", event.target.value as QuotaUnit)
                }
              >
                <option value="MB">MB</option>
                <option value="GB">GB</option>
              </select>
            </div>
          </Field>
        </div>
        {creatingAccount ? (
          <div className="form-stack">
            <p className="panel-subtitle">{t("sync.accounts.newAccountInline")}</p>
            <AccountFields
              form={newAccount}
              update={updateNewAccount}
              idPrefix="target-account"
              editing={false}
            />
          </div>
        ) : null}
        <Field
          label={t("sync.fields.exclude")}
          htmlFor="sync-exclude"
          hint={t("sync.fields.excludeHint")}
        >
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
  const loadAccounts = useSyncStore((state) => state.loadAccounts);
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
    void loadAccounts();
    load();
    const timer = setInterval(load, 1500);
    return () => {
      active = false;
      clearInterval(timer);
    };
  }, [vault.id, refresh, loadAccounts]);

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
      <SyncAccountsPanel />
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
              const result = status.result;
              const quotaLimit = target.daily_upload_limit_bytes;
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
                        {target.account_name ? (
                          <span>
                            {t("sync.accounts.select")}: {target.account_name}
                          </span>
                        ) : null}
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

                  {result ? (
                    <div className="sync-summary">
                      <span>{t("sync.summary.uploaded")}: {result.uploaded}</span>
                      <span>{t("sync.summary.downloaded")}: {result.downloaded}</span>
                      <span>{t("sync.summary.deleted")}: {result.deleted}</span>
                      <span>{t("sync.summary.conflicts")}: {result.conflicts}</span>
                      <span>{t("sync.summary.errors")}: {result.errors}</span>
                      <span>{t("sync.summary.deferred")}: {result.deferred ?? 0}</span>
                      {quotaLimit > 0 || (result.quota_used_bytes ?? 0) > 0 ? (
                        <span>
                          {t("sync.summary.quotaUsed", {
                            used: formatBytes(result.quota_used_bytes ?? 0, language),
                            limit:
                              quotaLimit > 0
                                ? formatBytes(quotaLimit, language)
                                : t("sync.summary.unlimited"),
                          })}
                        </span>
                      ) : null}
                    </div>
                  ) : null}

                  {result && result.deferred > 0 ? (
                    <div className="form-error mt-sm" role="status">
                      {t("sync.summary.quotaDeferred", { count: result.deferred })}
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
