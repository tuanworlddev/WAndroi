// Shared types mirroring the Rust structs exposed via Tauri commands.

export type InstanceStatus = "stopped" | "booting" | "running" | "error";

export type EngineType = "qemu" | "microvm";

export interface Instance {
  id: string;
  name: string;
  avd_name: string;
  /** "qemu" = standard emulator (Google Play); "microvm" = lightweight Waydroid Android in a VZ Linux VM (no Google Play). */
  engine_type: EngineType;
  android_version: string | null;
  api_level: number | null;
  system_image: string | null;
  resolution_width: number;
  resolution_height: number;
  dpi: number;
  ram_mb: number;
  cpu_cores: number;
  adb_serial: string | null;
  emulator_pid: number | null;
  status: InstanceStatus;
  created_at: string;
  updated_at: string;
}

export interface Component {
  name: string;
  installed: boolean;
  version: string | null;
  path: string;
}

export interface SyncGroup {
  id: string;
  master_id: string;
  slave_ids: string[];
  active: boolean;
  delay_range: [number, number] | null;
}

export interface ProxyConfig {
  host: string;
  port: number;
  username?: string | null;
  password?: string | null;
}

/** Status of the internal (bundled) SDK — no external SDK is ever used. */
export interface SdkStatus {
  sdk_root: string;
  data_dir: string;
  ready: boolean; // tools + at least one system image
  tools_ready: boolean; // emulator + adb present
  emulator: Component;
  platform_tools: Component;
  installed_images: string[];
  bundle_available: boolean;
  bundle_has_image: boolean;
  hypervisor_ok: boolean;
  licenses_accepted: boolean;
}

export interface SystemImage {
  package: string; // e.g. "system-images;android-34;google_apis_playstore;arm64-v8a"
  api_level: number;
  api_target: string; // e.g. "android-34"
  tag: string; // e.g. "google_apis_playstore"
  installed: boolean;
  display_name: string;
  url: string;
  size_mb: number;
  checksum: string;
}

export interface SetupProgress {
  component: string; // "emulator" | "platform-tools" | "system-image" | "all"
  phase: string; // "copying" | "downloading" | "unzipping" | "done" | "error"
  percent: number;
}

export interface InstalledApp {
  package: string;
  version_name: string | null;
  system: boolean;
}

export interface RemoteFile {
  name: string;
  path: string;
  is_dir: boolean;
  size: number;
  modified: string;
}

export interface LogEntry {
  ts: string;
  level: "debug" | "info" | "warn" | "error";
  target: string;
  message: string;
}

export interface OperationRecord {
  id: number;
  ts: string;
  command: string;
  status: "ok" | "error";
  detail: string | null;
}

export type Page =
  | "dashboard"
  | "instances"
  | "display"
  | "apps"
  | "files"
  | "gamepad"
  | "sync"
  | "density"
  | "settings"
  | "logs";

export interface KeyMapping {
  id: string;
  key: string; // e.g. "w", "space"
  kind: "tap" | "swipe" | "hold";
  x: number;
  y: number;
  x2: number | null;
  y2: number | null;
  duration_ms: number | null;
}

export interface KeymapProfile {
  id: string;
  name: string;
  package: string;
  mappings: KeyMapping[];
}
