import { useApp } from "../store";
import type { Page } from "../types";
import StatusDot from "./StatusDot";

const NAV: { page: Page; label: string; icon: string }[] = [
  { page: "dashboard", label: "Dashboard", icon: "▦" },
  { page: "instances", label: "Instances", icon: "▤" },
  { page: "display", label: "Display", icon: "📺" },
  { page: "apps", label: "Apps", icon: "◱" },
  { page: "files", label: "Files", icon: "🗀" },
  { page: "gamepad", label: "Game UX", icon: "🎮" },
  { page: "logs", label: "Logs", icon: "≣" },
  { page: "settings", label: "Settings", icon: "⚙" },
];

export default function Sidebar() {
  const { page, setPage, instances, selectInstance } = useApp();

  return (
    <aside className="flex w-56 shrink-0 flex-col border-r border-gray-200 bg-white dark:border-gray-800 dark:bg-gray-900">
      <div className="flex items-center gap-2 px-4 py-4">
        <div className="flex size-8 items-center justify-center rounded-lg bg-emerald-600 font-bold text-white">
          W
        </div>
        <div>
          <div className="text-sm leading-tight font-semibold">WAndroid</div>
          <div className="text-[11px] leading-tight text-gray-500">
            Emulator Manager
          </div>
        </div>
      </div>

      <nav className="px-2">
        {NAV.map((item) => (
          <button
            key={item.page}
            onClick={() => setPage(item.page)}
            className={`flex w-full items-center gap-2.5 rounded-lg px-3 py-2 text-left text-sm ${
              page === item.page
                ? "bg-gray-100 font-medium text-gray-900 dark:bg-gray-800 dark:text-gray-50"
                : "text-gray-600 hover:bg-gray-50 dark:text-gray-400 dark:hover:bg-gray-800/60"
            }`}
          >
            <span className="w-4 text-center text-xs">{item.icon}</span>
            {item.label}
          </button>
        ))}
      </nav>

      <div className="mt-4 min-h-0 flex-1 overflow-y-auto px-2 pb-2">
        <div className="px-3 pb-1 text-[11px] font-semibold tracking-wide text-gray-400 uppercase">
          Instances
        </div>
        {instances.length === 0 && (
          <div className="px-3 py-1 text-xs text-gray-400">No devices yet</div>
        )}
        {instances.map((inst) => (
          <button
            key={inst.id}
            onClick={() => {
              selectInstance(inst.id);
              setPage("instances");
            }}
            className="flex w-full items-center gap-2 rounded-lg px-3 py-1.5 text-left text-xs text-gray-600 hover:bg-gray-50 dark:text-gray-400 dark:hover:bg-gray-800/60"
          >
            <StatusDot status={inst.status} />
            <span className="truncate">{inst.name}</span>
          </button>
        ))}
      </div>
    </aside>
  );
}
