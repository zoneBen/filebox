import { useState, type FormEvent } from "react";
import { Link, useNavigate } from "react-router-dom";

import { pickDirectory, pickKeyFile } from "../api/native";
import { isWebHost, toApiError } from "../api/transport";
import type { KdfParams, VaultSummary } from "../api/types";
import { ExportKeyWizard } from "../components/vault/ExportKeyWizard";
import { Button } from "../components/ui/Button";
import { Dialog } from "../components/ui/Dialog";
import { Field } from "../components/ui/Field";
import { ArrowLeftIcon, ShieldIcon } from "../components/ui/Icons";
import { useI18n } from "../i18n";
import { useUiStore } from "../stores/ui";
import { useVaultsStore } from "../stores/vaults";
import { passwordStrength } from "../utils/format";

type Mode = "create" | "open" | "import";

function randomSaltBase64Url(): string {
  const bytes = new Uint8Array(16);
  const cryptoApi = globalThis.crypto;
  if (cryptoApi && typeof cryptoApi.getRandomValues === "function") {
    cryptoApi.getRandomValues(bytes);
  } else {
    for (let i = 0; i < bytes.length; i += 1) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  let binary = "";
  for (const byte of bytes) {
    binary += String.fromCharCode(byte);
  }
  return btoa(binary).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/g, "");
}

interface FormProps {
  onCreated: (vault: VaultSummary) => void;
}

