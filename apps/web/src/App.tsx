import { useEffect } from "react";
import { HashRouter, Navigate, Route, Routes } from "react-router-dom";

import { ErrorBoundary } from "./components/ErrorBoundary";
import { AppShell } from "./components/layout/AppShell";
import { I18nProvider } from "./i18n";
import { OnboardingPage } from "./routes/Onboarding";
import { SettingsPage } from "./routes/Settings";
import { VaultDetailPage } from "./routes/VaultDetail";
import { VaultListPage } from "./routes/VaultList";
import { startAppSync } from "./stores/bootstrap";
import { applyTheme, useUiStore, watchSystemTheme } from "./stores/ui";

function App() {
  useEffect(() => {
    applyTheme(useUiStore.getState().theme);
    if (typeof document !== "undefined") {
      document.documentElement.lang = useUiStore.getState().language;
    }
    const stopWatching = watchSystemTheme();
    const stopSync = startAppSync();
    return () => {
      stopWatching();
      stopSync();
    };
  }, []);

  return (
    <ErrorBoundary>
      <I18nProvider>
        <HashRouter>
          <AppShell>
            <Routes>
              <Route path="/" element={<VaultListPage />} />
              <Route path="/onboarding" element={<OnboardingPage />} />
              <Route path="/vault/:vaultId" element={<VaultDetailPage />} />
              <Route path="/settings" element={<SettingsPage />} />
              <Route path="*" element={<Navigate to="/" replace />} />
            </Routes>
          </AppShell>
        </HashRouter>
      </I18nProvider>
    </ErrorBoundary>
  );
}

export default App;
