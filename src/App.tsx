import { useEffect } from "react";
import { useApp } from "./store";
import { getSdkStatus, uiLog, errorMessage } from "./api";
import Sidebar from "./components/Sidebar";
import TopBar from "./components/TopBar";
import LogDrawer from "./components/LogDrawer";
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
  }, [setSdkStatus]);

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
    </div>
  );
}
