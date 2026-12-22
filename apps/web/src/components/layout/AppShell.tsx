import type { ReactNode } from "react";
import { NavLink } from "react-router-dom";

import { isWebHost } from "../../api/transport";
import { useI18n } from "../../i18n";
import { useAuthStore } from "../../stores/auth";
import { useConnectionStore } from "../../stores/connection";
import { LockIcon, ShieldIcon, SettingsIcon, FolderIcon } from "../ui/Icons";
import { ConnectionBanner } from "./ConnectionBanner";
import { Toaster } from "./Toaster";

interface AppShellProps {
  children: ReactNode;
}

export function AppShell({ children }: AppShellProps) {
  const { t } = useI18n();
  const status = useConnectionStore((state) => state.status);
  const logout = useAuthStore((state) => state.logout);
  const webHost = isWebHost();

  const navClass = ({ isActive }: { isActive: boolean }) =>
    `nav-link${isActive ? " active" : ""}`;
  const connectionLabel =
    status === "connected"
      ? t("nav.connection.connected")
      : status === "connecting"
        ? t("nav.connection.connecting")
        : t("nav.connection.disconnected");

  return (
    <div className="app-shell">
      <aside className="sidebar">
        <NavLink to="/" className="brand" end>
          <span className="brand-mark" aria-hidden="true">
            <ShieldIcon size={21} />
          </span>
          <span className="brand-copy">
            <span className="brand-name">{t("app.name")}</span>
            <span className="brand-tagline">{t("app.tagline")}</span>
          </span>
        </NavLink>

        <nav className="sidebar-nav" aria-label="Main navigation">
          <NavLink to="/" end className={navClass}>
            <FolderIcon size={17} />
            {t("nav.vaults")}
          </NavLink>
          <NavLink to="/settings" className={navClass}>
            <SettingsIcon size={17} />
            {t("nav.settings")}
          </NavLink>
        </nav>

        <div className="sidebar-footer">
          <div className="connection-pill" title={connectionLabel}>
            <span
              className="status-dot"
              style={{
                color:
                  status === "connected"
                    ? "var(--sidebar-active)"
                    : status === "connecting"
                      ? "var(--warning)"
                      : "var(--danger)",
              }}
              aria-hidden="true"
            />
            <span>{connectionLabel}</span>
          </div>
          {webHost ? (
            <button
              type="button"
              className="sidebar-logout"
              onClick={() => void logout()}
            >
              <LockIcon size={14} />
              {t("nav.logout")}
            </button>
          ) : null}
        </div>
      </aside>

      <div className="main-area">
        <ConnectionBanner />
        <main>{children}</main>
      </div>
      <Toaster />
    </div>
  );
}
