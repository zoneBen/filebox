import { useState } from "react";

import { useI18n } from "../../i18n";
import { useConfigStore } from "../../stores/config";
import { useConnectionStore } from "../../stores/connection";
import { useVaultsStore } from "../../stores/vaults";
import { Button } from "../ui/Button";

export function ConnectionBanner() {
  const { t } = useI18n();
  const status = useConnectionStore((state) => state.status);
  const error = useConnectionStore((state) => state.error);
  const check = useConnectionStore((state) => state.check);
  const [checking, setChecking] = useState(false);

  if (status === "connected") {
    return null;
  }

  const retry = async () => {
    setChecking(true);
    try {
      const ok = await check();
      if (ok) {
        await Promise.all([
          useVaultsStore.getState().refresh(),
          useConfigStore.getState().load(),
        ]);
      }
    } finally {
      setChecking(false);
    }
  };

  return (
    <div className="connection-banner" role="alert">
      <span className="banner-dot" aria-hidden="true" />
      <div className="banner-copy">
        <strong>{t("connection.banner.title")}</strong>
        <span>
          {t("connection.banner.detail")}
          {error ? ` (${error})` : ""}
        </span>
      </div>
      <Button
        variant="secondary"
        size="sm"
        className="banner-action"
        loading={checking}
        onClick={() => void retry()}
      >
        {checking ? t("connection.banner.checking") : t("connection.banner.retry")}
      </Button>
    </div>
  );
}
