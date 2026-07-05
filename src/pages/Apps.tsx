import { useCallback, useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { getCurrentWebview } from "@tauri-apps/api/webview";
import type { InstalledApp } from "../types";
import { adb, errorMessage, notify } from "../api";
import { Package, RefreshCw } from "lucide-react";
import { Card, Button, EmptyState, Spinner } from "../components/ui";
import InstanceSelector from "../components/InstanceSelector";
import { useApp } from "../store";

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
  // Lightweight (microVM/Waydroid) devices ship no Google Play / GApps, so the
  // Play Store isn't installed — apps are sideloaded as APKs instead.
  const instances = useApp((s) => s.instances);
  const isMicrovm =
    instances.find((i) => i.id === instanceId)?.engine_type === "microvm";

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

  const installFiles = useCallback(
    async (paths: string[]) => {
      if (!instanceId) return;
      const apks = paths.filter((p) => p.toLowerCase().endsWith(".apk"));
      if (apks.length === 0) {
        notify("info", "Drop .apk files to install");
        return;
      }
      setInstalling(true);
      for (const apk of apks) {
        try {
          notify("info", `Installing ${apk.split("/").pop()}…`);
          await adb.installApk(instanceId, apk);
          notify("success", `Installed ${apk.split("/").pop()}`);
        } catch (e) {
          notify("error", errorMessage(e));
        }
      }
      setInstalling(false);
      refresh();
    },
    [instanceId, refresh],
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
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">Apps</h1>
        <InstanceSelector value={instanceId} onChange={setInstanceId} />
      </div>

      {!instanceId ? (
        <Card>
          <EmptyState
            icon={<Package />}
            title="No running device"
            hint="Start a device on the Instances page to manage its apps."
          />
        </Card>
      ) : (
        <>
          <div
            className={`grid gap-4 ${isMicrovm ? "grid-cols-1" : "grid-cols-2"}`}
          >
            {!isMicrovm && (
              <Card>
                <div className="flex items-center justify-between">
                  <div>
                    <div className="text-sm font-medium">Google Play Store</div>
                    <div className="text-xs text-gray-400">
                      Sign in with your Google account on the device screen
                      (Display tab)
                    </div>
                  </div>
                  <Button
                    variant="primary"
                    onClick={() =>
                      adb
                        .openPlayStore(instanceId)
                        .then(() => notify("success", "Play Store opened"))
                        .catch((e) => notify("error", errorMessage(e)))
                    }
                  >
                    Open Play Store
                  </Button>
                </div>
              </Card>
            )}
            <Card>
              <div
                className={`flex items-center justify-between rounded-lg border-2 border-dashed p-2 transition-colors ${
                  dragOver
                    ? "border-emerald-500 bg-emerald-50 dark:bg-emerald-950"
                    : "border-transparent"
                }`}
              >
                <div>
                  <div className="text-sm font-medium">Install APK</div>
                  <div className="text-xs text-gray-400">
                    Drop .apk files anywhere, or pick one
                  </div>
                </div>
                <Button onClick={pickApk} disabled={installing}>
                  {installing ? <Spinner /> : "Choose APK…"}
                </Button>
              </div>
            </Card>
          </div>

          {isMicrovm && (
            <p className="px-1 text-xs text-gray-400">
              Lightweight devices run Waydroid without Google Play / GApps, so
              there's no Play Store — install apps by sideloading an APK
              (download one in the device's browser on the Display tab, or drop
              a .apk here).
            </p>
          )}

          <Card
            title={`Installed apps${apps ? ` (${apps.length})` : ""}`}
            actions={
              <Button onClick={refresh} disabled={loading}>
                {loading ? <Spinner /> : <RefreshCw className="size-3.5" />}
              </Button>
            }
          >
            {apps === null || loading ? (
              <div className="flex items-center gap-2 py-6 text-sm text-gray-500">
                <Spinner /> Loading apps…
              </div>
            ) : apps.length === 0 ? (
              <EmptyState
                icon={<Package />}
                title="No user apps installed"
                hint={
                  isMicrovm
                    ? "Sideload an APK — drop a .apk here or download one in the browser."
                    : "Install an APK or get apps from the Play Store."
                }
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
        </>
      )}
    </div>
  );
}
