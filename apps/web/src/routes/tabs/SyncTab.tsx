import { useI18n } from "../../i18n";

export function SyncTab() {
  const { t } = useI18n();
  return (
    <section className="panel">
      <div className="panel-header">
        <div>
          <h2 className="panel-title">{t("detail.sync.title")}</h2>
        </div>
      </div>
      <div className="empty-state">
        <strong>{t("detail.sync.title")}</strong>
        <p>{t("detail.sync.placeholder")}</p>
      </div>
    </section>
  );
}
