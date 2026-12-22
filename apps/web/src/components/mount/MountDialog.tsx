import { useEffect, useState, type FormEvent } from "react";

import { pickDirectory } from "../../api/native";
import { isWebHost, toApiError } from "../../api/transport";
import type { MountInfo, VaultSummary } from "../../api/types";
import { useI18n } from "../../i18n";
import { useUiStore } from "../../stores/ui";
import { useVaultsStore } from "../../stores/vaults";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Field } from "../ui/Field";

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
  const [readOnly, setReadOnly] = useState(false);
  const [allowOther, setAllowOther] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    setMountPoint("");
    setReadOnly(false);
    setAllowOther(false);
    setError(null);
    setSubmitting(false);
  }, [vault?.id]);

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
            {!webHost ? (
              <Button variant="secondary" onClick={() => void browse()}>
                {t("common.browse")}
              </Button>
            ) : null}
          </div>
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
          <Button type="submit" variant="primary" loading={submitting}>
            {submitting ? t("mount.submitting") : t("common.mount")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
