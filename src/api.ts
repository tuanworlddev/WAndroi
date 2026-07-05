import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  Instance,
  InstalledApp,
  OperationRecord,
  ProxyConfig,
  RemoteFile,
  SdkStatus,
  SyncGroup,
} from "./types";
import { useApp } from "./store";

/** Backend error payload shape (see src-tauri/src/core/error.rs). */
export interface BackendError {
  message: string;
  detail: string | null;
}

export function errorMessage(e: unknown): string {
  if (e && typeof e === "object" && "message" in e) {
    return String((e as BackendError).message);
  }
  return String(e);
}

export function errorDetail(e: unknown): string | null {
  if (e && typeof e === "object" && "detail" in e) {
    return (e as BackendError).detail;
  }
  return null;
}

/** Log an entry into the UI activity feed. */
export function uiLog(
  level: "debug" | "info" | "warn" | "error",
  message: string,
) {
  useApp.getState().pushLog({
    ts: new Date().toISOString(),
    level,
    target: "ui",
    message,
  });
}

/** User-facing outcome: shows a toast AND records it in the activity feed. */
export function notify(kind: "success" | "error" | "info", message: string) {
  useApp.getState().pushToast(kind, message);
  uiLog(kind === "success" ? "info" : kind, message);
}

// ---- Runtime readiness / first-run setup ----

export const getSdkStatus = () => invoke<SdkStatus>("get_sdk_status");

export const runInternalSetup = () => invoke<SdkStatus>("run_internal_setup");

// ---- Instances / devices ----

export const listInstances = () => invoke<Instance[]>("list_instances");
export const refreshInstances = () => invoke<Instance[]>("refresh_instances");

export const startInstance = (id: string) =>
  invoke<Instance>("start_instance", { id });
export const stopInstance = (id: string) =>
  invoke<Instance>("stop_instance", { id });
export const forceStopInstance = (id: string) =>
  invoke<Instance>("force_stop_instance", { id });
export const stopAllInstances = () => invoke<void>("stop_all_instances");
export const deleteDevice = (id: string, deleteAvd: boolean) =>
  invoke<void>("delete_device", { id, deleteAvd });
export const cloneDevice = (id: string, newName: string) =>
  invoke<Instance>("clone_device", { id, newName });
export const cloneDeviceBulk = (id: string, newName: string, count: number) =>
  invoke<Instance[]>("clone_device_bulk", { id, newName, count });

// Fast suspend/resume snapshots (Lightweight instances only).
export interface SnapshotStatus {
  exists: boolean;
  fresh: boolean;
  created_at: string | null;
  state_bytes: number;
}
export const hasSnapshot = (id: string) =>
  invoke<SnapshotStatus>("has_snapshot", { id });
export const saveInstanceSnapshot = (id: string) =>
  invoke<SnapshotStatus>("save_instance_snapshot", { id });
export const restoreInstanceSnapshot = (id: string) =>
  invoke<Instance>("restore_instance_snapshot", { id });
export const deleteSnapshot = (id: string) =>
  invoke<void>("delete_snapshot", { id });

export interface HostResources {
  total_ram_mb: number;
  cpu_cores: number;
  running_instances: number;
  reserved_ram_mb: number;
}

export const getHostResources = () =>
  invoke<HostResources>("get_host_resources");

// Density read-out: how many live Android instances the host can hold now vs
// how many are running, plus the governor verdict. Backed by the
// density_scheduler engine (docs/research/ram-density-50.md). Read-only.
export interface MemFacts {
  total_mb: number;
  free_mb: number;
  free_pct: number;
  swap_used_mb: number;
  pressure: "normal" | "warn" | "critical";
}

export interface DensityStatus {
  capacity: number;
  live: number;
  can_promote: boolean;
  mem: MemFacts;
}

export const getDensityStatus = () =>
  invoke<DensityStatus>("get_density_status");

// Auto Farm Management: opt-in background loop that parks idle instances under
// memory pressure and wakes them on demand. See core/background_loop.rs.
export type FarmTier = "active" | "idle" | "parked";

export interface FarmStatus {
  enabled: boolean;
  active_count: number;
  idle_count: number;
  parked_count: number;
  memory_pressure: number; // host used %
  free_pct: number;
}

export const setFarmToggle = (enabled: boolean) =>
  invoke<void>("set_farm_toggle", { enabled });

export const getFarmStatus = () => invoke<FarmStatus>("get_farm_status");

// Returns [instanceId, tier] pairs for badging.
export const getFarmTiers = () =>
  invoke<[string, FarmTier][]>("get_farm_tiers");

export const markInstanceInteraction = (id: string) =>
  invoke<void>("mark_instance_interaction", { id });

// ---- Settings ----

export const getSettings = () => invoke<Record<string, string>>("get_settings");
export const updateSetting = (key: string, value: string) =>
  invoke<void>("update_setting", { key, value });

