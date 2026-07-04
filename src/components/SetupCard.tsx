import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useApp } from "../store";
import type { SetupProgress } from "../types";
import {
  acceptLicenses,
  getSdkStatus,
  runInternalSetup,
  errorMessage,
  notify,
} from "../api";
import { Card, Button, Spinner } from "./ui";

const PHASE_LABEL: Record<string, string> = {
  copying: "Installing from app bundle…",
  downloading: "Downloading",
  unzipping: "Unpacking",
};

const COMPONENT_LABEL: Record<string, string> = {
  emulator: "Android Emulator",
  "platform-tools": "Device bridge (adb)",
  "system-image": "Android system (Google Play)",
};

function ComponentRow({
  label,
  installed,
  version,
}: {
  label: string;
  installed: boolean;
  version?: string | null;
}) {
  return (
    <div className="flex items-center gap-2 py-1 text-xs">
      <span
        className={`size-1.5 rounded-full ${installed ? "bg-emerald-500" : "bg-gray-300 dark:bg-gray-600"}`}
      />
      <span className="flex-1 font-medium">{label}</span>
      <span className="text-gray-400">
        {installed ? (version ? `v${version}` : "installed") : "not installed"}
      </span>
    </div>
  );
}

/**
 * First-run / repair card for the internal SDK. WAndroid is self-contained:
 * components come from the app bundle when shipped there, otherwise they are
 * downloaded from Google's official repository after license acceptance.
 */
export default function SetupCard() {
  const { sdkStatus, setSdkStatus } = useApp();
  const [running, setRunning] = useState(false);
  const [progress, setProgress] = useState<SetupProgress | null>(null);
  const [licenseChecked, setLicenseChecked] = useState(false);

  useEffect(() => {
    const unlisten = listen<SetupProgress>("setup-progress", (event) => {
      setProgress(event.payload);
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  if (!sdkStatus) {
    return (
      <Card title="Android runtime">
        <div className="flex items-center gap-2 text-sm text-gray-500">
          <Spinner /> Checking…
        </div>
      </Card>
    );
  }

  // Downloads happen only when the bundle doesn't already cover everything.
  const needsDownload = !(
    sdkStatus.bundle_available && sdkStatus.bundle_has_image
  );
  const licensesAccepted = sdkStatus.licenses_accepted || licenseChecked;

  const start = async () => {
    setRunning(true);
    setProgress(null);
    try {
      if (needsDownload && licenseChecked) {
        await acceptLicenses();
      }
      const status = await runInternalSetup();
      setSdkStatus(status);
      notify(
        status.ready ? "success" : "error",
        status.ready
          ? "Android runtime is ready"
          : "Setup finished but something is still missing — see Logs",
      );
    } catch (e) {
      notify("error", errorMessage(e));
      getSdkStatus().then(setSdkStatus).catch(console.error);
    } finally {
      setRunning(false);
      setProgress(null);
    }
  };

  return (
    <Card title="Android runtime">
      {sdkStatus.ready ? (
        <div className="space-y-1">
          <div className="flex items-center gap-2 text-sm">
            <span className="size-2.5 rounded-full bg-emerald-500" />
            <span className="font-medium">Ready — fully self-contained</span>
          </div>
          <ComponentRow
            label="Android Emulator"
            installed={sdkStatus.emulator.installed}
            version={sdkStatus.emulator.version}
          />
          <ComponentRow
            label="Device bridge (adb)"
            installed={sdkStatus.platform_tools.installed}
            version={sdkStatus.platform_tools.version}
          />
          <ComponentRow
            label={`Android system image${sdkStatus.installed_images.length > 1 ? "s" : ""} (${sdkStatus.installed_images.length})`}
            installed={sdkStatus.installed_images.length > 0}
          />
          <p className="pt-1 text-[11px] text-gray-400">
            Installed in {sdkStatus.data_dir}
          </p>
        </div>
      ) : (
        <div className="space-y-3">
          <div className="flex items-center gap-2 text-sm">
            <span className="size-2.5 rounded-full bg-amber-400" />
            <span className="font-medium">
              One-time setup needed
              {sdkStatus.bundle_available
                ? " — components ship inside the app"
                : ""}
            </span>
          </div>

          <div>
            <ComponentRow
              label="Android Emulator"
              installed={sdkStatus.emulator.installed}
              version={sdkStatus.emulator.version}
            />
            <ComponentRow
              label="Device bridge (adb)"
              installed={sdkStatus.platform_tools.installed}
              version={sdkStatus.platform_tools.version}
            />
            <ComponentRow
              label="Android system (Google Play)"
              installed={sdkStatus.installed_images.length > 0}
            />
          </div>

          {!sdkStatus.hypervisor_ok && (
            <p className="text-xs text-red-500">
              This Mac does not support hardware virtualization
              (Hypervisor.framework) — Android cannot run here.
            </p>
          )}

          {running ? (
            <div className="space-y-1">
              <div className="flex justify-between text-xs text-gray-500">
                <span>
                  {progress
                    ? `${COMPONENT_LABEL[progress.component] ?? progress.component}: ${PHASE_LABEL[progress.phase] ?? progress.phase}`
                    : "Preparing…"}
                </span>
                {progress &&
                  ["downloading", "unzipping"].includes(progress.phase) && (
                    <span>{progress.percent}%</span>
                  )}
              </div>
              <div className="h-1.5 overflow-hidden rounded-full bg-gray-100 dark:bg-gray-800">
                <div
                  className="h-full rounded-full bg-emerald-500 transition-all duration-300"
                  style={{ width: `${progress?.percent ?? 5}%` }}
                />
              </div>
            </div>
          ) : (
            <>
              {needsDownload && !licensesAccepted && (
                <label className="flex items-start gap-2 text-xs text-gray-600 dark:text-gray-300">
                  <input
                    type="checkbox"
                    className="mt-0.5 accent-emerald-600"
                    checked={licenseChecked}
                    onChange={(e) => setLicenseChecked(e.target.checked)}
                  />
                  <span>
                    I accept the{" "}
                    <a
                      href="https://developer.android.com/studio/terms"
                      target="_blank"
                      rel="noreferrer"
                      className="text-emerald-600 underline"
                    >
                      Android SDK license terms
                    </a>{" "}
                    (components are downloaded from Google's official
                    repository, ~2 GB).
                  </span>
                </label>
              )}
              <Button
                variant="primary"
                onClick={start}
                disabled={
                  !sdkStatus.hypervisor_ok ||
                  (needsDownload && !licensesAccepted)
                }
              >
                {sdkStatus.bundle_available && sdkStatus.bundle_has_image
                  ? "Finish setup (instant)"
                  : "Download & set up"}
              </Button>
            </>
          )}
        </div>
      )}
    </Card>
  );
}
