import { useEffect, useRef } from "react";
import { X } from "lucide-react";
import { useApp } from "../store";

const LEVEL_COLOR: Record<string, string> = {
  error: "text-red-500",
  warn: "text-amber-500",
  info: "text-gray-500 dark:text-gray-400",
  debug: "text-gray-400 dark:text-gray-500",
};

export default function LogDrawer() {
  const { logDrawerOpen, logs, toggleLogDrawer } = useApp();
  const endRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (logDrawerOpen) endRef.current?.scrollIntoView({ behavior: "instant" });
  }, [logs, logDrawerOpen]);

  if (!logDrawerOpen) return null;

  return (
    <div className="h-48 shrink-0 border-t border-gray-200 bg-white dark:border-gray-800 dark:bg-gray-900">
      <div className="flex items-center justify-between border-b border-gray-100 px-4 py-1.5 dark:border-gray-800">
        <span className="text-xs font-medium text-gray-500">Activity</span>
        <button
          onClick={toggleLogDrawer}
          className="rounded px-1.5 text-xs text-gray-400 hover:bg-gray-100 dark:hover:bg-gray-800"
        >
          <X className="size-3.5" />
        </button>
      </div>
      <div className="h-[calc(100%-2rem)] overflow-y-auto px-4 py-1 font-mono text-[11px] leading-5">
        {logs.length === 0 && (
          <div className="py-2 text-gray-400">No activity yet.</div>
        )}
        {logs.map((log, i) => (
          <div key={i} className="flex gap-2 whitespace-pre-wrap">
            <span className="shrink-0 text-gray-400">
              {log.ts.slice(11, 19)}
            </span>
            <span className={`shrink-0 ${LEVEL_COLOR[log.level] ?? ""}`}>
              {log.level.toUpperCase().padEnd(5)}
            </span>
            <span className="text-gray-700 dark:text-gray-300">
              {log.message}
            </span>
          </div>
        ))}
        <div ref={endRef} />
      </div>
    </div>
  );
}
