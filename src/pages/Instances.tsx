import { useApp } from "../store";
import { Card, Button, EmptyState } from "../components/ui";
import StatusDot from "../components/StatusDot";

export default function Instances() {
  const { instances } = useApp();

  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">Instances</h1>
        <Button variant="primary">＋ Create device</Button>
      </div>

      <Card>
        {instances.length === 0 ? (
          <EmptyState
            icon="▤"
            title="No devices yet"
            hint="Devices are official Android Emulator AVDs managed by WAndroid."
          />
        ) : (
          <ul className="divide-y divide-gray-100 dark:divide-gray-800">
            {instances.map((inst) => (
              <li key={inst.id} className="flex items-center gap-3 py-2.5">
                <StatusDot status={inst.status} />
                <div className="flex-1">
                  <div className="text-sm font-medium">{inst.name}</div>
                  <div className="text-xs text-gray-400">
                    {inst.android_version
                      ? `Android ${inst.android_version} · `
                      : ""}
                    {inst.resolution_width}×{inst.resolution_height} ·{" "}
                    {Math.round(inst.ram_mb / 1024)} GB RAM
                  </div>
                </div>
                <Button>Start</Button>
              </li>
            ))}
          </ul>
        )}
      </Card>
    </div>
  );
}
