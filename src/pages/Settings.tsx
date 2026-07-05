import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { useApp } from "../store";
import {
  configureNotificationMirroring,
  getSettings,
  updateSetting,
  errorMessage,
  notify,
} from "../api";
import { Card, Button } from "../components/ui";
import SetupCard from "../components/SetupCard";
import { applyTheme } from "../theme";

const field =
  "rounded-lg border border-gray-200 bg-white px-3 py-1.5 text-sm dark:border-gray-700 dark:bg-gray-800";

export default function Settings() {
  const { settings, setSettings } = useApp();
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    getSettings()
      .then((s) => {
        setSettings(s);
        setLoaded(true);
      })
      .catch((e) => notify("error", errorMessage(e)));
  }, [setSettings]);

  const set = async (key: string, value: string) => {
    setSettings({ ...settings, [key]: value });
    try {
      await updateSetting(key, value);
      if (key === "theme") applyTheme(value);
    } catch (e) {
      notify("error", errorMessage(e));
    }
  };

  const pickFolder = async (key: string, title: string) => {
    const dir = await open({ directory: true, title });
    if (typeof dir === "string") await set(key, dir);
  };

  if (!loaded) return null;

  const theme = settings.theme ?? "system";
  const gpuMode = settings.gpu_mode ?? "host";

  return (
    <div className="mx-auto max-w-3xl space-y-4">
      <h1 className="text-lg font-semibold">Settings</h1>

      <SetupCard />

      <Card title="Appearance">
        <label className="flex items-center justify-between text-sm">
          <span>Theme</span>
          <select
            className={field}
            value={theme}
            onChange={(e) => set("theme", e.target.value)}
          >
            <option value="system">System</option>
            <option value="light">Light</option>
            <option value="dark">Dark</option>
          </select>
        </label>
      </Card>

      <Card title="Emulator defaults">
        <div className="space-y-3 text-sm">
          <label className="flex items-center justify-between">
            <span>
              GPU mode
              <span className="block text-xs text-gray-400">
                “host” uses Metal (recommended); switch to SwiftShader if
                rendering glitches
              </span>
            </span>
            <select
              className={field}
              value={gpuMode}
              onChange={(e) => set("gpu_mode", e.target.value)}
            >
              <option value="host">host (Metal)</option>
              <option value="swiftshader_indirect">
                swiftshader_indirect (software)
              </option>
              <option value="auto">auto</option>
            </select>
          </label>
          <label className="flex items-center justify-between">
            <span>Default RAM (new devices)</span>
            <select
              className={field}
              value={settings.default_ram_mb ?? "4096"}
              onChange={(e) => set("default_ram_mb", e.target.value)}
            >
              {[2, 3, 4, 6, 8, 12, 16].map((gb) => (
                <option key={gb} value={gb * 1024}>
                  {gb} GB
                </option>
              ))}
            </select>
          </label>
          <label className="flex items-center justify-between">
            <span>Default CPU cores</span>
            <select
              className={field}
              value={settings.default_cpu_cores ?? "4"}
              onChange={(e) => set("default_cpu_cores", e.target.value)}
            >
              {[1, 2, 4, 6, 8].map((c) => (
                <option key={c} value={c}>
                  {c}
                </option>
              ))}
            </select>
          </label>
        </div>
      </Card>

      <Card title="Folders">
        <div className="space-y-3 text-sm">
          <div className="flex items-center justify-between gap-4">
            <span>
              Screenshots
              <span className="block max-w-md truncate text-xs text-gray-400">
                {settings.screenshot_dir ?? "~/Pictures/WAndroid (default)"}
              </span>
            </span>
            <Button
              onClick={() => pickFolder("screenshot_dir", "Screenshot folder")}
            >
              Choose…
            </Button>
          </div>
          <div className="flex items-center justify-between gap-4">
            <span>
              Downloads (from device)
              <span className="block max-w-md truncate text-xs text-gray-400">
                {settings.download_dir ?? "Ask every time (default)"}
              </span>
            </span>
            <Button
              onClick={() => pickFolder("download_dir", "Download folder")}
            >
              Choose…
            </Button>
          </div>
        </div>
      </Card>

      <Card title="Device experience">
        <div className="space-y-3 text-sm">
          <label className="flex items-center justify-between">
            <span>
              Show native emulator window
              <span className="block text-xs text-gray-400">
                Devices run hidden by default — the screen lives in the Display
                tab. Enable to also open the emulator's own window (takes effect
                on next start).
              </span>
            </span>
            <input
              type="checkbox"
              className="size-4 accent-emerald-600"
              checked={settings.native_window === "true"}
              onChange={(e) =>
                set("native_window", e.target.checked ? "true" : "false")
              }
            />
          </label>
          <label className="flex items-center justify-between">
            <span>
              Clipboard sync
              <span className="block text-xs text-gray-400">
                Bidirectional Mac ⇄ Android clipboard while the embedded display
                is streaming
              </span>
            </span>
            <input
              type="checkbox"
              className="size-4 accent-emerald-600"
              checked={settings.clipboard_sync !== "false"}
              onChange={(e) =>
                set("clipboard_sync", e.target.checked ? "true" : "false")
              }
            />
          </label>
          <label className="flex items-center justify-between">
            <span>
              Fast snapshots (Lightweight)
              <span className="block text-xs text-gray-400">
                Suspend Lightweight devices to a snapshot on stop and resume
                them in under a second on the next start (instead of a ~40 s
                boot). Uses extra disk for the saved state.
              </span>
            </span>
            <input
              type="checkbox"
              className="size-4 accent-emerald-600"
              checked={settings.fast_snapshot !== "false"}
              onChange={(e) =>
                set("fast_snapshot", e.target.checked ? "true" : "false")
              }
            />
          </label>
          <label className="flex items-center justify-between">
            <span>
              Notification mirroring
              <span className="block text-xs text-gray-400">
                Forward Android notifications to the macOS Notification Center
                (poll-based)
              </span>
            </span>
            <input
              type="checkbox"
              className="size-4 accent-emerald-600"
              checked={settings.notification_mirroring === "true"}
              onChange={(e) => {
                const enabled = e.target.checked;
                set("notification_mirroring", enabled ? "true" : "false");
                configureNotificationMirroring(
                  enabled,
                  Number(settings.notification_interval ?? "5"),
                ).catch((err) => notify("error", errorMessage(err)));
              }}
            />
          </label>
          <label className="flex items-center justify-between">
            <span>Notification polling interval</span>
            <select
              className={field}
              value={settings.notification_interval ?? "5"}
              onChange={(e) => {
                set("notification_interval", e.target.value);
                configureNotificationMirroring(
                  settings.notification_mirroring === "true",
                  Number(e.target.value),
                ).catch(() => {});
              }}
            >
              {[2, 5, 10, 30].map((s) => (
                <option key={s} value={s}>
                  {s} s
                </option>
              ))}
            </select>
          </label>
        </div>
      </Card>

      <Card title="Developer">
        <label className="flex items-center justify-between text-sm">
          <span>
            Developer mode
            <span className="block text-xs text-gray-400">
              Reveals the Logs and Density Lab pages, raw adb shell access and
              verbose logging. Off by default to keep the UI simple.
            </span>
          </span>
          <input
            type="checkbox"
            className="size-4 accent-emerald-600"
            checked={settings.developer_mode === "true"}
            onChange={(e) =>
              set("developer_mode", e.target.checked ? "true" : "false")
            }
          />
        </label>
      </Card>
    </div>
  );
}
