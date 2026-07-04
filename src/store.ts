import { create } from "zustand";
import type { Instance, LogEntry, Page, SdkStatus } from "./types";

interface AppState {
  page: Page;
  setPage: (page: Page) => void;

  sdkStatus: SdkStatus | null;
  setSdkStatus: (status: SdkStatus | null) => void;

  instances: Instance[];
  setInstances: (instances: Instance[]) => void;

  selectedInstanceId: string | null;
  selectInstance: (id: string | null) => void;

  logs: LogEntry[];
  pushLog: (entry: LogEntry) => void;
  clearLogs: () => void;

  logDrawerOpen: boolean;
  toggleLogDrawer: () => void;

  settings: Record<string, string>;
  setSettings: (settings: Record<string, string>) => void;
}

const MAX_UI_LOGS = 500;

export const useApp = create<AppState>((set) => ({
  page: "dashboard",
  setPage: (page) => set({ page }),

  sdkStatus: null,
  setSdkStatus: (sdkStatus) => set({ sdkStatus }),

  instances: [],
  setInstances: (instances) => set({ instances }),

  selectedInstanceId: null,
  selectInstance: (selectedInstanceId) => set({ selectedInstanceId }),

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
