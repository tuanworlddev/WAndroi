import { useEffect, useState } from "react";
import { Globe } from "lucide-react";
import {
  getInstanceProxy,
  setInstanceProxy,
  errorMessage,
  notify,
} from "../api";
import { Button } from "./ui";

/**
 * Per-instance HTTP proxy editor (lives in the instance's Advanced panel).
 * Sets Android's global http_proxy via adb so this instance can use a
 * different egress. Android has no built-in proxy auth — we warn if creds are
 * entered. The password is stored unencrypted in the local DB (see warning).
 */
export default function ProxyEditor({ instanceId }: { instanceId: string }) {
  const [host, setHost] = useState("");
  const [port, setPort] = useState("");
  const [username, setUsername] = useState("");
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState(false);
  const [loaded, setLoaded] = useState(false);

  useEffect(() => {
    getInstanceProxy(instanceId)
      .then((p) => {
        if (p) {
          setHost(p.host);
          setPort(String(p.port));
          setUsername(p.username ?? "");
          setPassword(p.password ?? "");
        }
      })
      .catch(() => {})
      .finally(() => setLoaded(true));
  }, [instanceId]);

  const apply = async () => {
    const portNum = Number(port);
    if (!host.trim() || !portNum) {
      notify("error", "Enter a proxy host and port");
      return;
    }
    setBusy(true);
    try {
      await setInstanceProxy(instanceId, {
        host: host.trim(),
        port: portNum,
        username: username.trim() || null,
        password: password || null,
      });
      notify("success", "Proxy applied");
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const clear = async () => {
    setBusy(true);
    try {
      await setInstanceProxy(instanceId, null);
      setHost("");
      setPort("");
      setUsername("");
      setPassword("");
      notify("success", "Proxy cleared");
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  if (!loaded) return null;

  return (
    <div className="space-y-1.5 border-t border-gray-200 pt-2 dark:border-gray-700">
      <div className="flex items-center gap-1.5 text-gray-500">
        <Globe className="size-3.5" /> HTTP proxy
      </div>
      <div className="flex flex-wrap items-center gap-1.5">
        <input
          className="w-36 rounded border border-gray-200 bg-white px-2 py-1 dark:border-gray-700 dark:bg-gray-900"
          value={host}
          onChange={(e) => setHost(e.target.value)}
          placeholder="host"
        />
        <input
          type="number"
          className="w-20 rounded border border-gray-200 bg-white px-2 py-1 dark:border-gray-700 dark:bg-gray-900"
          value={port}
          onChange={(e) => setPort(e.target.value)}
          placeholder="port"
        />
        <input
          className="w-28 rounded border border-gray-200 bg-white px-2 py-1 dark:border-gray-700 dark:bg-gray-900"
          value={username}
          onChange={(e) => setUsername(e.target.value)}
          placeholder="user (opt)"
        />
        <input
          type="password"
          className="w-28 rounded border border-gray-200 bg-white px-2 py-1 dark:border-gray-700 dark:bg-gray-900"
          value={password}
          onChange={(e) => setPassword(e.target.value)}
          placeholder="pass (opt)"
        />
        <Button variant="primary" onClick={apply} disabled={busy}>
          Apply
        </Button>
        <Button onClick={clear} disabled={busy}>
          Clear
        </Button>
      </div>
      {username.trim() && (
        <p className="text-amber-600 dark:text-amber-400">
          Android doesn't support authenticated proxies directly — this may not
          work without an in-guest proxy app. The password is stored unencrypted
          locally.
        </p>
      )}
    </div>
  );
}
