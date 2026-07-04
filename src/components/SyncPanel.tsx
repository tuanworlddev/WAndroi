import { useEffect, useState } from "react";
import { Link2, Trash2, Play, Pause } from "lucide-react";
import { useApp } from "../store";
import {
  createSyncGroup,
  getSyncGroups,
  setSyncActive,
  updateSyncDelay,
  removeSyncGroup,
  errorMessage,
  notify,
} from "../api";
import type { Instance, SyncGroup } from "../types";
import { Card, Button, EmptyState } from "./ui";

/**
 * Multi-instance input sync: pick a master and one or more slaves; the master's
 * touches/keys/text are mirrored onto the slaves (optionally with a small random
 * per-slave delay so they don't look robotic). Works across both engines.
 */
export default function SyncPanel() {
  const instances = useApp((s) => s.instances);
  const [groups, setGroups] = useState<SyncGroup[]>([]);
  const [master, setMaster] = useState<string>("");
  const [slaves, setSlaves] = useState<Set<string>>(new Set());

  const byId = (id: string) => instances.find((i) => i.id === id);
  const isRunning = (id: string) => byId(id)?.status === "running";

  const refresh = () =>
    getSyncGroups()
      .then(setGroups)
      .catch(() => {});
  useEffect(() => {
    refresh();
    const t = setInterval(refresh, 3000);
    return () => clearInterval(t);
  }, []);

  const toggleSlave = (id: string) => {
    setSlaves((prev) => {
      const next = new Set(prev);
      if (next.has(id)) next.delete(id);
      else next.add(id);
      return next;
    });
  };

  const create = async () => {
    if (!master || slaves.size === 0) return;
    try {
      await createSyncGroup(
        master,
        [...slaves].filter((s) => s !== master),
      );
      setSlaves(new Set());
      notify("success", "Sync group created");
      refresh();
    } catch (e) {
      notify("error", errorMessage(e));
    }
  };

  const act = async (fn: () => Promise<unknown>) => {
    try {
      await fn();
      refresh();
    } catch (e) {
      notify("error", errorMessage(e));
    }
  };

  const availableAsMaster = instances;
  const availableAsSlave = instances.filter((i) => i.id !== master);

  return (
    <div className="space-y-3">
      <Card title="New sync group">
        <div className="space-y-3">
          <label className="block text-sm">
            <span className="mb-1 block text-gray-600 dark:text-gray-300">
              Master
            </span>
            <select
              className="w-full rounded-md border border-gray-300 px-2 py-1.5 text-sm dark:border-gray-700 dark:bg-gray-800"
              value={master}
              onChange={(e) => {
                setMaster(e.target.value);
                setSlaves((prev) => {
                  const n = new Set(prev);
                  n.delete(e.target.value);
                  return n;
                });
              }}
            >
              <option value="">Choose a master…</option>
              {availableAsMaster.map((i) => (
                <option key={i.id} value={i.id}>
                  {i.name}
                  {isRunning(i.id) ? "" : " (stopped)"}
                </option>
              ))}
            </select>
          </label>

          {master && (
            <div>
              <div className="mb-1 text-sm text-gray-600 dark:text-gray-300">
                Slaves (mirror the master)
              </div>
              <div className="max-h-40 space-y-1 overflow-y-auto rounded-md border border-gray-200 p-2 dark:border-gray-700">
                {availableAsSlave.length === 0 ? (
                  <div className="text-xs text-gray-400">
                    No other instances.
                  </div>
                ) : (
                  availableAsSlave.map((i) => (
                    <label
                      key={i.id}
                      className="flex items-center gap-2 text-sm"
                    >
                      <input
                        type="checkbox"
                        className="size-3.5 accent-emerald-600"
                        checked={slaves.has(i.id)}
                        onChange={() => toggleSlave(i.id)}
                      />
                      <SlaveDot inst={i} />
                      {i.name}
                    </label>
                  ))
                )}
              </div>
            </div>
          )}

          <Button
            variant="primary"
            onClick={create}
            disabled={!master || slaves.size === 0}
          >
            <Link2 className="size-4" /> Create sync group ({slaves.size} slave
            {slaves.size === 1 ? "" : "s"})
          </Button>
          {master && !isRunning(master) && (
            <p className="text-xs text-amber-600 dark:text-amber-400">
              The master isn't running — start it (and the slaves) for sync to
              take effect.
            </p>
          )}
        </div>
      </Card>

      {groups.length === 0 ? (
        <Card>
          <EmptyState
            icon={<Link2 />}
            title="No sync groups"
            hint="Create one above to mirror a master's input onto other instances."
          />
        </Card>
      ) : (
        groups.map((g) => {
          const masterInst = byId(g.master_id);
          const max = g.delay_range?.[1] ?? 0;
          return (
            <Card key={g.id}>
              <div className="flex items-start justify-between gap-3">
                <div className="min-w-0">
                  <div className="flex items-center gap-2 text-sm font-medium">
                    <Link2 className="size-4 text-emerald-600" />
                    {masterInst?.name ?? g.master_id}
                    <span className="text-xs font-normal text-gray-400">
                      → {g.slave_ids.length} slave
                      {g.slave_ids.length === 1 ? "" : "s"}
                    </span>
                    {g.active && (
                      <span className="rounded-full bg-emerald-100 px-1.5 py-0.5 text-[10px] font-medium text-emerald-700 dark:bg-emerald-950 dark:text-emerald-300">
                        SYNC ON · {g.slave_ids.length + 1} machines
                      </span>
                    )}
                  </div>
                  <div className="mt-1 flex flex-wrap gap-1.5">
                    {g.slave_ids.map((sid) => {
                      const s = byId(sid);
                      return (
                        <span
                          key={sid}
                          className="flex items-center gap-1 rounded bg-gray-100 px-1.5 py-0.5 text-xs dark:bg-gray-800"
                        >
                          {s && <SlaveDot inst={s} />}
                          {s?.name ?? sid}
                        </span>
                      );
                    })}
                  </div>
                </div>
                <div className="flex shrink-0 items-center gap-1.5">
                  <Button
                    variant={g.active ? "ghost" : "primary"}
                    onClick={() => act(() => setSyncActive(g.id, !g.active))}
                    title={g.active ? "Pause sync" : "Activate sync"}
                  >
                    {g.active ? (
                      <Pause className="size-3.5" />
                    ) : (
                      <Play className="size-3.5" />
                    )}
                  </Button>
                  <Button
                    variant="ghost"
                    onClick={() => act(() => removeSyncGroup(g.id))}
                    title="Delete group"
                  >
                    <Trash2 className="size-3.5" />
                  </Button>
                </div>
              </div>

              <div className="mt-3 flex items-center gap-3 text-xs">
                <span className="text-gray-500">Human-like delay</span>
                <input
                  type="range"
                  min={0}
                  max={2}
                  step={0.05}
                  value={max}
                  onChange={(e) => {
                    const v = Number(e.target.value);
                    act(() => updateSyncDelay(g.id, 0, v));
                  }}
                  className="flex-1 accent-emerald-600"
                />
                <span className="w-16 text-right text-gray-500 tabular-nums">
                  {max === 0 ? "off" : `0–${max.toFixed(2)}s`}
                </span>
              </div>
            </Card>
          );
        })
      )}
    </div>
  );
}

function SlaveDot({ inst }: { inst: Instance }) {
  const online = inst.status === "running";
  return (
    <span
      className={`size-2 rounded-full ${online ? "bg-emerald-500" : "bg-gray-400"}`}
      title={online ? "online" : "offline"}
    />
  );
}
