import { useEffect, useState } from "react";

import { copyText, openLocalPath } from "../../api/native";
import { toApiError } from "../../api/transport";
import type { VaultSummary } from "../../api/types";
import { Badge } from "../../components/ui/Badge";
import { Button } from "../../components/ui/Button";
import {
  CopyIcon,
  DriveIcon,
  ExternalLinkIcon,
  LockIcon,
  UnlockIcon,
} from "../../components/ui/Icons";
import { useI18n } from "../../i18n";
import { useUiStore } from "../../stores/ui";
import { useVaultsStore } from "../../stores/vaults";
import { formatBytes, formatDate } from "../../utils/format";

interface OverviewTabProps {
  vault: VaultSummary;
  onUnlock: () => void;
  onMount: () => void;
}

export function OverviewTab({ vault, onUnlock, onMount }: OverviewTabProps) {
  const { t, errorText } = useI18n();
  const language = useUiStore((state) => state.language);
  const addToast = useUiStore((state) => state.addToast);
  const unmountVault = useVaultsStore((state) => state.unmountVault);
  const usage = useVaultsStore((state) => state.usageByVault[vault.id]);
  const loadUsage = useVaultsStore((state) => state.loadUsage);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    void loadUsage(vault.id);
  }, [vault.id, vault.mounts.length, loadUsage]);

  const openLocation = async (path: string) => {
    const ok = await openLocalPath(path);
    if (!ok) {
      addToast({ level: "error", title: t("common.error"), message: t("errors.OPEN_PATH_FAILED") });
    }
  };

  const copyId = async () => {
    const ok = await copyText(vault.id);
    if (ok) {
      addToast({ level: "info", title: t("common.copied") });
    }
  };

  const unmount = async (mountId: string) => {
    setError(null);
    try {
      await unmountVault(mountId);
      addToast({ level: "success", title: t("toast.unmounted") });
    } catch (err) {
      const apiError = toApiError(err);
      setError(errorText(apiError.kind, apiError.message));
    }
  };

  return (
    <div className="section-stack">
      <section className="panel">
        <div className="panel-header">
          <div>
            <h2 className="panel-title">{t("detail.tabs.overview")}</h2>
          </div>
          <div className="row gap-sm">
            {vault.locked ? (
              <Button variant="primary" onClick={onUnlock}>
                <UnlockIcon size={15} />
                {t("common.unlock")}
              </Button>
            ) : vault.mounts.length === 0 ? (
              <Button variant="primary" onClick={onMount}>
                <DriveIcon size={15} />
                {t("common.mount")}
              </Button>
            ) : null}
          </div>
        </div>

        <div className="info-grid">
          <div className="info-row wide">
            <span className="info-label">{t("detail.overview.storage")}</span>
            <span className="info-value mono">{vault.storage_path}</span>
          </div>
          <div className="info-row">
            <span className="info-label">{t("detail.overview.usage")}</span>
            <span className="info-value">
              {usage
                ? `${formatBytes(usage.total_bytes, language)} · ${t("detail.overview.usageFiles", {
                    count: usage.file_count,
                  })}`
                : t("common.loading")}
            </span>
          </div>
          <div className="info-row">
            <span className="info-label">{t("detail.overview.vaultId")}</span>
            <span className="copy-field">
              <span className="info-value mono">{vault.id}</span>
              <Button size="sm" variant="ghost" onClick={() => void copyId()} title={t("common.copy")}>
                <CopyIcon />
              </Button>
            </span>
          </div>
          <div className="info-row">
            <span className="info-label">{t("detail.overview.createdAt")}</span>
            <span className="info-value">{formatDate(vault.created_at, language)}</span>
          </div>
          <div className="info-row">
            <span className="info-label">{t("detail.overview.status")}</span>
            <span className="info-value">
              {vault.locked ? (
                <Badge tone="neutral">
                  <LockIcon size={12} />
                  {t("vaults.status.locked")}
                </Badge>
              ) : (
                <Badge tone="success">
                  <UnlockIcon size={12} />
                  {t("vaults.status.unlocked")}
                </Badge>
              )}
            </span>
          </div>
        </div>
      </section>

      <section className="panel">
        <div className="panel-header">
          <div>
            <h2 className="panel-title">{t("detail.overview.mounts")}</h2>
            <p className="panel-subtitle">{t("detail.overview.quickActions")}</p>
          </div>
        </div>
        {vault.mounts.length === 0 ? (
          <div className="empty-state">
            <strong>{t("mount.empty")}</strong>
            <p>{t("mount.emptyHint")}</p>
          </div>
        ) : (
          <div className="mount-list">
            {vault.mounts.map((mount) => (
              <div className="mount-row" key={mount.mount_id}>
                <div className="mount-info">
                  <div className="mount-path">{mount.mount_point}</div>
                  <div className="mount-meta">
                    {mount.read_only ? (
                      <Badge tone="warning">{t("mount.readOnlyBadge")}</Badge>
                    ) : null}
                    <span>{t("mount.startedAt", { time: mount.started_at })}</span>
                  </div>
                </div>
                <div className="row gap-sm">
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => void openLocation(mount.mount_point)}
                  >
                    <ExternalLinkIcon size={14} />
                    {t("detail.overview.openMount")}
                  </Button>
                  <Button
                    size="sm"
                    variant="ghost"
                    onClick={() => void unmount(mount.mount_id)}
                  >
                    {t("common.unmount")}
                  </Button>
                </div>
              </div>
            ))}
          </div>
        )}
        {error ? (
          <div className="form-error mt-sm" role="alert">
            {error}
          </div>
        ) : null}
      </section>
    </div>
  );
}
