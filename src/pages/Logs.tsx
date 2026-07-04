import { Card, EmptyState } from "../components/ui";
import { useApp } from "../store";

export default function Logs() {
  const logs = useApp((s) => s.logs);

  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <h1 className="text-lg font-semibold">Logs</h1>
      <Card>
        {logs.length === 0 ? (
          <EmptyState icon="≣" title="No log entries yet" />
        ) : (
          <div className="max-h-[60vh] overflow-y-auto font-mono text-[11px] leading-5">
            {logs.map((log, i) => (
              <div key={i}>
                {log.ts} {log.level.toUpperCase()} {log.message}
              </div>
            ))}
          </div>
        )}
      </Card>
    </div>
  );
}
