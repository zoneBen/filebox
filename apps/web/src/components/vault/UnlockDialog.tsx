import { useEffect, useState, type FormEvent } from "react";

import { toApiError } from "../../api/transport";
import type { VaultSummary } from "../../api/types";
import { useI18n } from "../../i18n";
import { useUiStore } from "../../stores/ui";
import { useVaultsStore } from "../../stores/vaults";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { Field } from "../ui/Field";

interface UnlockDialogProps {
  vault: VaultSummary | null;
  onClose: () => void;
  onUnlocked?: (vault: VaultSummary) => void;
}

export function UnlockDialog({ vault, onClose, onUnlocked }: UnlockDialogProps) {
  const { t, errorText } = useI18n();
  const addToast = useUiStore((state) => state.addToast);
  const unlockVault = useVaultsStore((state) => state.unlockVault);
  const [password, setPassword] = useState("");
  const [remember, setRemember] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  useEffect(() => {
    setPassword("");
    setRemember(false);
    setError(null);
    setSubmitting(false);
  }, [vault?.id]);

  if (!vault) {
    return null;
  }

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    if (!password) {
      setError(t("fields.passwordRequired"));
      return;
    }
    setSubmitting(true);
    setError(null);
    try {
      await unlockVault(vault.id, password, remember);
      setPassword("");
      addToast({ level: "success", title: t("toast.unlocked"), message: vault.name });
      onUnlocked?.(vault);
      onClose();
    } catch (err) {
      const apiError = toApiError(err);
      setError(errorText(apiError.kind, apiError.message));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <Dialog open={Boolean(vault)} title={t("unlock.title")} onClose={onClose}>
      <form className="form-stack" onSubmit={(event) => void submit(event)}>
        <p className="muted">{t("unlock.body", { name: vault.name })}</p>
        <Field label={t("fields.password")} htmlFor="unlock-password" error={error ?? undefined}>
          <input
            id="unlock-password"
            className="input"
            type="password"
            autoComplete="current-password"
            autoFocus
            value={password}
            aria-invalid={Boolean(error)}
            onChange={(event) => setPassword(event.target.value)}
            placeholder={t("fields.passwordPlaceholder")}
          />
        </Field>
        <label className="checkbox-row">
          <input
            type="checkbox"
            checked={remember}
            onChange={(event) => setRemember(event.target.checked)}
          />
          <span>
            {t("fields.rememberPassword")}
            <br />
            <span className="field-hint">{t("fields.rememberUnavailable")}</span>
          </span>
        </label>
        <div className="dialog-footer" style={{ padding: "8px 0 0", borderTop: "none" }}>
          <Button variant="ghost" onClick={onClose} disabled={submitting}>
            {t("common.cancel")}
          </Button>
          <Button type="submit" variant="primary" loading={submitting}>
            {submitting ? t("unlock.submitting") : t("common.unlock")}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}
