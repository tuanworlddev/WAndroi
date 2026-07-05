import React from "react";
import ReactDOM from "react-dom/client";
import { getCurrentWindow } from "@tauri-apps/api/window";
import App from "./App";
import FloatingDisplay from "./components/FloatingDisplay";
import "./index.css";

// Pop-out windows carry their instance id in the URL (?float=<id>) and, as a
// belt-and-braces fallback, in the window label (float-<id>) in case a Tauri
// version mangles the query string of WebviewUrl::App.
const params = new URLSearchParams(window.location.search);
const label = getCurrentWindow().label;
const floatInstanceId =
  params.get("float") ??
  (label.startsWith("float-") ? label.slice("float-".length) : null);

const root = ReactDOM.createRoot(
  document.getElementById("root") as HTMLElement,
);

if (floatInstanceId) {
  // Floating pop-out window: a single always-on-top device display, fully
  // independent of the main window (both stream + control concurrently).
  // Registering onCloseRequested makes Tauri intercept the ✕ and hand the
  // close to JS: we unmount (detaching the stream subscription), then the
  // API wrapper destroys the window — which needs core:window:allow-destroy
  // in the capability, and is skipped if the handler throws. So never throw.
  void getCurrentWindow().onCloseRequested(() => {
    try {
      root.unmount();
    } catch {
      // still let the wrapper destroy the window
    }
  });
  root.render(
    <React.StrictMode>
      <FloatingDisplay
        instanceId={floatInstanceId}
        name={params.get("name") ?? ""}
      />
    </React.StrictMode>,
  );
} else {
  root.render(
    <React.StrictMode>
      <App />
    </React.StrictMode>,
  );
}