function CreateVaultForm({ onCreated }: FormProps) {
  const { t, errorText } = useI18n();
  const webHost = isWebHost();
  const createVault = useVaultsStore((state) => state.createVault);
  const [name, setName] = useState("");
  const [path, setPath] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [kdfMode, setKdfMode] = useState<"standard" | "strong" | "advanced">("standard");
  const [mCost, setMCost] = useState("65536");
  const [tCost, setTCost] = useState("3");
  const [pCost, setPCost] = useState("1");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const strength = passwordStrength(password);

  const browse = async () => {
    const selected = await pickDirectory(t("fields.storagePath"));
    if (selected) setPath(selected);
  };

  const buildKdf = (): KdfParams | null | { error: string } => {
    if (kdfMode === "standard") {
      return null;
    }
    let m = 131072;
    let iters = 4;
    let parallel = 1;
    if (kdfMode === "advanced") {
      m = Number.parseInt(mCost, 10);
      iters = Number.parseInt(tCost, 10);
      parallel = Number.parseInt(pCost, 10);
      if (
        !Number.isInteger(m) ||
        !Number.isInteger(iters) ||
        !Number.isInteger(parallel) ||
        m < 8 ||
        m > 1048576 ||
        iters < 1 ||
        iters > 16 ||
        parallel < 1 ||
        parallel > 16 ||
        m < 8 * parallel
      ) {
        return { error: t("create.kdf.invalid") };
      }
    }
    return {
      algorithm: "argon2id",
      m_cost_kib: m,
      t_cost: iters,
      p_cost: parallel,
      salt: randomSaltBase64Url(),
    };
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setError(null);
    if (!name.trim()) return setError(t("fields.nameRequired"));
    if (!path.trim()) return setError(t("fields.pathRequired"));
    if (!password) return setError(t("fields.passwordRequired"));
    if (password.length < 8) return setError(t("fields.passwordTooShort"));
    if (password.length > 1024) return setError(t("fields.passwordTooLong"));
    if (password !== confirm) return setError(t("fields.passwordsMismatch"));
    const kdf = buildKdf();
    if (kdf && "error" in kdf) return setError(kdf.error);
    setSubmitting(true);
    try {
      const summary = await createVault({
        name: name.trim(),
        storage_path: path.trim(),
        password,
        kdf,
      });
      setPassword("");
      setConfirm("");
      onCreated(summary);
    } catch (err) {
      const apiError = toApiError(err);
      setError(errorText(apiError.kind, apiError.message));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <form className="form-stack" onSubmit={(event) => void submit(event)} noValidate>
      <div>
        <h2 className="panel-title">{t("onboarding.create.heading")}</h2>
        <p className="panel-subtitle">{t("onboarding.create.hint")}</p>
      </div>
      <div className="form-grid">
        <Field label={t("fields.name")} htmlFor="create-name">
          <input
            id="create-name"
            className="input"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder={t("fields.namePlaceholder")}
          />
        </Field>
        <Field
          label={t("fields.storagePath")}
          htmlFor="create-path"
          hint={webHost ? t("fields.storagePathWebHint") : undefined}
        >
          <div className="input-group">
            <input
              id="create-path"
              className="input"
              value={path}
              onChange={(event) => setPath(event.target.value)}
              placeholder={t("fields.storagePathPlaceholder")}
            />
            {!webHost ? (
              <Button variant="secondary" onClick={() => void browse()}>
                {t("common.browse")}
              </Button>
            ) : null}
          </div>
        </Field>
        <Field label={t("fields.password")} htmlFor="create-password">
          <input
            id="create-password"
            className="input"
            type="password"
            autoComplete="new-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            placeholder={t("fields.passwordPlaceholder")}
          />
          {password ? (
            <div className="strength-meter">
              <div className="strength-bars" aria-hidden="true">
                {[1, 2, 3].map((bar) => (
                  <span
                    key={bar}
                    className={`strength-bar${bar <= strength.bars ? ` ${strength.level}` : ""}`}
                  />
                ))}
              </div>
              <span className="strength-label">
                {t("create.strength.label")}: {t(`create.strength.${strength.level}`)}
              </span>
            </div>
          ) : null}
        </Field>
        <Field label={t("fields.confirmPassword")} htmlFor="create-confirm">
          <input
            id="create-confirm"
            className="input"
            type="password"
            autoComplete="new-password"
            value={confirm}
            onChange={(event) => setConfirm(event.target.value)}
            placeholder={t("fields.confirmPasswordPlaceholder")}
          />
        </Field>
      </div>
      <div className="field">
        <span className="field-label">{t("create.kdf.label")}</span>
        <div className="segmented" role="radiogroup" aria-label={t("create.kdf.label")}>
          {(["standard", "strong", "advanced"] as const).map((mode) => (
            <button
              key={mode}
              type="button"
              role="radio"
              aria-checked={kdfMode === mode}
              className="segmented-option"
              onClick={() => setKdfMode(mode)}
            >
              {t(`create.kdf.${mode}`)}
            </button>
          ))}
        </div>
        {kdfMode === "advanced" ? (
          <div className="form-grid mt-sm">
            <Field label={t("create.kdf.memory")} htmlFor="kdf-m">
              <input
                id="kdf-m"
                className="input"
                type="number"
                min={8}
                max={1048576}
                value={mCost}
                onChange={(event) => setMCost(event.target.value)}
              />
            </Field>
            <Field label={t("create.kdf.iterations")} htmlFor="kdf-t">
              <input
                id="kdf-t"
                className="input"
                type="number"
                min={1}
                max={16}
                value={tCost}
                onChange={(event) => setTCost(event.target.value)}
              />
            </Field>
            <Field label={t("create.kdf.parallelism")} htmlFor="kdf-p">
              <input
                id="kdf-p"
                className="input"
                type="number"
                min={1}
                max={16}
                value={pCost}
                onChange={(event) => setPCost(event.target.value)}
              />
            </Field>
          </div>
        ) : null}
        <span className="field-hint">{t("create.kdf.note")}</span>
      </div>
      {error ? (
        <div className="form-error" role="alert">
          {error}
        </div>
      ) : null}
      <div className="row-between">
        <span />
        <Button type="submit" variant="primary" loading={submitting}>
          {submitting ? t("create.submitting") : t("common.create")}
        </Button>
      </div>
    </form>
  );
}

function OpenVaultForm() {
  const { t, errorText } = useI18n();
  const webHost = isWebHost();
  const navigate = useNavigate();
  const registerVault = useVaultsStore((state) => state.registerVault);
  const unlockVault = useVaultsStore((state) => state.unlockVault);
  const addToast = useUiStore((state) => state.addToast);
  const [name, setName] = useState("");
  const [path, setPath] = useState("");
  const [password, setPassword] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const browse = async () => {
    const selected = await pickDirectory(t("fields.storagePath"));
    if (selected) setPath(selected);
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setError(null);
    if (!path.trim()) return setError(t("fields.pathRequired"));
    if (!password) return setError(t("fields.passwordRequired"));
    setSubmitting(true);
    try {
      const summary = await registerVault({
        name: name.trim() || path.trim().split(/[\\/]/).filter(Boolean).pop() || "Vault",
        storage_path: path.trim(),
      });
      await unlockVault(summary.id, password);
      setPassword("");
      addToast({ level: "success", title: t("toast.unlocked"), message: summary.name });
      navigate(`/vault/${summary.id}`);
    } catch (err) {
      const apiError = toApiError(err);
      setError(errorText(apiError.kind, apiError.message));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <form className="form-stack" onSubmit={(event) => void submit(event)} noValidate>
      <div>
        <h2 className="panel-title">{t("onboarding.open.heading")}</h2>
        <p className="panel-subtitle">{t("onboarding.open.hint")}</p>
      </div>
      <div className="form-grid">
        <Field label={`${t("fields.name")} (${t("common.optional")})`} htmlFor="open-name">
          <input
            id="open-name"
            className="input"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder={t("fields.namePlaceholder")}
          />
        </Field>
        <Field
          label={t("fields.storagePath")}
          htmlFor="open-path"
          hint={webHost ? t("fields.storagePathWebHint") : undefined}
        >
          <div className="input-group">
            <input
              id="open-path"
              className="input"
              value={path}
              onChange={(event) => setPath(event.target.value)}
              placeholder={t("fields.storagePathPlaceholder")}
            />
            {!webHost ? (
              <Button variant="secondary" onClick={() => void browse()}>
                {t("common.browse")}
              </Button>
            ) : null}
          </div>
        </Field>
        <Field label={t("fields.password")} htmlFor="open-password">
          <input
            id="open-password"
            className="input"
            type="password"
            autoComplete="current-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            placeholder={t("fields.passwordPlaceholder")}
          />
        </Field>
      </div>
      {error ? (
        <div className="form-error" role="alert">
          {error}
        </div>
      ) : null}
      <div className="row-between">
        <span />
        <Button type="submit" variant="primary" loading={submitting}>
          {submitting ? t("register.submitting") : t("common.open")}
        </Button>
      </div>
    </form>
  );
}

function ImportKeyForm() {
  const { t, errorText } = useI18n();
  const webHost = isWebHost();
  const navigate = useNavigate();
  const importVault = useVaultsStore((state) => state.importVault);
  const addToast = useUiStore((state) => state.addToast);
  const [name, setName] = useState("");
  const [path, setPath] = useState("");
  const [keyPath, setKeyPath] = useState("");
  const [keyContent, setKeyContent] = useState<string | null>(null);
  const [keyFileName, setKeyFileName] = useState("");
  const [keyPassphrase, setKeyPassphrase] = useState("");
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [submitting, setSubmitting] = useState(false);

  const browseDir = async () => {
    const selected = await pickDirectory(t("fields.storagePath"));
    if (selected) setPath(selected);
  };
  const browseKey = async () => {
    const selected = await pickKeyFile(t("fields.keyFile"));
    if (selected) setKeyPath(selected);
  };

  const onKeyFileSelected = async (file: File | undefined) => {
    setError(null);
    if (!file) {
      setKeyContent(null);
      setKeyFileName("");
      return;
    }
    if (file.size > 1024 * 1024) {
      setError(t("fields.keyFileTooLarge"));
      setKeyContent(null);
      setKeyFileName(file.name);
      return;
    }
    try {
      const content = await file.text();
      setKeyContent(content);
      setKeyFileName(file.name);
    } catch {
      setKeyContent(null);
      setError(t("fields.keyFileReadError"));
    }
  };

  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setError(null);
    if (webHost) {
      if (!keyContent) return setError(t("fields.keyRequired"));
    } else if (!keyPath.trim()) {
      return setError(t("fields.keyRequired"));
    }
    if (!path.trim()) return setError(t("fields.pathRequired"));
    if (!password) return setError(t("fields.passwordRequired"));
    if (password.length < 8) return setError(t("fields.passwordTooShort"));
    if (password.length > 1024) return setError(t("fields.passwordTooLong"));
    if (password !== confirm) return setError(t("fields.passwordsMismatch"));
    setSubmitting(true);
    try {
      const summary = await importVault({
        name: name.trim() || "Imported Vault",
        storage_path: path.trim(),
        key_file_path: webHost ? "" : keyPath.trim(),
        key_content: webHost ? keyContent : null,
        key_passphrase: keyPassphrase ? keyPassphrase : null,
        new_password: password,
        kdf: null,
      });
      setPassword("");
      setKeyPassphrase("");
      setKeyContent(null);
      setKeyFileName("");
      addToast({ level: "success", title: t("toast.unlocked"), message: summary.name });
      navigate(`/vault/${summary.id}`);
    } catch (err) {
      const apiError = toApiError(err);
      setError(errorText(apiError.kind, apiError.message));
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <form className="form-stack" onSubmit={(event) => void submit(event)} noValidate>
      <div>
        <h2 className="panel-title">{t("onboarding.import.heading")}</h2>
        <p className="panel-subtitle">{t("onboarding.import.hint")}</p>
      </div>
      <div className="form-grid">
        {webHost ? (
          <Field
            label={t("fields.keyFile")}
            htmlFor="import-key-file"
            hint={
              keyFileName
                ? t("fields.keyFileUploaded", { name: keyFileName })
                : t("fields.keyFileUploadHint")
            }
          >
            <input
              id="import-key-file"
              className="input"
              type="file"
              accept=".fbkey,application/json"
              onChange={(event) => void onKeyFileSelected(event.target.files?.[0])}
            />
          </Field>
        ) : (
          <Field label={t("fields.keyFile")} htmlFor="import-key">
            <div className="input-group">
              <input
                id="import-key"
                className="input"
                value={keyPath}
                onChange={(event) => setKeyPath(event.target.value)}
                placeholder={t("fields.keyFilePlaceholder")}
              />
              <Button variant="secondary" onClick={() => void browseKey()}>
                {t("common.browse")}
              </Button>
            </div>
          </Field>
        )}
        <Field
          label={t("fields.storagePath")}
          htmlFor="import-path"
          hint={webHost ? t("fields.storagePathWebHint") : undefined}
        >
          <div className="input-group">
            <input
              id="import-path"
              className="input"
              value={path}
              onChange={(event) => setPath(event.target.value)}
              placeholder={t("fields.storagePathPlaceholder")}
            />
            {!webHost ? (
              <Button variant="secondary" onClick={() => void browseDir()}>
                {t("common.browse")}
              </Button>
            ) : null}
          </div>
        </Field>
        <Field label={`${t("fields.name")} (${t("common.optional")})`} htmlFor="import-name">
          <input
            id="import-name"
            className="input"
            value={name}
            onChange={(event) => setName(event.target.value)}
            placeholder={t("fields.namePlaceholder")}
          />
        </Field>
        <Field
          label={`${t("fields.keyPassphrase")} (${t("common.optional")})`}
          htmlFor="import-key-passphrase"
        >
          <input
            id="import-key-passphrase"
            className="input"
            type="password"
            autoComplete="off"
            value={keyPassphrase}
            onChange={(event) => setKeyPassphrase(event.target.value)}
            placeholder={t("fields.keyPassphrasePlaceholder")}
          />
        </Field>
        <Field label={t("fields.newPassword")} htmlFor="import-password">
          <input
            id="import-password"
            className="input"
            type="password"
            autoComplete="new-password"
            value={password}
            onChange={(event) => setPassword(event.target.value)}
            placeholder={t("fields.passwordPlaceholder")}
          />
        </Field>
        <Field label={t("fields.confirmPassword")} htmlFor="import-confirm">
          <input
            id="import-confirm"
            className="input"
            type="password"
            autoComplete="new-password"
            value={confirm}
            onChange={(event) => setConfirm(event.target.value)}
            placeholder={t("fields.confirmPasswordPlaceholder")}
          />
        </Field>
      </div>
      {error ? (
        <div className="form-error" role="alert">
          {error}
        </div>
      ) : null}
      <div className="row-between">
        <span />
        <Button type="submit" variant="primary" loading={submitting}>
          {submitting ? t("import.submitting") : t("common.open")}
        </Button>
      </div>
    </form>
  );
}

export function OnboardingPage() {
  const { t } = useI18n();
  const navigate = useNavigate();
  const vaults = useVaultsStore((state) => state.vaults);
  const [mode, setMode] = useState<Mode>("create");
  const [createdVault, setCreatedVault] = useState<VaultSummary | null>(null);
  const [showExport, setShowExport] = useState(false);

  return (
    <div className="page">
      {vaults.length > 0 ? (
        <Link to="/" className="back-link">
          <ArrowLeftIcon />
          {t("nav.back")}
        </Link>
      ) : null}

      <div className="onboarding-hero" style={{ marginTop: vaults.length > 0 ? 14 : 0 }}>
        <div>
          <div className="eyebrow">FILEBOX · PRIVATE VAULT</div>
          <h1 className="onboarding-title mt-sm">{t("onboarding.title")}</h1>
          <p className="onboarding-subtitle">{t("onboarding.subtitle")}</p>
        </div>
        <div className="panel" style={{ padding: "18px 20px" }}>
          <div className="row gap-md">
            <span className="vault-emblem">
              <ShieldIcon size={20} />
            </span>
            <div>
              <div className="eyebrow">LOCAL-FIRST SECURITY</div>
              <div className="mt-sm" style={{ fontSize: 13, color: "var(--ink-muted)" }}>
                AES-256-GCM · AES-256-SIV · Argon2id
                <br />
                Dokan2 / FUSE3 · 密文云同步
              </div>
            </div>
          </div>
        </div>
      </div>

      {createdVault ? (
        <div className="panel onboarding-panel success-panel" role="status">
          <div className="row gap-md">
            <span className="vault-emblem">
              <ShieldIcon size={20} />
            </span>
            <div>
              <h2 className="panel-title">{t("create.success.title")}</h2>
              <p className="panel-subtitle">{createdVault.name}</p>
            </div>
          </div>
          <p className="mt-md">{t("create.success.body")}</p>
          <div className="row wrap gap-md mt-lg">
            <Button variant="primary" onClick={() => setShowExport(true)}>
              {t("create.success.export")}
            </Button>
            <Button
              variant="secondary"
              onClick={() => navigate(`/vault/${createdVault.id}`)}
            >
              {t("create.success.later")}
            </Button>
          </div>
        </div>
      ) : (
        <>
          <div
            className="mode-switch"
            role="tablist"
            aria-label={t("onboarding.title")}
          >
            {(["create", "open", "import"] as const).map((item) => (
              <button
                key={item}
                type="button"
                role="tab"
                aria-selected={mode === item}
                className="mode-tab"
                onClick={() => setMode(item)}
              >
                <strong>{t(`onboarding.tab.${item}`)}</strong>
                <span>
                  {item === "create"
                    ? "AES-256-GCM"
                    : item === "open"
                      ? ".filebox"
                      : ".fbkey"}
                </span>
              </button>
            ))}
          </div>
          <div className="panel onboarding-panel mt-md">
            {mode === "create" ? <CreateVaultForm onCreated={setCreatedVault} /> : null}
            {mode === "open" ? <OpenVaultForm /> : null}
            {mode === "import" ? <ImportKeyForm /> : null}
          </div>
        </>
      )}

      {createdVault ? (
        <Dialog
          open={showExport}
          title={t("export.title")}
          onClose={() => setShowExport(false)}
          wide
        >
          <ExportKeyWizard
            vault={createdVault}
            onCancel={() => setShowExport(false)}
          />
        </Dialog>
      ) : null}
    </div>
  );
}
