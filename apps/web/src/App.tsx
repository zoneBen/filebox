import { useEffect } from "react";
import { HashRouter, Navigate, Route, Routes } from "react-router-dom";

import { setTrayLanguage } from "./api/native";
import { getTransport } from "./api/transport";
import { ErrorBoundary } from "./components/ErrorBoundary";
import { AppShell } from "./components/layout/AppShell";
import { I18nProvider } from "./i18n";
import { LoginPage } from "./routes/Login";
import { OnboardingPage } from "./routes/Onboarding";
import { SettingsPage } from "./routes/Settings";
import { VaultDetailPage } from "./routes/VaultDetail";
import { VaultListPage } from "./routes/VaultList";
import { useAuthStore } from "./stores/auth";
import { startAppSync } from "./stores/bootstrap";
import { useConnectionStore, initialConnectionState } from "./stores/connection";
import { useConfigStore, initialConfigState } from "./stores/config";
import { applyTheme, useUiStore, watchSystemTheme } from "./stores/ui";
import { useVaultsStore, initialVaultsState } from "./stores/vaults";

function AuthenticatedApp() {
  useEffect(() => {
    const stopSync = startAppSync();
    return () => stopSync();
  }, []);

  return (
    <AppShell>
      <Routes>
        <Route path="/" element={<VaultListPage />} />
        <Route path="/onboarding" element={<OnboardingPage />} />
        <Route path="/vault/:vaultId" element={<VaultDetailPage />} />
        <Route path="/settings" element={<SettingsPage />} />
        <Route path="/login" element={<Navigate to="/" replace />} />
        <Route path="*" element={<Navigate to="/" replace />} />
      </Routes>
    </AppShell>
  );
}

function AppContent() {
  const kind = getTransport().kind;
  const status = useAuthStore((state) => state.status);
  const initialized = useAuthStore((state) => state.initialized);

  useEffect(() => {
    if (!initialized) {
      void useAuthStore.getState().check();
    }
  }, [initialized]);

  useEffect(() => {
    if (kind === "http" && status === "unauthenticated") {
      useVaultsStore.setState({ ...initialVaultsState });
      useConfigStore.setState({ ...initialConfigState });
      useConnectionStore.setState({ ...initialConnectionState });
    }
  }, [kind, status]);

  if (kind === "http" && status !== "authenticated") {
    return <LoginPage initializing={!initialized} />;
  }
  return <AuthenticatedApp />;
}

function App() {
  const language = useUiStore((state) => state.language);

  useEffect(() => {
    applyTheme(useUiStore.getState().theme);
    const stopWatching = watchSystemTheme();
    return () => stopWatching();
  }, []);

  useEffect(() => {
    if (typeof document !== "undefined") {
      document.documentElement.lang = language;
    }
    void setTrayLanguage(language);
  }, [language]);

  return (
    <ErrorBoundary>
      <I18nProvider>
        <HashRouter>
          <AppContent />
        </HashRouter>
      </I18nProvider>
    </ErrorBoundary>
  );
}

export default App;
