import { useEffect, useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { useApp } from "../store";
import { getSettings, updateSetting, errorMessage, notify } from "../api";
import { Card, Button } from "../components/ui";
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

  return (
    <div className="mx-auto max-w-3xl space-y-4">
      <h1 className="text-lg font-semibold">Settings</h1>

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
              Fast snapshots
              <span className="block text-xs text-gray-400">
                Suspend a device to a snapshot on stop and resume it in under a
                second on the next start (instead of a ~40 s boot). Uses extra
                disk for the saved state.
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
