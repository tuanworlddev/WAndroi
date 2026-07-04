import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { useApp } from "../store";
import type { SetupProgress } from "../types";

const STEP_LABEL: Record<string, string> = {
  "platform-tools": "Installing device bridge…",
  emulator: "Installing Android Emulator…",
  "system-image": "Installing Android system…",
};

/**
 * Full-screen "preparing your environment" screen shown during the automatic
 * first-run setup. Disappears on its own when the runtime is ready — the
 * user never interacts with it, they just wait a moment.
 */
export default function FirstRunOverlay() {
  const setupActive = useApp((s) => s.setupActive);
  const [progress, setProgress] = useState<SetupProgress | null>(null);

  useEffect(() => {
    if (!setupActive) return;
    const unlisten = listen<SetupProgress>("setup-progress", (event) => {
      setProgress(event.payload);
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [setupActive]);

  if (!setupActive) return null;

  const label = progress
    ? (STEP_LABEL[progress.component] ??
      (progress.phase === "done" ? "Almost there…" : "Preparing…"))
    : "Preparing your Android environment…";
  const showPercent =
    progress && ["downloading", "unzipping"].includes(progress.phase);

  return (
    <div className="animate-overlay-in fixed inset-0 z-[90] flex flex-col items-center justify-center gap-5 bg-white dark:bg-gray-950">
      <div className="flex size-16 items-center justify-center rounded-2xl bg-emerald-600 text-3xl font-bold text-white shadow-lg">
        W
      </div>
      <div className="text-center">
        <h1 className="text-lg font-semibold">Setting up WAndroid</h1>
        <p className="mt-1 text-sm text-gray-500">
          {label}
          {showPercent ? ` ${progress?.percent}%` : ""}
        </p>
      </div>
      <div className="h-1.5 w-72 overflow-hidden rounded-full bg-gray-100 dark:bg-gray-800">
        <div
          className={`h-full rounded-full bg-emerald-500 transition-all duration-300 ${
            showPercent ? "" : "animate-pulse"
          }`}
          style={{ width: showPercent ? `${progress?.percent}%` : "100%" }}
        />
      </div>
      <p className="max-w-sm text-center text-xs text-gray-400">
        One-time setup — Android installs into WAndroid's own data folder. This
        usually takes under a minute.
      </p>
    </div>
  );
}
