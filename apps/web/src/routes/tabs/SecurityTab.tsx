import { useState, type FormEvent } from "react";

import { toApiError } from "../../api/transport";
import type { VaultSummary } from "../../api/types";
import { Button } from "../../components/ui/Button";
import { Dialog } from "../../components/ui/Dialog";
import { KeyIcon, LockIcon, TrashIcon } from "../../components/ui/Icons";
import { ChangePasswordForm } from "../../components/vault/ChangePasswordForm";
import { ExportKeyWizard } from "../../components/vault/ExportKeyWizard";
import { useI18n } from "../../i18n";
import { useUiStore } from "../../stores/ui";
import { useVaultsStore } from "../../stores/vaults";

interface SecurityTabProps {
  vault: VaultSummary;
  onRemoved: () => void;
}

type SecurityDialog = "password" | "export" | "remove" | null;

export function SecurityTab({ vault, onRemoved }: SecurityTabProps) {
  const { t, errorText } = useI18n();
  const addToast = useUiStore((state) => state.addToast);
  const lockVault = useVaultsStore((state) => state.lockVault);
  const removeVault = useVaultsStore((state) => state.removeVault);
  const [dialog, setDialog] = useState<SecurityDialog>(null);
  const [lockError, setLockError] = useState<string | null>(null);
  const [locking, setLocking] = useState(false);
  const [deleteData, setDeleteData] = useState(false);
  const [removeError, setRemoveError] = useState<string | null>(null);
  const [removing, setRemoving] = useState(false);

  const lock = async () => {
    setLockError(null);
    setLocking(true);
    try {
      await lockVault(vault.id);
      addToast({ level: "success", title: t("toast.locked"), message: vault.name });
    } catch (err) {
      const apiError = toApiError(err);
      setLockError(errorText(apiError.kind, apiError.message));
    } finally {
      setLocking(false);
    }
  };

  const submitRemove = async (event: FormEvent) => {
    event.preventDefault();
    setRemoveError(null);
    setRemoving(true);
    try {
      await removeVault(vault.id, deleteData);
      addToast({ level: "success", title: t("toast.vaultRemoved"), message: vault.name });
      setDialog(null);
      onRemoved();
    } catch (err) {
      const apiError = toApiError(err);
      setRemoveError(errorText(apiError.kind, apiError.message));
    } finally {
      setRemoving(false);
    }
  };

  const lockDisabled = vault.locked || vault.mounts.length > 0;

  return (
    <div className="section-stack">
      <section className="panel">
        <div className="panel-header">
          <div>
            <h2 className="panel-title">{t("detail.security.title")}</h2>
            <p className="panel-subtitle">{t("detail.security.subtitle")}</p>
          </div>
        </div>

        <div className="security-action-list">
          <div className="security-action-row">
            <span className="security-action-icon" aria-hidden="true">
              <KeyIcon size={18} />
            </span>
            <div className="security-action-copy">
              <strong>{t("detail.security.changePassword")}</strong>
              <p>{t("detail.security.changePasswordHint")}</p>
            </div>
            <Button variant="secondary" size="sm" onClick={() => setDialog("password")}>
              {t("detail.security.changePassword")}
            </Button>
          </div>

          <div className="security-action-row">
            <span className="security-action-icon" aria-hidden="true">
              <KeyIcon size={18} />
            </span>
            <div className="security-action-copy">
              <strong>{t("detail.security.exportKey")}</strong>
              <p>{t("detail.security.exportKeyHint")}</p>
            </div>
            <Button variant="secondary" size="sm" onClick={() => setDialog("export")}>
              {t("detail.security.exportKey")}
            </Button>
          </div>

          <div className="security-action-row">
            <span className="security-action-icon" aria-hidden="true">
              <LockIcon size={18} />
            </span>
            <div className="security-action-copy">
              <strong>{t("detail.security.lock")}</strong>
              <p>
                {vault.mounts.length > 0 ? t("lock.mountedHint") : t("lock.confirmBody")}
              </p>
              {lockError ? (
                <div className="form-error mt-sm" role="alert">
                  {lockError}
                </div>
              ) : null}
            </div>
            <Button
              variant="secondary"
              size="sm"
              onClick={() => void lock()}
              disabled={lockDisabled}
              loading={locking}
              title={lockDisabled ? t("lock.disabledMounted") : undefined}
            >
              <LockIcon size={14} />
              {t("detail.security.lock")}
            </Button>
          </div>

          <div className="security-action-row danger">
            <span className="security-action-icon" aria-hidden="true">
              <TrashIcon size={18} />
            </span>
            <div className="security-action-copy">
              <strong>{t("detail.security.remove")}</strong>
              <p>{t("detail.security.removeHint")}</p>
            </div>
            <Button
              variant="danger-ghost"
              size="sm"
              onClick={() => {
                setDeleteData(false);
                setRemoveError(null);
                setDialog("remove");
              }}
            >
              <TrashIcon size={14} />
              {t("detail.security.remove")}
            </Button>
          </div>
        </div>
      </section>

      <Dialog
        open={dialog === "password"}
        title={t("detail.security.changePassword")}
        onClose={() => setDialog(null)}
      >
        <div className="form-stack">
          <p className="muted">{t("detail.security.changePasswordHint")}</p>
          <ChangePasswordForm vault={vault} />
        </div>
      </Dialog>

      <Dialog
        open={dialog === "export"}
        title={t("export.title")}
        onClose={() => setDialog(null)}
        wide
      >
        <ExportKeyWizard vault={vault} onCancel={() => setDialog(null)} />
      </Dialog>

      <Dialog
        open={dialog === "remove"}
        title={t("remove.title")}
        onClose={() => setDialog(null)}
      >
        <form className="form-stack" onSubmit={(event) => void submitRemove(event)}>
          <p>{t("remove.body", { name: vault.name })}</p>
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={deleteData}
              onChange={(event) => setDeleteData(event.target.checked)}
            />
            <span>{t("remove.deleteData")}</span>
          </label>
          {removeError ? (
            <div className="form-error" role="alert">
              {removeError}
            </div>
          ) : null}
          <div className="dialog-footer" style={{ padding: "8px 0 0", borderTop: "none" }}>
            <Button variant="ghost" onClick={() => setDialog(null)} disabled={removing}>
              {t("common.cancel")}
            </Button>
            <Button type="submit" variant="danger" loading={removing}>
              {removing ? t("remove.submitting") : t("common.remove")}
            </Button>
          </div>
        </form>
      </Dialog>
    </div>
  );
}
