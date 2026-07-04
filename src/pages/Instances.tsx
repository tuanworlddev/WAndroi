import { useState } from "react";
import { useApp } from "../store";
import type { Instance } from "../types";
import {
  startInstance,
  stopInstance,
  forceStopInstance,
  stopAllInstances,
  deleteDevice,
  cloneDevice,
  getHostResources,
  setGpsLocation,
  openCamera,
  errorMessage,
  notify,
} from "../api";
import { Card, Button, EmptyState, Spinner } from "../components/ui";
import StatusDot from "../components/StatusDot";
import CreateDeviceModal from "../components/CreateDeviceModal";
import ScreenTools from "../components/ScreenTools";

function InstanceRow({ inst }: { inst: Instance }) {
  const [busy, setBusy] = useState(false);
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [cloneName, setCloneName] = useState<string | null>(null);
  const [gps, setGps] = useState({ lat: "21.0285", lng: "105.8542" });
  const selectInstance = useApp((s) => s.selectInstance);
  const setPage = useApp((s) => s.setPage);

  const act = async (fn: () => Promise<unknown>, okMsg?: string) => {
    setBusy(true);
    try {
      await fn();
      if (okMsg) notify("success", okMsg);
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const start = () =>
    act(async () => {
      // Resource guardrail: warn when RAM is likely to be exhausted.
      const res = await getHostResources();
      const projected = res.reserved_ram_mb + inst.ram_mb + 1024;
      if (projected > res.total_ram_mb * 0.7) {
        const ok = window.confirm(
          `Starting "${inst.name}" would reserve about ${Math.round(projected / 1024)} GB of your ${Math.round(res.total_ram_mb / 1024)} GB RAM across ${res.running_instances + 1} instance(s). The system may become slow. Start anyway?`,
        );
        if (!ok) return;
      }
      await startInstance(inst.id);
      notify(
        "info",
        `Starting "${inst.name}" — the emulator opens in its own window`,
      );
    });

  return (
    <li className="py-2.5">
      <div className="flex items-center gap-3">
        <StatusDot status={inst.status} />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2 text-sm font-medium">
            {inst.name}
            {inst.status === "booting" && (
              <span className="flex items-center gap-1.5 text-xs font-normal text-amber-500">
                <Spinner className="size-3" /> Booting Android…
              </span>
            )}
            {inst.status === "error" && (
              <span className="text-xs font-normal text-red-500">
                error — check Logs
              </span>
            )}
          </div>
          <div className="text-xs text-gray-400">
            {inst.android_version ? `Android ${inst.android_version} · ` : ""}
            {inst.resolution_width}×{inst.resolution_height} ·{" "}
            {Math.round(inst.ram_mb / 1024)} GB · {inst.cpu_cores} cores
          </div>
        </div>

        <div className="flex items-center gap-1.5">
          {inst.status === "stopped" || inst.status === "error" ? (
            <Button variant="primary" onClick={start} disabled={busy}>
              {busy ? <Spinner /> : "Start"}
            </Button>
          ) : (
            <Button
              onClick={() =>
                act(() => stopInstance(inst.id), `Stopped "${inst.name}"`)
              }
              disabled={busy}
            >
              {busy ? <Spinner /> : "Stop"}
            </Button>
          )}
          {inst.status === "running" && (
            <>
              <Button
                variant="primary"
                onClick={() => {
                  selectInstance(inst.id);
                  setPage("display");
                }}
                title="Open the embedded display (low-latency)"
              >
                📺 Display
              </Button>
              <Button
                onClick={() =>
                  act(async () => {
                    await stopInstance(inst.id);
                    await startInstance(inst.id);
                  }, `Restarting "${inst.name}"`)
                }
                disabled={busy}
              >
                Restart
              </Button>
            </>
          )}
          <Button
            variant="ghost"
            onClick={() => setShowAdvanced((v) => !v)}
            title="Advanced"
          >
            ⋯
          </Button>
        </div>
      </div>

      {inst.status === "running" && (
        <div className="mt-2 ml-5 space-y-2">
          <ScreenTools instanceId={inst.id} />
          <div className="flex flex-wrap items-center gap-1.5 text-xs">
            <span className="text-gray-400">Sensors:</span>
            <input
              className="w-24 rounded border border-gray-200 bg-white px-2 py-1 dark:border-gray-700 dark:bg-gray-900"
              value={gps.lat}
              onChange={(e) => setGps({ ...gps, lat: e.target.value })}
              placeholder="latitude"
              title="Latitude (-90..90)"
            />
            <input
              className="w-24 rounded border border-gray-200 bg-white px-2 py-1 dark:border-gray-700 dark:bg-gray-900"
              value={gps.lng}
              onChange={(e) => setGps({ ...gps, lng: e.target.value })}
              placeholder="longitude"
              title="Longitude (-180..180)"
            />
            <Button
              onClick={() => {
                const lat = parseFloat(gps.lat);
                const lng = parseFloat(gps.lng);
                if (Number.isNaN(lat) || Number.isNaN(lng)) {
                  notify("error", "Enter numeric coordinates");
                  return;
                }
                act(
                  () => setGpsLocation(inst.id, lat, lng),
                  `GPS set to ${lat}, ${lng}`,
                );
              }}
              disabled={busy}
              title="Send a GPS fix to the emulator (emulator-only feature)"
            >
              📍 Set location
            </Button>
            <Button
              onClick={() => act(() => openCamera(inst.id), "Camera opened")}
              disabled={busy}
              title="Opens the camera app (emulator virtual scene)"
            >
              📷 Camera
            </Button>
          </div>
        </div>
      )}

      {showAdvanced && (
        <div className="mt-2 ml-5 space-y-2 rounded-lg bg-gray-50 p-3 text-xs dark:bg-gray-800/50">
          <div className="grid grid-cols-2 gap-x-4 gap-y-1 text-gray-500">
            <span>AVD: {inst.avd_name}</span>
            <span>Serial: {inst.adb_serial ?? "—"}</span>
            <span>PID: {inst.emulator_pid ?? "—"}</span>
            <span>Image: {inst.system_image?.split(";")[1] ?? "—"}</span>
          </div>
          <div className="flex gap-2 pt-1">
            {cloneName === null ? (
              <Button
                onClick={() => setCloneName(`${inst.name} copy`)}
                disabled={busy || inst.status !== "stopped"}
                title={
                  inst.status !== "stopped"
                    ? "Stop the instance before cloning"
                    : undefined
                }
              >
                Clone
              </Button>
            ) : (
              <span className="flex items-center gap-1.5">
                <input
                  className="rounded border border-gray-200 bg-white px-2 py-1 dark:border-gray-700 dark:bg-gray-900"
                  value={cloneName}
                  onChange={(e) => setCloneName(e.target.value)}
                />
                <Button
                  variant="primary"
                  onClick={() =>
                    act(async () => {
                      await cloneDevice(inst.id, cloneName.trim());
                      setCloneName(null);
                    }, `Cloned "${inst.name}" → "${cloneName.trim()}"`)
                  }
                  disabled={
                    busy || !cloneName.trim() || cloneName.trim().length > 40
                  }
                  title={
                    !cloneName.trim()
                      ? "Enter a name for the clone"
                      : cloneName.trim().length > 40
                        ? "Keep the name under 40 characters"
                        : undefined
                  }
                >
                  OK
                </Button>
                <Button onClick={() => setCloneName(null)}>✕</Button>
              </span>
            )}
            {(inst.status === "booting" || inst.status === "error") && (
              <Button
                variant="danger"
                onClick={() =>
                  act(
                    () => forceStopInstance(inst.id),
                    `Force-stopped "${inst.name}"`,
                  )
                }
                disabled={busy}
              >
                Force stop
              </Button>
            )}
            {!confirmDelete ? (
              <Button
                variant="danger"
                onClick={() => setConfirmDelete(true)}
                disabled={busy}
              >
                Delete
              </Button>
            ) : (
              <span className="flex items-center gap-1.5">
                <span className="text-red-500">Delete device + AVD files?</span>
                <Button
                  variant="danger"
                  onClick={() =>
                    act(
                      () => deleteDevice(inst.id, true),
                      `Deleted "${inst.name}"`,
                    )
                  }
                  disabled={busy}
                >
                  Yes, delete
                </Button>
                <Button onClick={() => setConfirmDelete(false)}>Cancel</Button>
              </span>
            )}
          </div>
        </div>
      )}
    </li>
  );
}

export default function Instances() {
  const { instances, sdkStatus } = useApp();
  const [showCreate, setShowCreate] = useState(false);
  const anyActive = instances.some(
    (i) => i.status === "running" || i.status === "booting",
  );

  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">Instances</h1>
        <div className="flex gap-2">
          {anyActive && (
            <Button
              onClick={() => {
                if (window.confirm("Stop all running instances?")) {
                  stopAllInstances().catch((e) =>
                    notify("error", errorMessage(e)),
                  );
                }
              }}
            >
              Stop all
            </Button>
          )}
          <Button
            variant="primary"
            onClick={() => setShowCreate(true)}
            disabled={!sdkStatus?.ready}
            title={
              sdkStatus?.ready
                ? undefined
                : "Android SDK is not ready — see Settings"
            }
          >
            ＋ Create device
          </Button>
        </div>
      </div>

      <Card>
        {instances.length === 0 ? (
          <EmptyState
            icon="▤"
            title="No devices yet"
            hint="Devices are official Android Emulator AVDs managed by WAndroid. The Android screen opens in the emulator's own window."
            action={
              <Button
                variant="primary"
                onClick={() => setShowCreate(true)}
                disabled={!sdkStatus?.ready}
              >
                Create your first device
              </Button>
            }
          />
        ) : (
          <ul className="divide-y divide-gray-100 dark:divide-gray-800">
            {instances.map((inst) => (
              <InstanceRow key={inst.id} inst={inst} />
            ))}
          </ul>
        )}
      </Card>

      {showCreate && <CreateDeviceModal onClose={() => setShowCreate(false)} />}
    </div>
  );
}
