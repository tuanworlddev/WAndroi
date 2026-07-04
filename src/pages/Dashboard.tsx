import { useApp, runningCount } from "../store";
import { Card, Button, EmptyState } from "../components/ui";
import { Smartphone } from "lucide-react";
import StatusDot from "../components/StatusDot";
import SetupCard from "../components/SetupCard";

export default function Dashboard() {
  const { sdkStatus, instances, setPage } = useApp();
  const running = runningCount(instances);

  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <h1 className="text-lg font-semibold">Dashboard</h1>

      <div className="grid grid-cols-3 gap-4">
        <Card>
          <div className="text-2xl font-semibold">{instances.length}</div>
          <div className="text-xs text-gray-500">Devices</div>
        </Card>
        <Card>
          <div className="text-2xl font-semibold">{running}</div>
          <div className="text-xs text-gray-500">Running</div>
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
