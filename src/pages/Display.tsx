import { useEffect, useState } from "react";
import { useApp } from "../store";
import { Card, Button, EmptyState } from "../components/ui";
import { MonitorPlay, Square, Link2, Unlink, Smartphone } from "lucide-react";
import EmbeddedDisplay from "../components/EmbeddedDisplay";
import {
  stopInstance,
  createSyncGroup,
  setSyncActive,
  getSyncGroups,
  removeSyncGroup,
  errorMessage,
  notify,
} from "../api";
import type { SyncGroup } from "../types";

/**
 * Embedded device displays (V1.1).
 *
 * Grid mode: every running instance streams in its own independent tile. A
 * selection toolbar lets you stop or sync several devices right from here.
 * Expanding a tile (⤢) switches to solo mode; ← Grid returns.
 */
export default function Display() {
  const { instances, selectedInstanceId, selectInstance } = useApp();
  const running = instances.filter((i) => i.status === "running");

  const [solo, setSolo] = useState<string | null>(() =>
    running.some((i) => i.id === selectedInstanceId) ? selectedInstanceId : null,
  );
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [groups, setGroups] = useState<SyncGroup[]>([]);

  useEffect(() => {
    if (selectedInstanceId) selectInstance(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    if (solo && !running.some((i) => i.id === solo)) setSolo(null);
  }, [running, solo]);

  // Keep the selection to running devices only; poll sync groups for state.
  useEffect(() => {
    setSelected((prev) => new Set([...prev].filter((id) => running.some((i) => i.id === id))));
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [running.length]);
  useEffect(() => {
    const tick = () => getSyncGroups().then(setGroups).catch(() => {});
    tick();
    const t = setInterval(tick, 3000);
    return () => clearInterval(t);
  }, []);

  const soloInstance = running.find((i) => i.id === solo);
  const selectedRunning = running.filter((i) => selected.has(i.id));
  const allSelected = running.length > 0 && running.every((i) => selected.has(i.id));
  const anySelectedSynced = selectedRunning.some((i) =>
    groups.some((g) => g.active && g.master_id === i.id),
  );

  const toggle = (id: string) =>
    setSelected((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  const toggleAll = () =>
    setSelected(allSelected ? new Set() : new Set(running.map((i) => i.id)));

  const stopSelected = async () => {
    setBusy(true);
    for (const inst of selectedRunning) {
      try {
        await stopInstance(inst.id);
      } catch (e) {
        notify("error", `${inst.name}: ${errorMessage(e)}`);
      }
    }
    setBusy(false);
    setSelected(new Set());
    notify("success", `Stopped ${selectedRunning.length} device(s)`);
  };

  const syncSelected = async () => {
    if (selectedRunning.length < 2) {
      notify("error", "Select at least 2 devices to sync");
      return;
    }
    setBusy(true);
    try {
      const [master, ...slaves] = selectedRunning;
      const g = await createSyncGroup(
        master.id,
        slaves.map((s) => s.id),
      );
      await setSyncActive(g.id, true);
      notify(
        "success",
        `Syncing ${selectedRunning.length} devices — master: ${master.name}`,
      );
      getSyncGroups().then(setGroups);
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const unsyncSelected = async () => {
    setBusy(true);
    try {
      const ids = new Set(selectedRunning.map((i) => i.id));
      const toRemove = groups.filter(
        (g) => ids.has(g.master_id) || g.slave_ids.some((s) => ids.has(s)),
      );
      for (const g of toRemove) await removeSyncGroup(g.id);
      notify("success", `Unsynced ${toRemove.length} group(s)`);
      getSyncGroups().then(setGroups);
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const gridCols =
    running.length <= 1
      ? "grid-cols-1"
      : running.length <= 4
        ? "grid-cols-2"
        : "grid-cols-3";

  return (
    <div className="mx-auto flex h-full max-w-7xl flex-col space-y-3">
      <div className="flex shrink-0 items-center justify-between">
        <div className="flex items-center gap-3">
          {soloInstance && (
            <Button onClick={() => setSolo(null)} title="Back to the grid">
              ← Grid
            </Button>
          )}
          <h1 className="text-lg font-semibold">
            {soloInstance ? soloInstance.name : "Display"}
          </h1>
          {!soloInstance && running.length > 0 && (
            <label className="flex cursor-pointer items-center gap-1.5 text-xs text-gray-500">
              <input
                type="checkbox"
                className="size-3.5 accent-emerald-600"
                checked={allSelected}
                onChange={toggleAll}
              />
              Select all ({running.length})
            </label>
          )}
        </div>

        {/* Selection toolbar (grid mode) */}
        {!soloInstance && selectedRunning.length > 0 ? (
          <div className="flex items-center gap-2">
            <span className="text-xs text-gray-400">
              {selectedRunning.length} selected
            </span>
            <Button onClick={stopSelected} disabled={busy} title="Stop selected devices">
              <span className="flex items-center gap-1.5">
                <Square className="size-3.5" /> Stop
              </span>
            </Button>
            <Button
              onClick={syncSelected}
              disabled={busy || selectedRunning.length < 2}
              title="Mirror the first selected device's input onto the rest"
            >
              <span className="flex items-center gap-1.5">
                <Link2 className="size-3.5" /> Sync
              </span>
            </Button>
            {anySelectedSynced && (
              <Button onClick={unsyncSelected} disabled={busy} title="Remove sync for selected">
                <span className="flex items-center gap-1.5">
                  <Unlink className="size-3.5" /> Unsync
                </span>
              </Button>
            )}
          </div>
        ) : (
          <span className="text-xs text-gray-400">
            Input via scrcpy control (~5–15 ms)
          </span>
        )}
      </div>

      {running.length === 0 ? (
        <Card>
          <EmptyState
            icon={<MonitorPlay />}
            title="No running device"
            hint="Start one or more devices on the Instances page — every running device appears here as its own live tile."
          />
        </Card>
      ) : soloInstance ? (
        <div className="min-h-0 flex-1">
          <EmbeddedDisplay key={soloInstance.id} instanceId={soloInstance.id} />
        </div>
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto">
          <div className={`grid auto-rows-[480px] gap-3 pb-2 ${gridCols}`}>
            {running.map((inst) => (
              <div key={inst.id} className="relative h-[480px]">
                <label
                  className={`absolute top-2 left-2 z-20 flex cursor-pointer items-center rounded p-1 ${
                    selected.has(inst.id)
                      ? "bg-emerald-600"
                      : "bg-black/50 hover:bg-black/70"
                  }`}
                  title="Select this device"
                >
                  <input
                    type="checkbox"
                    className="size-3.5 accent-white"
                    checked={selected.has(inst.id)}
                    onChange={() => toggle(inst.id)}
                  />
                </label>
                {inst.engine_type === "microvm" ? (
                  // Lightweight devices use a fragile adb-over-TCP bridge that
                  // can't handle many concurrent scrcpy streams — show a
                  // placeholder and stream one at a time on demand (solo).
                  <button
                    onClick={() => setSolo(inst.id)}
                    className="flex h-full w-full flex-col items-center justify-center gap-2 rounded-xl bg-gray-900 text-gray-300 hover:bg-gray-800"
                  >
                    <Smartphone className="size-8 text-emerald-500" />
                    <span className="text-sm font-medium">{inst.name}</span>
                    <span className="text-xs text-gray-500">
                      Lightweight · tap to view live
                    </span>
                  </button>
                ) : (
                  <EmbeddedDisplay
                    instanceId={inst.id}
                    title={inst.name}
                    compact
                    onExpand={() => setSolo(inst.id)}
                  />
                )}
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
