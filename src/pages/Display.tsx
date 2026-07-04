import { useState } from "react";
import { useApp } from "../store";
import { Card, EmptyState } from "../components/ui";
import InstanceSelector from "../components/InstanceSelector";
import EmbeddedDisplay from "../components/EmbeddedDisplay";

/**
 * Embedded device display (V1.1): the Android screen streamed straight into
 * WAndroid via the scrcpy protocol, with near-native input latency. The
 * native emulator window keeps running — closing this view never interrupts
 * the device ("detach" is simply navigating away).
 */
export default function Display() {
  const { instances, selectedInstanceId } = useApp();
  const running = instances.filter((i) => i.status === "running");
  const [instanceId, setInstanceId] = useState<string | null>(
    running.some((i) => i.id === selectedInstanceId)
      ? selectedInstanceId
      : null,
  );

  return (
    <div className="mx-auto flex h-full max-w-6xl flex-col space-y-3">
      <div className="flex shrink-0 items-center justify-between">
        <h1 className="text-lg font-semibold">Display</h1>
        <div className="flex items-center gap-2">
          <span className="text-xs text-gray-400">
            Input via scrcpy control (~5–15 ms)
          </span>
          <InstanceSelector value={instanceId} onChange={setInstanceId} />
        </div>
      </div>

      {!instanceId ? (
        <Card>
          <EmptyState
            icon="📺"
            title="No running device"
            hint="Start a device on the Instances page, then open its display here. The emulator's own window stays available — this embedded view mirrors it with low-latency input."
          />
        </Card>
      ) : (
        <div className="min-h-0 flex-1">
          <EmbeddedDisplay key={instanceId} instanceId={instanceId} />
        </div>
      )}
    </div>
  );
}
