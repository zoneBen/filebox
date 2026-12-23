import { useState } from "react";

import { toApiError } from "../../api/transport";
import type { SyncAccountInfo } from "../../api/types";
import { useI18n } from "../../i18n";
import { useSyncStore } from "../../stores/sync";
import { useUiStore } from "../../stores/ui";
import { Badge } from "../ui/Badge";
import { Button } from "../ui/Button";
import { Dialog } from "../ui/Dialog";
import { PlusIcon, TrashIcon } from "../ui/Icons";
import { SyncAccountDialog, accountEndpoint } from "./SyncAccountDialog";

export function SyncAccountsPanel() {
  const { t, errorText } = useI18n();
  const accounts = useSyncStore((state) => state.accounts);
  const accountsError = useSyncStore((state) => state.accountsError);
  const removeAccount = useSyncStore((state) => state.removeAccount);
  const testAccount = useSyncStore((state) => state.testAccount);
  const addToast = useUiStore((state) => state.addToast);

  const [wizard, setWizard] = useState<{ account: SyncAccountInfo | null } | null>(null);
  const [deleteAccount, setDeleteAccount] = useState<SyncAccountInfo | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [testingId, setTestingId] = useState<string | null>(null);

  const reportError = (error: unknown) => {
    const apiError = toApiError(error);
    addToast({
      level: "error",
      title: t("common.error"),
      message: errorText(apiError.kind, apiError.message),
    });
  };

  const test = async (account: SyncAccountInfo) => {
    setTestingId(account.id);
    try {
      const result = await testAccount(account.id);
      if (result.ok) {
        addToast({
          level: "success",
          title: t("sync.testOk"),
          message: t("sync.testOkDetail", { ms: result.latency_ms }),
        });
      } else {
        addToast({
          level: "error",
          title: t("sync.testFailed"),
          message: result.message ?? t("errors.UNKNOWN"),
        });
      }
    } catch (error) {
      reportError(error);
    } finally {
      setTestingId(null);
    }
  };

  const confirmDelete = async () => {
    if (!deleteAccount) return;
    const account = deleteAccount;
    setDeleting(true);
    try {
      await removeAccount(account.id);
      addToast({
        level: "success",
        title: t("sync.accounts.removed"),
        message: account.name,
      });
      setDeleteAccount(null);
    } catch (error) {
      reportError(error);
    } finally {
      setDeleting(false);
    }
  };

  return (
    <section className="panel">
      <div className="panel-header">
        <div>
          <h2 className="panel-title">{t("sync.accounts.title")}</h2>
          <p className="panel-subtitle">{t("sync.accounts.subtitle")}</p>
        </div>
        <Button variant="secondary" onClick={() => setWizard({ account: null })}>
          <PlusIcon size={15} />
          {t("sync.accounts.add")}
        </Button>
      </div>
      {accountsError ? (
        <div className="form-error" role="alert">
          {errorText(accountsError.kind, accountsError.message)}
        </div>
      ) : null}
      {accounts.length === 0 ? (
        <div className="empty-state">
          <strong>{t("sync.accounts.noAccounts")}</strong>
        </div>
      ) : (
        <div className="sync-target-list">
          {accounts.map((account) => (
            <article className="sync-card" key={account.id}>
              <div className="sync-card-head">
                <div>
                  <div className="sync-card-title">
                    <strong>{account.name}</strong>
                    <Badge tone="neutral">{account.backend.toUpperCase()}</Badge>
                    <Badge tone={account.target_count > 0 ? "info" : "neutral"}>
                      {account.target_count > 0
                        ? t("sync.accounts.sharedCount", { count: account.target_count })
                        : t("sync.accounts.noTargets")}
                    </Badge>
                  </div>
                  <div className="sync-card-meta">
                    <span className="mono">{accountEndpoint(account) || "—"}</span>
                  </div>
                </div>
                <div className="vault-actions sync-actions">
                  <Button
                    variant="secondary"
                    size="sm"
                    loading={testingId === account.id}
                    onClick={() => void test(account)}
                  >
                    {t("sync.test")}
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => setWizard({ account })}
                  >
                    {t("sync.edit")}
                  </Button>
                  <Button
                    variant="danger-ghost"
                    size="sm"
                    disabled={account.target_count > 0}
                    title={
                      account.target_count > 0
                        ? t("sync.accounts.deleteInUse")
                        : undefined
                    }
                    onClick={() => setDeleteAccount(account)}
                  >
                    <TrashIcon size={14} />
                    {t("common.delete")}
                  </Button>
                </div>
              </div>
            </article>
          ))}
        </div>
      )}

      {wizard ? (
        <SyncAccountDialog
          account={wizard.account}
          onClose={() => setWizard(null)}
        />
      ) : null}

      <Dialog
        open={Boolean(deleteAccount)}
        title={t("sync.accounts.deleteTitle")}
        onClose={() => setDeleteAccount(null)}
      >
        <div className="form-stack">
          <p>{t("sync.accounts.deleteBody", { name: deleteAccount?.name ?? "" })}</p>
          <div className="dialog-footer" style={{ padding: "8px 0 0", borderTop: "none" }}>
            <Button variant="ghost" onClick={() => setDeleteAccount(null)}>
              {t("common.cancel")}
            </Button>
            <Button
              variant="danger"
              loading={deleting}
              onClick={() => void confirmDelete()}
            >
              {t("common.remove")}
            </Button>
          </div>
        </div>
      </Dialog>
    </section>
  );
}
