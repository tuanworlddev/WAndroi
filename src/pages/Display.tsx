import { useEffect, useState } from "react";
import { useApp } from "../store";
import { Card, Button, EmptyState } from "../components/ui";
import { MonitorPlay } from "lucide-react";
import EmbeddedDisplay from "../components/EmbeddedDisplay";

/**
 * Embedded device displays (V1.1).
 *
 * Grid mode: every running instance streams in its own independent tile —
 * each tile has its own header pane (status, Back/Home, expand, fullscreen)
 * and its own stream lifecycle. Expanding a tile (⤢) switches to solo mode
 * for that device; ← Grid returns. Devices keep running either way.
 */
export default function Display() {
  const { instances, selectedInstanceId, selectInstance } = useApp();
  const running = instances.filter((i) => i.status === "running");

  // Arriving via an instance row's Display button opens that device solo.
  const [solo, setSolo] = useState<string | null>(() =>
    running.some((i) => i.id === selectedInstanceId)
      ? selectedInstanceId
      : null,
  );

  // Clear the one-shot navigation intent, and drop solo if the device stops.
  useEffect(() => {
    if (selectedInstanceId) selectInstance(null);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);
  useEffect(() => {
    if (solo && !running.some((i) => i.id === solo)) setSolo(null);
  }, [running, solo]);

  const soloInstance = running.find((i) => i.id === solo);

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
            <span className="text-xs text-gray-400">
              {running.length} device{running.length > 1 ? "s" : ""} streaming —
              each tile is independent
            </span>
          )}
        </div>
        <span className="text-xs text-gray-400">
          Input via scrcpy control (~5–15 ms)
        </span>
      </div>

      {running.length === 0 ? (
        <Card>
          <EmptyState
            icon={<MonitorPlay />}
            title="No running device"
            hint="Start one or more devices on the Instances page — every running device appears here as its own live tile (devices run hidden; this is their screen)."
          />
        </Card>
      ) : soloInstance ? (
        <div className="min-h-0 flex-1">
          <EmbeddedDisplay key={soloInstance.id} instanceId={soloInstance.id} />
        </div>
      ) : (
        // Container scrolls; grid rows are a FIXED height so extra rows flow
        // below (and scroll) instead of being squeezed by auto-rows-fr, which
        // caused rows to overlap once they exceeded the viewport.
        <div className="min-h-0 flex-1 overflow-y-auto">
          <div className={`grid auto-rows-[480px] gap-3 pb-2 ${gridCols}`}>
            {running.map((inst) => (
              <div key={inst.id} className="h-[480px]">
                <EmbeddedDisplay
                  instanceId={inst.id}
                  title={inst.name}
                  compact
                  onExpand={() => setSolo(inst.id)}
                />
              </div>
            ))}
          </div>
        </div>
      )}
    </div>
  );
}
