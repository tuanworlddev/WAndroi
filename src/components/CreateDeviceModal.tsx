import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { SystemImage } from "../types";
import {
  acceptLicenses,
  createDevice,
  listSystemImages,
  errorMessage,
  errorDetail,
  notify,
} from "../api";
import { useApp } from "../store";
import { Button, Spinner } from "./ui";

/** Field-level validation; returns error strings keyed by field. */
export function validateDeviceForm(input: {
  name: string;
  width: number;
  height: number;
  dpi: number;
}): Record<string, string> {
  const errors: Record<string, string> = {};
  const name = input.name.trim();
  if (!name) errors.name = "Device name is required";
  else if (name.length > 40) errors.name = "Keep the name under 40 characters";
  if (!Number.isFinite(input.width) || input.width < 320 || input.width > 3840)
    errors.width = "Width must be 320–3840";
  if (
    !Number.isFinite(input.height) ||
    input.height < 320 ||
    input.height > 3840
  )
    errors.height = "Height must be 320–3840";
  if (!Number.isFinite(input.dpi) || input.dpi < 120 || input.dpi > 640)
    errors.dpi = "DPI must be 120–640";
  return errors;
}

const RESOLUTION_PRESETS = [
  { label: "Phone (1080×1920)", w: 1080, h: 1920, dpi: 420 },
  { label: "Tablet (1600×2560)", w: 1600, h: 2560, dpi: 320 },
  { label: "Custom", w: 0, h: 0, dpi: 0 },
];

interface Progress {
  step: string;
  percent: number;
}

