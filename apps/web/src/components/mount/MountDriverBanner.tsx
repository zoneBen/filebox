import { useEffect, useRef, useState } from "react";

import {
  getMountDriverStatus,
  installMountDriver,
  type MountDriverStatus,
} from "../../api/native";
import { useI18n } from "../../i18n";
import { Button } from "../ui/Button";

interface MountDriverBannerProps {
  /** Keep showing the banner (as a status row) after the driver is installed. */
  showWhenInstalled?: boolean;
  onStatusChange?: (status: MountDriverStatus | null) => void;
}

export function MountDriverBanner({
  showWhenInstalled = false,
  onStatusChange,
}: MountDriverBannerProps) {
  const { t } = useI18n();
  const [status, setStatus] = useState<MountDriverStatus | null>(null);
  const [installing, setInstalling] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const callbackRef = useRef(onStatusChange);
  callbackRef.current = onStatusChange;

  useEffect(() => {
    let active = true;
    void getMountDriverStatus().then((result) => {
      if (!active) {
        return;
      }
      setStatus(result);
      callbackRef.current?.(result);
    });
    return () => {
      active = false;
    };
  }, []);

  if (!status || status.platform !== "windows") {
    return null;
  }
  if (status.installed && !showWhenInstalled && !message && !error) {
    return null;
  }

  const install = async () => {
    setInstalling(true);
    setError(null);
    setMessage(null);
    try {
      const result = await installMountDriver();
      const next: MountDriverStatus = { ...status, installed: result.installed };
      setStatus(next);
      callbackRef.current?.(next);
      if (result.reboot_required) {
        setMessage(t("mount.driver.installReboot"));
      } else if (result.installed) {
        setMessage(t("mount.driver.installSuccess"));
      }
    } catch (err) {
      const detail = err instanceof Error ? err.message : String(err);
      setError(t("mount.driver.installFailed", { detail }));
    } finally {
      setInstalling(false);
    }
  };

  return (
    <div
      className={`driver-banner ${status.installed ? "driver-banner-ok" : "driver-banner-missing"}`}
      role="status"
    >
      <div className="driver-banner-copy">
        <strong>{t("mount.driver.title")}</strong>
        <span>
          {status.installed
            ? t("mount.driver.installed")
            : status.bundled
              ? t("mount.driver.missing")
              : t("mount.driver.bundleMissing")}
        </span>
      </div>
      {!status.installed && status.bundled ? (
        <Button
          size="sm"
          variant="primary"
          loading={installing}
          onClick={() => void install()}
        >
          {installing ? t("mount.driver.installing") : t("mount.driver.install")}
        </Button>
      ) : null}
      {message ? <div className="driver-banner-message">{message}</div> : null}
      {error ? (
        <div className="form-error driver-banner-message" role="alert">
          {error}
        </div>
      ) : null}
    </div>
  );
}
