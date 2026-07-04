import { invoke } from "@tauri-apps/api/core";
import type {
  Instance,
  InstalledApp,
  OperationRecord,
  RemoteFile,
  SdkStatus,
  SystemImage,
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

// ---- Internal SDK / first-run setup ----

export const getSdkStatus = () => invoke<SdkStatus>("get_sdk_status");

export const acceptLicenses = () => invoke<void>("accept_licenses");

export const runInternalSetup = () => invoke<SdkStatus>("run_internal_setup");

export const downloadSystemImage = (pkg: string) =>
  invoke<void>("download_system_image", { package: pkg });

// ---- Instances / devices ----

export const listInstances = () => invoke<Instance[]>("list_instances");
export const refreshInstances = () => invoke<Instance[]>("refresh_instances");
export const listSystemImages = () =>
  invoke<SystemImage[]>("list_system_images");

export interface CreateDeviceRequest {
  name: string;
  system_image: string;
  resolution_width: number;
  resolution_height: number;
  dpi: number;
  ram_mb: number;
  cpu_cores: number;
}

export const createDevice = (req: CreateDeviceRequest) =>
  invoke<Instance>("create_device", { req });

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
export const getAvdConfig = (id: string) =>
  invoke<Record<string, string>>("get_avd_config", { id });

export interface HostResources {
  total_ram_mb: number;
  cpu_cores: number;
  running_instances: number;
  reserved_ram_mb: number;
}

export const getHostResources = () =>
  invoke<HostResources>("get_host_resources");

// ---- Settings ----

export const getSettings = () => invoke<Record<string, string>>("get_settings");
export const updateSetting = (key: string, value: string) =>
  invoke<void>("update_setting", { key, value });

// ---- ADB ----

export const adb = {
  installApk: (instanceId: string, apkPath: string) =>
    invoke<void>("adb_install_apk", { instanceId, apkPath }),
  uninstall: (instanceId: string, pkg: string) =>
    invoke<void>("adb_uninstall_package", { instanceId, package: pkg }),
  listApps: (instanceId: string, includeSystem = false) =>
    invoke<InstalledApp[]>("adb_list_apps", { instanceId, includeSystem }),
  appVersion: (instanceId: string, pkg: string) =>
    invoke<string | null>("adb_app_version", { instanceId, package: pkg }),
  launch: (instanceId: string, pkg: string) =>
    invoke<void>("adb_launch_package", { instanceId, package: pkg }),
  openPlayStore: (instanceId: string) =>
    invoke<void>("adb_open_play_store", { instanceId }),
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
