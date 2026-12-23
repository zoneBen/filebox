import { useEffect, useState, type KeyboardEvent } from "react";
import { Link, useNavigate, useParams } from "react-router-dom";

import type { VaultSummary } from "../api/types";
import { MountDialog } from "../components/mount/MountDialog";
import { Badge } from "../components/ui/Badge";
import { Button } from "../components/ui/Button";
import {
  ArrowLeftIcon,
  DriveIcon,
  LockIcon,
  UnlockIcon,
} from "../components/ui/Icons";
import { UnlockDialog } from "../components/vault/UnlockDialog";
import { useI18n } from "../i18n";
import { useVaultsStore } from "../stores/vaults";
import { MountTab } from "./tabs/MountTab";
import { OverviewTab } from "./tabs/OverviewTab";
import { SecurityTab } from "./tabs/SecurityTab";
import { SyncTab } from "./tabs/SyncTab";

type TabId = "overview" | "mount" | "security" | "sync";
const TABS: TabId[] = ["overview", "mount", "security", "sync"];

function StatusBadges({ vault }: { vault: VaultSummary }) {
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
        {t("vaults.status.mounted")} · {vault.mounts.length}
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

export function VaultDetailPage() {
  const { t } = useI18n();
  const { vaultId } = useParams<{ vaultId: string }>();
  const navigate = useNavigate();
  const vaults = useVaultsStore((state) => state.vaults);
  const initialized = useVaultsStore((state) => state.initialized);
  const refresh = useVaultsStore((state) => state.refresh);
  const [tab, setTab] = useState<TabId>("overview");
  const [unlockTarget, setUnlockTarget] = useState<VaultSummary | null>(null);
  const [mountTarget, setMountTarget] = useState<VaultSummary | null>(null);

  useEffect(() => {
    if (!initialized) {
      void refresh();
    }
  }, [initialized, refresh]);

  const vault = vaults.find((item) => item.id === vaultId);

  if (!initialized) {
    return (
      <div className="page">
        <div className="loading-block">
          <div className="skeleton" style={{ width: "40%" }} />
          <div className="skeleton" style={{ width: "70%" }} />
        </div>
      </div>
    );
  }

  if (!vault) {
    return (
      <div className="page">
        <Link to="/" className="back-link">
          <ArrowLeftIcon />
          {t("nav.back")}
        </Link>
        <div className="panel mt-md">
          <h1 className="panel-title">{t("vaults.notFound")}</h1>
          <p className="panel-subtitle">{t("vaults.notFoundHint")}</p>
          <Button className="mt-md" variant="primary" onClick={() => navigate("/")}>
            {t("nav.back")}
          </Button>
        </div>
      </div>
    );
  }

  const onTabKeyDown = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    if (event.key !== "ArrowRight" && event.key !== "ArrowLeft") {
      return;
    }
    event.preventDefault();
    const nextIndex =
      event.key === "ArrowRight"
        ? (index + 1) % TABS.length
        : (index - 1 + TABS.length) % TABS.length;
    const nextTab = TABS[nextIndex];
    setTab(nextTab);
    const parent = event.currentTarget.parentElement;
    const button = parent?.querySelectorAll<HTMLButtonElement>('[role="tab"]')[nextIndex];
    button?.focus();
  };

  return (
    <div className="page">
      <header className="detail-header">
        <Link to="/" className="back-link">
          <ArrowLeftIcon />
          {t("nav.vaults")}
        </Link>
        <div className="row-between wrap">
          <div className="detail-title-row">
            <h1 className="detail-title">{vault.name}</h1>
            <StatusBadges vault={vault} />
          </div>
          <div className="page-actions">
            {vault.locked ? (
              <Button variant="primary" onClick={() => setUnlockTarget(vault)}>
                <UnlockIcon size={15} />
                {t("common.unlock")}
              </Button>
            ) : vault.mounts.length === 0 ? (
              <Button variant="primary" onClick={() => setMountTarget(vault)}>
                <DriveIcon size={15} />
                {t("common.mount")}
              </Button>
            ) : null}
          </div>
        </div>
      </header>

      <div className="tabs" role="tablist" aria-label={vault.name}>
        {TABS.map((item, index) => (
          <button
            key={item}
            type="button"
            role="tab"
            id={`tab-${item}`}
            aria-selected={tab === item}
            aria-controls={`panel-${item}`}
            tabIndex={tab === item ? 0 : -1}
            className="tab"
            onClick={() => setTab(item)}
            onKeyDown={(event) => onTabKeyDown(event, index)}
          >
            {t(`detail.tabs.${item}`)}
          </button>
        ))}
      </div>

      <div role="tabpanel" id={`panel-${tab}`} aria-labelledby={`tab-${tab}`}>
        {tab === "overview" ? (
          <OverviewTab
            vault={vault}
            onUnlock={() => setUnlockTarget(vault)}
            onMount={() => setMountTarget(vault)}
          />
        ) : null}
        {tab === "mount" ? (
          <MountTab vault={vault} onMount={() => setMountTarget(vault)} />
        ) : null}
        {tab === "security" ? (
          <SecurityTab
            key={vault.id}
            vault={vault}
            onRemoved={() => navigate("/")}
          />
        ) : null}
        {tab === "sync" ? <SyncTab vault={vault} /> : null}
      </div>

      <UnlockDialog vault={unlockTarget} onClose={() => setUnlockTarget(null)} />
      <MountDialog vault={mountTarget} onClose={() => setMountTarget(null)} />
    </div>
  );
}
