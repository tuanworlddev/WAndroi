import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Smartphone, X, Cpu } from "lucide-react";
import {
  microvmAndroidAvailable,
  microvmBaseProvisioned,
  microvmProvisionBase,
  microvmHostFreeMb,
  createMicrovmInstance,
  errorMessage,
  notify,
} from "../api";
import { Button, Spinner } from "./ui";

/**
 * Create a lightweight (microVM / Waydroid) instance. If the shared base rootfs
 * isn't provisioned yet, this first runs the one-time provisioning (~20-40 min)
 * with a live progress bar, then creates an instant COW clone as the instance.
 */
export default function LightweightModal({ onClose }: { onClose: () => void }) {
  const [available, setAvailable] = useState<boolean | null>(null);
  const [provisioned, setProvisioned] = useState<boolean | null>(null);
  const [name, setName] = useState("Light Device");
  // Default 1.5 GB: with the in-guest zram swap, Android 13 idles comfortably
  // and the host pays ~0.5 GB less per instance than the old 2 GB default.
  const [ramMb, setRamMb] = useState(1536);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<{ pct: number; msg: string } | null>(
    null,
  );
  const [freeMb, setFreeMb] = useState<number | null>(null);

  useEffect(() => {
    microvmAndroidAvailable()
      .then(setAvailable)
      .catch(() => setAvailable(false));
    microvmBaseProvisioned()
      .then(setProvisioned)
      .catch(() => setProvisioned(false));
    microvmHostFreeMb()
      .then(setFreeMb)
      .catch(() => {});
    const un = listen<{ percent: number; message: string }>(
      "microvm-provision-progress",
      (e) => setProgress({ pct: e.payload.percent, msg: e.payload.message }),
    );
    return () => {
      un.then((f) => f());
    };
  }, []);

  // An instance costs about its allocation + ~256 MB of VZ overhead (same
  // formula as the backend's reserved-RAM estimate); keep ~2 GB for macOS.
  const capacity =
    freeMb != null
      ? Math.max(0, Math.floor((freeMb - 2000) / (ramMb + 256)))
      : null;

  const provision = async () => {
    setBusy(true);
    setProgress({ pct: 0, msg: "Starting…" });
    try {
      await microvmProvisionBase();
      setProvisioned(true);
      notify("success", "Base image provisioned");
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(false);
      setProgress(null);
    }
  };

  const create = async () => {
    setBusy(true);
    try {
      await createMicrovmInstance(name.trim() || "Light Device", ramMb);
      notify("success", `Created lightweight instance "${name.trim()}"`);
      onClose();
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="animate-overlay-in fixed inset-0 z-50 flex items-center justify-center bg-black/40 p-4">
      <div className="animate-modal-in w-full max-w-md rounded-lg bg-white p-5 shadow-xl dark:bg-gray-900">
        <div className="mb-3 flex items-center justify-between">
          <h2 className="flex items-center gap-2 text-base font-semibold">
            <Smartphone className="size-4 text-emerald-600" /> New lightweight
            instance
          </h2>
          <button
            onClick={onClose}
            className="text-gray-400 hover:text-gray-600"
          >
            <X className="size-4" />
          </button>
        </div>

        <p className="mb-4 text-xs text-gray-500">
          Runs Android 13 (Waydroid) in a VZ Linux microVM — up to ~2 GB host
          RAM each (capped) vs ~2.6 GB for a standard emulator, and an instant
          copy of the base image.{" "}
          <span className="text-amber-600 dark:text-amber-400">
            No Google Play / GApps; software GPU.
          </span>
          {capacity != null && (
            <>
              {" "}
              With your current free RAM you can run about <b>
                ~{capacity}
              </b>{" "}
              lightweight instance{capacity === 1 ? "" : "s"} at once.
            </>
          )}
        </p>

        {available === false ? (
          <div className="rounded-md bg-gray-50 p-3 text-xs text-gray-500 dark:bg-gray-800">
            The microVM engine isn't available in this build (the binder kernel
            isn't bundled). Build it with{" "}
            <code>resources/vz/build-kernel-android.sh</code>.
          </div>
        ) : provisioned === false ? (
          <div className="space-y-3">
            <div className="rounded-md bg-amber-50 p-3 text-xs text-amber-800 dark:bg-amber-950 dark:text-amber-300">
              First use downloads and builds the shared base image (Debian +
              Waydroid + Android, ~20-40 min). It's a one-time step — every
              instance after is an instant copy.
            </div>
            {progress && (
              <div>
                <div className="mb-1 flex justify-between text-xs text-gray-500">
                  <span>{progress.msg}</span>
                  <span>{progress.pct}%</span>
                </div>
                <div className="h-2 overflow-hidden rounded-full bg-gray-200 dark:bg-gray-700">
                  <div
                    className="h-full bg-emerald-500 transition-all"
                    style={{ width: `${progress.pct}%` }}
                  />
                </div>
              </div>
            )}
            <Button variant="primary" onClick={provision} disabled={busy}>
              {busy ? <Spinner /> : <Cpu className="size-4" />}
              {busy ? "Provisioning…" : "Provision base image"}
            </Button>
          </div>
        ) : (
          <div className="space-y-3">
            <label className="block text-sm">
              <span className="mb-1 block text-gray-600 dark:text-gray-300">
                Name
              </span>
              <input
                className="w-full rounded-md border border-gray-300 px-2 py-1.5 text-sm dark:border-gray-700 dark:bg-gray-800"
                value={name}
                onChange={(e) => setName(e.target.value)}
                autoFocus
              />
            </label>
            <div className="block text-sm">
              <span className="mb-1 block text-gray-600 dark:text-gray-300">
                RAM:{" "}
                {ramMb % 1024 === 0
                  ? `${ramMb / 1024} GB`
                  : `${(ramMb / 1024).toFixed(1)} GB`}
              </span>
              <div className="flex gap-1.5">
                {[
                  { mb: 1024, label: "1 GB · saver" },
                  { mb: 1536, label: "1.5 GB · default" },
                  { mb: 2048, label: "2 GB" },
                  { mb: 4096, label: "4 GB" },
                ].map((p) => (
                  <button
                    key={p.mb}
                    type="button"
                    onClick={() => setRamMb(p.mb)}
                    className={`rounded-md border px-2 py-1 text-xs transition-colors ${
                      ramMb === p.mb
                        ? "border-emerald-600 bg-emerald-50 text-emerald-700 dark:bg-emerald-950 dark:text-emerald-300"
                        : "border-gray-300 text-gray-500 hover:border-gray-400 dark:border-gray-700"
                    }`}
                  >
                    {p.label}
                  </button>
                ))}
              </div>
              <span className="mt-1 block text-xs text-gray-400">
                Compressed swap (zram) inside the device keeps low-RAM instances
                stable — 1–1.5 GB is enough for most apps and lets the most
                devices run at once. Storage is the shared 16 GB base image (not
                per-device).
              </span>
            </div>
            <div className="flex justify-end gap-2">
              <Button onClick={onClose} disabled={busy}>
                Cancel
              </Button>
              <Button variant="primary" onClick={create} disabled={busy}>
                {busy ? <Spinner /> : <Smartphone className="size-4" />}
                Create instance
              </Button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}
