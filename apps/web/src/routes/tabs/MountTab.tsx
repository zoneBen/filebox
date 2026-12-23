import { useState } from "react";

import { openLocalPath } from "../../api/native";
import { toApiError } from "../../api/transport";
import type { VaultSummary } from "../../api/types";
import { Badge } from "../../components/ui/Badge";
import { Button } from "../../components/ui/Button";
import { DriveIcon, ExternalLinkIcon } from "../../components/ui/Icons";
import { MountDriverBanner } from "../../components/mount/MountDriverBanner";
import { useI18n } from "../../i18n";
import { useUiStore } from "../../stores/ui";
import { useVaultsStore } from "../../stores/vaults";

interface MountTabProps {
  vault: VaultSummary;
  onMount: () => void;
}

export function MountTab({ vault, onMount }: MountTabProps) {
  const { t, errorText } = useI18n();
  const addToast = useUiStore((state) => state.addToast);
  const unmountVault = useVaultsStore((state) => state.unmountVault);
  const [error, setError] = useState<string | null>(null);

  const openLocation = async (path: string) => {
    const ok = await openLocalPath(path);
    if (!ok) {
      addToast({ level: "error", title: t("common.error"), message: t("errors.OPEN_PATH_FAILED") });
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
      <MountDriverBanner showWhenInstalled />
      <section className="panel">
        <div className="panel-header">
          <div>
            <h2 className="panel-title">{t("detail.tabs.mount")}</h2>
            <p className="panel-subtitle">{t("mount.body")}</p>
          </div>
          {vault.mounts.length === 0 ? (
            <Button
              variant="primary"
              onClick={onMount}
              disabled={vault.locked}
              title={vault.locked ? t("mount.lockedHint") : undefined}
            >
              <DriveIcon size={15} />
              {t("detail.mount.add")}
            </Button>
          ) : null}
        </div>

        {vault.locked ? (
          <div className="hint-box mb-md">{t("mount.lockedHint")}</div>
        ) : null}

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
                    <Badge tone={mount.read_only ? "warning" : "info"}>
                      {mount.read_only ? t("mount.readOnlyBadge") : t("vaults.status.mounted")}
                    </Badge>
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
                    {t("vaults.openLocation")}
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

      <div className="hint-box">{t("detail.mount.driverTip")}</div>
    </div>
  );
}
