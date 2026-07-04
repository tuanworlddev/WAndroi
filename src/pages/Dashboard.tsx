import { useEffect, useState } from "react";
import { useApp, runningCount } from "../store";
import { Card, Button, EmptyState } from "../components/ui";
import { Smartphone } from "lucide-react";
import StatusDot from "../components/StatusDot";
import SetupCard from "../components/SetupCard";
import { getHostResources, type HostResources } from "../api";

export default function Dashboard() {
  const { sdkStatus, instances, setPage } = useApp();
  const running = runningCount(instances);
  const [res, setRes] = useState<HostResources | null>(null);

  useEffect(() => {
    const tick = () =>
      getHostResources()
        .then(setRes)
        .catch(() => {});
    tick();
    const t = setInterval(tick, 4000);
    return () => clearInterval(t);
  }, []);

  const ramPct =
    res && res.total_ram_mb > 0
      ? Math.min(
          100,
          Math.round((res.reserved_ram_mb / res.total_ram_mb) * 100),
        )
      : 0;

  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">Dashboard</h1>
        <Button variant="primary" onClick={() => setPage("instances")}>
          + New device
        </Button>
      </div>

      <div className="grid grid-cols-3 gap-4">
        <Card>
          <div className="text-2xl font-semibold">{running}</div>
          <div className="text-xs text-gray-500">
            Running / {instances.length} device
            {instances.length === 1 ? "" : "s"}
          </div>
        </Card>
        <Card>
          <div className="text-2xl font-semibold">
            {res ? `${(res.reserved_ram_mb / 1024).toFixed(1)} GB` : "—"}
          </div>
          <div className="text-xs text-gray-500">
            RAM reserved{" "}
            {res ? `of ${Math.round(res.total_ram_mb / 1024)} GB` : ""}
            {res ? ` · ${res.cpu_cores} cores` : ""}
          </div>
          <div className="mt-1.5 h-1.5 overflow-hidden rounded-full bg-gray-200 dark:bg-gray-700">
            <div
              className={`h-full ${ramPct > 80 ? "bg-red-500" : "bg-emerald-500"}`}
              style={{ width: `${ramPct}%` }}
            />
          </div>
        </Card>
        <Card>
          <div className="flex items-center gap-2 pt-1.5">
            <span
              className={`size-2.5 rounded-full ${
                sdkStatus?.ready ? "bg-emerald-500" : "bg-red-500"
              }`}
            />
            <span className="text-sm font-medium">
              {sdkStatus?.ready ? "Runtime ready" : "Setup needed"}
            </span>
          </div>
          <div className="mt-1 truncate text-xs text-gray-500">
            {sdkStatus?.ready
              ? "Self-contained Android runtime"
              : "One-time setup required"}
          </div>
        </Card>
      </div>

      {!sdkStatus?.ready && <SetupCard />}

      <Card
        title="Devices"
        actions={
          <Button variant="primary" onClick={() => setPage("instances")}>
            Manage devices
          </Button>
        }
      >
        {instances.length === 0 ? (
          <EmptyState
            icon={<Smartphone />}
            title="No devices yet"
            hint="Create your first Android device to get started."
            action={
              <Button variant="primary" onClick={() => setPage("instances")}>
                Create device
              </Button>
            }
          />
        ) : (
          <ul className="divide-y divide-gray-100 dark:divide-gray-800">
            {instances.map((inst) => (
              <li key={inst.id} className="flex items-center gap-3 py-2">
                <StatusDot status={inst.status} />
                <span className="flex-1 text-sm">{inst.name}</span>
                <span className="text-xs text-gray-400">
                  {inst.android_version
                    ? `Android ${inst.android_version}`
                    : ""}
                </span>
              </li>
            ))}
          </ul>
        )}
      </Card>
    </div>
  );
}
