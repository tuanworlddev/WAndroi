import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { InstalledApp } from "../types";
import { adb, errorMessage, notify } from "../api";
import { useApp } from "../store";
import { Package, RefreshCw } from "lucide-react";
import { Card, Button, EmptyState, Spinner } from "../components/ui";
import InstanceSelector from "../components/InstanceSelector";

function AppRow({
  app,
  instanceId,
  onChanged,
}: {
  app: InstalledApp;
  instanceId: string;
  onChanged: () => void;
}) {
  const [busy, setBusy] = useState(false);

  return (
    <li className="flex items-center gap-3 py-2">
      <div className="flex size-8 items-center justify-center rounded-lg bg-gray-100 text-sm dark:bg-gray-800">
        {app.package.split(".").pop()?.[0]?.toUpperCase() ?? "?"}
      </div>
      <div className="min-w-0 flex-1">
        <div className="truncate text-sm font-medium">{app.package}</div>
        <div className="text-xs text-gray-400">
          {app.version_name ?? (app.system ? "system app" : "user app")}
        </div>
      </div>
      <Button
        onClick={async () => {
          setBusy(true);
          try {
            await adb.launch(instanceId, app.package);
            notify("success", `Launched ${app.package}`);
          } catch (e) {
            notify("error", errorMessage(e));
          } finally {
            setBusy(false);
          }
        }}
        disabled={busy}
      >
        Launch
      </Button>
      {!app.system && (
        <Button
          variant="danger"
          onClick={async () => {
            if (!window.confirm(`Uninstall ${app.package}?`)) return;
            setBusy(true);
            try {
              await adb.uninstall(instanceId, app.package);
              notify("success", `Uninstalled ${app.package}`);
              onChanged();
            } catch (e) {
              notify("error", errorMessage(e));
            } finally {
              setBusy(false);
            }
          }}
          disabled={busy}
        >
          Uninstall
        </Button>
      )}
    </li>
  );
}

export default function Apps() {
  const [instanceId, setInstanceId] = useState<string | null>(null);
  const [apps, setApps] = useState<InstalledApp[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [installing, setInstalling] = useState(false);
  const [dragOver, setDragOver] = useState(false);
  // Installs target EVERY running device at once, so we count them for the UI.
  const runningCount = useApp(
    (s) => s.instances.filter((i) => i.status === "running").length,
  );

  const refresh = useCallback(async () => {
    if (!instanceId) {
      setApps(null);
      return;
    }
    setLoading(true);
    try {
      const list = await adb.listApps(instanceId, false);
      // Fetch versions for a small list (best-effort, sequential is fine).
      for (const app of list.slice(0, 30)) {
        app.version_name = (await adb
          .appVersion(instanceId, app.package)
          .catch(() => null)) as string | null;
      }
      setApps(list);
    } catch (e) {
      notify("error", errorMessage(e));
      setApps([]);
    } finally {
      setLoading(false);
    }
  }, [instanceId]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  // Install dropped/picked APKs on EVERY running device at once.
  const installFiles = useCallback(
    async (paths: string[]) => {
      const apks = paths.filter((p) => p.toLowerCase().endsWith(".apk"));
      if (apks.length === 0) {
        notify("info", "Drop .apk files to install");
        return;
      }
      setInstalling(true);
      for (const apk of apks) {
        const fileName = apk.split("/").pop();
        try {
          notify("info", `Installing ${fileName} on all running devices…`);
          const results = await adb.installApkAll(apk);
          const ok = results.filter((r) => r.ok).length;
          const failed = results.filter((r) => !r.ok);
          if (failed.length === 0) {
            notify("success", `Installed ${fileName} on ${ok} device(s)`);
          } else {
            notify(
              ok > 0 ? "info" : "error",
              `${fileName}: ${ok} ok, ${failed.length} failed — ${failed
                .map((f) => f.name)
                .join(", ")}`,
            );
          }
        } catch (e) {
          // Whole-op failure (e.g. no running devices).
          notify("error", errorMessage(e));
        }
      }
      setInstalling(false);
      refresh();
    },
    [refresh],
  );

  // Native OS file drag & drop (Tauri webview event carries real paths).
  useEffect(() => {
    const unlisten = getCurrentWebview().onDragDropEvent((event) => {
      if (event.payload.type === "over") setDragOver(true);
      else if (event.payload.type === "drop") {
        setDragOver(false);
        installFiles(event.payload.paths);
      } else setDragOver(false);
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [installFiles]);

  const pickApk = async () => {
    const file = await open({
      multiple: true,
      filters: [{ name: "Android app", extensions: ["apk"] }],
    });
    if (!file) return;
    installFiles(Array.isArray(file) ? file : [file]);
  };

  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <h1 className="text-lg font-semibold">Apps</h1>

      {/* Install targets EVERY running device at once — no per-device pick. */}
      <Card>
        <div
          className={`flex items-center justify-between rounded-lg border-2 border-dashed p-2 transition-colors ${
            dragOver
              ? "border-emerald-500 bg-emerald-50 dark:bg-emerald-950"
              : "border-transparent"
          }`}
        >
          <div>
            <div className="text-sm font-medium">
              Install APK on all devices
            </div>
            <div className="text-xs text-gray-400">
              Drop .apk files anywhere, or pick one —{" "}
              {runningCount === 0
                ? "no devices are running yet"
                : `installs on all ${runningCount} running device${runningCount === 1 ? "" : "s"} at once`}
            </div>
          </div>
          <Button onClick={pickApk} disabled={installing || runningCount === 0}>
            {installing ? <Spinner /> : "Choose APK…"}
          </Button>
        </div>
      </Card>

      <p className="px-1 text-xs text-gray-400">
        Devices run Waydroid without Google Play / GApps, so there's no Play
        Store — install apps by sideloading an APK. Dropping or picking a .apk
        here installs it on every running device at once; only running devices
        receive it.
      </p>

      <Card
        title="Installed apps"
        actions={
          <div className="flex items-center gap-2">
            <span className="text-xs text-gray-400">View device:</span>
            <InstanceSelector value={instanceId} onChange={setInstanceId} />
            {instanceId && (
              <Button onClick={refresh} disabled={loading}>
                {loading ? <Spinner /> : <RefreshCw className="size-3.5" />}
              </Button>
            )}
          </div>
        }
      >
        {!instanceId ? (
          <EmptyState
            icon={<Package />}
            title="Pick a device to see its apps"
            hint="Installs above hit every running device; choose one here to view or launch/uninstall its apps."
          />
        ) : apps === null || loading ? (
          <div className="flex items-center gap-2 py-6 text-sm text-gray-500">
            <Spinner /> Loading apps…
          </div>
        ) : apps.length === 0 ? (
          <EmptyState
            icon={<Package />}
            title="No user apps installed"
            hint="Sideload an APK above — it installs on every running device."
          />
        ) : (
          <ul className="divide-y divide-gray-100 dark:divide-gray-800">
            {apps.map((app) => (
              <AppRow
                key={app.package}
                app={app}
                instanceId={instanceId}
                onChanged={refresh}
              />
            ))}
          </ul>
        )}
      </Card>
    </div>
  );
}
