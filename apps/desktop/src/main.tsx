import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "@fontsource/instrument-serif/latin-400.css";
import "./tokens.css";
import "./app.css";
import App from "./App.tsx";
import { detectPlatform } from "./lib/platform.ts";
import { applyTheme, loadTheme } from "./lib/theme.ts";

document.documentElement.dataset.platform = detectPlatform();
applyTheme(loadTheme());

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
