import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useApp } from "./store";
import {
  configureNotificationMirroring,
  getSdkStatus,
  getSettings,
  listInstances,
  refreshInstances,
  runInternalSetup,
  notify,
  uiLog,
  errorMessage,
} from "./api";
import { applyTheme, watchSystemTheme } from "./theme";
import Sidebar from "./components/Sidebar";
import TopBar from "./components/TopBar";
import LogDrawer from "./components/LogDrawer";
import SetupWizard from "./components/SetupWizard";
import FirstRunOverlay from "./components/FirstRunOverlay";
import Toaster from "./components/Toaster";
import Dashboard from "./pages/Dashboard";
import Instances from "./pages/Instances";
import Apps from "./pages/Apps";
import Display from "./pages/Display";
import Files from "./pages/Files";
import GamePad from "./pages/GamePad";
import Sync from "./pages/Sync";
import DensityLab from "./pages/DensityLab";
import Settings from "./pages/Settings";
import Logs from "./pages/Logs";

const PAGES = {
  dashboard: Dashboard,
  instances: Instances,
  display: Display,
  apps: Apps,
  files: Files,
  gamepad: GamePad,
  sync: Sync,
  density: DensityLab,
  settings: Settings,
  logs: Logs,
} as const;

export default function App() {
  const page = useApp((s) => s.page);
  const setSdkStatus = useApp((s) => s.setSdkStatus);
  const PageComponent = PAGES[page];

  const setInstances = useApp((s) => s.setInstances);
  const setSettings = useApp((s) => s.setSettings);

  useEffect(() => {
    getSettings()
      .then((s) => {
        setSettings(s);
        applyTheme(s.theme ?? "system");
        // Restore notification mirroring across restarts.
        if (s.notification_mirroring === "true") {
          configureNotificationMirroring(
            true,
            Number(s.notification_interval ?? "5"),
          ).catch(console.error);
        }
      })
      .catch(console.error);
    const unwatch = watchSystemTheme(
      () => useApp.getState().settings.theme ?? "system",
    );
    return unwatch;
  }, [setSettings]);

  useEffect(() => {
    getSdkStatus()
      .then((status) => {
        setSdkStatus(status);
        uiLog(
          status.ready ? "info" : "warn",
          status.ready
            ? "Android runtime ready (self-contained)"
            : "First-run setup pending",
        );
        // Fully-bundled install: set up automatically on first launch behind
        // a blocking "preparing" screen. No downloads — components are
        // copied out of the .app.
        if (
          !status.ready &&
          status.bundle_available &&
          status.bundle_has_image
        ) {
          uiLog("info", "Installing bundled Android runtime…");
          useApp.getState().setSetupActive(true);
          runInternalSetup()
            .then((s) => {
              setSdkStatus(s);
              if (s.ready) notify("success", "Android runtime installed");
              return listInstances().then(setInstances);
            })
            .catch((e) => notify("error", errorMessage(e)))
            .finally(() => useApp.getState().setSetupActive(false));
        }
      })
      .catch((e) => uiLog("error", errorMessage(e)));

    // Initial load reconciles stored status with reality.
    refreshInstances().then(setInstances).catch(console.error);

    const unlisten = listen("instances-changed", () => {
      listInstances().then(setInstances).catch(console.error);
    });
    // Light periodic health reconciliation.
    const timer = setInterval(() => {
      refreshInstances().then(setInstances).catch(console.error);
    }, 5000);

    return () => {
      unlisten.then((fn) => fn());
      clearInterval(timer);
    };
  }, [setSdkStatus, setInstances]);

  return (
    <div className="flex h-full">
      <Sidebar />
      <div className="flex min-w-0 flex-1 flex-col">
        <TopBar />
        <main className="min-h-0 flex-1 overflow-y-auto p-6">
          <PageComponent />
        </main>
        <LogDrawer />
      </div>
      <SetupWizard />
      <FirstRunOverlay />
      <Toaster />
    </div>
  );
}
