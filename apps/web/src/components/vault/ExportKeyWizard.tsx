import { useState, type FormEvent } from "react";

import { pickSavePath } from "../../api/native";
import { getTransport, isWebHost, toApiError } from "../../api/transport";
import type { KeyExportResult, VaultSummary } from "../../api/types";
import { useI18n } from "../../i18n";
import { useUiStore } from "../../stores/ui";
import { Button } from "../ui/Button";
import { Field } from "../ui/Field";
import { CheckIcon } from "../ui/Icons";

type Protection = "passphrase" | "none";

interface ExportKeyWizardProps {
  vault: VaultSummary;
  onDone?: (result: KeyExportResult) => void;
  onCancel?: () => void;
}

export function ExportKeyWizard({ vault, onDone, onCancel }: ExportKeyWizardProps) {
  const { t, errorText } = useI18n();
  const addToast = useUiStore((state) => state.addToast);
  const webHost = isWebHost();
  const [protection, setProtection] = useState<Protection>("passphrase");
  const [passphrase, setPassphrase] = useState("");
  const [confirmPassphrase, setConfirmPassphrase] = useState("");
  const [outputPath, setOutputPath] = useState("");
  const [riskyChecked, setRiskyChecked] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);
  const [result, setResult] = useState<KeyExportResult | null>(null);

  const browse = async () => {
    const selected = await pickSavePath(
      t("fields.outputPath"),
      `${vault.id}.fbkey`,
    );
    if (selected) {
      setOutputPath(selected);
    }
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setError(null);
    const outPath = outputPath.trim();
    if (!outPath && !webHost) {
      setError(t("fields.outputPathRequired"));
      return;
    }
    if (protection === "passphrase") {
      if (!passphrase) {
        setError(t("fields.passphraseRequired"));
        return;
      }
      if (passphrase.length < 8) {
        setError(t("fields.passphraseTooShort"));
        return;
      }
      if (passphrase.length > 1024) {
        setError(t("fields.passphraseTooLong"));
        return;
      }
      if (passphrase !== confirmPassphrase) {
        setError(t("fields.passphraseMismatch"));
        return;
      }
    } else if (!riskyChecked) {
      setError(t("export.confirmRisk"));
      return;
    }
    setSubmitting(true);
    try {
      const exported = await getTransport().call<KeyExportResult>("key.export", {
        vault_id: vault.id,
        out_path: outPath,
        protection,
        passphrase: protection === "passphrase" ? passphrase : null,
        confirm_insecure: protection === "none",
      });
      setResult(exported);
      setPassphrase("");
      setConfirmPassphrase("");
      addToast({ level: "success", title: t("toast.keyExported"), message: exported.path });
      onDone?.(exported);
    } catch (err) {
      const apiError = toApiError(err);
      setError(errorText(apiError.kind, apiError.message));
    } finally {
      setSubmitting(false);
    }
  };

  if (result) {
    return (
      <div className="export-steps">
        <div className="key-result" role="status">
          <div className="row gap-sm">
            <CheckIcon />
            <strong>{t("export.doneTitle")}</strong>
          </div>
          <div>
            <div className="eyebrow">{t("export.donePath")}</div>
            <div className="mono">{result.path}</div>
          </div>
          <div>
            <div className="eyebrow">{t("export.doneChecksum")}</div>
            <div className="mono">{result.checksum}</div>
          </div>
        </div>
        <p className="field-hint">{t("export.doneReminder")}</p>
        <div>
          <Button variant="secondary" onClick={() => setResult(null)}>
            {t("export.another")}
          </Button>
        </div>
      </div>
    );
  }

  return (
    <form className="form-stack" onSubmit={(event) => void submit(event)}>
      <div className="hint-box danger">
        <strong>{t("export.warningTitle")}</strong>
        <div className="mt-sm">{t("export.warningBody")}</div>
      </div>

      <div className="field">
        <span className="field-label">{t("fields.protection")}</span>
        <div className="segmented" role="radiogroup" aria-label={t("export.protectionLabel")}>
          <button
            type="button"
            role="radio"
            aria-checked={protection === "passphrase"}
            className="segmented-option"
            onClick={() => setProtection("passphrase")}
          >
            <strong>{t("export.protection.passphrase")}</strong>
            <div className="field-hint">{t("export.protection.passphraseHint")}</div>
          </button>
          <button
            type="button"
            role="radio"
            aria-checked={protection === "none"}
            className="segmented-option"
            onClick={() => setProtection("none")}
          >
            <strong>{t("export.protection.none")}</strong>
            <div className="field-hint">{t("export.protection.noneHint")}</div>
          </button>
        </div>
      </div>

      {protection === "passphrase" ? (
        <div className="form-grid">
          <Field label={t("fields.passphrase")} htmlFor="export-passphrase">
            <input
              id="export-passphrase"
              className="input"
              type="password"
              autoComplete="new-password"
              value={passphrase}
              maxLength={1024}
              onChange={(event) => setPassphrase(event.target.value)}
              placeholder={t("fields.passphrasePlaceholder")}
            />
          </Field>
          <Field label={t("fields.confirmPassphrase")} htmlFor="export-passphrase-confirm">
            <input
              id="export-passphrase-confirm"
              className="input"
              type="password"
              autoComplete="new-password"
              value={confirmPassphrase}
              onChange={(event) => setConfirmPassphrase(event.target.value)}
              placeholder={t("fields.confirmPassphrase")}
            />
          </Field>
        </div>
      ) : (
        <div className="form-stack">
          <div className="hint-box danger">
            <strong>{t("export.noneWarningTitle")}</strong>
            <div className="mt-sm">{t("export.noneWarningBody")}</div>
          </div>
          <label className="checkbox-row">
            <input
              type="checkbox"
              checked={riskyChecked}
              onChange={(event) => setRiskyChecked(event.target.checked)}
            />
            <span>{t("export.confirmRisk")}</span>
          </label>
        </div>
      )}

      <Field
        label={t("fields.outputPath")}
        htmlFor="export-path"
        error={error ?? undefined}
        hint={webHost ? t("export.webPathHint") : undefined}
      >
        <div className="input-group">
          <input
            id="export-path"
            className="input"
            value={outputPath}
            aria-invalid={Boolean(error)}
            onChange={(event) => setOutputPath(event.target.value)}
            placeholder={
              webHost
                ? t("export.defaultPathPlaceholder")
                : t("fields.outputPathPlaceholder")
            }
          />
          {!webHost ? (
            <Button variant="secondary" onClick={() => void browse()}>
              {t("common.browse")}
            </Button>
          ) : null}
        </div>
      </Field>

      <div className="dialog-footer" style={{ padding: "6px 0 0", borderTop: "none" }}>
        {onCancel ? (
          <Button variant="ghost" onClick={onCancel} disabled={submitting}>
            {t("common.cancel")}
          </Button>
        ) : null}
        <Button type="submit" variant="primary" loading={submitting}>
          {submitting ? t("export.submitting") : t("export.submit")}
        </Button>
      </div>
    </form>
  );
}
