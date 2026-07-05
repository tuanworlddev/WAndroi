import { create } from "zustand";
import type { Instance, LogEntry, Page, SdkStatus } from "./types";

export interface Toast {
  id: number;
  kind: "success" | "error" | "info";
  message: string;
  leaving?: boolean;
}

interface AppState {
  toasts: Toast[];
  pushToast: (kind: Toast["kind"], message: string) => void;
  dismissToast: (id: number) => void;

  page: Page;
  setPage: (page: Page) => void;

  sdkStatus: SdkStatus | null;
  setSdkStatus: (status: SdkStatus | null) => void;

  /** First-run auto-setup in progress → blocking "preparing" screen. */
  setupActive: boolean;
  setSetupActive: (active: boolean) => void;

  instances: Instance[];
  setInstances: (instances: Instance[]) => void;

  selectedInstanceId: string | null;
  selectInstance: (id: string | null) => void;

  /** Sidebar collapsed to an icon-only rail (persisted). */
  sidebarCollapsed: boolean;
  toggleSidebar: () => void;

  /** The "main" device the user primarily controls (persisted); pages that
   *  target one instance default to it and the Display grid highlights it. */
  mainInstanceId: string | null;
  setMainInstance: (id: string | null) => void;

  logs: LogEntry[];
  pushLog: (entry: LogEntry) => void;
  clearLogs: () => void;

  logDrawerOpen: boolean;
  toggleLogDrawer: () => void;

  settings: Record<string, string>;
  setSettings: (settings: Record<string, string>) => void;
}

const MAX_UI_LOGS = 500;
const TOAST_LIFETIME_MS = 4000;
const TOAST_LEAVE_MS = 200;
let nextToastId = 1;

export const useApp = create<AppState>((set) => ({
  toasts: [],
  pushToast: (kind, message) => {
    const id = nextToastId++;
    set((s) => ({ toasts: [...s.toasts.slice(-4), { id, kind, message }] }));
    // Errors linger longer so they can be read and acted on.
    const life = kind === "error" ? TOAST_LIFETIME_MS * 2 : TOAST_LIFETIME_MS;
    setTimeout(() => useApp.getState().dismissToast(id), life);
  },
  dismissToast: (id) => {
    // Two-phase removal so the leave animation can play.
    set((s) => ({
      toasts: s.toasts.map((t) => (t.id === id ? { ...t, leaving: true } : t)),
    }));
    setTimeout(
      () => set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })),
      TOAST_LEAVE_MS,
    );
  },

  page: "dashboard",
  setPage: (page) => set({ page }),

  sdkStatus: null,
  setSdkStatus: (sdkStatus) => set({ sdkStatus }),

  setupActive: false,
  setSetupActive: (setupActive) => set({ setupActive }),

  instances: [],
  setInstances: (instances) => set({ instances }),

  selectedInstanceId: localStorage.getItem("ui.mainInstanceId"),
  selectInstance: (selectedInstanceId) => set({ selectedInstanceId }),

  sidebarCollapsed: localStorage.getItem("ui.sidebarCollapsed") === "true",
  toggleSidebar: () =>
    set((s) => {
      localStorage.setItem("ui.sidebarCollapsed", String(!s.sidebarCollapsed));
      return { sidebarCollapsed: !s.sidebarCollapsed };
    }),

  mainInstanceId: localStorage.getItem("ui.mainInstanceId"),
  setMainInstance: (mainInstanceId) => {
    if (mainInstanceId)
      localStorage.setItem("ui.mainInstanceId", mainInstanceId);
    else localStorage.removeItem("ui.mainInstanceId");
    // The main device is also the app-wide selection (Apps/Files/GamePad…).
    set({ mainInstanceId, selectedInstanceId: mainInstanceId });
  },

  logs: [],
  pushLog: (entry) =>
    set((s) => ({ logs: [...s.logs.slice(-(MAX_UI_LOGS - 1)), entry] })),
  clearLogs: () => set({ logs: [] }),

  logDrawerOpen: false,
  toggleLogDrawer: () => set((s) => ({ logDrawerOpen: !s.logDrawerOpen })),

  settings: {},
  setSettings: (settings) => set({ settings }),
}));

export const runningCount = (instances: Instance[]) =>
  instances.filter((i) => i.status === "running").length;
