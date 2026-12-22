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

export function SecurityTab({ vault, onRemoved }: SecurityTabProps) {
  const { t, errorText } = useI18n();
  const addToast = useUiStore((state) => state.addToast);
  const lockVault = useVaultsStore((state) => state.lockVault);
  const removeVault = useVaultsStore((state) => state.removeVault);
  const [lockError, setLockError] = useState<string | null>(null);
  const [locking, setLocking] = useState(false);
  const [removeOpen, setRemoveOpen] = useState(false);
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
      setRemoveOpen(false);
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
            <h2 className="panel-title">{t("detail.security.changePassword")}</h2>
            <p className="panel-subtitle">{t("detail.security.changePasswordHint")}</p>
          </div>
        </div>
        <ChangePasswordForm vault={vault} />
      </section>

      <section className="panel">
        <div className="panel-header">
          <div>
            <h2 className="panel-title">{t("detail.security.exportKey")}</h2>
            <p className="panel-subtitle">{t("detail.security.exportKeyHint")}</p>
          </div>
          <KeyIcon />
        </div>
        <ExportKeyWizard vault={vault} />
      </section>

      <section className="panel">
        <div className="panel-header">
          <div>
            <h2 className="panel-title">{t("detail.security.lock")}</h2>
            <p className="panel-subtitle">{t("lock.confirmBody")}</p>
          </div>
          <Button
            variant="secondary"
            onClick={() => void lock()}
            disabled={lockDisabled}
            loading={locking}
            title={lockDisabled ? t("lock.disabledMounted") : undefined}
          >
            <LockIcon size={15} />
            {t("detail.security.lock")}
          </Button>
        </div>
        {vault.mounts.length > 0 ? (
          <div className="hint-box">{t("lock.mountedHint")}</div>
        ) : null}
        {lockError ? (
          <div className="form-error mt-sm" role="alert">
            {lockError}
          </div>
        ) : null}
      </section>

      <section className="panel danger-zone">
        <div className="panel-header">
          <div>
            <h2 className="panel-title">{t("detail.security.dangerZone")}</h2>
            <p className="panel-subtitle">{t("detail.security.removeHint")}</p>
          </div>
          <Button
            variant="danger-ghost"
            onClick={() => {
              setDeleteData(false);
              setRemoveError(null);
              setRemoveOpen(true);
            }}
          >
            <TrashIcon />
            {t("detail.security.remove")}
          </Button>
        </div>
      </section>

      <Dialog
        open={removeOpen}
        title={t("remove.title")}
        onClose={() => setRemoveOpen(false)}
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
            <Button variant="ghost" onClick={() => setRemoveOpen(false)} disabled={removing}>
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
