import { useEffect, useMemo, useState } from "react";
import { Link, Navigate } from "react-router-dom";

import { openLocalPath } from "../api/native";
import { toApiError } from "../api/transport";
import type { VaultSummary } from "../api/types";
import { Badge } from "../components/ui/Badge";
import { Button } from "../components/ui/Button";
import {
  DriveIcon,
  ExternalLinkIcon,
  FolderIcon,
  LockIcon,
  PlusIcon,
  SearchIcon,
  UnlockIcon,
} from "../components/ui/Icons";
import { MountDialog } from "../components/mount/MountDialog";
import { UnlockDialog } from "../components/vault/UnlockDialog";
import { useI18n } from "../i18n";
import { useUiStore } from "../stores/ui";
import { useVaultsStore } from "../stores/vaults";
import { formatBytes, formatDate } from "../utils/format";

function VaultBadges({ vault }: { vault: VaultSummary }) {
  const { t } = useI18n();
  if (vault.locked) {
    return (
      <Badge tone="neutral">
        <LockIcon size={12} />
        {t("vaults.status.locked")}
      </Badge>
    );
  }
  if (vault.mounts.length > 0) {
    return (
      <Badge tone="info">
        <DriveIcon size={12} />
        {t("vaults.status.mounted")} · {vault.mounts[0].mount_point}
      </Badge>
    );
  }
  return (
    <Badge tone="success">
      <UnlockIcon size={12} />
      {t("vaults.status.unlocked")}
    </Badge>
  );
}

