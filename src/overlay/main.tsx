import React from "react";
import ReactDOM from "react-dom/client";
import { listen } from "@tauri-apps/api/event";
import RecordingOverlay from "./RecordingOverlay";
import {
  applyTheme,
  getStoredTheme,
  syncThemeFromSettings,
} from "@/lib/utils/theme";
import { commands, type Theme } from "@/bindings";
import { applyAccent, getStoredAccent } from "@/lib/utils/accent";
import "@/i18n";
// Saylo typeface (Jost, OFL), bundled so the overlay never waits on a network font.
import "@fontsource-variable/jost";
import "@fontsource-variable/jost/wght-italic.css";

// A separate webview from the settings window, so the overlay has to set
// `data-theme` on its own document: last-known theme before render (shared
// localStorage) to avoid a flash, reconcile with the persisted setting in case
// the overlay booted first, then follow live changes.
applyTheme(getStoredTheme());
syncThemeFromSettings();
listen<Theme>("theme-changed", (event) => applyTheme(event.payload));

// Saylo accent: last-known color first, then the saved setting, then live
// changes broadcast by `change_accent_color_setting`.
applyAccent(getStoredAccent());
commands
  .getAppSettings()
  .then((r) => r.status === "ok" && applyAccent(r.data.accent_color))
  .catch(() => {});
listen<string>("accent-changed", (event) => applyAccent(event.payload));

// The overlay floats over other apps, so a stray right-click must not open the
// webview's default menu (Reload, Save as, Print, ...). Kept in dev for Inspect.
if (import.meta.env.PROD) {
  window.addEventListener("contextmenu", (e) => e.preventDefault());
}

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <RecordingOverlay />
  </React.StrictMode>,
);
