import { useEffect, useState } from "react";
import { getSettings, listInstances } from "../api";
import { applyTheme } from "../theme";
import EmbeddedDisplay from "./EmbeddedDisplay";

/**
 * Root of a floating pop-out window (`?float=<instanceId>&name=<name>`):
 * one device display filling the window, streaming and controllable in
 * parallel with the main window (the backend hub fans the capture out to
 * every subscriber).
 */
export default function FloatingDisplay({
  instanceId,
  name,
}: {
  instanceId: string;
  name: string;
}) {
  // The name usually arrives via the URL; fall back to a lookup when it
  // didn't survive the window-creation round trip.
  const [title, setTitle] = useState(name);
  useEffect(() => {
    getSettings()
      .then((s) => applyTheme(s.theme ?? "system"))
      .catch(() => {});
    if (!name) {
      listInstances()
        .then((all) => {
          const inst = all.find((i) => i.id === instanceId);
          setTitle(inst?.name ?? "Device");
        })
        .catch(() => setTitle("Device"));
    }
  }, [instanceId, name]);

  return (
    <div className="h-full bg-gray-950 p-1.5">
      <EmbeddedDisplay instanceId={instanceId} title={title} />
    </div>
  );
}