// ---- ADB ----

export interface BulkInstallResult {
  instance_id: string;
  name: string;
  ok: boolean;
  error: string | null;
}

export const adb = {
  installApk: (instanceId: string, apkPath: string) =>
    invoke<void>("adb_install_apk", { instanceId, apkPath }),
  /** Install an APK on every running device at once (parallel). */
  installApkAll: (apkPath: string) =>
    invoke<BulkInstallResult[]>("adb_install_apk_all", { apkPath }),
  uninstall: (instanceId: string, pkg: string) =>
    invoke<void>("adb_uninstall_package", { instanceId, package: pkg }),
  listApps: (instanceId: string, includeSystem = false) =>
    invoke<InstalledApp[]>("adb_list_apps", { instanceId, includeSystem }),
  appVersion: (instanceId: string, pkg: string) =>
    invoke<string | null>("adb_app_version", { instanceId, package: pkg }),
  launch: (instanceId: string, pkg: string) =>
    invoke<void>("adb_launch_package", { instanceId, package: pkg }),
  pushFile: (instanceId: string, hostPath: string, remotePath: string) =>
    invoke<void>("adb_push_file", { instanceId, hostPath, remotePath }),
  pullFile: (instanceId: string, remotePath: string, hostPath: string) =>
    invoke<void>("adb_pull_file", { instanceId, remotePath, hostPath }),
  listDir: (instanceId: string, path: string) =>
    invoke<RemoteFile[]>("adb_list_dir", { instanceId, path }),
  mkdir: (instanceId: string, path: string) =>
    invoke<void>("adb_mkdir", { instanceId, path }),
  deletePath: (instanceId: string, path: string, recursive: boolean) =>
    invoke<void>("adb_delete_path", { instanceId, path, recursive }),
  renamePath: (instanceId: string, from: string, to: string) =>
    invoke<void>("adb_rename_path", { instanceId, from, to }),
  screenshot: (instanceId: string) =>
    invoke<string>("adb_screenshot", { instanceId }),
  screenrecord: (instanceId: string, seconds: number) =>
    invoke<string>("adb_screenrecord", { instanceId, seconds }),
  sendText: (instanceId: string, text: string) =>
    invoke<void>("adb_send_text", { instanceId, text }),
  tap: (instanceId: string, x: number, y: number) =>
    invoke<void>("adb_input_tap", { instanceId, x, y }),
  swipe: (
    instanceId: string,
    x1: number,
    y1: number,
    x2: number,
    y2: number,
    durationMs: number,
  ) =>
    invoke<void>("adb_input_swipe", {
      instanceId,
      x1,
      y1,
      x2,
      y2,
      durationMs,
    }),
  shell: (instanceId: string, command: string) =>
    invoke<string>("adb_shell_command", { instanceId, command }),
};

export const getOperationHistory = () =>
  invoke<OperationRecord[]>("get_operation_history");

// ---- v2.0 microVM density engine ----

export interface VmStatus {
  id: string;
  running: boolean;
  booted: boolean;
  guest_ip: string | null;
  pid: number | null;
}

export const microvmAvailable = () => invoke<boolean>("microvm_available");
export const microvmList = () => invoke<VmStatus[]>("microvm_list");
export const microvmStart = (id: string, memoryMb: number) =>
  invoke<VmStatus>("microvm_start", { id, memoryMb });
export const microvmStop = (id: string) => invoke<void>("microvm_stop", { id });
export const microvmHostFreeMb = () => invoke<number>("microvm_host_free_mb");

export interface AndroidVm {
  id: string;
  vm: VmStatus;
  adb_endpoint: string | null;
  android_ready: boolean;
}
/** Real Android in a microVM: binder kernel + VZ engine present. */
export const microvmAndroidAvailable = () =>
  invoke<boolean>("microvm_android_available");
/** Whether this id has a provisioned Android rootfs (Debian+Waydroid+image). */
export const microvmAndroidProvisioned = (id: string) =>
  invoke<boolean>("microvm_android_provisioned", { id });
/** Boot real Android 13 in the VM and attach adb-over-TCP (~30 s). */
export const microvmStartAndroid = (id: string) =>
  invoke<AndroidVm>("microvm_start_android", { id });
/** Whether the shared base Android rootfs is provisioned (instances clone it). */
export const microvmBaseProvisioned = () =>
  invoke<boolean>("microvm_base_provisioned");
/** Provision the shared base rootfs once (~20-40 min); emits microvm-provision-progress. */
export const microvmProvisionBase = () =>
  invoke<void>("microvm_provision_base");
/** Create a lightweight (microVM/Waydroid) instance from the provisioned base. */
export const createMicrovmInstance = (name: string, ramMb?: number) =>
  invoke<Instance>("create_microvm_instance", { name, ramMb });

