import { useEffect, useState } from "react";
import { invoke } from "@tauri-apps/api/core";
import { save } from "@tauri-apps/plugin-dialog";
import type { OperationRecord } from "../types";
import { getOperationHistory, errorMessage, notify } from "../api";
import { ScrollText, TerminalSquare } from "lucide-react";
import { Card, Button, EmptyState, Spinner } from "../components/ui";

interface ParsedLog {
  ts: string;
  level: string;
  target: string;
  message: string;
}

function parseLine(line: string): ParsedLog | null {
  try {
    const obj = JSON.parse(line);
    return {
      ts: obj.ts ?? "",
      level: obj.level ?? "info",
      target: obj.target ?? "",
      message: obj.message ?? "",
    };
  } catch {
    return line.trim()
      ? { ts: "", level: "info", target: "", message: line }
      : null;
  }
}

const LEVEL_COLOR: Record<string, string> = {
  error: "text-red-500",
  warn: "text-amber-500",
  info: "text-gray-600 dark:text-gray-300",
  debug: "text-gray-400",
};

export default function Logs() {
  const [lines, setLines] = useState<ParsedLog[]>([]);
  const [search, setSearch] = useState("");
  const [level, setLevel] = useState<string>("all");
  const [loading, setLoading] = useState(false);
  const [history, setHistory] = useState<OperationRecord[]>([]);

  const refresh = () => {
    setLoading(true);
    invoke<string[]>("read_log_tail", {
      maxLines: 500,
      filter: search || null,
    })
      .then((raw) =>
        setLines(raw.map(parseLine).filter((l): l is ParsedLog => l !== null)),
      )
      .catch((e) => notify("error", errorMessage(e)))
      .finally(() => setLoading(false));
    getOperationHistory().then(setHistory).catch(console.error);
  };

  useEffect(() => {
    refresh();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const exportLogs = async () => {
    const dest = await save({
      defaultPath: `wandroid-logs-${new Date().toISOString().slice(0, 10)}.zip`,
      title: "Export logs",
    });
    if (!dest) return;
    try {
      const path = await invoke<string>("export_logs", { destination: dest });
      notify("success", `Logs exported to ${path}`);
      await invoke("reveal_in_finder", { path });
    } catch (e) {
      notify("error", errorMessage(e));
    }
  };

  const visible = lines.filter((l) => level === "all" || l.level === level);

  return (
    <div className="mx-auto max-w-6xl space-y-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">Logs</h1>
        <div className="flex items-center gap-2">
          <input
            className="w-56 rounded-lg border border-gray-200 bg-white px-3 py-1.5 text-sm dark:border-gray-700 dark:bg-gray-800"
            placeholder="Search logs…"
            value={search}
            onChange={(e) => setSearch(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && refresh()}
          />
          <select
            className="rounded-lg border border-gray-200 bg-white px-2 py-1.5 text-sm dark:border-gray-700 dark:bg-gray-800"
            value={level}
            onChange={(e) => setLevel(e.target.value)}
          >
            <option value="all">All levels</option>
            <option value="error">Errors</option>
            <option value="warn">Warnings</option>
            <option value="info">Info</option>
            <option value="debug">Debug</option>
          </select>
          <Button onClick={refresh} disabled={loading}>
            {loading ? <Spinner /> : "Refresh"}
          </Button>
          <Button onClick={exportLogs}>Export logs…</Button>
        </div>
      </div>

      <div className="grid grid-cols-[1fr_300px] gap-4">
        <Card title={`Application log (${visible.length})`}>
          {visible.length === 0 ? (
            <EmptyState icon={<ScrollText />} title="No matching log entries" />
          ) : (
            <div className="max-h-[60vh] overflow-y-auto font-mono text-[11px] leading-5">
              {visible.map((l, i) => (
                <div key={i} className="flex gap-2">
                  <span className="shrink-0 text-gray-400">
                    {l.ts.slice(11, 19)}
                  </span>
                  <span
                    className={`w-11 shrink-0 ${LEVEL_COLOR[l.level] ?? ""}`}
                  >
                    {l.level.toUpperCase()}
                  </span>
                  <span className="w-16 shrink-0 truncate text-gray-400">
                    {l.target}
                  </span>
                  <span className="break-all whitespace-pre-wrap">
                    {l.message}
                  </span>
                </div>
              ))}
            </div>
          )}
        </Card>

        <Card title="Recent operations">
          {history.length === 0 ? (
            <EmptyState icon={<TerminalSquare />} title="No operations yet" />
          ) : (
            <ul className="max-h-[60vh] space-y-1.5 overflow-y-auto">
              {[...history].reverse().map((op) => (
                <li key={op.id} className="text-xs">
                  <div className="flex items-center gap-1.5">
                    <span
                      className={`size-1.5 shrink-0 rounded-full ${
                        op.status === "ok" ? "bg-emerald-500" : "bg-red-500"
                      }`}
                    />
                    <span className="shrink-0 text-gray-400">
                      {op.ts.slice(11, 19)}
                    </span>
                    <span className="truncate font-mono" title={op.command}>
                      {op.command}
                    </span>
                  </div>
                  {op.detail && (
                    <details className="mt-0.5 ml-3">
                      <summary className="cursor-pointer text-gray-400">
                        details
                      </summary>
                      <pre className="mt-1 max-h-24 overflow-auto rounded bg-gray-50 p-1.5 text-[10px] whitespace-pre-wrap dark:bg-gray-800">
                        {op.detail}
                      </pre>
                    </details>
                  )}
                </li>
              ))}
            </ul>
          )}
        </Card>
      </div>
    </div>
  );
}
