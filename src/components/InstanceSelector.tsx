import { useApp } from "../store";

/** Dropdown over running instances; auto-selects the first running one. */
export default function InstanceSelector({
  value,
  onChange,
}: {
  value: string | null;
  onChange: (id: string | null) => void;
}) {
  const instances = useApp((s) => s.instances);
  const running = instances.filter((i) => i.status === "running");

  if (running.length > 0 && (!value || !running.some((i) => i.id === value))) {
    onChange(running[0].id);
  }
  if (running.length === 0 && value) {
    onChange(null);
  }

  return (
    <select
      className="rounded-lg border border-gray-200 bg-white px-3 py-1.5 text-sm dark:border-gray-700 dark:bg-gray-800"
      value={value ?? ""}
      onChange={(e) => onChange(e.target.value || null)}
      disabled={running.length === 0}
    >
      {running.length === 0 && <option value="">No running device</option>}
      {running.map((i) => (
        <option key={i.id} value={i.id}>
          {i.name} ({i.adb_serial})
        </option>
      ))}
    </select>
  );
}