export function VaultListPage() {
  const { t, errorText } = useI18n();
  const language = useUiStore((state) => state.language);
  const addToast = useUiStore((state) => state.addToast);
  const vaults = useVaultsStore((state) => state.vaults);
  const loading = useVaultsStore((state) => state.loading);
  const initialized = useVaultsStore((state) => state.initialized);
  const error = useVaultsStore((state) => state.error);
  const refresh = useVaultsStore((state) => state.refresh);
  const unmountVault = useVaultsStore((state) => state.unmountVault);
  const usageByVault = useVaultsStore((state) => state.usageByVault);
  const loadUsage = useVaultsStore((state) => state.loadUsage);
  const [search, setSearch] = useState("");
  const [unlockTarget, setUnlockTarget] = useState<VaultSummary | null>(null);
  const [mountTarget, setMountTarget] = useState<VaultSummary | null>(null);

  useEffect(() => {
    if (!initialized) {
      void refresh();
    }
  }, [initialized, refresh]);

  useEffect(() => {
    if (!initialized) return;
    for (const vault of vaults) {
      if (!usageByVault[vault.id]) {
        void loadUsage(vault.id);
      }
    }
  }, [initialized, vaults, usageByVault, loadUsage]);

  const openMountedPath = async (path: string) => {
    const ok = await openLocalPath(path);
    if (!ok) {
      addToast({ level: "error", title: t("common.error"), message: t("errors.OPEN_PATH_FAILED") });
    }
  };

  const filtered = useMemo(() => {
    const query = search.trim().toLowerCase();
    if (!query) return vaults;
    return vaults.filter(
      (vault) =>
        vault.name.toLowerCase().includes(query) ||
        vault.storage_path.toLowerCase().includes(query),
    );
  }, [search, vaults]);

  if (!initialized) {
    return (
      <div className="page">
        <div className="loading-block" aria-label={t("common.loading")}>
          <div className="skeleton" style={{ width: "36%" }} />
          <div className="skeleton" style={{ width: "68%" }} />
          <div className="skeleton" style={{ width: "52%" }} />
        </div>
      </div>
    );
  }

  if (vaults.length === 0) {
    if (error && !loading) {
      return (
        <div className="page">
          <div className="panel">
            <h1 className="panel-title">{t("common.error")}</h1>
            <p className="panel-subtitle">
              {errorText(error.kind, error.message)}
            </p>
            <Button className="mt-md" variant="primary" onClick={() => void refresh()}>
              {t("common.retry")}
            </Button>
          </div>
        </div>
      );
    }
    return <Navigate to="/onboarding" replace />;
  }

  const unmountAll = async (vault: VaultSummary) => {
    try {
      for (const mount of vault.mounts) {
        await unmountVault(mount.mount_id);
      }
      addToast({ level: "success", title: t("toast.unmounted"), message: vault.name });
    } catch (err) {
      const apiError = toApiError(err);
      addToast({
        level: "error",
        title: t("common.error"),
        message: errorText(apiError.kind, apiError.message),
      });
    }
  };

  return (
    <div className="page">
      <header className="page-header">
        <div>
          <div className="eyebrow">VAULT INDEX</div>
          <h1 className="page-title">{t("vaults.title")}</h1>
          <p className="page-subtitle">{t("vaults.subtitle")}</p>
        </div>
        <div className="page-actions">
          <Link to="/onboarding" className="btn btn-primary">
            <PlusIcon size={16} />
            {t("vaults.add")}
          </Link>
        </div>
      </header>

      <div className="vault-toolbar">
        <div className="search-wrap">
          <SearchIcon size={15} />
          <input
            className="input"
            type="search"
            value={search}
            onChange={(event) => setSearch(event.target.value)}
            placeholder={t("vaults.search")}
            aria-label={t("vaults.search")}
          />
        </div>
        <span className="vault-count">{t("vaults.count", { count: vaults.length })}</span>
      </div>

      {filtered.length === 0 ? (
        <div className="empty-state">
          <strong>{t("vaults.empty.search")}</strong>
          <p>{t("vaults.empty.searchHint")}</p>
        </div>
      ) : (
        <div className="vault-list">
          {filtered.map((vault) => (
            <article key={vault.id} className="vault-row" data-testid={`vault-row-${vault.id}`}>
              <span className="vault-emblem" aria-hidden="true">
                <FolderIcon size={20} />
              </span>
              <div className="vault-main">
                <div className="vault-title-line">
                  <span className="vault-name">{vault.name}</span>
                  <VaultBadges vault={vault} />
                </div>
                <div className="vault-path" title={vault.storage_path}>
                  {vault.storage_path}
                </div>
                <div className="vault-meta">
                  <span>
                    {t("vaults.created", {
                      date: formatDate(vault.created_at, language),
                    })}
                  </span>
                  {usageByVault[vault.id] ? (
                    <span>· {formatBytes(usageByVault[vault.id].total_bytes, language)}</span>
                  ) : null}
                  {vault.mounts.length > 0 ? (
                    <span>· {t("vaults.mountsCount", { count: vault.mounts.length })}</span>
                  ) : null}
                </div>
              </div>
              <div className="vault-actions">
                {vault.locked ? (
                  <Button
                    size="sm"
                    variant="secondary"
                    onClick={() => setUnlockTarget(vault)}
                  >
                    <UnlockIcon size={14} />
                    {t("common.unlock")}
                  </Button>
                ) : vault.mounts.length === 0 ? (
                  <Button size="sm" variant="secondary" onClick={() => setMountTarget(vault)}>
                    <DriveIcon size={14} />
                    {t("common.mount")}
                  </Button>
                ) : (
                  <>
                    <Button
                      size="sm"
                      variant="secondary"
                      onClick={() => void openMountedPath(vault.mounts[0].mount_point)}
                    >
                      <ExternalLinkIcon size={14} />
                      {t("vaults.openLocation")}
                    </Button>
                    <Button
                      size="sm"
                      variant="ghost"
                      onClick={() => void unmountAll(vault)}
                    >
                      {t("common.unmount")}
                    </Button>
                  </>
                )}
                <Link to={`/vault/${vault.id}`} className="btn btn-ghost btn-sm">
                  {t("vaults.details")}
                </Link>
              </div>
            </article>
          ))}
        </div>
      )}

      <UnlockDialog
        vault={unlockTarget}
        onClose={() => setUnlockTarget(null)}
      />
      <MountDialog
        vault={mountTarget}
        onClose={() => setMountTarget(null)}
      />
    </div>
  );
}
