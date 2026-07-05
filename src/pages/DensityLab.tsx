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
  getDensityStatus,
  getFarmStatus,
  setFarmToggle,
  errorMessage,
  notify,
  type VmStatus,
  type DensityStatus,
  type FarmStatus,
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
  const [density, setDensity] = useState<DensityStatus | null>(null);
  const [farm, setFarm] = useState<FarmStatus | null>(null);
  const [ram, setRam] = useState(768);
  const [busy, setBusy] = useState(false);
  const [androidAvailable, setAndroidAvailable] = useState(false);

  const refresh = () => {
    microvmList()
      .then(setVms)
      .catch(() => {});
    microvmHostFreeMb()
      .then(setFreeMb)
      .catch(() => {});
    getDensityStatus()
      .then(setDensity)
      .catch(() => {});
    getFarmStatus()
      .then(setFarm)
      .catch(() => {});
  };

  const toggleFarm = async (on: boolean) => {
    try {
      await setFarmToggle(on);
      refresh();
    } catch (e) {
      notify("error", errorMessage(e));
    }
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
  // Capacity from the density_scheduler engine (RAM budget ÷ measured real
  // per-VM cost, governor-gated); falls back to a rough guess pre-load.
  const canFitMore =
    density != null
      ? Math.max(0, density.capacity - density.live)
      : freeMb != null
        ? Math.max(0, Math.floor((freeMb - 500) / 256))
        : null;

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
            {density != null
              ? ` · ${density.live}/${density.capacity} live${
                  density.can_promote ? "" : " · paused (pressure)"
                }`
              : canFitMore != null
                ? ` · room for ~${canFitMore} more`
                : ""}
          </span>
        )}
      </div>

      <Card>
        <div className="flex items-center justify-between gap-4">
          <div className="min-w-0">
            <div className="flex items-center gap-2 text-sm font-medium">
              Tự động điều phối
              {farm?.enabled && (
                <span className="rounded-full bg-emerald-100 px-1.5 py-0.5 text-[10px] font-medium text-emerald-700 dark:bg-emerald-950 dark:text-emerald-300">
                  ĐANG BẬT
                </span>
              )}
            </div>
            <p className="mt-0.5 text-xs text-gray-500 dark:text-gray-400">
              WAndroid sẽ tự động "ngủ đông" các máy không dùng đến để tiết kiệm
              RAM và đánh thức chúng ngay lập tức khi bạn cần.
            </p>
            {farm?.enabled && (
              <p className="mt-1 text-xs text-gray-400">
                {farm.active_count} active · {farm.idle_count} idle ·{" "}
                {farm.parked_count} ❄️ parked · RAM đã dùng{" "}
                {farm.memory_pressure}%
              </p>
            )}
          </div>
          <button
            type="button"
            role="switch"
            aria-checked={!!farm?.enabled}
            onClick={() => toggleFarm(!farm?.enabled)}
            className={`relative inline-flex h-6 w-11 shrink-0 items-center rounded-full transition-colors ${
              farm?.enabled ? "bg-emerald-500" : "bg-gray-300 dark:bg-gray-600"
            }`}
            title="Bật/tắt tự động ngủ đông máy nhàn rỗi khi thiếu RAM"
          >
            <span
              className={`inline-block size-4 transform rounded-full bg-white transition-transform ${
                farm?.enabled ? "translate-x-6" : "translate-x-1"
              }`}
            />
          </button>
        </div>
      </Card>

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
                {[768, 1024, 2048].map((m) => (
                  <option key={m} value={m}>
                    {m === 768 ? "768 MB (Density)" : `${m / 1024} GB`}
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
              <div className="text-sm font-medium">
                Real Android in a microVM
              </div>
              <div className="text-xs text-gray-500">
                Boots Android 13 (Waydroid) on the bundled binder kernel and
                attaches adb-over-TCP — the VM's Android then appears as an
                ordinary device across the app.
              </div>
            </div>
          </div>
          <Button
            onClick={() => (window.location.hash = "#/instances")}
            disabled={!androidAvailable}
            title={
              androidAvailable
                ? "Create a lightweight instance in the Instances page"
                : "Requires the binder kernel (build-kernel-android.sh)"
            }
          >
            <Smartphone className="h-4 w-4" />
            Create in Instances →
          </Button>
        </div>
        <div className="mt-3 text-xs text-gray-500">
          Real Android is now a first-class instance type: go to{" "}
          <b>Instances → New lightweight</b> to provision (once) and create
          Android VMs that appear as ordinary devices across the app.
        </div>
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
