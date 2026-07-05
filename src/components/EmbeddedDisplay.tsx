import { useCallback, useEffect, useRef, useState } from "react";
import type { CSSProperties } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
  startScreenStream,
  stopScreenStream,
  sendTouch,
  syncGesture,
  sendKey,
  sendText,
  sendDeviceControl,
  getDeviceRotation,
  syncMachineCount,
  errorMessage,
  notify,
  type StreamPacket,
} from "../api";
import {
  ChevronLeft,
  Circle,
  Square,
  Bell,
  Maximize,
  PictureInPicture2,
  Star,
} from "lucide-react";
import { Button, Spinner } from "./ui";

/** Android keycodes for non-printable keys (printable text goes as text). */
const ANDROID_KEYCODES: Record<string, number> = {
  Enter: 66,
  Backspace: 67,
  Delete: 112,
  Tab: 61,
  Escape: 4, // BACK
  ArrowUp: 19,
  ArrowDown: 20,
  ArrowLeft: 21,
  ArrowRight: 22,
  Home: 122,
  End: 123,
  PageUp: 92,
  PageDown: 93,
};

/** avc1 codec string from the first SPS NAL in an Annex B config packet. */
function codecFromSps(config: Uint8Array): string {
  for (let i = 0; i + 4 < config.length - 3; i++) {
    if (
      config[i] === 0 &&
      config[i + 1] === 0 &&
      config[i + 2] === 1 &&
      (config[i + 3] & 0x1f) === 7
    ) {
      const p = config[i + 4];
      const c = config[i + 5];
      const l = config[i + 6];
      const hex = (n: number) => n.toString(16).padStart(2, "0");
      return `avc1.${hex(p)}${hex(c)}${hex(l)}`;
    }
  }
  return "avc1.42C02A"; // baseline fallback (matches the emulator's encoder)
}

interface DisplayState {
  phase: "connecting" | "streaming" | "error" | "closed";
  detail?: string;
}

