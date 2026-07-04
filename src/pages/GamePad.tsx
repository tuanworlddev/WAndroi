import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import type { KeyMapping, KeymapProfile } from "../types";
import { adb, sendSwipe, sendTouch, errorMessage, notify } from "../api";
import { Card, Button, EmptyState, Spinner } from "../components/ui";
import { Gamepad2, Keyboard, Play, Plus, Crosshair, X } from "lucide-react";
import InstanceSelector from "../components/InstanceSelector";

/** Profile-level validation: returns human-readable problems (empty = valid). */
export function validateProfile(profile: KeymapProfile): string[] {
  const problems: string[] = [];
  if (!profile.name.trim()) problems.push("Profile name is required");
  if (profile.package && !/^[a-zA-Z][\w.]*(\.[\w]+)+$/.test(profile.package))
    problems.push("App package looks invalid (e.g. com.example.game)");
  const seen = new Set<string>();
  for (const m of profile.mappings) {
    if (!m.key.trim()) {
      problems.push("Every mapping needs a key");
      break;
    }
    if (seen.has(m.key)) {
      problems.push(`Key "${m.key}" is mapped more than once`);
      break;
    }
    seen.add(m.key);
  }
  if (
    profile.mappings.some(
      (m) => m.kind === "swipe" && (m.x2 === null || m.y2 === null),
    )
  )
    problems.push("Swipe mappings need a target point (use the crosshair)");
  return problems;
}

const listProfiles = () => invoke<KeymapProfile[]>("list_keymap_profiles");
const saveProfile = (profile: KeymapProfile) =>
  invoke<KeymapProfile>("save_keymap_profile", { profile });
const deleteProfile = (id: string) =>
  invoke<void>("delete_keymap_profile", { id });

let mappingCounter = 0;
const newMappingId = () => `m${Date.now()}_${mappingCounter++}`;

/** WASD directional preset around a virtual stick + space to tap center. */
function wasdPreset(w: number, h: number): KeyMapping[] {
  const cx = Math.round(w * 0.25);
  const cy = Math.round(h * 0.7);
  const r = Math.round(Math.min(w, h) * 0.12);
  const mk = (key: string, x: number, y: number): KeyMapping => ({
    id: newMappingId(),
    key,
    kind: "hold",
    x,
    y,
    x2: null,
    y2: null,
    duration_ms: 120,
  });
  return [
    mk("w", cx, cy - r),
    mk("a", cx - r, cy),
    mk("s", cx, cy + r),
    mk("d", cx + r, cy),
    {
      id: newMappingId(),
      key: "space",
      kind: "tap",
      x: Math.round(w * 0.75),
      y: cy,
      x2: null,
      y2: null,
      duration_ms: null,
    },
  ];
}

function normalizeKey(e: KeyboardEvent): string {
  if (e.key === " ") return "space";
  return e.key.length === 1 ? e.key.toLowerCase() : e.key.toLowerCase();
}

