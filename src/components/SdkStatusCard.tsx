import { useState } from "react";
import { open } from "@tauri-apps/plugin-dialog";
import { useApp } from "../store";
import { refreshSdkStatus, setSdkPath, errorMessage, notify } from "../api";
import { Card, Button, Spinner } from "./ui";

const SETUP_STEPS = [
  {
    text: "Install Android Studio (includes the Android SDK)",
    link: "https://developer.android.com/studio",
  },
  {
    text: "Open Android Studio → Settings → SDK Manager and note the “Android SDK Location”",
    link: null,
  },
  {
    text: "In SDK Manager → SDK Tools, install “Android SDK Command-line Tools” and “Android Emulator”",
    link: null,
  },
  {
    text: "Back in WAndroid, click “Choose folder…” below and select the SDK location",
    link: null,
  },
];

function BinaryRow({
  label,
  path,
  version,
}: {
  label: string;
  path: string | null;
  version: string | null;
}) {
  return (
    <div className="flex items-center gap-2 py-1 text-xs">
      <span
        className={`size-1.5 rounded-full ${path ? "bg-emerald-500" : "bg-red-400"}`}
      />
      <span className="w-24 font-medium">{label}</span>
      <span className="truncate text-gray-400" title={path ?? undefined}>
        {path ?? "not found"}
      </span>
      {version && (
        <span className="ml-auto shrink-0 text-gray-400">v{version}</span>
      )}
    </div>
  );
}

export default function SdkStatusCard() {
  const { sdkStatus, setSdkStatus } = useApp();
  const [busy, setBusy] = useState(false);

  const refresh = async () => {
    setBusy(true);
    try {
      const status = await refreshSdkStatus();
      setSdkStatus(status);
      notify("success", `SDK re-detected: ${status.sdk_root ?? "not found"}`);
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const chooseFolder = async () => {
    const dir = await open({
      directory: true,
      title: "Select Android SDK folder",
    });
    if (typeof dir !== "string") return;
    setBusy(true);
    try {
      const status = await setSdkPath(dir);
      setSdkStatus(status);
      notify(
        status.ready ? "success" : "info",
        status.ready
          ? `SDK path set: ${dir}`
          : `Path saved, but components are missing: ${status.missing.join(", ")}`,
      );
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  if (!sdkStatus) {
    return (
      <Card title="Android SDK">
        <div className="flex items-center gap-2 text-sm text-gray-500">
          <Spinner /> Detecting…
        </div>
      </Card>
    );
  }

  return (
    <Card
      title="Android SDK"
      actions={
        <>
          <Button onClick={refresh} disabled={busy}>
            {busy ? <Spinner /> : "Re-detect"}
          </Button>
          <Button onClick={chooseFolder} disabled={busy}>
            Choose folder…
          </Button>
        </>
      }
    >
      {sdkStatus.ready ? (
        <div className="space-y-1">
          <div className="flex items-center gap-2 text-sm">
            <span className="size-2.5 rounded-full bg-emerald-500" />
            <span className="font-medium">Ready</span>
            <span className="truncate text-xs text-gray-400">
              {sdkStatus.sdk_root}
              {sdkStatus.source ? ` (${sdkStatus.source})` : ""}
            </span>
          </div>
          <div className="pt-1">
            <BinaryRow label="adb" {...sdkStatus.adb} />
            <BinaryRow label="emulator" {...sdkStatus.emulator} />
            <BinaryRow label="avdmanager" {...sdkStatus.avdmanager} />
            <BinaryRow label="sdkmanager" {...sdkStatus.sdkmanager} />
          </div>
          {!sdkStatus.hypervisor_ok && (
            <p className="pt-1 text-xs text-red-500">
              Hardware virtualization (Hypervisor.framework) is unavailable —
              the emulator cannot run on this Mac.
            </p>
          )}
        </div>
      ) : (
        <div className="space-y-3">
          <div className="flex items-center gap-2 text-sm">
            <span className="size-2.5 rounded-full bg-red-500" />
            <span className="font-medium">
              {sdkStatus.sdk_root
                ? `SDK found, but components are missing: ${sdkStatus.missing.join(", ")}`
                : "Android SDK not found"}
            </span>
          </div>
          {sdkStatus.sdk_root && (
            <div>
              <BinaryRow label="adb" {...sdkStatus.adb} />
              <BinaryRow label="emulator" {...sdkStatus.emulator} />
              <BinaryRow label="avdmanager" {...sdkStatus.avdmanager} />
              <BinaryRow label="sdkmanager" {...sdkStatus.sdkmanager} />
              {sdkStatus.missing.includes("java") && (
                <p className="pt-1 text-xs text-amber-600">
                  A Java JDK (17+) is required for avdmanager/sdkmanager.
                  Install one with <code>brew install openjdk</code> or from
                  adoptium.net.
                </p>
              )}
            </div>
          )}
          <ol className="list-decimal space-y-1 pl-5 text-xs text-gray-600 dark:text-gray-300">
            {SETUP_STEPS.map((step, i) => (
              <li key={i}>
                {step.text}
                {step.link && (
                  <>
                    {" — "}
                    <a
                      href={step.link}
                      target="_blank"
                      rel="noreferrer"
                      className="text-emerald-600 underline"
                    >
                      {step.link}
                    </a>
                  </>
                )}
              </li>
            ))}
          </ol>
        </div>
      )}
    </Card>
  );
}