// ---- multi-instance input sync ----
export const createSyncGroup = (masterId: string, slaveIds: string[]) =>
  invoke<SyncGroup>("create_sync_group", { masterId, slaveIds });
export const updateSyncDelay = (
  groupId: string,
  minSec: number,
  maxSec: number,
) => invoke<SyncGroup>("update_sync_delay", { groupId, minSec, maxSec });
export const setSyncActive = (groupId: string, active: boolean) =>
  invoke<SyncGroup>("set_sync_active", { groupId, active });
export const getSyncGroups = () => invoke<SyncGroup[]>("get_sync_groups");
export const removeSyncGroup = (groupId: string) =>
  invoke<void>("remove_sync_group", { groupId });
export const syncMachineCount = (masterId: string) =>
  invoke<number>("sync_machine_count", { masterId });

// ---- per-instance proxy ----
export const setInstanceProxy = (
  instanceId: string,
  proxy: ProxyConfig | null,
) => invoke<void>("set_instance_proxy", { instanceId, proxy });
export const getInstanceProxy = (instanceId: string) =>
  invoke<ProxyConfig | null>("get_instance_proxy", { instanceId });

// ---- Embedded display (VNC→JPEG streaming) ----

export interface StreamStats {
  running: boolean;
  width: number;
  height: number;
  frames: number;
  bytes: number;
  fps: number;
  keyframes: number;
}

/** Binary packets from the backend stream channel. */
export interface StreamPacket {
  kind: "session" | "config" | "frame" | "closed" | "jpeg";
  keyframe: boolean;
  ptsUs: number;
  payload: Uint8Array;
}

function parseStreamPacket(data: ArrayBuffer): StreamPacket {
  const view = new DataView(data);
  // index matches the backend packet `kind` byte (see commands/stream.rs):
  // 0=session 1=config 2=frame(H.264) 3=closed 4=jpeg(microVM/VNC)
  const kinds = ["session", "config", "frame", "closed", "jpeg"] as const;
  return {
    kind: kinds[view.getUint8(0)] ?? "closed",
    keyframe: (view.getUint8(1) & 1) === 1,
    ptsUs: Number(view.getBigUint64(4, true)),
    payload: new Uint8Array(data, 12),
  };
}

export async function startScreenStream(
  instanceId: string,
  onPacket: (packet: StreamPacket) => void,
  lowPower = false,
): Promise<string> {
  const channel = new Channel<ArrayBuffer>();
  channel.onmessage = (data) => {
    if (data instanceof ArrayBuffer) onPacket(parseStreamPacket(data));
  };
  return invoke<string>("start_screen_stream", {
    instanceId,
    channel,
    lowPower,
  });
}

/** Pass the scid from startScreenStream so a stale unmount can never kill a
 *  newer stream for the same instance (grid ⇄ solo switches). */
export const stopScreenStream = (instanceId: string, scid?: string) =>
  invoke<void>("stop_screen_stream", { instanceId, scid: scid ?? null });

export const getStreamStatus = (instanceId: string) =>
  invoke<StreamStats | null>("get_stream_status", { instanceId });

// Live touch/key input over adb (motionevent / keysym via VNC).
export const sendTouch = (
  instanceId: string,
  x: number,
  y: number,
  action: "down" | "up" | "move" | "tap",
) => invoke<void>("send_touch_event", { instanceId, x, y, action });

export const sendSwipe = (
  instanceId: string,
  x1: number,
  y1: number,
  x2: number,
  y2: number,
  durationMs: number,
) =>
  invoke<void>("send_swipe_event", { instanceId, x1, y1, x2, y2, durationMs });

// Mirror a finished pointer gesture onto sync-group slaves in ONE call — the
// backend decides tap vs swipe. Sent on pointer release; per-event mirroring
// was racy and intermittently dropped gestures.
export const syncGesture = (
  instanceId: string,
  x1: number,
  y1: number,
  x2: number,
  y2: number,
  durationMs: number,
) =>
  invoke<void>("send_sync_gesture", { instanceId, x1, y1, x2, y2, durationMs });

export const sendKey = (instanceId: string, keycode: number, down: boolean) =>
  invoke<void>("send_key_event", { instanceId, keycode, down });

export const sendText = (instanceId: string, text: string) =>
  invoke<void>("send_text_input", { instanceId, text });

export const sendDeviceControl = (instanceId: string, action: string) =>
  invoke<void>("send_device_control", { instanceId, action });

/** Logical display rotation 0–3 (0°/90°/180°/270°) — polled so the embedded
 *  display can counter-rotate microVM devices whose app forced landscape. */
export const getDeviceRotation = (instanceId: string) =>
  invoke<number>("get_device_rotation", { instanceId });

/** Open (or focus) a floating always-on-top window streaming this device. */
export const openDisplayWindow = (instanceId: string, name: string) =>
  invoke<void>("open_display_window", { instanceId, name });