export default function CreateDeviceModal({
  onClose,
}: {
  onClose: () => void;
}) {
  const [images, setImages] = useState<SystemImage[] | null>(null);
  const [imagesError, setImagesError] = useState<string | null>(null);

  const instances = useApp((s) => s.instances);
  const [name, setName] = useState(() => {
    // Sequential default: "My Device N" (next free number).
    let n = 1;
    const taken = new Set(instances.map((i) => i.name));
    while (taken.has(`My Device ${n}`)) n++;
    return `My Device ${n}`;
  });
  const [image, setImage] = useState<string>("");
  const [preset, setPreset] = useState(0);
  const [width, setWidth] = useState(1080);
  const [height, setHeight] = useState(1920);
  const [dpi, setDpi] = useState(420);
  const [ramGb, setRamGb] = useState(4);
  const [cores, setCores] = useState(4);

  const [creating, setCreating] = useState(false);
  const [licenseChecked, setLicenseChecked] = useState(false);
  const [progress, setProgress] = useState<Progress | null>(null);
  const [error, setError] = useState<{
    msg: string;
    detail: string | null;
  } | null>(null);

  useEffect(() => {
    listSystemImages()
      .then((list) => {
        setImages(list);
        // Default: newest installed image, else newest available.
        const preferred = list.find((i) => i.installed) ?? list[0];
        if (preferred) setImage(preferred.package);
      })
      .catch((e) => setImagesError(errorMessage(e)));
  }, []);

  useEffect(() => {
    const unlisten = listen<Progress>("create-progress", (event) => {
      setProgress(event.payload);
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, []);

  const applyPreset = (idx: number) => {
    setPreset(idx);
    const p = RESOLUTION_PRESETS[idx];
    if (p.w > 0) {
      setWidth(p.w);
      setHeight(p.h);
      setDpi(p.dpi);
    }
  };

  const selectedImage = images?.find((i) => i.package === image);
  const needsDownload = selectedImage && !selectedImage.installed;
  const sdkStatus = useApp((s) => s.sdkStatus);
  const needsLicense =
    !!needsDownload && !sdkStatus?.licenses_accepted && !licenseChecked;

  const fieldErrors = validateDeviceForm({ name, width, height, dpi });
  const isValid = Object.keys(fieldErrors).length === 0 && !!image;

  const submit = async () => {
    if (!isValid || needsLicense) return;
    setCreating(true);
    setError(null);
    try {
      if (needsDownload && licenseChecked && !sdkStatus?.licenses_accepted) {
        await acceptLicenses();
      }
      const instance = await createDevice({
        name: name.trim(),
        system_image: image,
        resolution_width: width,
        resolution_height: height,
        dpi,
        ram_mb: ramGb * 1024,
        cpu_cores: cores,
      });
      notify("success", `Device "${instance.name}" created`);
      onClose();
    } catch (e) {
      setError({ msg: errorMessage(e), detail: errorDetail(e) });
      setCreating(false);
      setProgress(null);
    }
  };

  const field =
    "w-full rounded-lg border border-gray-200 bg-white px-3 py-1.5 text-sm dark:border-gray-700 dark:bg-gray-800";

  return (
    <div className="animate-overlay-in fixed inset-0 z-50 flex items-center justify-center bg-black/30">
      <div className="animate-modal-in max-h-[90vh] w-[480px] overflow-y-auto rounded-xl border border-gray-200 bg-white p-5 shadow-xl dark:border-gray-700 dark:bg-gray-900">
        <h2 className="mb-4 text-base font-semibold">Create device</h2>

        <div className="space-y-3">
          <label className="block text-sm">
            <span className="mb-1 block text-xs font-medium text-gray-500">
              Device name
            </span>
            <input
              className={`${field} ${fieldErrors.name ? "border-red-400 dark:border-red-700" : ""}`}
              value={name}
              onChange={(e) => setName(e.target.value)}
              disabled={creating}
            />
            {fieldErrors.name && (
              <span className="mt-0.5 block text-xs text-red-500">
                {fieldErrors.name}
              </span>
            )}
          </label>

          <label className="block text-sm">
            <span className="mb-1 block text-xs font-medium text-gray-500">
              Android version (arm64 Google Play images)
            </span>
            {images === null && !imagesError && (
              <div className="flex items-center gap-2 py-1 text-xs text-gray-500">
                <Spinner /> Loading image list…
              </div>
            )}
            {imagesError && (
              <div className="text-xs text-red-500">{imagesError}</div>
            )}
            {images && (
              <select
                className={field}
                value={image}
                onChange={(e) => setImage(e.target.value)}
                disabled={creating}
              >
                {images.map((img) => (
                  <option key={img.package} value={img.package}>
                    {img.display_name}
                    {img.installed
                      ? " — installed"
                      : ` — download ${img.size_mb > 0 ? `${(img.size_mb / 1024).toFixed(1)} GB` : ""}`}
                  </option>
                ))}
              </select>
            )}
          </label>

          <label className="block text-sm">
            <span className="mb-1 block text-xs font-medium text-gray-500">
              Resolution
            </span>
            <select
              className={field}
              value={preset}
              onChange={(e) => applyPreset(Number(e.target.value))}
              disabled={creating}
            >
              {RESOLUTION_PRESETS.map((p, i) => (
                <option key={p.label} value={i}>
                  {p.label}
                </option>
              ))}
            </select>
          </label>

          {RESOLUTION_PRESETS[preset].label === "Custom" && (
            <div className="grid grid-cols-3 gap-2">
              <label className="text-sm">
                <span className="mb-1 block text-xs text-gray-500">Width</span>
                <input
                  type="number"
                  className={`${field} ${fieldErrors.width ? "border-red-400 dark:border-red-700" : ""}`}
                  value={width}
                  min={320}
                  max={3840}
                  onChange={(e) => setWidth(Number(e.target.value))}
                  disabled={creating}
                />
                {fieldErrors.width && (
                  <span className="mt-0.5 block text-[11px] text-red-500">
                    {fieldErrors.width}
                  </span>
                )}
              </label>
              <label className="text-sm">
                <span className="mb-1 block text-xs text-gray-500">Height</span>
                <input
                  type="number"
                  className={`${field} ${fieldErrors.height ? "border-red-400 dark:border-red-700" : ""}`}
                  value={height}
                  min={320}
                  max={3840}
                  onChange={(e) => setHeight(Number(e.target.value))}
                  disabled={creating}
                />
                {fieldErrors.height && (
                  <span className="mt-0.5 block text-[11px] text-red-500">
                    {fieldErrors.height}
                  </span>
                )}
              </label>
              <label className="text-sm">
                <span className="mb-1 block text-xs text-gray-500">DPI</span>
                <input
                  type="number"
                  className={`${field} ${fieldErrors.dpi ? "border-red-400 dark:border-red-700" : ""}`}
                  value={dpi}
                  min={120}
                  max={640}
                  onChange={(e) => setDpi(Number(e.target.value))}
                  disabled={creating}
                />
                {fieldErrors.dpi && (
                  <span className="mt-0.5 block text-[11px] text-red-500">
                    {fieldErrors.dpi}
                  </span>
                )}
              </label>
            </div>
          )}

          <div className="grid grid-cols-2 gap-2">
            <label className="text-sm">
              <span className="mb-1 block text-xs font-medium text-gray-500">
                RAM: {ramGb} GB
              </span>
              <input
                type="range"
                min={1}
                max={16}
                value={ramGb}
                onChange={(e) => setRamGb(Number(e.target.value))}
                className="w-full accent-emerald-600"
                disabled={creating}
              />
            </label>
            <label className="text-sm">
              <span className="mb-1 block text-xs font-medium text-gray-500">
                CPU cores: {cores}
              </span>
              <input
                type="range"
                min={1}
                max={8}
                value={cores}
                onChange={(e) => setCores(Number(e.target.value))}
                className="w-full accent-emerald-600"
                disabled={creating}
              />
            </label>
          </div>
        </div>

        {creating && (
          <div className="mt-4 space-y-1">
            <div className="flex justify-between text-xs text-gray-500">
              <span>
                {progress?.step === "downloading" &&
                  "Downloading system image…"}
                {progress?.step === "unzipping" && "Unpacking system image…"}
                {progress?.step === "installing" && "Installing system image…"}
                {progress?.step === "creating" && "Creating virtual device…"}
                {progress?.step === "done" && "Done"}
                {!progress &&
                  (needsDownload ? "Preparing download…" : "Creating…")}
              </span>
              {progress && progress.step !== "creating" && (
                <span>{progress.percent}%</span>
              )}
            </div>
            <div className="h-1.5 overflow-hidden rounded-full bg-gray-100 dark:bg-gray-800">
              <div
                className="h-full rounded-full bg-emerald-500 transition-all duration-300"
                style={{
                  width: progress ? `${progress.percent}%` : "8%",
                }}
              />
            </div>
          </div>
        )}

        {error && (
          <div className="mt-4 rounded-lg border border-red-200 bg-red-50 p-3 text-xs text-red-700 dark:border-red-900 dark:bg-red-950 dark:text-red-300">
            <div className="font-medium">{error.msg}</div>
            {error.detail && (
              <details className="mt-1">
                <summary className="cursor-pointer text-red-500">
                  Details
                </summary>
                <pre className="mt-1 max-h-32 overflow-auto whitespace-pre-wrap">
                  {error.detail}
                </pre>
              </details>
            )}
          </div>
        )}

        {needsDownload && !sdkStatus?.licenses_accepted && !creating && (
          <label className="mt-4 flex items-start gap-2 text-xs text-gray-600 dark:text-gray-300">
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
              for downloading this system image from Google.
            </span>
          </label>
        )}

        <div className="mt-5 flex justify-end gap-2">
          <Button onClick={onClose} disabled={creating}>
            Cancel
          </Button>
          <Button
            variant="primary"
            onClick={submit}
            disabled={creating || !isValid || needsLicense}
            title={
              needsLicense
                ? "Accept the license terms to download this image"
                : !isValid && !creating
                  ? (Object.values(fieldErrors)[0] ??
                    "Select an Android version")
                  : undefined
            }
          >
            {creating ? (
              <span className="flex items-center gap-2">
                <Spinner /> Creating…
              </span>
            ) : needsDownload ? (
              "Download & create"
            ) : (
              "Create"
            )}
          </Button>
        </div>
      </div>
    </div>
  );
}
