import React from "react";
import ReactDOM from "react-dom/client";

import App from "./App";
import { initDefaultTransport } from "./api";
import { applyTheme, useUiStore } from "./stores/ui";
import "./styles/global.css";

initDefaultTransport();
applyTheme(useUiStore.getState().theme);
document.documentElement.lang = useUiStore.getState().language;

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>,
);
