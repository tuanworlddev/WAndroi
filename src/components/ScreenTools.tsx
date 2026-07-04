import { useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { adb, errorMessage, notify } from "../api";
import { Camera, Send, Video } from "lucide-react";
import { Button, Spinner } from "./ui";

/** Screenshot / recording / clipboard tools for a running instance. */
export default function ScreenTools({ instanceId }: { instanceId: string }) {
  const [busy, setBusy] = useState<string | null>(null);
  const [preview, setPreview] = useState<{ path: string; data: string } | null>(
    null,
  );
  const [text, setText] = useState("");

  const screenshot = async () => {
    setBusy("shot");
    try {
      const path = await adb.screenshot(instanceId);
      notify("success", `Screenshot saved: ${path}`);
      const data = await invoke<string>("read_image_base64", { path });
      setPreview({ path, data });
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(null);
    }
  };

  const record = async (seconds: number) => {
    setBusy("rec");
    notify("success", `Recording ${seconds}s of screen (no audio)…`);
    try {
      const path = await adb.screenrecord(instanceId, seconds);
      notify("success", `Recording saved: ${path}`);
      await invoke("reveal_in_finder", { path });
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(null);
    }
  };

  const sendText = async () => {
    if (!text) return;
    setBusy("text");
    try {
      await adb.sendText(instanceId, text);
      notify("success", "Text sent to device");
      setText("");
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(null);
    }
  };

  return (
    <div className="flex flex-wrap items-center gap-2">
      <Button onClick={screenshot} disabled={busy !== null}>
        {busy === "shot" ? (
          <Spinner />
        ) : (
          <span className="flex items-center gap-1.5">
            <Camera className="size-3.5" /> Screenshot
          </span>
        )}
      </Button>
      <Button
        onClick={() => record(30)}
        disabled={busy !== null}
        title="Records up to 30 s. ADB recordings have no audio and are limited to 3 minutes."
      >
        {busy === "rec" ? (
          <span className="flex items-center gap-1.5">
            <Spinner /> Recording…
          </span>
        ) : (
          <span className="flex items-center gap-1.5">
            <Video className="size-3.5" /> Record 30 s
          </span>
        )}
      </Button>
      <span className="flex items-center gap-1.5">
        <input
          className="w-44 rounded-lg border border-gray-200 bg-white px-2 py-1 text-xs dark:border-gray-700 dark:bg-gray-900"
          placeholder="Send text to device…"
          value={text}
          onChange={(e) => setText(e.target.value)}
          onKeyDown={(e) => e.key === "Enter" && sendText()}
          title="Sent via adb input; ASCII only, ~100-300 ms latency"
        />
        <Button onClick={sendText} disabled={busy !== null || !text}>
          <Send className="size-3.5" />
        </Button>
      </span>

      {preview && (
        <div
          className="animate-overlay-in fixed inset-0 z-50 flex items-center justify-center bg-black/50"
          onClick={() => setPreview(null)}
        >
          <div
            className="animate-modal-in max-h-[90vh] rounded-xl bg-white p-4 shadow-xl dark:bg-gray-900"
            onClick={(e) => e.stopPropagation()}
          >
            <img
              src={`data:image/png;base64,${preview.data}`}
              alt="Screenshot"
              className="max-h-[70vh] rounded-lg border border-gray-200 dark:border-gray-700"
            />
            <div className="mt-3 flex items-center justify-between gap-2">
              <span className="truncate text-xs text-gray-400">
                {preview.path}
              </span>
              <div className="flex gap-2">
                <Button
                  onClick={() =>
                    invoke("copy_image_to_clipboard", { path: preview.path })
                      .then(() =>
                        notify("success", "Screenshot copied to clipboard"),
                      )
                      .catch((e) => notify("error", errorMessage(e)))
                  }
                >
                  Copy to clipboard
                </Button>
                <Button
                  onClick={() =>
                    invoke("reveal_in_finder", { path: preview.path })
                  }
                >
                  Show in Finder
                </Button>
                <Button onClick={() => setPreview(null)}>Close</Button>
              </div>
            </div>
          </div>
        </div>
      )}
    </div>
  );
}
