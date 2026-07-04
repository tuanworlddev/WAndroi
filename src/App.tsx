import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useApp } from "./store";
import {
  getSdkStatus,
  getSettings,
  listInstances,
  refreshInstances,
  refreshSdkStatus,
  notify,
  uiLog,
  errorMessage,
} from "./api";
import { applyTheme, watchSystemTheme } from "./theme";
import Sidebar from "./components/Sidebar";
import TopBar from "./components/TopBar";
import LogDrawer from "./components/LogDrawer";
import SetupWizard from "./components/SetupWizard";
import Toaster from "./components/Toaster";
import Dashboard from "./pages/Dashboard";
import Instances from "./pages/Instances";
import Apps from "./pages/Apps";
import Files from "./pages/Files";
import GamePad from "./pages/GamePad";
import Settings from "./pages/Settings";
import Logs from "./pages/Logs";

const PAGES = {
  dashboard: Dashboard,
  instances: Instances,
  apps: Apps,
  files: Files,
  gamepad: GamePad,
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
            ? `Android SDK detected at ${status.sdk_root}`
            : "Android SDK not ready",
        );
      })
      .catch((e) => uiLog("error", errorMessage(e)));

    // While the SDK isn't ready, keep re-detecting so a fresh install
    // (Android Studio, brew, sdkmanager) is picked up without user action.
    const sdkTimer = setInterval(() => {
      if (useApp.getState().sdkStatus?.ready) return;
      refreshSdkStatus()
        .then((status) => {
          const wasReady = useApp.getState().sdkStatus?.ready;
          setSdkStatus(status);
          if (status.ready && !wasReady) {
            notify("success", `Android SDK detected at ${status.sdk_root}`);
          }
        })
        .catch(() => {});
    }, 10000);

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
      clearInterval(sdkTimer);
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
      <Toaster />
    </div>
  );
}
