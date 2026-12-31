import { useEffect, useState, type FormEvent } from "react";

import { openLocalPath } from "../api/native";
import { getTransport, toApiError } from "../api/transport";
import type { AppInfoResult, ConfigGetResult, PingResult } from "../api/types";
import { Button } from "../components/ui/Button";
import { Field } from "../components/ui/Field";
import { useI18n } from "../i18n";
import { useConfigStore } from "../stores/config";
import { useConnectionStore } from "../stores/connection";
import { useUiStore, type Language, type Theme } from "../stores/ui";
import { formatDate } from "../utils/format";

function SettingsContent({
  config,
  appInfo,
}: {
  config: ConfigGetResult;
  appInfo: AppInfoResult;
}) {
  const { t, errorText } = useI18n();
  const addToast = useUiStore((state) => state.addToast);
  const theme = useUiStore((state) => state.theme);
  const language = useUiStore((state) => state.language);
  const setTheme = useUiStore((state) => state.setTheme);
  const setLanguage = useUiStore((state) => state.setLanguage);
  const update = useConfigStore((state) => state.update);
  const connectionStatus = useConnectionStore((state) => state.status);

  const [logLevel, setLogLevel] = useState(config.log_level);
  const [attrTtl, setAttrTtl] = useState(String(config.attr_ttl_ms));
  const [mountUid, setMountUid] = useState(String(config.mount_default_uid));
  const [mountGid, setMountGid] = useState(String(config.mount_default_gid));
  const [webEnabled, setWebEnabled] = useState(config.web_enabled);
  const [webBind, setWebBind] = useState(config.web_bind);
  const [webPort, setWebPort] = useState(String(config.web_port));
  const [trustMachine, setTrustMachine] = useState(config.trust_this_machine);
  const [saveError, setSaveError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [ping, setPing] = useState<PingResult | null>(null);

  useEffect(() => {
    let active = true;
    getTransport()
      .call<PingResult>("system.ping")
      .then((value) => {
        if (active) setPing(value);
      })
      .catch(() => {
        if (active) setPing(null);
      });
    return () => {
      active = false;
    };
  }, [connectionStatus]);

  const save = async (event: FormEvent) => {
    event.preventDefault();
    setSaveError(null);
    const ttl = Number.parseInt(attrTtl, 10);
    const uid = Number.parseInt(mountUid, 10);
    const gid = Number.parseInt(mountGid, 10);
    const port = Number.parseInt(webPort, 10);
    if (
      !Number.isFinite(ttl) || ttl < 0 ||
      !Number.isFinite(uid) || uid < 0 ||
      !Number.isFinite(gid) || gid < 0 ||
      !Number.isFinite(port) || port < 0 || port > 65535
    ) {
      setSaveError(t("errors.INVALID_ARGUMENT"));
      return;
    }
    setSaving(true);
    try {
      await update({
        language,
        log_level: logLevel,
        attr_ttl_ms: ttl,
        mount_default_uid: uid,
        mount_default_gid: gid,
        web_enabled: webEnabled,
        web_bind: webBind.trim(),
        web_port: port,
        trust_this_machine: trustMachine,
      });
      addToast({ level: "success", title: t("settings.saved") });
    } catch (err) {
      const apiError = toApiError(err);
      setSaveError(errorText(apiError.kind, apiError.message));
    } finally {
      setSaving(false);
    }
  };

  const themes: Array<{ value: Theme; label: string }> = [
    { value: "system", label: t("settings.theme.system") },
    { value: "light", label: t("settings.theme.light") },
    { value: "dark", label: t("settings.theme.dark") },
  ];

  return (
    <div className="settings-grid">
      <div className="section-stack">
        <section className="panel">
          <div className="panel-header">
            <div>
              <h2 className="panel-title">{t("settings.appearance")}</h2>
            </div>
          </div>
          <div className="form-stack">
            <div className="field">
              <span className="field-label">{t("settings.theme")}</span>
              <div className="segmented-theme" role="group" aria-label={t("settings.theme")}>
                {themes.map((item) => (
                  <button
                    key={item.value}
                    type="button"
                    aria-pressed={theme === item.value}
                    onClick={() => setTheme(item.value)}
                  >
                    {item.label}
                  </button>
                ))}
              </div>
            </div>
            <Field label={t("settings.language")} htmlFor="settings-language">
              <select
                id="settings-language"
                className="select"
                value={language}
                onChange={(event) => setLanguage(event.target.value as Language)}
              >
                <option value="zh-CN">{t("settings.language.zh-CN")}</option>
                <option value="en-US">{t("settings.language.en-US")}</option>
              </select>
            </Field>
          </div>
        </section>

        <section className="panel">
          <div className="panel-header">
            <div>
              <h2 className="panel-title">{t("settings.daemonDefaults")}</h2>
            </div>
          </div>
          <form className="form-stack" onSubmit={(event) => void save(event)} noValidate>
            <div className="form-grid">
              <Field label={t("settings.logLevel")} htmlFor="settings-log-level">
                <select
                  id="settings-log-level"
                  className="select"
                  value={logLevel}
                  onChange={(event) => setLogLevel(event.target.value)}
                >
                  {["error", "warn", "info", "debug", "trace"].map((level) => (
                    <option key={level} value={level}>
                      {level}
                    </option>
                  ))}
                </select>
              </Field>
              <Field label={t("settings.attrTtl")} htmlFor="settings-attr-ttl">
                <input
                  id="settings-attr-ttl"
                  className="input"
                  type="number"
                  min={0}
                  value={attrTtl}
                  onChange={(event) => setAttrTtl(event.target.value)}
                />
              </Field>
              <Field label={t("settings.mountUid")} htmlFor="settings-uid">
                <input
                  id="settings-uid"
                  className="input"
                  type="number"
                  min={0}
                  value={mountUid}
                  onChange={(event) => setMountUid(event.target.value)}
                />
              </Field>
              <Field label={t("settings.mountGid")} htmlFor="settings-gid">
                <input
                  id="settings-gid"
                  className="input"
                  type="number"
                  min={0}
                  value={mountGid}
                  onChange={(event) => setMountGid(event.target.value)}
                />
              </Field>
              <Field label={t("settings.webBind")} htmlFor="settings-web-bind">
                <input
                  id="settings-web-bind"
                  className="input"
                  value={webBind}
                  onChange={(event) => setWebBind(event.target.value)}
                />
              </Field>
              <Field label={t("settings.webPort")} htmlFor="settings-web-port">
                <input
                  id="settings-web-port"
                  className="input"
                  type="number"
                  min={0}
                  max={65535}
                  value={webPort}
                  onChange={(event) => setWebPort(event.target.value)}
                />
              </Field>
            </div>
            <label className="checkbox-row">
              <input
                type="checkbox"
                checked={webEnabled}
                onChange={(event) => setWebEnabled(event.target.checked)}
              />
              <span>{t("settings.webEnabled")}</span>
            </label>
            <div className="form-stack">
              <label className="checkbox-row">
                <input
                  type="checkbox"
                  checked={trustMachine}
                  onChange={(event) => setTrustMachine(event.target.checked)}
                />
                <span>{t("settings.trustMachineEnabled")}</span>
              </label>
              <p className="field-hint">{t("settings.trustMachineHint")}</p>
            </div>
            {saveError ? (
              <div className="form-error" role="alert">
                {saveError}
              </div>
            ) : null}
            <div>
              <Button type="submit" variant="primary" loading={saving}>
                {saving ? t("common.saving") : t("settings.save")}
              </Button>
            </div>
          </form>
        </section>
      </div>

      <div className="settings-side">
        <section className="panel">
          <div className="panel-header">
            <div>
              <h2 className="panel-title">{t("settings.daemon")}</h2>
            </div>
          </div>
          <p className="panel-subtitle">
            {ping
              ? t("settings.daemonConnected", {
                  pid: ping.pid,
                  uptime: ping.uptime_secs,
                })
              : t("settings.daemonDisconnected")}
          </p>
        </section>

        <section className="panel">
          <div className="panel-header">
            <div>
              <h2 className="panel-title">{t("settings.about")}</h2>
              <p className="panel-subtitle">{t("settings.aboutHint")}</p>
            </div>
          </div>
          <div className="info-grid">
            <div className="info-row">
              <span className="info-label">{t("settings.version")}</span>
              <span className="info-value mono">{appInfo.version}</span>
            </div>
            <div className="info-row">
              <span className="info-label">{t("settings.platform")}</span>
              <span className="info-value mono">{appInfo.os}</span>
            </div>
            <div className="info-row wide">
              <span className="info-label">{t("settings.home")}</span>
              <span className="info-value mono">{appInfo.home}</span>
            </div>
            <div className="info-row wide">
              <span className="info-label">{t("settings.configDir")}</span>
              <span className="info-value mono">{appInfo.config_dir}</span>
            </div>
            <div className="info-row wide">
              <span className="info-label">{t("settings.logsDir")}</span>
              <span className="info-value mono">{appInfo.logs_dir}</span>
            </div>
            <div className="info-row wide">
              <span className="info-label">{t("settings.dataDir")}</span>
              <span className="info-value mono">{appInfo.data_dir}</span>
            </div>
            <div className="info-row wide">
              <span className="info-label">{t("settings.socket")}</span>
              <span className="info-value mono">{appInfo.socket}</span>
            </div>
          </div>
          <div className="row wrap gap-sm mt-md">
            <Button
              size="sm"
              variant="secondary"
              onClick={() => void openLocalPath(appInfo.logs_dir)}
            >
              {t("settings.openLogs")}
            </Button>
            <Button
              size="sm"
              variant="secondary"
              onClick={() => void openLocalPath(appInfo.config_dir)}
            >
              {t("settings.openConfig")}
            </Button>
          </div>
          <p className="field-hint mt-sm">
            {appInfo.version} · {formatDate(new Date().toISOString(), language)}
          </p>
        </section>
      </div>
    </div>
  );
}

export function SettingsPage() {
  const { t, errorText } = useI18n();
  const config = useConfigStore((state) => state.config);
  const appInfo = useConfigStore((state) => state.appInfo);
  const loading = useConfigStore((state) => state.loading);
  const error = useConfigStore((state) => state.error);
  const load = useConfigStore((state) => state.load);

  useEffect(() => {
    if (!config && !loading) {
      void load();
    }
  }, [config, loading, load]);

  return (
    <div className="page">
      <header className="page-header">
        <div>
          <div className="eyebrow">PREFERENCES</div>
          <h1 className="page-title">{t("settings.title")}</h1>
          <p className="page-subtitle">{t("settings.subtitle")}</p>
        </div>
      </header>

      {!config || !appInfo ? (
        error && !loading ? (
          <div className="panel">
            <h2 className="panel-title">{t("common.error")}</h2>
            <p className="panel-subtitle">{errorText(error.kind, error.message)}</p>
            <Button className="mt-md" variant="primary" onClick={() => void load()}>
              {t("common.retry")}
            </Button>
          </div>
        ) : (
          <div className="loading-block" aria-label={t("common.loading")}>
            <div className="skeleton" style={{ width: "30%" }} />
            <div className="skeleton" style={{ width: "64%" }} />
            <div className="skeleton" style={{ width: "48%" }} />
          </div>
        )
      ) : (
        <SettingsContent config={config} appInfo={appInfo} />
      )}
    </div>
  );
}
