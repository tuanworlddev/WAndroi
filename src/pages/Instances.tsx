import { useEffect, useState } from "react";
import { useApp } from "../store";
import type { Instance } from "../types";
import {
  startInstance,
  stopInstance,
  forceStopInstance,
  deleteDevice,
  cloneDeviceBulk,
  getHostResources,
  hasSnapshot,
  getFarmTiers,
  errorMessage,
  notify,
  type SnapshotStatus,
  type FarmTier,
} from "../api";
import {
  Copy,
  MonitorPlay,
  MoreHorizontal,
  Play,
  Plus,
  RotateCw,
  Smartphone,
  Square,
  Trash2,
  X,
} from "lucide-react";
import { Card, Button, EmptyState, Spinner } from "../components/ui";
import StatusDot from "../components/StatusDot";
import LightweightModal from "../components/LightweightModal";
import ProxyEditor from "../components/ProxyEditor";
import ConfirmModal from "../components/ConfirmModal";
import ScreenTools from "../components/ScreenTools";

function reservedRamEstimateMb(inst: Instance) {
  return inst.ram_mb + 256;
}

function FarmBadge({
  status,
  tier,
}: {
  status: Instance["status"];
  tier?: FarmTier;
}) {
  // Parked instances read from status; running instances from the live tier.
  const kind = status === "parked" ? "parked" : tier;
  if (kind === "parked")
    return (
      <span
        className="flex items-center gap-1 rounded-full bg-sky-100 px-1.5 py-0.5 text-[10px] font-medium text-sky-700 dark:bg-sky-950 dark:text-sky-300"
        title="Ngủ đông — đã snapshot, giải phóng RAM; đánh thức trong <1 giây"
      >
        ❄️ Parked
      </span>
    );
  if (status !== "running") return null;
  if (kind === "active")
    return (
      <span
        className="rounded-full bg-emerald-100 px-1.5 py-0.5 text-[10px] font-medium text-emerald-700 dark:bg-emerald-950 dark:text-emerald-300"
        title="Đang hiển thị hoặc có thao tác gần đây — không bị tự ngủ đông"
      >
        Active
      </span>
    );
  if (kind === "idle")
    return (
      <span
        className="rounded-full bg-amber-100 px-1.5 py-0.5 text-[10px] font-medium text-amber-700 dark:bg-amber-950 dark:text-amber-300"
        title="Đang chạy, không tương tác — có thể bị tự ngủ đông khi thiếu RAM"
      >
        Idle
      </span>
    );
  return null;
}