export default function EmbeddedDisplay({
  instanceId,
  title,
  onPopOut,
  isMain = false,
  onSetMain,
  compact = false,
}: {
  instanceId: string;
  /** When set, a header pane with the name + tile actions is rendered. */
  title?: string;
  /** "Open this device in its own floating window" action for grid tiles. */
  onPopOut?: () => void;
  /** This device is the user's main (primary-control) device. */
  isMain?: boolean;
  /** "Make this the main device" action for grid tiles. */
  onSetMain?: () => void;
  /** Grid tiles: slimmer chrome (no bottom nav bar) + lighter encode. */
  compact?: boolean;
}) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const containerRef = useRef<HTMLDivElement>(null);
  const stageRef = useRef<HTMLDivElement>(null);
  const [state, setState] = useState<DisplayState>({ phase: "connecting" });
  const [videoSize, setVideoSize] = useState({ w: 0, h: 0 });
  const [stageSize, setStageSize] = useState({ w: 0, h: 0 });
  const [fps, setFps] = useState(0);
  const [syncCount, setSyncCount] = useState(0);
  // Logical Android rotation (0–3). microVM devices keep a fixed portrait
  // framebuffer, so a landscape game arrives sideways — we counter-rotate.
  const [rotation, setRotation] = useState(0);

  // Poll whether this instance is an active sync master (for the indicator).
  useEffect(() => {
    let alive = true;
    const tick = () =>
      syncMachineCount(instanceId)
        .then((n) => alive && setSyncCount(n))
        .catch(() => {});
    tick();
    const t = setInterval(tick, 2000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [instanceId]);

  // Decode pipeline state kept in refs (not React state — 60 Hz churn).
  const decoderRef = useRef<VideoDecoder | null>(null);
  const configRef = useRef<Uint8Array | null>(null);
  const configuredRef = useRef(false);
  const frameTimesRef = useRef<number[]>([]);
  const jpegStreamRef = useRef(false);
  const pointerDownRef = useRef(false);
  const lastMoveSentRef = useRef(0);
  const downPosRef = useRef<{ x: number; y: number } | null>(null);
  const downTimeRef = useRef(0);
  const draggingRef = useRef(false);

  // The fps readout updates once per second (not per frame — a per-frame
  // setState made the number churn/flicker constantly).
  useEffect(() => {
    const t = setInterval(() => {
      const now = performance.now();
      const times = frameTimesRef.current;
      while (times.length > 0 && times[0] < now - 2000) times.shift();
      setFps(Math.round(times.length / 2));
    }, 1000);
    return () => clearInterval(t);
  }, []);

  // Rotation poll — only meaningful for microVM (JPEG) streams; H.264 streams
  // re-negotiate their size on rotation so the canvas already follows.
  useEffect(() => {
    let alive = true;
    const t = setInterval(() => {
      if (!jpegStreamRef.current) return;
      getDeviceRotation(instanceId)
        .then((r) => alive && setRotation(r))
        .catch(() => {});
    }, 2000);
    return () => {
      alive = false;
      clearInterval(t);
    };
  }, [instanceId]);

  // Track the stage (canvas area) size so the rotated canvas can be fitted
  // manually — CSS max-w/max-h constrain the pre-transform box, which is the
  // wrong axis once the canvas is rotated 90°.
  useEffect(() => {
    const el = stageRef.current;
    if (!el) return;
    const ro = new ResizeObserver(() =>
      setStageSize({ w: el.clientWidth, h: el.clientHeight }),
    );
    ro.observe(el);
    setStageSize({ w: el.clientWidth, h: el.clientHeight });
    return () => ro.disconnect();
  }, []);

  const noteFrame = useCallback(() => {
    frameTimesRef.current.push(performance.now());
  }, []);

  const drawFrame = useCallback(
    (frame: VideoFrame) => {
      const canvas = canvasRef.current;
      if (!canvas) {
        frame.close();
        return;
      }
      if (
        canvas.width !== frame.displayWidth ||
        canvas.height !== frame.displayHeight
      ) {
        canvas.width = frame.displayWidth;
        canvas.height = frame.displayHeight;
      }
      const ctx = canvas.getContext("2d");
      ctx?.drawImage(frame, 0, 0);
      frame.close();
      noteFrame();
    },
    [noteFrame],
  );

  const handlePacket = useCallback(
    (packet: StreamPacket) => {
      switch (packet.kind) {
        case "session": {
          const view = new DataView(
            packet.payload.buffer,
            packet.payload.byteOffset,
          );
          const w = view.getUint32(0, true);
          const h = view.getUint32(4, true);
          setVideoSize({ w, h });
          break;
        }
        case "jpeg": {
          // microVM (Waydroid) devices stream JPEG frames from the guest wayvnc
          // (no H.264 encoder), decoded straight to the canvas — no WebCodecs.
          jpegStreamRef.current = true;
          const blob = new Blob([packet.payload], { type: "image/jpeg" });
          createImageBitmap(blob)
            .then((bmp) => {
              const canvas = canvasRef.current;
              if (!canvas) {
                bmp.close();
                return;
              }
              if (canvas.width !== bmp.width || canvas.height !== bmp.height) {
                canvas.width = bmp.width;
                canvas.height = bmp.height;
              }
              canvas.getContext("2d")?.drawImage(bmp, 0, 0);
              bmp.close();
              noteFrame();
              setState((s) =>
                s.phase === "streaming" ? s : { phase: "streaming" },
              );
            })
            .catch(() => {});
          break;
        }
        case "config": {
          configRef.current = packet.payload.slice();
          const decoder = decoderRef.current;
          if (!decoder) {
            setState({
              phase: "error",
              detail:
                "WebCodecs is not available in this WebView (macOS 13.3+ required)",
            });
            return;
          }
          if (decoder && !configuredRef.current) {
            decoder.configure({
              codec: codecFromSps(packet.payload),
              optimizeForLatency: true,
              hardwareAcceleration: "prefer-hardware",
            });
            configuredRef.current = true;
          }
          break;
        }
        case "frame": {
          const decoder = decoderRef.current;
          if (!decoder || !configuredRef.current) return;
          if (decoder.state !== "configured") return;
          let data = packet.payload;
          // Annex B: prepend SPS/PPS to keyframes so seeks/restarts decode.
          if (packet.keyframe && configRef.current) {
            const merged = new Uint8Array(
              configRef.current.length + data.length,
            );
            merged.set(configRef.current, 0);
            merged.set(data, configRef.current.length);
            data = merged;
          }
          try {
            decoder.decode(
              new EncodedVideoChunk({
                type: packet.keyframe ? "key" : "delta",
                timestamp: packet.ptsUs,
                data,
              }),
            );
            setState((s) =>
              s.phase === "streaming" ? s : { phase: "streaming" },
            );
          } catch (e) {
            setState({ phase: "error", detail: String(e) });
          }
          break;
        }
        case "closed":
          setState({
            phase: "closed",
            detail: new TextDecoder().decode(packet.payload),
          });
          break;
      }
    },
    [noteFrame],
  );

  // Stream + decoder lifecycle. The H.264 decoder is created only when WebCodecs
  // is available; microVM devices stream JPEG frames and need no decoder, so the
  // stream always starts and only H.264 (QEMU) devices surface a WebCodecs error.
  useEffect(() => {
    let decoder: VideoDecoder | null = null;
    if (typeof VideoDecoder !== "undefined") {
      decoder = new VideoDecoder({
        output: drawFrame,
        error: (e) => setState({ phase: "error", detail: e.message }),
      });
    }
    decoderRef.current = decoder;
    configuredRef.current = false;

    let scid: string | undefined;
    let unmounted = false;
    startScreenStream(instanceId, handlePacket, compact)
      .then((id) => {
        scid = id;
        if (unmounted) stopScreenStream(instanceId, id).catch(() => {});
      })
      .catch((e) => setState({ phase: "error", detail: errorMessage(e) }));

    return () => {
      unmounted = true;
      // Only detach our own subscription — a bare stop (no scid) would tear
      // down the shared capture other windows may still be watching.
      if (scid) stopScreenStream(instanceId, scid).catch(() => {});
      if (decoder && decoder.state !== "closed") decoder.close();
      decoderRef.current = null;
    };
  }, [instanceId, drawFrame, handlePacket, compact]);

  // ---- Rotated-canvas fitting ----
  // The frontend counter-rotates the fixed-portrait microVM framebuffer when
  // the guest app forces landscape. The displayed (post-rotation) box is what
  // must fit the stage, and displayed coordinates equal Android's *logical*
  // coordinates — which is exactly what adb input expects — so pointer math
  // below just uses the displayed rect.
  const rotated = rotation === 1 || rotation === 3;
  const angle =
    rotation === 1 ? -90 : rotation === 2 ? 180 : rotation === 3 ? 90 : 0;
  const dispW = rotated ? videoSize.h : videoSize.w;
  const dispH = rotated ? videoSize.w : videoSize.h;
  let canvasStyle: CSSProperties;
  if (videoSize.w > 0 && stageSize.w > 0 && stageSize.h > 0) {
    const scale = Math.min(stageSize.w / dispW, stageSize.h / dispH);
    const w = Math.max(1, Math.floor(dispW * scale));
    const h = Math.max(1, Math.floor(dispH * scale));
    canvasStyle = {
      width: rotated ? h : w,
      height: rotated ? w : h,
      transform: angle !== 0 ? `rotate(${angle}deg)` : undefined,
    };
  } else {
    canvasStyle = {
      maxWidth: "100%",
      maxHeight: "100%",
      aspectRatio:
        videoSize.w > 0 ? `${videoSize.w} / ${videoSize.h}` : undefined,
    };
  }

  // ---- Input: pointer → touch ----
  const videoCoords = (
    e: React.PointerEvent,
  ): { x: number; y: number } | null => {
    const canvas = canvasRef.current;
    if (!canvas || videoSize.w === 0) return null;
    // Post-transform bounding box == displayed rect == logical display space.
    const rect = canvas.getBoundingClientRect();
    const x = Math.round(((e.clientX - rect.left) / rect.width) * dispW);
    const y = Math.round(((e.clientY - rect.top) / rect.height) * dispH);
    if (x < 0 || y < 0 || x >= dispW || y >= dispH) return null;
    return { x, y };
  };

  const onPointerDown = (e: React.PointerEvent) => {
    const p = videoCoords(e);
    if (!p) return;
    e.currentTarget.setPointerCapture(e.pointerId);
    pointerDownRef.current = true;
    downPosRef.current = p;
    downTimeRef.current = performance.now();
    draggingRef.current = false;
    sendTouch(instanceId, p.x, p.y, "down").catch(() => {});
  };
  const onPointerMove = (e: React.PointerEvent) => {
    if (!pointerDownRef.current) return;
    const p = videoCoords(e);
    if (!p) return;
    // Dead-zone: don't emit moves until the pointer has clearly left the press
    // point, so a click with a few px of jitter stays a tap and never registers
    // as a swipe (which near the top edge would yank down the notification shade).
    const d = downPosRef.current;
    if (!draggingRef.current && d) {
      if (Math.hypot(p.x - d.x, p.y - d.y) < 8) return;
      draggingRef.current = true;
    }
    const now = performance.now();
    if (now - lastMoveSentRef.current < 12) return; // ~80 Hz cap
    lastMoveSentRef.current = now;
    sendTouch(instanceId, p.x, p.y, "move").catch(() => {});
  };
  // Always release the touch when the press ends for ANY reason (up, cancel, or
  // lost capture). A dropped "up" would leave the button stuck down, so the next
  // pointer motion drags — near the top edge that yanks the notification shade.
  const releasePointer = (e: React.PointerEvent) => {
    if (!pointerDownRef.current) return;
    pointerDownRef.current = false;
    draggingRef.current = false;
    const p = videoCoords(e) ?? downPosRef.current;
    if (p) sendTouch(instanceId, p.x, p.y, "up").catch(() => {});
    // Mirror the whole finished gesture onto sync slaves in ONE call. The
    // per-event down/move/up stream is not order-safe across the backend's
    // thread pool, so sync gestures were intermittently lost.
    const d = downPosRef.current;
    if (p && d) {
      const durationMs = Math.max(
        1,
        Math.round(performance.now() - downTimeRef.current),
      );
      syncGesture(instanceId, d.x, d.y, p.x, p.y, durationMs).catch(() => {});
    }
  };

  // ---- Input: keyboard ----
  const onKeyDown = (e: React.KeyboardEvent) => {
    e.preventDefault();
    const keycode = ANDROID_KEYCODES[e.key];
    if (keycode !== undefined) {
      sendKey(instanceId, keycode, true).catch(() => {});
      sendKey(instanceId, keycode, false).catch(() => {});
    } else if (e.key.length === 1 && !e.metaKey && !e.ctrlKey) {
      sendText(instanceId, e.key).catch(() => {});
    }
  };

  const toggleFullscreen = () => {
    const el = containerRef.current;
    const fallback = () => {
      // WKWebView often refuses element fullscreen — use the native window.
      const win = getCurrentWindow();
      win
        .isFullscreen()
        .then((f) => win.setFullscreen(!f))
        .catch(() => {});
    };
    if (document.fullscreenElement) {
      void document.exitFullscreen();
    } else if (el?.requestFullscreen) {
      el.requestFullscreen().catch(fallback);
    } else {
      fallback();
    }
  };

  const control = (action: string) =>
    sendDeviceControl(instanceId, action).catch((e) =>
      notify("error", errorMessage(e)),
    );

  return (
    <div
      ref={containerRef}
      className={`flex h-full min-h-0 flex-col rounded-xl bg-gray-950 p-2 ${
        isMain ? "ring-2 ring-emerald-500" : ""
      }`}
    >
      {title !== undefined && (
        <div className="mb-1.5 flex shrink-0 items-center justify-between rounded-lg bg-gray-900 px-2 py-1">
          <div className="flex min-w-0 items-center gap-2">
            <span
              className={`size-1.5 shrink-0 rounded-full ${
                state.phase === "streaming" ? "bg-emerald-500" : "bg-amber-400"
              }`}
            />
            <span className="truncate text-xs font-medium text-gray-200">
              {title}
            </span>
            {isMain && (
              <span className="shrink-0 rounded bg-emerald-600/90 px-1.5 py-0.5 text-[10px] font-medium text-white">
                MAIN
              </span>
            )}
            <span className="shrink-0 text-[10px] text-gray-500">
              {state.phase === "streaming" ? `${fps} fps` : ""}
            </span>
            {syncCount > 0 && (
              <span className="flex shrink-0 items-center gap-1 rounded bg-emerald-600/90 px-1.5 py-0.5 text-[10px] font-medium text-white">
                SYNC: {syncCount} machines
              </span>
            )}
          </div>
          <div className="flex shrink-0 items-center gap-0.5">
            <Button
              variant="ghost"
              onClick={() => control("back")}
              title="Back"
            >
              <ChevronLeft className="size-4" />
            </Button>
            <Button
              variant="ghost"
              onClick={() => control("home")}
              title="Home"
            >
              <Circle className="size-3.5" />
            </Button>
            {onPopOut && (
              <Button
                variant="ghost"
                onClick={onPopOut}
                title="Open in a floating window (control from both)"
              >
                <PictureInPicture2 className="size-4" />
              </Button>
            )}
            {onSetMain && (
              <Button
                variant="ghost"
                onClick={onSetMain}
                title={
                  isMain
                    ? "This is the main device"
                    : "Set as the main device to control"
                }
              >
                <Star
                  className={`size-4 ${
                    isMain ? "fill-emerald-400 text-emerald-400" : ""
                  }`}
                />
              </Button>
            )}
          </div>
        </div>
      )}
      <div
        ref={stageRef}
        className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden"
      >
        {state.phase === "connecting" && (
          <div className="absolute inset-0 flex items-center justify-center gap-2 text-sm text-gray-400">
            <Spinner /> Connecting to display…
          </div>
        )}
        {(state.phase === "error" || state.phase === "closed") && (
          <div className="absolute inset-0 flex flex-col items-center justify-center gap-1 text-sm text-gray-400">
            <span>
              {state.phase === "error" ? "Display error" : "Stream ended"}
            </span>
            {state.detail && (
              <span className="max-w-md text-center text-xs text-gray-500">
                {state.detail}
              </span>
            )}
          </div>
        )}
        <canvas
          ref={canvasRef}
          tabIndex={0}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={releasePointer}
          onPointerCancel={releasePointer}
          onLostPointerCapture={releasePointer}
          onKeyDown={onKeyDown}
          className="cursor-crosshair rounded-lg outline-none focus:ring-2 focus:ring-emerald-500"
          style={canvasStyle}
        />
      </div>

      {compact ? null : (
        <div className="mt-2 flex items-center justify-between px-1">
          <div className="flex gap-1">
            <Button
              variant="ghost"
              onClick={() => control("back")}
              title="Back"
            >
              <ChevronLeft className="size-4" />
            </Button>
            <Button
              variant="ghost"
              onClick={() => control("home")}
              title="Home"
            >
              <Circle className="size-3.5" />
            </Button>
            <Button
              variant="ghost"
              onClick={() => control("app_switch")}
              title="Recent apps"
            >
              <Square className="size-3.5" />
            </Button>
            <Button
              variant="ghost"
              onClick={() => control("notifications")}
              title="Notifications"
            >
              <Bell className="size-4" />
            </Button>
          </div>
          <div className="flex items-center gap-3">
            <span className="text-[11px] text-gray-500">
              {state.phase === "streaming"
                ? `${videoSize.w}×${videoSize.h} · ${fps} fps · ~10 ms input`
                : ""}
            </span>
            <Button
              variant="ghost"
              onClick={toggleFullscreen}
              title="Fullscreen"
            >
              <Maximize className="size-4" />
            </Button>
          </div>
        </div>
      )}
    </div>
  );
}
