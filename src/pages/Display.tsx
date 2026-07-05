import { useEffect, useState } from "react";
import { useApp } from "../store";
import { Card, Button, EmptyState } from "../components/ui";
import { MonitorPlay, Square, Link2, Unlink } from "lucide-react";
import EmbeddedDisplay from "../components/EmbeddedDisplay";
import {
  stopInstance,
  createSyncGroup,
  setSyncActive,
  getSyncGroups,
  removeSyncGroup,
  openDisplayWindow,
  errorMessage,
  notify,
} from "../api";
import type { SyncGroup } from "../types";

/**
 * Embedded device displays (V1.1).
 *
 * Grid mode: every running instance streams in its own independent tile. The
 * column picker (Auto/1–5) resizes every tile; a selection toolbar lets you
 * stop or sync several devices; ⧉ pops a device out into its own floating
 * window (both windows stay live and controllable); ★ marks the main device.
 */
type Cols = 0 | 1 | 2 | 3 | 4 | 5; // 0 = auto

/** Tile height per column count — more columns per row, smaller tiles. */
const ROW_HEIGHT: Record<number, number> = {
  1: 680,
  2: 480,
  3: 400,
  4: 330,
  5: 280,
};

export default function Display() {
  const { instances, mainInstanceId, setMainInstance } = useApp();
  const running = instances.filter((i) => i.status === "running");

  const [cols, setCols] = useState<Cols>(() => {
    const saved = Number(localStorage.getItem("ui.displayCols"));
    return Number.isInteger(saved) && saved >= 0 && saved <= 5
      ? (saved as Cols)
      : 0;
  });
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [groups, setGroups] = useState<SyncGroup[]>([]);

  const pickCols = (c: Cols) => {
    setCols(c);
    localStorage.setItem("ui.displayCols", String(c));
  };

  // Keep the selection to running devices only; poll sync groups for state.
  useEffect(() => {
    setSelected(
      (prev) =>
        new Set([...prev].filter((id) => running.some((i) => i.id === id))),
    );
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [running.length]);
  useEffect(() => {
    const tick = () =>
      getSyncGroups()
        .then(setGroups)
        .catch(() => {});
    tick();
    const t = setInterval(tick, 3000);
    return () => clearInterval(t);
  }, []);

  const selectedRunning = running.filter((i) => selected.has(i.id));
  const allSelected =
    running.length > 0 && running.every((i) => selected.has(i.id));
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
      // Re-syncing must not stack groups: a stale duplicate group would make
      // every slave replay the master's input once per group.
      const ids = new Set(selectedRunning.map((i) => i.id));
      const stale = (await getSyncGroups()).filter(
        (g) => ids.has(g.master_id) || g.slave_ids.some((s) => ids.has(s)),
      );
      for (const g of stale) await removeSyncGroup(g.id);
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

  const popOut = (id: string, name: string) =>
    openDisplayWindow(id, name).catch((e) => notify("error", errorMessage(e)));

  const autoCols = running.length <= 1 ? 1 : running.length <= 4 ? 2 : 3;
  const effectiveCols = cols === 0 ? autoCols : cols;
  const rowHeight = ROW_HEIGHT[effectiveCols];

  return (
    <div className="mx-auto flex h-full max-w-7xl flex-col space-y-3">
      <div className="flex shrink-0 items-center justify-between">
        <div className="flex items-center gap-3">
          <h1 className="text-lg font-semibold">Display</h1>
          {running.length > 0 && (
            <>
              {/* Column picker: devices per row; tiles shrink to fit. */}
              <div className="flex items-center overflow-hidden rounded-lg border border-gray-200 text-xs dark:border-gray-700">
                {([0, 1, 2, 3, 4, 5] as Cols[]).map((c) => (
                  <button
                    key={c}
                    onClick={() => pickCols(c)}
                    title={
                      c === 0 ? "Automatic columns" : `${c} device(s) per row`
                    }
                    className={`px-2 py-1 ${
                      cols === c
                        ? "bg-emerald-600 font-medium text-white"
                        : "text-gray-500 hover:bg-gray-100 dark:hover:bg-gray-800"
                    }`}
                  >
                    {c === 0 ? "Auto" : c}
                  </button>
                ))}
              </div>
              <label className="flex cursor-pointer items-center gap-1.5 text-xs text-gray-500">
                <input
                  type="checkbox"
                  className="size-3.5 accent-emerald-600"
                  checked={allSelected}
                  onChange={toggleAll}
                />
                Select all ({running.length})
              </label>
            </>
          )}
        </div>

        {/* Selection toolbar */}
        {selectedRunning.length > 0 ? (
          <div className="flex items-center gap-2">
            <span className="text-xs text-gray-400">
              {selectedRunning.length} selected
            </span>
            <Button
              onClick={stopSelected}
              disabled={busy}
              title="Stop selected devices"
            >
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
              <Button
                onClick={unsyncSelected}
                disabled={busy}
                title="Remove sync for selected"
              >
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
      ) : (
        <div className="min-h-0 flex-1 overflow-y-auto">
          <div
            className="grid gap-3 pb-2"
            style={{
              gridTemplateColumns: `repeat(${effectiveCols}, minmax(0, 1fr))`,
              gridAutoRows: `${rowHeight}px`,
            }}
          >
            {running.map((inst) => (
              <div
                key={inst.id}
                className="relative"
                style={{ height: rowHeight }}
              >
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
                {/* Both engines stream live in the grid. microVM (Lightweight)
                    devices stream over VNC (independent per-device wayvnc, and
                    frames only flow on change), so several tiles at once are
                    cheap — unlike the old scrcpy/adb-bridge path. */}
                <EmbeddedDisplay
                  instanceId={inst.id}
                  title={inst.name}
                  compact
                  onPopOut={() => popOut(inst.id, inst.name)}
                  isMain={mainInstanceId === inst.id}
                  onSetMain={() =>
                    setMainInstance(mainInstanceId === inst.id ? null : inst.id)
                  }
                />
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
