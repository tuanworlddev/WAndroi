import { useApp, runningCount } from "../store";

export default function TopBar() {
  const { sdkStatus, instances, toggleLogDrawer, setPage } = useApp();
  const running = runningCount(instances);

  return (
    <header className="flex h-12 shrink-0 items-center justify-between border-b border-gray-200 bg-white px-4 dark:border-gray-800 dark:bg-gray-900">
      <div className="flex items-center gap-3 text-sm">
        <button
          onClick={() => setPage("settings")}
          className="flex items-center gap-2 rounded-full border border-gray-200 px-3 py-1 text-xs hover:bg-gray-50 dark:border-gray-700 dark:hover:bg-gray-800"
          title={sdkStatus?.sdk_root ?? "Android SDK not detected"}
        >
          <span
            className={`size-2 rounded-full ${
              sdkStatus == null
                ? "bg-gray-300"
                : sdkStatus.ready
                  ? "bg-emerald-500"
                  : "bg-red-500"
            }`}
          />
          {sdkStatus == null
            ? "Checking SDK…"
            : sdkStatus.ready
              ? "Android SDK ready"
              : "Android SDK missing"}
        </button>
        {running > 0 && (
          <span className="text-xs text-gray-500">
            {running} device{running > 1 ? "s" : ""} running
          </span>
        )}
      </div>
      <button
        onClick={toggleLogDrawer}
        className="rounded-lg px-2.5 py-1 text-xs text-gray-500 hover:bg-gray-100 dark:hover:bg-gray-800"
      >
        ≣ Activity
      </button>
    </header>
  );
}
