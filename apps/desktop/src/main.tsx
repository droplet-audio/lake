import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./tokens.css";
import "./app.css";
import App from "./App.tsx";
import { detectPlatform } from "./lib/platform.ts";

document.documentElement.dataset.platform = detectPlatform();

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
