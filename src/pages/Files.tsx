import { useCallback, useEffect, useState } from "react";
import { open, save } from "@tauri-apps/plugin-dialog";
import type { RemoteFile } from "../types";
import { adb, errorMessage, notify } from "../api";
import {
  Download,
  File,
  Folder,
  FolderOpen,
  FolderPlus,
  Pencil,
  RefreshCw,
  Trash2,
  Upload,
  X,
} from "lucide-react";
import { Card, Button, EmptyState, Spinner } from "../components/ui";
import InstanceSelector from "../components/InstanceSelector";

const QUICK_FOLDERS = [
  { label: "Download", path: "/sdcard/Download" },
  { label: "Pictures", path: "/sdcard/Pictures" },
  { label: "DCIM", path: "/sdcard/DCIM" },
  { label: "Documents", path: "/sdcard/Documents" },
];

function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 ** 3) return `${(bytes / 1024 ** 2).toFixed(1)} MB`;
  return `${(bytes / 1024 ** 3).toFixed(2)} GB`;
}

export default function Files() {
  const [instanceId, setInstanceId] = useState<string | null>(null);
  const [path, setPath] = useState("/sdcard/Download");
  const [files, setFiles] = useState<RemoteFile[] | null>(null);
  const [loading, setLoading] = useState(false);
  const [busy, setBusy] = useState(false);
  const [renaming, setRenaming] = useState<{ from: string; to: string } | null>(
    null,
  );

  const refresh = useCallback(async () => {
    if (!instanceId) {
      setFiles(null);
      return;
    }
    setLoading(true);
    try {
      const list = await adb.listDir(instanceId, path);
      list.sort((a, b) =>
        a.is_dir === b.is_dir
          ? a.name.localeCompare(b.name)
          : a.is_dir
            ? -1
            : 1,
      );
      setFiles(list);
    } catch (e) {
      notify("error", errorMessage(e));
      setFiles([]);
    } finally {
      setLoading(false);
    }
  }, [instanceId, path]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  const act = async (fn: () => Promise<unknown>, okMsg?: string) => {
    setBusy(true);
    try {
      await fn();
      if (okMsg) notify("success", okMsg);
      await refresh();
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const upload = async () => {
    if (!instanceId) return;
    const picked = await open({ multiple: true, title: "Upload to device" });
    if (!picked) return;
    const paths = Array.isArray(picked) ? picked : [picked];
    await act(async () => {
      for (const host of paths) {
        const name = host.split("/").pop() ?? "file";
        notify("success", `Uploading ${name}…`);
        await adb.pushFile(instanceId, host, `${path}/${name}`);
      }
    }, `Uploaded ${paths.length} file(s) to ${path}`);
  };

  const download = async (file: RemoteFile) => {
    if (!instanceId) return;
    const target = await save({
      defaultPath: file.name,
      title: "Download to Mac",
    });
    if (!target) return;
    await act(
      () => adb.pullFile(instanceId, file.path, target),
      `Downloaded ${file.name} → ${target}`,
    );
  };

  const crumbs = path.split("/").filter(Boolean);

  return (
    <div className="mx-auto max-w-5xl space-y-4">
      <div className="flex items-center justify-between">
        <h1 className="text-lg font-semibold">Files</h1>
        <InstanceSelector value={instanceId} onChange={setInstanceId} />
      </div>

      {!instanceId ? (
        <Card>
          <EmptyState
            icon={<FolderOpen />}
            title="No running device"
            hint="Start a device on the Instances page to browse its files."
          />
        </Card>
      ) : (
        <Card
          title="Device storage"
          actions={
            <>
              <Button onClick={upload} disabled={busy}>
                <span className="flex items-center gap-1.5">
                  <Upload className="size-3.5" /> Upload
                </span>
              </Button>
              <Button
                onClick={() =>
                  act(async () => {
                    const name = window.prompt("New folder name")?.trim();
                    if (!name) return;
                    if (/[/\\:*?"<>|]/.test(name)) {
                      notify(
                        "error",
                        'Folder names cannot contain / \\ : * ? " < > |',
                      );
                      return;
                    }
                    await adb.mkdir(instanceId, `${path}/${name}`);
                  })
                }
                disabled={busy}
              >
                <span className="flex items-center gap-1.5">
                  <FolderPlus className="size-3.5" /> Folder
                </span>
              </Button>
              <Button onClick={refresh} disabled={loading}>
                {loading ? <Spinner /> : <RefreshCw className="size-3.5" />}
              </Button>
            </>
          }
        >
          <div className="mb-3 flex items-center gap-1 text-xs">
            {QUICK_FOLDERS.map((f) => (
              <button
                key={f.path}
                onClick={() => setPath(f.path)}
                className={`rounded-full px-2.5 py-1 ${
                  path === f.path
                    ? "bg-emerald-100 text-emerald-700 dark:bg-emerald-900 dark:text-emerald-300"
                    : "text-gray-500 hover:bg-gray-100 dark:hover:bg-gray-800"
                }`}
              >
                {f.label}
              </button>
            ))}
          </div>

          <div className="mb-2 flex items-center gap-1 text-xs text-gray-500">
            <button
              className="hover:text-emerald-600"
              onClick={() => setPath("/sdcard")}
            >
              /
            </button>
            {crumbs.map((c, i) => (
              <span key={i} className="flex items-center gap-1">
                <span className="text-gray-300">/</span>
                <button
                  className="hover:text-emerald-600"
                  onClick={() =>
                    setPath("/" + crumbs.slice(0, i + 1).join("/"))
                  }
                >
                  {c}
                </button>
              </span>
            ))}
          </div>

          {files === null || loading ? (
            <div className="flex items-center gap-2 py-6 text-sm text-gray-500">
              <Spinner /> Loading…
            </div>
          ) : files.length === 0 ? (
            <EmptyState icon={<FolderOpen />} title="Empty folder" />
          ) : (
            <ul className="divide-y divide-gray-100 dark:divide-gray-800">
              {files.map((file) => (
                <li key={file.path} className="flex items-center gap-3 py-1.5">
                  <span className="w-5 opacity-60">
                    {file.is_dir ? (
                      <Folder className="size-4" />
                    ) : (
                      <File className="size-4" />
                    )}
                  </span>
                  {renaming?.from === file.path ? (
                    <span className="flex flex-1 items-center gap-1.5">
                      <input
                        className="flex-1 rounded border border-gray-200 bg-white px-2 py-1 text-sm dark:border-gray-700 dark:bg-gray-900"
                        value={renaming.to}
                        onChange={(e) =>
                          setRenaming({ ...renaming, to: e.target.value })
                        }
                        autoFocus
                      />
                      <Button
                        variant="primary"
                        onClick={() =>
                          act(async () => {
                            await adb.renamePath(
                              instanceId,
                              renaming.from,
                              `${path}/${renaming.to.trim()}`,
                            );
                            setRenaming(null);
                          }, "Renamed")
                        }
                        disabled={
                          busy ||
                          !renaming.to.trim() ||
                          /[/\\:*?"<>|]/.test(renaming.to)
                        }
                        title={
                          /[/\\:*?"<>|]/.test(renaming.to)
                            ? "Name contains invalid characters"
                            : undefined
                        }
                      >
                        OK
                      </Button>
                      <Button onClick={() => setRenaming(null)}>
                        <X className="size-3.5" />
                      </Button>
                    </span>
                  ) : (
                    <>
                      <button
                        className={`min-w-0 flex-1 truncate text-left text-sm ${
                          file.is_dir
                            ? "font-medium hover:text-emerald-600"
                            : ""
                        }`}
                        onClick={() => file.is_dir && setPath(file.path)}
                        disabled={!file.is_dir}
                      >
                        {file.name}
                      </button>
                      <span className="w-20 text-right text-xs text-gray-400">
                        {file.is_dir ? "—" : formatSize(file.size)}
                      </span>
                      <span className="w-32 text-right text-xs text-gray-400">
                        {file.modified}
                      </span>
                      <div className="flex gap-1">
                        {!file.is_dir && (
                          <Button
                            variant="ghost"
                            onClick={() => download(file)}
                            disabled={busy}
                            title="Download to Mac"
                          >
                            <Download className="size-3.5" />
                          </Button>
                        )}
                        <Button
                          variant="ghost"
                          onClick={() =>
                            setRenaming({ from: file.path, to: file.name })
                          }
                          disabled={busy}
                          title="Rename"
                        >
                          <Pencil className="size-3.5" />
                        </Button>
                        <Button
                          variant="ghost"
                          onClick={() => {
                            if (window.confirm(`Delete ${file.name}?`))
                              act(
                                () =>
                                  adb.deletePath(
                                    instanceId,
                                    file.path,
                                    file.is_dir,
                                  ),
                                `Deleted ${file.name}`,
                              );
                          }}
                          disabled={busy}
                          title="Delete"
                        >
                          <Trash2 className="size-3.5" />
                        </Button>
                      </div>
                    </>
                  )}
                </li>
              ))}
            </ul>
          )}
        </Card>
      )}
    </div>
  );
}
