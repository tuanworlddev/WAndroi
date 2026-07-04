import { useState } from "react";
import { useApp } from "../store";
import { updateSetting } from "../api";
import { Button } from "./ui";
import SetupCard from "./SetupCard";
import CreateDeviceModal from "./CreateDeviceModal";

/**
 * First-run wizard: Welcome → one-time runtime setup → first device.
 * Shown until a device exists or the user skips it (settings.wizard_done).
 */
export default function SetupWizard() {
  const { sdkStatus, instances, settings, setSettings } = useApp();
  const [step, setStep] = useState(0);
  const [showCreate, setShowCreate] = useState(false);

  const done = settings.wizard_done === "true" || instances.length > 0;
  if (done || sdkStatus === null) return null;

  const finish = () => {
    setSettings({ ...settings, wizard_done: "true" });
    updateSetting("wizard_done", "true").catch(console.error);
  };

  return (
    <div className="animate-overlay-in fixed inset-0 z-40 flex items-center justify-center bg-black/40">
      <div className="animate-modal-in max-h-[90vh] w-[560px] overflow-y-auto rounded-xl border border-gray-200 bg-white p-6 shadow-xl dark:border-gray-700 dark:bg-gray-900">
        <div className="mb-4 flex items-center gap-2">
          {[0, 1, 2].map((i) => (
            <span
              key={i}
              className={`h-1 flex-1 rounded-full ${
                i <= step ? "bg-emerald-500" : "bg-gray-200 dark:bg-gray-700"
              }`}
            />
          ))}
        </div>

        {step === 0 && (
          <div className="space-y-3">
            <h2 className="text-lg font-semibold">Welcome to WAndroid</h2>
            <p className="text-sm text-gray-600 dark:text-gray-300">
              WAndroid manages official Android Emulator devices on your Mac:
              create devices with the Google Play Store, install apps, transfer
              files, and take screenshots — all from one dashboard.
            </p>
            <p className="text-sm text-gray-600 dark:text-gray-300">
              Devices run in the background — their screens stream straight into
              WAndroid's Display tab with near-native input latency.
            </p>
            <p className="text-xs text-gray-400">
              Everything Android needs ships inside WAndroid — no Android
              Studio, SDK or Java required. Allow about 10 GB of disk space per
              device.
            </p>
          </div>
        )}

        {step === 1 && (
          <div className="space-y-3">
            <h2 className="text-lg font-semibold">One-time setup</h2>
            <p className="text-sm text-gray-600 dark:text-gray-300">
              WAndroid installs its own private Android runtime (emulator,
              device bridge and system image) into its data folder. This happens
              once and takes seconds when components ship inside the app.
            </p>
            <SetupCard />
          </div>
        )}

        {step === 2 && (
          <div className="space-y-3">
            <h2 className="text-lg font-semibold">Create your first device</h2>
            <p className="text-sm text-gray-600 dark:text-gray-300">
              A device is an Android virtual machine with the Google Play Store.
              If the Android system image isn't downloaded yet, WAndroid
              downloads it for you (about 1.5–2.5 GB).
            </p>
            <Button variant="primary" onClick={() => setShowCreate(true)}>
              Create device
            </Button>
            {showCreate && (
              <CreateDeviceModal
                onClose={() => {
                  setShowCreate(false);
                  // If a device was created, `instances` updates and the
                  // wizard disappears on its own.
                }}
              />
            )}
          </div>
        )}

        <div className="mt-6 flex items-center justify-between">
          <button
            className="text-xs text-gray-400 hover:text-gray-600"
            onClick={finish}
          >
            Skip setup
          </button>
          <div className="flex gap-2">
            {step > 0 && (
              <Button onClick={() => setStep(step - 1)}>Back</Button>
            )}
            {step < 2 && (
              <Button
                variant="primary"
                onClick={() => setStep(step + 1)}
                disabled={step === 1 && !sdkStatus.ready}
                title={
                  step === 1 && !sdkStatus.ready
                    ? "Finish the runtime setup first"
                    : undefined
                }
              >
                {step === 0 ? "Get started" : "Next"}
              </Button>
            )}
          </div>
        </div>
      </div>
    </div>
  );
}
