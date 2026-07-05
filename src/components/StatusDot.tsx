import type { InstanceStatus } from "../types";

const COLORS: Record<InstanceStatus, string> = {
  running: "bg-emerald-500",
  booting: "bg-amber-400 animate-pulse",
  stopped: "bg-gray-400 dark:bg-gray-600",
  error: "bg-red-500",
  parked: "bg-sky-400 dark:bg-sky-600",
};

export default function StatusDot({ status }: { status: InstanceStatus }) {
  return (
    <span
      className={`inline-block size-2 shrink-0 rounded-full ${COLORS[status]}`}
      title={status}
    />
  );
}
