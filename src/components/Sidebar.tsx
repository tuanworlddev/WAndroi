import {
  LayoutDashboard,
  Smartphone,
  MonitorPlay,
  Package,
  FolderOpen,
  Gamepad2,
  Link2,
  Boxes,
  ScrollText,
  Settings as SettingsIcon,
  PanelLeftClose,
  PanelLeftOpen,
  type LucideIcon,
} from "lucide-react";
import { useApp } from "../store";
import type { Page } from "../types";

// `dev: true` items only appear when Developer mode is on (Settings) to keep
// the default UI uncluttered.
const NAV: { page: Page; label: string; icon: LucideIcon; dev?: boolean }[] = [
  { page: "dashboard", label: "Dashboard", icon: LayoutDashboard },
  { page: "instances", label: "Instances", icon: Smartphone },
  { page: "display", label: "Display", icon: MonitorPlay },
  { page: "apps", label: "Apps", icon: Package },
  { page: "files", label: "Files", icon: FolderOpen },
  { page: "gamepad", label: "Game UX", icon: Gamepad2 },
  { page: "sync", label: "Sync", icon: Link2 },
  { page: "density", label: "Density Lab", icon: Boxes, dev: true },
  { page: "logs", label: "Logs", icon: ScrollText, dev: true },
  { page: "settings", label: "Settings", icon: SettingsIcon },
];

export default function Sidebar() {
  const { page, setPage, instances, sidebarCollapsed, toggleSidebar } =
    useApp();
  const devMode = useApp((s) => s.settings.developer_mode === "true");
  const nav = NAV.filter((item) => !item.dev || devMode);
  const runningCount = instances.filter((i) => i.status === "running").length;

  return (
    <aside
      className={`flex shrink-0 flex-col overflow-hidden border-r border-gray-200 bg-white transition-[width] duration-200 dark:border-gray-800 dark:bg-gray-900 ${
        sidebarCollapsed ? "w-[60px]" : "w-56"
      }`}
    >
      <div className="flex items-center gap-2 px-3.5 py-4">
        <div className="flex size-8 shrink-0 items-center justify-center rounded-lg bg-emerald-600 font-bold text-white">
          W
        </div>
        {!sidebarCollapsed && (
          <div className="min-w-0">
            <div className="truncate text-sm leading-tight font-semibold">
              WAndroid
            </div>
            <div className="truncate text-[11px] leading-tight text-gray-500">
              Emulator Manager
            </div>
          </div>
        )}
      </div>

      <nav className="flex-1 overflow-x-hidden overflow-y-auto px-2">
        {nav.map((item) => (
          <button
            key={item.page}
            onClick={() => setPage(item.page)}
            title={sidebarCollapsed ? item.label : undefined}
            className={`flex w-full items-center gap-2.5 rounded-lg py-2 text-left text-sm whitespace-nowrap transition-colors ${
              sidebarCollapsed ? "justify-center px-0" : "px-3"
            } ${
              page === item.page
                ? "bg-gray-100 font-medium text-gray-900 dark:bg-gray-800 dark:text-gray-50"
                : "text-gray-600 hover:bg-gray-50 dark:text-gray-400 dark:hover:bg-gray-800/60"
            }`}
          >
            <item.icon className="size-4 shrink-0" strokeWidth={1.8} />
            {!sidebarCollapsed && item.label}
          </button>
        ))}
      </nav>

      <div
        className={`flex items-center py-2 ${
          sidebarCollapsed ? "justify-center px-0" : "justify-between px-3"
        }`}
      >
        {!sidebarCollapsed && (
          <span className="text-[11px] text-gray-400">
            {runningCount} running
          </span>
        )}
        <button
          onClick={toggleSidebar}
          title={sidebarCollapsed ? "Expand sidebar" : "Collapse sidebar"}
          className="rounded-lg p-1.5 text-gray-500 hover:bg-gray-100 dark:text-gray-400 dark:hover:bg-gray-800"
        >
          {sidebarCollapsed ? (
            <PanelLeftOpen className="size-4" />
          ) : (
            <PanelLeftClose className="size-4" />
          )}
        </button>
      </div>
    </aside>
  );
}