function InstanceRow({
  inst,
  tier,
  checked,
  onToggle,
}: {
  inst: Instance;
  tier?: FarmTier;
  checked: boolean;
  onToggle: () => void;
}) {
  const [busy, setBusy] = useState(false);
  const [showAdvanced, setShowAdvanced] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [cloneName, setCloneName] = useState<string | null>(null);
  const [cloneCount, setCloneCount] = useState(1);
  const [snapshot, setSnapshot] = useState<SnapshotStatus | null>(null);
  const selectInstance = useApp((s) => s.selectInstance);
  const setPage = useApp((s) => s.setPage);

  // Snapshot badge (Lightweight only): a fresh snapshot means the next start
  // resumes in under a second. Re-check whenever the status flips.
  useEffect(() => {
    if (inst.engine_type !== "microvm") return;
    hasSnapshot(inst.id)
      .then(setSnapshot)
      .catch(() => setSnapshot(null));
  }, [inst.id, inst.engine_type, inst.status]);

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
      const projected = res.reserved_ram_mb + reservedRamEstimateMb(inst);
      if (projected > res.total_ram_mb * 0.7) {
        const ok = window.confirm(
          `Starting "${inst.name}" would reserve about ${Math.round(projected / 1024)} GB of your ${Math.round(res.total_ram_mb / 1024)} GB RAM across ${res.running_instances + 1} instance(s). The system may become slow. Start anyway?`,
        );
        if (!ok) return;
      }
      await startInstance(inst.id);
      notify(
        "info",
        `Starting "${inst.name}" — open the Display tab to see the screen`,
      );
    });

  return (
    <li className="py-2.5">
      <div className="flex items-center gap-3">
        <input
          type="checkbox"
          className="size-3.5 accent-emerald-600"
          checked={checked}
          onChange={onToggle}
          title="Select for bulk start/stop"
        />
        <StatusDot status={inst.status} />
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2 text-sm font-medium">
            {inst.name}
            {inst.engine_type === "microvm" && (
              <span
                className="flex items-center gap-1 rounded-full bg-emerald-100 px-1.5 py-0.5 text-[10px] font-medium text-emerald-700 dark:bg-emerald-950 dark:text-emerald-300"
                title="Lightweight Waydroid Android in a VZ microVM (no Google Play)"
              >
                <Smartphone className="size-2.5" /> Lightweight
              </span>
            )}
            <FarmBadge status={inst.status} tier={tier} />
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
            {inst.ram_mb % 1024 === 0
              ? `${inst.ram_mb / 1024} GB`
              : `${(inst.ram_mb / 1024).toFixed(1)} GB`}{" "}
            · {inst.cpu_cores} cores
            {inst.engine_type === "microvm" && " · no Google Play"}
            {inst.engine_type === "microvm" &&
              inst.status === "stopped" &&
              (snapshot?.exists && snapshot.fresh ? (
                <span
                  className="ml-1 text-emerald-500"
                  title="A suspend snapshot exists — the next start resumes in under a second"
                >
                  · ⚡ Snapshot ready
                </span>
              ) : (
                <span title="No snapshot yet — the next start is a full boot, then a snapshot is saved automatically">
                  {" "}
                  · No snapshot
                </span>
              ))}
          </div>
        </div>

        <div className="flex items-center gap-1.5">
          {inst.status === "stopped" ||
          inst.status === "error" ||
          inst.status === "parked" ? (
            <Button variant="primary" onClick={start} disabled={busy}>
              {busy ? (
                <Spinner />
              ) : (
                <span className="flex items-center gap-1.5">
                  <Play className="size-3.5" />{" "}
                  {inst.status === "parked" ? "Wake" : "Start"}
                </span>
              )}
            </Button>
          ) : (
            <Button
              onClick={() =>
                act(() => stopInstance(inst.id), `Stopped "${inst.name}"`)
              }
              disabled={busy}
            >
              {busy ? (
                <Spinner />
              ) : (
                <span className="flex items-center gap-1.5">
                  <Square className="size-3.5" /> Stop
                </span>
              )}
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
                <span className="flex items-center gap-1.5">
                  <MonitorPlay className="size-3.5" /> Display
                </span>
              </Button>
              <Button
                onClick={() =>
                  act(async () => {
                    await stopInstance(inst.id);
                    await startInstance(inst.id);
                  }, `Restarting "${inst.name}"`)
                }
                disabled={busy}
                title="Restart"
              >
                <RotateCw className="size-3.5" />
              </Button>
            </>
          )}
          <Button
            variant="ghost"
            onClick={() => setShowAdvanced((v) => !v)}
            title="Advanced"
          >
            <MoreHorizontal className="size-4" />
          </Button>
        </div>
      </div>

      {inst.status === "running" && (
        <div className="mt-2 ml-5 space-y-2">
          <ScreenTools instanceId={inst.id} />
        </div>
      )}

      {showAdvanced && (
        <div className="mt-2 ml-5 space-y-2 rounded-lg bg-gray-50 p-3 text-xs dark:bg-gray-800/50">
          <div className="grid grid-cols-2 gap-x-4 gap-y-1 text-gray-500">
            <span>Container: {inst.avd_name}</span>
            <span>Serial: {inst.adb_serial ?? "—"}</span>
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
                <span className="flex items-center gap-1">
                  <Copy className="size-3.5" /> Clone
                </span>
              </Button>
            ) : (
              <span className="flex items-center gap-1.5">
                <input
                  className="w-40 rounded border border-gray-200 bg-white px-2 py-1 dark:border-gray-700 dark:bg-gray-900"
                  value={cloneName}
                  onChange={(e) => setCloneName(e.target.value)}
                  placeholder="Clone name"
                />
                <span className="flex items-center gap-1 text-gray-400">
                  ×
                  <input
                    type="number"
                    min={1}
                    max={40}
                    className="w-14 rounded border border-gray-200 bg-white px-2 py-1 dark:border-gray-700 dark:bg-gray-900"
                    value={cloneCount}
                    onChange={(e) =>
                      setCloneCount(
                        Math.max(1, Math.min(40, Number(e.target.value) || 1)),
                      )
                    }
                    title="Number of copy-on-write clones (share one base — cheap)"
                  />
                </span>
                <Button
                  variant="primary"
                  onClick={() =>
                    act(async () => {
                      const made = await cloneDeviceBulk(
                        inst.id,
                        cloneName.trim(),
                        cloneCount,
                      );
                      setCloneName(null);
                      setCloneCount(1);
                      notify(
                        "success",
                        `Created ${made.length} copy-on-write clone${made.length > 1 ? "s" : ""} of "${inst.name}"`,
                      );
                    })
                  }
                  disabled={
                    busy || !cloneName.trim() || cloneName.trim().length > 40
                  }
                  title={
                    !cloneName.trim()
                      ? "Enter a name for the clone"
                      : cloneName.trim().length > 40
                        ? "Keep the name under 40 characters"
                        : cloneCount > 1
                          ? `Creates "${cloneName.trim()} 1…${cloneCount}"`
                          : undefined
                  }
                >
                  Clone
                </Button>
                <Button
                  onClick={() => {
                    setCloneName(null);
                    setCloneCount(1);
                  }}
                >
                  <X className="size-3.5" />
                </Button>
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
            <Button
              variant="danger"
              onClick={() => setConfirmDelete(true)}
              disabled={busy}
            >
              <span className="flex items-center gap-1">
                <Trash2 className="size-3.5" /> Delete
              </span>
            </Button>
          </div>
          <ProxyEditor instanceId={inst.id} />
        </div>
      )}
      {confirmDelete && (
        <ConfirmModal
          title="Delete device?"
          danger
          confirmLabel="Delete"
          busy={busy}
          message={
            <>
              Delete <b>{inst.name}</b> and its{" "}
              {inst.engine_type === "microvm" ? "microVM rootfs" : "AVD files"}?
              This can't be undone.
            </>
          }
          onConfirm={() =>
            act(async () => {
              await deleteDevice(inst.id, true);
              setConfirmDelete(false);
            }, `Deleted "${inst.name}"`)
          }
          onClose={() => setConfirmDelete(false)}
        />
      )}
    </li>
  );
}

