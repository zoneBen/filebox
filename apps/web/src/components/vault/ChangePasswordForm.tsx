import { useState, type FormEvent } from "react";

import { getTransport, toApiError } from "../../api/transport";
import type { VaultSummary } from "../../api/types";
import { useI18n } from "../../i18n";
import { useUiStore } from "../../stores/ui";
import { Button } from "../ui/Button";
import { Field } from "../ui/Field";

interface ChangePasswordFormProps {
  vault: VaultSummary;
}

export function ChangePasswordForm({ vault }: ChangePasswordFormProps) {
  const { t, errorText } = useI18n();
  const addToast = useUiStore((state) => state.addToast);
  const [oldPassword, setOldPassword] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmPassword, setConfirmPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [done, setDone] = useState(false);
  const [submitting, setSubmitting] = useState(false);

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setError(null);
    setDone(false);
    if (!oldPassword) {
      setError(t("fields.oldPasswordPlaceholder"));
      return;
    }
    if (!newPassword) {
      setError(t("fields.passwordRequired"));
      return;
    }
    if (newPassword.length < 8) {
      setError(t("fields.passwordTooShort"));
      return;
    }
    if (newPassword.length > 1024) {
      setError(t("fields.passwordTooLong"));
      return;
    }
    if (newPassword !== confirmPassword) {
      setError(t("fields.passwordsMismatch"));
      return;
    }
    setSubmitting(true);
    try {
      await getTransport().call("key.change_password", {
        vault_id: vault.id,
        old_password: oldPassword,
        new_password: newPassword,
      });
      setOldPassword("");
      setNewPassword("");
      setConfirmPassword("");
      setDone(true);
      addToast({ level: "success", title: t("detail.security.changePasswordDone") });
    } catch (err) {
      const apiError = toApiError(err);
      setError(errorText(apiError.kind, apiError.message));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <form className="form-stack" onSubmit={(event) => void submit(event)}>
      <div className="form-grid">
        <Field label={t("fields.oldPassword")} htmlFor="change-old">
          <input
            id="change-old"
            className="input"
            type="password"
            autoComplete="current-password"
            value={oldPassword}
            onChange={(event) => setOldPassword(event.target.value)}
            placeholder={t("fields.oldPasswordPlaceholder")}
          />
        </Field>
        <div />
        <Field label={t("fields.newPassword")} htmlFor="change-new">
          <input
            id="change-new"
            className="input"
            type="password"
            autoComplete="new-password"
            value={newPassword}
            onChange={(event) => setNewPassword(event.target.value)}
            placeholder={t("fields.passwordPlaceholder")}
          />
        </Field>
        <Field label={t("fields.confirmPassword")} htmlFor="change-confirm">
          <input
            id="change-confirm"
            className="input"
            type="password"
            autoComplete="new-password"
            value={confirmPassword}
            onChange={(event) => setConfirmPassword(event.target.value)}
            placeholder={t("fields.confirmPasswordPlaceholder")}
          />
        </Field>
      </div>
      {error ? (
        <div className="form-error" role="alert">
          {error}
        </div>
      ) : null}
      {done ? (
        <div className="hint-box" role="status">
          {t("detail.security.changePasswordDone")}
        </div>
      ) : null}
      <div>
        <Button type="submit" variant="primary" loading={submitting}>
          {submitting ? t("changePassword.submitting") : t("detail.security.changePasswordSubmit")}
        </Button>
      </div>
    </form>
  );
}
