import { useEffect, useState, type FormEvent } from "react";

import { pickDirectory } from "../../api/native";
import { getTransport, isWebHost, toApiError } from "../../api/transport";
import type { MountCandidatesResult, MountInfo, VaultSummary } from "../../api/types";
import { useI18n } from "../../i18n";
import { useUiStore } from "../../stores/ui";
import { useVaultsStore } from "../../stores/vaults";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Field } from "../ui/Field";
import { MountDriverBanner } from "./MountDriverBanner";

interface MountDialogProps {
  vault: VaultSummary | null;
  onClose: () => void;
  onMounted?: (info: MountInfo) => void;
}

function isWindows(): boolean {
  return typeof navigator !== "undefined" && /windows/i.test(navigator.userAgent);
}

export function MountDialog({ vault, onClose, onMounted }: MountDialogProps) {
  const { t, errorText } = useI18n();
  const addToast = useUiStore((state) => state.addToast);
  const webHost = isWebHost();
  const mountVault = useVaultsStore((state) => state.mountVault);
  const [mountPoint, setMountPoint] = useState("");
  const [candidates, setCandidates] = useState<MountCandidatesResult | null>(null);
  const [customMode, setCustomMode] = useState(false);
  const [readOnly, setReadOnly] = useState(false);
  const [allowOther, setAllowOther] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [driverReady, setDriverReady] = useState(true);

  useEffect(() => {
    setMountPoint(vault?.last_mount_point ?? "");
    setCandidates(null);
    setCustomMode(false);
    setReadOnly(false);
    setAllowOther(false);
    setError(null);
    setSubmitting(false);
    setDriverReady(true);
    if (!vault) {
      return;
    }
    let active = true;
    void getTransport()
      .call<MountCandidatesResult>("mount.candidates", { vault_id: vault.id })
      .then((result) => {
        if (!active) return;
        setCandidates(result);
        const preferred =
          result.saved_mount_point || vault.last_mount_point || "";
        if (preferred) {
          setMountPoint(preferred);
        } else if (result.candidates.length > 0) {
          setMountPoint(result.candidates[0]);
        } else {
          setCustomMode(true);
        }
      })
      .catch(() => {
        if (!active) return;
        setCandidates({ vault_id: vault.id, platform: "unknown", candidates: [] });
        setCustomMode(true);
      });
    return () => {
      active = false;
    };
  }, [vault?.id, vault?.last_mount_point]);

  if (!vault) {
    return null;
  }

  const browse = async () => {
    const selected = await pickDirectory(t("fields.mountPoint"));
    if (selected) {
      setMountPoint(selected);
    }
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!driverReady) {
      return;
    }
    const point = mountPoint.trim();
    if (!point) {
      setError(t("fields.mountPointRequired"));
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      const info = await mountVault({
        vaultId: vault.id,
        mountPoint: point,
        readOnly,
        allowOther: isWindows() ? false : allowOther,
      });
      addToast({
        level: "success",
        title: t("toast.mounted"),
        message: t("mount.success", { point: info.mount_point }),
      });
      onMounted?.(info);
      onClose();
    } catch (err) {
      const apiError = toApiError(err);
      const base = errorText(apiError.kind, apiError.message);
      setError(
        apiError.kind === "MOUNT_DRIVER_MISSING"
          ? `${base} — ${t("mount.driverMissing")}`
          : base,
      );
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Dialog open={Boolean(vault)} title={t("mount.title")} onClose={onClose}>
      <form className="form-stack" onSubmit={(event) => void submit(event)}>
        <p className="muted">{t("mount.body")}</p>
        <MountDriverBanner
          onStatusChange={(status) => setDriverReady(!status || status.installed)}
        />
        <Field
          label={t("fields.mountPoint")}
          htmlFor="mount-point"
          hint={
            webHost
              ? t("mount.webPathHint")
              : isWindows()
                ? t("fields.mountPointPlaceholderWin")
                : t("fields.mountPointPlaceholder")
          }
          error={error ?? undefined}
        >
          {candidates === null ? (
            <select id="mount-point" className="select" disabled value="">
              <option value="">{t("common.loading")}</option>
            </select>
          ) : !customMode && candidates.candidates.length > 0 ? (
            <select
              id="mount-point"
              className="select"
              value={candidates.candidates.includes(mountPoint) ? mountPoint : candidates.candidates[0]}
              onChange={(event) => {
                const value = event.target.value;
                if (value === "__custom__") {
                  setCustomMode(true);
                  setMountPoint("");
                } else {
                  setMountPoint(value);
                }
              }}
            >
              {candidates.candidates.map((item) => (
                <option key={item} value={item}>
                  {item}
                </option>
              ))}
              <option value="__custom__">{t("fields.mountPointCustom")}</option>
            </select>
          ) : (
            <div className="input-group">
              <input
                id="mount-point"
                className="input"
                value={mountPoint}
                autoFocus
                aria-invalid={Boolean(error)}
                onChange={(event) => setMountPoint(event.target.value)}
                placeholder={
                  isWindows()
                    ? t("fields.mountPointPlaceholderWin")
                    : t("fields.mountPointPlaceholder")
                }
              />
              {candidates.candidates.length > 0 ? (
                <Button
                  variant="secondary"
                  onClick={() => {
                    setCustomMode(false);
                    setMountPoint(candidates.candidates[0]);
                  }}
                >
                  {t("fields.mountPointChoose")}
                </Button>
              ) : null}
              {!webHost ? (
                <Button variant="secondary" onClick={() => void browse()}>
                  {t("common.browse")}
                </Button>
              ) : null}
            </div>
          )}
        </Field>
        <label className="checkbox-row">
          <input
            type="checkbox"
            checked={readOnly}
            onChange={(event) => setReadOnly(event.target.checked)}
          />
          <span>
            {t("fields.readOnly")}
            <br />
            <span className="field-hint">{t("fields.readOnlyHint")}</span>
          </span>
        </label>
        {!isWindows() && (
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={allowOther}
              onChange={(event) => setAllowOther(event.target.checked)}
            />
            <span>{t("fields.allowOther")}</span>
          </label>
        )}
        <div className="dialog-footer" style={{ padding: "8px 0 0", borderTop: "none" }}>
          <Button variant="ghost" onClick={onClose} disabled={submitting}>
            {t("common.cancel")}
          </Button>
          <Button
            type="submit"
            variant="primary"
            loading={submitting}
            disabled={!driverReady}
          >
            {submitting ? t("mount.submitting") : t("common.mount")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