export default function Instances() {
  const { instances, sdkStatus } = useApp();
  const [tiers, setTiers] = useState<Map<string, FarmTier>>(new Map());
  const [showLightweight, setShowLightweight] = useState(false);
  const [showDeleteSelected, setShowDeleteSelected] = useState(false);
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [bulkBusy, setBulkBusy] = useState(false);

  // Poll farm tiers (active/idle/parked) for the status badges. Cheap; only
  // meaningful when auto-management is on, but harmless otherwise.
  useEffect(() => {
    let alive = true;
    const load = () =>
      getFarmTiers()
        .then((pairs) => {
          if (alive) setTiers(new Map(pairs));
        })
        .catch(() => {});
    load();
    const t = setInterval(load, 5000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, []);

  const selectedInstances = instances.filter((i) => selected.has(i.id));
  const allSelected =
    instances.length > 0 && instances.every((i) => selected.has(i.id));
  // Only offer bulk Start/Stop when the selection actually has something to
  // start (stopped/error) or stop (running/booting).
  const startableCount = selectedInstances.filter(
    (i) => i.status === "stopped" || i.status === "error",
  ).length;
  const stoppableCount = selectedInstances.filter(
    (i) => i.status === "running" || i.status === "booting",
  ).length;

  const deleteSelected = async () => {
    const targets = selectedInstances;
    if (targets.length === 0) return;
    setBulkBusy(true);
    for (const inst of targets) {
      try {
        await deleteDevice(inst.id, true);
      } catch (e) {
        notify("error", `${inst.name}: ${errorMessage(e)}`);
      }
    }
    setBulkBusy(false);
    setSelected(new Set());
    setShowDeleteSelected(false);
    notify("success", `Deleted ${targets.length} selected device(s)`);
  };

  const toggle = (id: string) =>
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });

  const toggleAll = () =>
    setSelected(allSelected ? new Set() : new Set(instances.map((i) => i.id)));

  const bulkStart = async () => {
    const targets = selectedInstances.filter(
      (i) => i.status === "stopped" || i.status === "error",
    );
    if (targets.length === 0) return;
    // One combined resource check for the whole batch.
    try {
      const res = await getHostResources();
      const extra = targets.reduce(
        (sum, i) => sum + reservedRamEstimateMb(i),
        0,
      );
      if (res.reserved_ram_mb + extra > res.total_ram_mb * 0.7) {
        const ok = window.confirm(
          `Starting ${targets.length} device(s) would reserve about ${Math.round((res.reserved_ram_mb + extra) / 1024)} GB of your ${Math.round(res.total_ram_mb / 1024)} GB RAM. The system may become slow. Start anyway?`,
        );
        if (!ok) return;
      }
    } catch {
      /* resource check is advisory */
    }
    setBulkBusy(true);
    for (const inst of targets) {
      try {
        await startInstance(inst.id);
      } catch (e) {
        notify("error", `${inst.name}: ${errorMessage(e)}`);
      }
    }
    setBulkBusy(false);
    notify(
      "info",
      `Starting ${targets.length} device(s) — see the Display tab`,
    );
  };

  const bulkStop = async () => {
    const targets = selectedInstances.filter(
      (i) => i.status === "running" || i.status === "booting",
    );
    if (targets.length === 0) return;
    setBulkBusy(true);
    for (const inst of targets) {
      try {
        await stopInstance(inst.id);
      } catch (e) {
        notify("error", `${inst.name}: ${errorMessage(e)}`);
      }
    }
    setBulkBusy(false);
    notify("success", `Stopped ${targets.length} device(s)`);
  };

  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">Instances</h1>
        <div className="flex gap-2">
          {startableCount > 0 && (
            <Button onClick={bulkStart} disabled={bulkBusy}>
              {bulkBusy ? (
                <Spinner />
              ) : (
                <span className="flex items-center gap-1.5">
                  <Play className="size-3.5" /> Start ({startableCount})
                </span>
              )}
            </Button>
          )}
          {stoppableCount > 0 && (
            <Button onClick={bulkStop} disabled={bulkBusy}>
              <span className="flex items-center gap-1.5">
                <Square className="size-3.5" /> Stop ({stoppableCount})
              </span>
            </Button>
          )}
          {selected.size > 0 && (
            <Button
              variant="danger"
              onClick={() => setShowDeleteSelected(true)}
              disabled={bulkBusy}
              title="Delete selected devices"
            >
              <span className="flex items-center gap-1.5">
                <Trash2 className="size-3.5" /> Delete selected
              </span>
            </Button>
          )}
          <Button
            variant="primary"
            onClick={() => setShowLightweight(true)}
            disabled={!sdkStatus?.ready}
            title="Waydroid Android 13 in a VZ microVM (~1.5 GB RAM, no Google Play)"
          >
            <span className="flex items-center gap-1.5">
              <Plus className="size-3.5" /> New device
            </span>
          </Button>
        </div>
      </div>

      <Card>
        {instances.length === 0 ? (
          <EmptyState
            icon={<Smartphone />}
            title="No devices yet"
            hint="Devices run headless — their screens live in the Display tab."
            action={
              <Button
                variant="primary"
                onClick={() => setShowLightweight(true)}
                disabled={!sdkStatus?.ready}
              >
                Create your first device
              </Button>
            }
          />
        ) : (
          <>
            <label className="flex items-center gap-2 border-b border-gray-100 pb-2 text-xs text-gray-500 dark:border-gray-800">
              <input
                type="checkbox"
                className="size-3.5 accent-emerald-600"
                checked={allSelected}
                onChange={toggleAll}
              />
              Select all ({instances.length})
            </label>
            <ul className="divide-y divide-gray-100 dark:divide-gray-800">
              {instances.map((inst) => (
                <InstanceRow
                  key={inst.id}
                  inst={inst}
                  tier={tiers.get(inst.id)}
                  checked={selected.has(inst.id)}
                  onToggle={() => toggle(inst.id)}
                />
              ))}
            </ul>
          </>
        )}
      </Card>

      {showLightweight && (
        <LightweightModal onClose={() => setShowLightweight(false)} />
      )}
      {showDeleteSelected && (
        <ConfirmModal
          title="Delete selected devices?"
          danger
          confirmLabel={`Delete selected (${selectedInstances.length})`}
          busy={bulkBusy}
          message={
            <>
              This permanently deletes <b>{selectedInstances.length}</b>{" "}
              selected device(s) and their files (AVDs / microVM rootfs). This
              can't be undone.
            </>
          }
          onConfirm={deleteSelected}
          onClose={() => setShowDeleteSelected(false)}
        />
      )}
    </div>
  );
}
