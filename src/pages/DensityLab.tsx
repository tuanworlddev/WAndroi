import { useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Boxes, Play, Square, Cpu, Zap, Smartphone } from "lucide-react";
import {
  microvmAvailable,
  microvmList,
  microvmStart,
  microvmStop,
  microvmHostFreeMb,
  microvmAndroidAvailable,
  microvmStartAndroid,
  errorMessage,
  notify,
  type VmStatus,
  type AndroidVm,
} from "../api";
import { Card, Button, EmptyState, Spinner } from "../components/ui";

/**
 * v2.0 density engine (experimental). Each Linux microVM boots in ~2 s and
 * costs ~180–260 MB host RAM (vs ~2.6 GB for a full Android emulator), so
 * many run at once. Android-in-VM (Waydroid) is the next layer — see the
 * note below and docs/research/containerized-android-microvm.md.
 */
export default function DensityLab() {
  const [available, setAvailable] = useState<boolean | null>(null);
  const [vms, setVms] = useState<VmStatus[]>([]);
  const [freeMb, setFreeMb] = useState<number | null>(null);
  const [ram, setRam] = useState(1024);
  const [busy, setBusy] = useState(false);
  const [androidAvailable, setAndroidAvailable] = useState(false);
  const [androidBusy, setAndroidBusy] = useState(false);
  const [androidVm, setAndroidVm] = useState<AndroidVm | null>(null);

  const refresh = () => {
    microvmList()
      .then(setVms)
      .catch(() => {});
    microvmHostFreeMb()
      .then(setFreeMb)
      .catch(() => {});
  };

  useEffect(() => {
    microvmAvailable()
      .then(setAvailable)
      .catch(() => setAvailable(false));
    microvmAndroidAvailable()
      .then(setAndroidAvailable)
      .catch(() => setAndroidAvailable(false));
    refresh();
    const unlisten = listen("microvm-changed", refresh);
    const t = setInterval(refresh, 3000);
    return () => {
      unlisten.then((f) => f());
      clearInterval(t);
    };
  }, []);

  const running = vms.filter((v) => v.running);
  // Rough capacity estimate: ~0.25 GB per VM.
  const canFitMore =
    freeMb != null ? Math.max(0, Math.floor((freeMb - 500) / 256)) : null;

  const startOne = async () => {
    setBusy(true);
    try {
      const id = `vm-${Date.now().toString(36)}`;
      const st = await microvmStart(id, ram);
      notify(
        "success",
        `microVM booted${st.guest_ip ? ` at ${st.guest_ip}` : ""}`,
      );
      refresh();
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setBusy(false);
    }
  };

  const startAndroid = async () => {
    setAndroidBusy(true);
    try {
      const vm = await microvmStartAndroid("android-1");
      setAndroidVm(vm);
      if (vm.android_ready && vm.adb_endpoint) {
        notify("success", `Android booted — adb attached at ${vm.adb_endpoint}`);
      } else {
        notify(
          "info",
          "Android VM started; adb not yet reachable (rootfs may need provisioning)",
        );
      }
      refresh();
    } catch (e) {
      notify("error", errorMessage(e));
    } finally {
      setAndroidBusy(false);
    }
  };

  if (available === false) {
    return (
      <div className="mx-auto max-w-4xl space-y-4">
        <h1 className="text-lg font-semibold">Density Lab</h1>
        <Card>
          <EmptyState
            icon={<Boxes />}
            title="microVM engine not available in this build"
            hint="The VZ helper and guest assets aren't bundled, or hardware virtualization is unavailable. Build them with src-tauri/resources/vz/build-guest.sh."
          />
        </Card>
      </div>
    );
  }

  return (
    <div className="mx-auto max-w-4xl space-y-4">
      <div className="flex items-center justify-between">
        <div className="flex items-center gap-3">
          <h1 className="text-lg font-semibold">Density Lab</h1>
          <span className="rounded-full bg-amber-100 px-2 py-0.5 text-xs text-amber-700 dark:bg-amber-950 dark:text-amber-300">
            v2.0 experimental
          </span>
        </div>
        {freeMb != null && (
          <span className="text-xs text-gray-400">
            {(freeMb / 1024).toFixed(1)} GB free
            {canFitMore != null ? ` · room for ~${canFitMore} more` : ""}
          </span>
        )}
      </div>

      <Card>
        <div className="flex items-start gap-3 text-sm">
          <Zap className="mt-0.5 size-4 shrink-0 text-emerald-500" />
          <div className="text-gray-600 dark:text-gray-300">
            Each Linux microVM boots in ~2 seconds and uses ~180–260 MB of host
            RAM — about{" "}
            <span className="font-medium text-emerald-600">17× lighter</span>{" "}
            than a full Android emulator (~2.6 GB). This is the engine behind
            running 20–40 instances. Android inside these VMs (via Waydroid) is
            the next layer; the Linux + networking foundation runs today.
          </div>
        </div>
      </Card>

      <Card
        title="microVMs"
        actions={
          <div className="flex items-center gap-2">
            <label className="flex items-center gap-1 text-xs text-gray-500">
              <Cpu className="size-3.5" />
              <select
                className="rounded border border-gray-200 bg-white px-2 py-1 dark:border-gray-700 dark:bg-gray-800"
                value={ram}
                onChange={(e) => setRam(Number(e.target.value))}
              >
                {[512, 1024, 2048].map((m) => (
                  <option key={m} value={m}>
                    {m >= 1024 ? `${m / 1024} GB` : `${m} MB`}
                  </option>
                ))}
              </select>
            </label>
            <Button variant="primary" onClick={startOne} disabled={busy}>
              {busy ? (
                <Spinner />
              ) : (
                <span className="flex items-center gap-1.5">
                  <Play className="size-3.5" /> Launch microVM
                </span>
              )}
            </Button>
          </div>
        }
      >
        {running.length === 0 ? (
          <EmptyState
            icon={<Boxes />}
            title="No microVMs running"
            hint="Launch one (or several) to see the density difference — watch host RAM barely move."
          />
        ) : (
          <ul className="divide-y divide-gray-100 dark:divide-gray-800">
            {running.map((vm) => (
              <li key={vm.id} className="flex items-center gap-3 py-2">
                <span
                  className={`size-2 rounded-full ${vm.booted ? "bg-emerald-500" : "animate-pulse bg-amber-400"}`}
                />
                <div className="min-w-0 flex-1">
                  <div className="font-mono text-xs">{vm.id}</div>
                  <div className="text-xs text-gray-400">
                    {vm.booted ? "booted" : "booting…"}
                    {vm.guest_ip ? ` · ${vm.guest_ip}` : ""}
                    {vm.pid ? ` · pid ${vm.pid}` : ""}
                  </div>
                </div>
                <Button
                  onClick={() =>
                    microvmStop(vm.id).catch((e) =>
                      notify("error", errorMessage(e)),
                    )
                  }
                >
                  <Square className="size-3.5" />
                </Button>
              </li>
            ))}
          </ul>
        )}
      </Card>

      <Card>
        <div className="flex items-center justify-between gap-3">
          <div className="flex items-center gap-2">
            <Smartphone className="h-4 w-4 text-emerald-600" />
            <div>
              <div className="text-sm font-medium">Real Android in a microVM</div>
              <div className="text-xs text-gray-500">
                Boots Android 13 (Waydroid) on the bundled binder kernel and
                attaches adb-over-TCP — the VM's Android then appears as an
                ordinary device across the app.
              </div>
            </div>
          </div>
          <Button
            onClick={startAndroid}
            disabled={!androidAvailable || androidBusy}
            title={
              androidAvailable
                ? "Boot real Android 13 in a microVM"
                : "Requires the binder kernel (build-kernel-android.sh)"
            }
          >
            {androidBusy ? <Spinner /> : <Smartphone className="h-4 w-4" />}
            {androidBusy ? "Booting Android…" : "Launch Android"}
          </Button>
        </div>
        {androidVm?.adb_endpoint && (
          <div className="mt-3 rounded-md bg-emerald-50 px-3 py-2 text-xs text-emerald-800 dark:bg-emerald-950 dark:text-emerald-300">
            {androidVm.android_ready ? "✓ adb attached" : "started"} at{" "}
            <code>{androidVm.adb_endpoint}</code>
            {androidVm.android_ready &&
              " — open the device to use apps, files and the embedded display."}
          </div>
        )}
        {!androidAvailable && (
          <p className="mt-3 text-xs text-gray-400">
            The binder-enabled kernel isn't bundled in this build. Build it with{" "}
            <code>resources/vz/build-kernel-android.sh</code> and provision a
            rootfs (Debian + Waydroid + Android image) — see
            docs/research/containerized-android-microvm.md.
          </p>
        )}
      </Card>
    </div>
  );
}