export default function GamePad() {
  const [instanceId, setInstanceId] = useState<string | null>(null);
  const [profiles, setProfiles] = useState<KeymapProfile[]>([]);
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [active, setActive] = useState(false);
  const [capture, setCapture] = useState<{
    mappingId: string;
    point: "primary" | "secondary";
    data: string;
    natW: number;
    natH: number;
  } | null>(null);
  const [dirty, setDirty] = useState(false);

  const profile = profiles.find((p) => p.id === selectedId) ?? null;
  const heldKeys = useRef<Map<string, ReturnType<typeof setInterval>>>(
    new Map(),
  );

  const refresh = useCallback(() => {
    listProfiles()
      .then((list) => {
        setProfiles(list);
        setSelectedId((cur) => cur ?? list[0]?.id ?? null);
      })
      .catch((e) => notify("error", errorMessage(e)));
  }, []);

  useEffect(() => {
    refresh();
  }, [refresh]);

  const mutateProfile = (fn: (p: KeymapProfile) => KeymapProfile) => {
    if (!profile) return;
    setProfiles((list) => list.map((p) => (p.id === profile.id ? fn(p) : p)));
    setDirty(true);
  };

  const problems = profile ? validateProfile(profile) : [];

  const persist = async () => {
    if (!profile) return;
    if (problems.length > 0) {
      notify("error", problems[0]);
      return;
    }
    try {
      const saved = await saveProfile(profile);
      setDirty(false);
      notify("success", `Profile "${saved.name}" saved`);
      refresh();
    } catch (e) {
      notify("error", errorMessage(e));
    }
  };

  // ---- live key routing ----
  useEffect(() => {
    if (!active || !profile || !instanceId) return;
    const held = heldKeys.current;

    const onDown = (e: KeyboardEvent) => {
      const key = normalizeKey(e);
      const mapping = profile.mappings.find((m) => m.key === key);
      if (!mapping) return;
      e.preventDefault();
      if (mapping.kind === "tap") {
        sendTouch(instanceId, mapping.x, mapping.y, "tap").catch(() => {});
      } else if (mapping.kind === "swipe") {
        sendSwipe(
          instanceId,
          mapping.x,
          mapping.y,
          mapping.x2 ?? mapping.x,
          mapping.y2 ?? mapping.y,
          mapping.duration_ms ?? 200,
        ).catch(() => {});
      } else if (mapping.kind === "hold" && !held.has(key)) {
        sendTouch(instanceId, mapping.x, mapping.y, "tap").catch(() => {});
        held.set(
          key,
          setInterval(() => {
            sendTouch(instanceId, mapping.x, mapping.y, "tap").catch(() => {});
          }, mapping.duration_ms ?? 150),
        );
      }
    };
    const onUp = (e: KeyboardEvent) => {
      const key = normalizeKey(e);
      const timer = held.get(key);
      if (timer) {
        clearInterval(timer);
        held.delete(key);
      }
    };

    window.addEventListener("keydown", onDown);
    window.addEventListener("keyup", onUp);
    return () => {
      window.removeEventListener("keydown", onDown);
      window.removeEventListener("keyup", onUp);
      held.forEach((t) => clearInterval(t));
      held.clear();
    };
  }, [active, profile, instanceId]);

  const startCapture = async (
    mappingId: string,
    point: "primary" | "secondary",
  ) => {
    if (!instanceId) return;
    try {
      const path = await adb.screenshot(instanceId);
      const data = await invoke<string>("read_image_base64", { path });
      setCapture({ mappingId, point, data, natW: 0, natH: 0 });
    } catch (e) {
      notify("error", errorMessage(e));
    }
  };

  const onCaptureClick = (e: React.MouseEvent<HTMLImageElement>) => {
    if (!capture) return;
    const img = e.currentTarget;
    const rect = img.getBoundingClientRect();
    const x = Math.round(
      ((e.clientX - rect.left) / rect.width) * img.naturalWidth,
    );
    const y = Math.round(
      ((e.clientY - rect.top) / rect.height) * img.naturalHeight,
    );
    mutateProfile((p) => ({
      ...p,
      mappings: p.mappings.map((m) =>
        m.id === capture.mappingId
          ? capture.point === "primary"
            ? { ...m, x, y }
            : { ...m, x2: x, y2: y }
          : m,
      ),
    }));
    setCapture(null);
  };

  const field =
    "rounded border border-gray-200 bg-white px-1.5 py-0.5 text-xs dark:border-gray-700 dark:bg-gray-900";

  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">Game UX — Key mapping</h1>
        <InstanceSelector value={instanceId} onChange={setInstanceId} />
      </div>

      <p className="rounded-lg border border-amber-200 bg-amber-50 px-3 py-2 text-xs text-amber-700 dark:border-amber-900 dark:bg-amber-950 dark:text-amber-300">
        Input is routed via ADB commands and may have 100–300 ms latency. This
        is suitable for casual games but not competitive real-time gaming.
      </p>

      <div className="grid grid-cols-[220px_1fr] gap-4">
        <Card title="Profiles">
          <div className="space-y-1">
            {profiles.map((p) => (
              <button
                key={p.id}
                onClick={() => {
                  setSelectedId(p.id);
                  setActive(false);
                }}
                className={`block w-full truncate rounded-lg px-2.5 py-1.5 text-left text-sm ${
                  p.id === selectedId
                    ? "bg-emerald-50 font-medium text-emerald-700 dark:bg-emerald-950 dark:text-emerald-300"
                    : "hover:bg-gray-50 dark:hover:bg-gray-800"
                }`}
              >
                {p.name}
                <span className="block truncate text-[10px] text-gray-400">
                  {p.package || "no app"}
                </span>
              </button>
            ))}
            <Button
              className="mt-2 w-full"
              onClick={async () => {
                try {
                  const saved = await saveProfile({
                    id: "",
                    name: `Profile ${profiles.length + 1}`,
                    package: "",
                    mappings: [],
                  });
                  refresh();
                  setSelectedId(saved.id);
                } catch (e) {
                  notify("error", errorMessage(e));
                }
              }}
            >
              <span className="flex items-center justify-center gap-1.5">
                <Plus className="size-3.5" /> New profile
              </span>
            </Button>
          </div>
        </Card>

        {!profile ? (
          <Card>
            <EmptyState
              icon={<Gamepad2 />}
              title="No profile selected"
              hint="Create a profile to map keyboard keys to screen taps and swipes."
            />
          </Card>
        ) : (
          <Card
            title="Mappings"
            actions={
              <>
                <label
                  className="flex items-center gap-1.5 text-xs"
                  title={
                    !instanceId
                      ? "Start a device first"
                      : problems.length > 0
                        ? problems[0]
                        : undefined
                  }
                >
                  <input
                    type="checkbox"
                    checked={active}
                    onChange={(e) => setActive(e.target.checked)}
                    disabled={!instanceId || problems.length > 0}
                    className="accent-emerald-600"
                  />
                  {active ? "Mapping ON — keys are captured" : "Enable mapping"}
                </label>
                <Button
                  onClick={persist}
                  disabled={!dirty}
                  variant="primary"
                  title={problems[0]}
                >
                  Save
                </Button>
                <Button
                  variant="danger"
                  onClick={async () => {
                    if (!window.confirm(`Delete profile "${profile.name}"?`))
                      return;
                    await deleteProfile(profile.id).catch((e) =>
                      notify("error", errorMessage(e)),
                    );
                    setSelectedId(null);
                    refresh();
                  }}
                >
                  Delete
                </Button>
              </>
            }
          >
            <div className="mb-3 grid grid-cols-2 gap-2">
              <label className="text-xs">
                <span className="mb-0.5 block text-gray-500">Profile name</span>
                <input
                  className={`${field} w-full`}
                  value={profile.name}
                  onChange={(e) =>
                    mutateProfile((p) => ({ ...p, name: e.target.value }))
                  }
                />
              </label>
              <label className="text-xs">
                <span className="mb-0.5 block text-gray-500">
                  App package (launch target)
                </span>
                <input
                  className={`${field} w-full`}
                  placeholder="com.example.game"
                  value={profile.package}
                  onChange={(e) =>
                    mutateProfile((p) => ({ ...p, package: e.target.value }))
                  }
                />
              </label>
            </div>

            {dirty && problems.length > 0 && (
              <ul className="mb-3 space-y-0.5 rounded-lg border border-red-200 bg-red-50 px-3 py-2 text-xs text-red-600 dark:border-red-900 dark:bg-red-950 dark:text-red-300">
                {problems.map((p) => (
                  <li key={p}>• {p}</li>
                ))}
              </ul>
            )}

            <div className="mb-2 flex gap-2">
              <Button
                onClick={() =>
                  mutateProfile((p) => ({
                    ...p,
                    mappings: [
                      ...p.mappings,
                      {
                        id: newMappingId(),
                        key: "",
                        kind: "tap",
                        x: 540,
                        y: 960,
                        x2: null,
                        y2: null,
                        duration_ms: null,
                      },
                    ],
                  }))
                }
              >
                <span className="flex items-center gap-1.5">
                  <Plus className="size-3.5" /> Add mapping
                </span>
              </Button>
              <Button
                onClick={() =>
                  mutateProfile((p) => ({
                    ...p,
                    mappings: [...p.mappings, ...wasdPreset(1080, 1920)],
                  }))
                }
                title="Adds W/A/S/D hold-to-move around a virtual stick plus Space tap"
              >
                WASD preset
              </Button>
              {profile.package && instanceId && (
                <Button
                  onClick={() =>
                    adb
                      .launch(instanceId, profile.package)
                      .then(() =>
                        notify("success", `Launched ${profile.package}`),
                      )
                      .catch((e) => notify("error", errorMessage(e)))
                  }
                >
                  <span className="flex items-center gap-1.5">
                    <Play className="size-3.5" /> Launch app
                  </span>
                </Button>
              )}
            </div>

            {profile.mappings.length === 0 ? (
              <EmptyState icon={<Keyboard />} title="No mappings yet" />
            ) : (
              <table className="w-full text-xs">
                <thead>
                  <tr className="text-left text-gray-400">
                    <th className="py-1 pr-2 font-medium">Key</th>
                    <th className="py-1 pr-2 font-medium">Action</th>
                    <th className="py-1 pr-2 font-medium">Position</th>
                    <th className="py-1 pr-2 font-medium">Target (swipe)</th>
                    <th className="py-1 pr-2 font-medium">ms</th>
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {profile.mappings.map((m) => (
                    <tr
                      key={m.id}
                      className="border-t border-gray-100 dark:border-gray-800"
                    >
                      <td className="py-1 pr-2">
                        <input
                          className={`${field} w-16`}
                          value={m.key}
                          placeholder="w"
                          onChange={(e) =>
                            mutateProfile((p) => ({
                              ...p,
                              mappings: p.mappings.map((x) =>
                                x.id === m.id
                                  ? { ...x, key: e.target.value.toLowerCase() }
                                  : x,
                              ),
                            }))
                          }
                        />
                      </td>
                      <td className="py-1 pr-2">
                        <select
                          className={field}
                          value={m.kind}
                          onChange={(e) =>
                            mutateProfile((p) => ({
                              ...p,
                              mappings: p.mappings.map((x) =>
                                x.id === m.id
                                  ? {
                                      ...x,
                                      kind: e.target
                                        .value as KeyMapping["kind"],
                                    }
                                  : x,
                              ),
                            }))
                          }
                        >
                          <option value="tap">Tap</option>
                          <option value="swipe">Swipe</option>
                          <option value="hold">Hold (repeat)</option>
                        </select>
                      </td>
                      <td className="py-1 pr-2 whitespace-nowrap">
                        {m.x},{m.y}{" "}
                        <button
                          className="text-emerald-600 hover:underline"
                          onClick={() => startCapture(m.id, "primary")}
                          title="Pick on screenshot"
                        >
                          <Crosshair className="inline size-3.5" />
                        </button>
                      </td>
                      <td className="py-1 pr-2 whitespace-nowrap">
                        {m.kind === "swipe" ? (
                          <>
                            {m.x2 ?? "—"},{m.y2 ?? "—"}{" "}
                            <button
                              className="text-emerald-600 hover:underline"
                              onClick={() => startCapture(m.id, "secondary")}
                              title="Pick on screenshot"
                            >
                              <Crosshair className="inline size-3.5" />
                            </button>
                          </>
                        ) : (
                          "—"
                        )}
                      </td>
                      <td className="py-1 pr-2">
                        <input
                          className={`${field} w-14`}
                          type="number"
                          value={m.duration_ms ?? ""}
                          placeholder={m.kind === "hold" ? "150" : "200"}
                          onChange={(e) =>
                            mutateProfile((p) => ({
                              ...p,
                              mappings: p.mappings.map((x) =>
                                x.id === m.id
                                  ? {
                                      ...x,
                                      duration_ms: e.target.value
                                        ? Number(e.target.value)
                                        : null,
                                    }
                                  : x,
                              ),
                            }))
                          }
                        />
                      </td>
                      <td className="py-1 text-right">
                        <button
                          className="text-red-500 hover:underline"
                          onClick={() =>
                            mutateProfile((p) => ({
                              ...p,
                              mappings: p.mappings.filter((x) => x.id !== m.id),
                            }))
                          }
                        >
                          <X className="inline size-3.5" />
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </Card>
        )}
      </div>

      {capture && (
        <div
          className="animate-overlay-in fixed inset-0 z-50 flex flex-col items-center justify-center gap-2 bg-black/60"
          onClick={() => setCapture(null)}
        >
          <div className="text-sm text-white">
            Click the position on the screenshot (
            {capture.point === "primary" ? "start point" : "swipe target"})
          </div>
          {capture.data ? (
            <img
              src={`data:image/png;base64,${capture.data}`}
              alt="Device screen"
              className="max-h-[80vh] cursor-crosshair rounded-lg"
              onClick={(e) => {
                e.stopPropagation();
                onCaptureClick(e);
              }}
            />
          ) : (
            <Spinner className="size-8" />
          )}
        </div>
      )}
    </div>
  );
}
