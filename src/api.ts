import { invoke } from "@tauri-apps/api/core";
import type { SdkStatus } from "./types";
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

// ---- SDK ----

export const getSdkStatus = () => invoke<SdkStatus>("get_android_sdk_status");

export const refreshSdkStatus = () =>
  invoke<SdkStatus>("refresh_android_sdk_status");

export const setSdkPath = (path: string | null) =>
  invoke<SdkStatus>("set_android_sdk_path", { path });
