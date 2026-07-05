//! Density scheduler — decide how many Android instances stay *live* (T2) at
//! once vs *parked* to disk (T1), so a farm far larger than physical RAM stays
//! responsive. This is the engine behind the RAM-density-50 research
//! (docs/research/ram-density-50.md): 49 live Android VMs verified on a 24 GB
//! M5, because a running VM's host cost is a flat ~alloc+56 MB (VZ cannot
//! reclaim a running guest's RAM) and the macOS compressor absorbs the
//! overcommit — but only when promotions are PACED and kept off the pressure cliff.
//!
//! The decision logic here is PURE (takes a [`MemFacts`] snapshot + instance
//! list, returns a [`SchedulePlan`]) so it is fully unit-testable without a
//! host; [`MemFacts::read_live`] is the only OS-touching part. Nothing here
//! parks or wakes a VM on its own — callers apply the plan through
//! `container_android::{start_from_snapshot, stop}` + `snapshot_manager::save`,
//! gated by [`RestorePermit`] so a wake burst never spikes the host into jetsam
//! (the one measured way to kill a VM: allocation outrunning the compressor).

use std::sync::{Condvar, Mutex, OnceLock};
use std::time::Duration;

use serde::Serialize;

/// macOS memory-pressure level (from `memory_pressure` / the pressure %).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Pressure {
    Normal,
    Warn,
    Critical,
}

/// A point-in-time host memory snapshot — the scheduler's only input from the OS.
#[derive(Debug, Clone, Serialize)]
pub struct MemFacts {
    pub total_mb: u64,
    pub free_mb: u64,
    pub free_pct: u32,
    pub swap_used_mb: u64,
    pub pressure: Pressure,
}

impl MemFacts {
    /// Read the live host memory state (macOS: `sysctl`, `memory_pressure`,
    /// `vm.swapusage`). Returns conservative values (free 0) on parse failure so
    /// the governor errs toward NOT promoting.
    pub fn read_live() -> Self {
        let total_mb = sysctl_u64("hw.memsize").unwrap_or(0) / (1024 * 1024);
        let free_pct = memory_pressure_free_pct().unwrap_or(0);
        let free_mb = total_mb * free_pct as u64 / 100;
        let swap_used_mb = swap_used_mb().unwrap_or(0);
        // Map free% to a pressure level. macOS's own `memory_pressure` daemon
        // uses ~ these bands; we only need a coarse gate.
        let pressure = if free_pct < 10 {
            Pressure::Critical
        } else if free_pct < 25 {
            Pressure::Warn
        } else {
            Pressure::Normal
        };
        MemFacts {
            total_mb,
            free_mb,
            free_pct,
            swap_used_mb,
            pressure,
        }
    }
}

/// Tunables. Defaults come from the RAM-density-50 measurements on 24 GB/M5;
/// they scale with `total_mb` in [`hot_set_capacity`], not with the machine.
#[derive(Debug, Clone, Serialize)]
pub struct DensityPolicy {
    /// Host RAM to keep for macOS + WindowServer + the app + adb. Measured
    /// baseline ~4 GB.
    pub host_reserve_mb: u64,
    /// Real physical RAM a live-idle 768 MB Android instance costs *after* the
    /// macOS compressor squeezes its idle pages (~3:1). Measured ~235 MB (49
    /// VMs held the host at 36% free). Nominal footprint is higher (~alloc+122),
    /// but the compressor is what makes overcommit fit — capacity budgets by the
    /// real cost.
    pub per_vm_mb: u64,
    /// Governor floor: never promote (wake) a VM when free% is below this. 30
    /// leaves margin above the ~critical cliff seen in the ladder run.
    pub min_free_pct: u32,
    /// Governor ceiling: never promote once swap exceeds this. Beyond ~10 GB the
    /// machine is leaning hard on disk.
    pub max_swap_mb: u64,
}

impl Default for DensityPolicy {
    fn default() -> Self {
        Self {
            host_reserve_mb: 4096,
            per_vm_mb: 235,
            min_free_pct: 30,
            max_swap_mb: 10_240,
        }
    }
}

/// Which state an instance is in for scheduling.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Tier {
    /// Suspended to disk (snapshot): 0 host RAM, wakes in ~0.4 s.
    Parked,
    /// Running, no user interaction: the tier the scheduler bounds.
    LiveIdle,
    /// A user is interacting: never auto-parked.
    Active,
}

/// A scheduling input: one instance's tier + how long since it was last touched.
#[derive(Debug, Clone)]
pub struct InstanceState {
    pub id: String,
    pub tier: Tier,
    /// Seconds since the last user interaction (adb/UI/VNC). Bigger = colder =
    /// evicted first. `Active` instances ignore this.
    pub idle_secs: u64,
}

/// The scheduler's recommendation. `park` are LiveIdle instances to suspend
/// (over capacity, coldest first); `capacity`/`can_promote` inform the UI and
/// the on-demand wake path. The scheduler never lists Active instances to park.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SchedulePlan {
    /// LiveIdle instance ids to park, coldest-first, to get under capacity.
    pub park: Vec<String>,
    /// Max live (Active + LiveIdle) instances the host can hold right now.
    pub capacity: usize,
    /// Whether the governor currently permits waking a parked instance.
    pub can_promote: bool,
    /// Live count after applying `park` (Active + remaining LiveIdle).
    pub live_after: usize,
}

/// How many live (Active + LiveIdle) instances the host can hold: the RAM
/// budget above the reserve, divided by the measured real per-VM cost. At least
/// 1 (a machine that can't hold one instance is a config error, not a plan).
pub fn hot_set_capacity(m: &MemFacts, p: &DensityPolicy) -> usize {
    let budget = m.total_mb.saturating_sub(p.host_reserve_mb);
    ((budget / p.per_vm_mb.max(1)) as usize).max(1)
}

/// Governor: is it safe to wake (promote) a parked instance right now? The wake
/// burst — not steady state — is the jetsam risk, so this gates every restore.
pub fn can_promote(m: &MemFacts, p: &DensityPolicy) -> bool {
    m.pressure == Pressure::Normal && m.free_pct >= p.min_free_pct && m.swap_used_mb < p.max_swap_mb
}

/// Decide which LiveIdle instances to park so the live set fits `capacity`.
/// Active instances are always kept and count against capacity; if Active alone
/// exceeds capacity nothing is parked (we never evict an in-use device — the
/// compressor must absorb the overrun) but `live_after` reports the overage so
/// the caller can warn.
pub fn plan(instances: &[InstanceState], m: &MemFacts, p: &DensityPolicy) -> SchedulePlan {
    let capacity = hot_set_capacity(m, p);
    let active = instances.iter().filter(|i| i.tier == Tier::Active).count();

    // LiveIdle candidates, WARMEST (smallest idle_secs) first, so the budget
    // keeps the most-recently-used and the coldest overflow tail gets parked.
    let mut idle: Vec<&InstanceState> = instances
        .iter()
        .filter(|i| i.tier == Tier::LiveIdle)
        .collect();
    idle.sort_by_key(|i| i.idle_secs);

    // Slots left for LiveIdle after Active claims its share; park the coldest
    // instances beyond that (the tail of the warmest-first list).
    let idle_budget = capacity.saturating_sub(active);
    let park: Vec<String> = if idle.len() > idle_budget {
        idle[idle_budget..].iter().map(|i| i.id.clone()).collect()
    } else {
        Vec::new()
    };

    let live_after = active + idle.len().saturating_sub(park.len());
    SchedulePlan {
        park,
        capacity,
        can_promote: can_promote(m, p),
        live_after,
    }
}

// ---- restore pacing -------------------------------------------------------

/// Wake bursts are the one measured way to kill a VM (allocation outruns the
/// compressor → jetsam), so restores are serialized through a small pool the
/// same way cold boots are (`container_android::BootPermit`). Held for the
/// duration of one restore, released on drop.
const MAX_CONCURRENT_RESTORES: usize = 3;

fn restore_gate() -> &'static (Mutex<usize>, Condvar) {
    static G: OnceLock<(Mutex<usize>, Condvar)> = OnceLock::new();
    G.get_or_init(|| (Mutex::new(MAX_CONCURRENT_RESTORES), Condvar::new()))
}

/// RAII restore permit: blocks until a restore slot is free, releases on drop.
pub struct RestorePermit;

impl RestorePermit {
    pub fn acquire() -> Self {
        let (lock, cvar) = restore_gate();
        let mut free = lock.lock().unwrap();
        while *free == 0 {
            free = cvar.wait(free).unwrap();
        }
        *free -= 1;
        RestorePermit
    }

    /// Try to take a slot without blocking (for a caller that would rather cold-
    /// boot than queue). Returns None if all slots are in use.
    pub fn try_acquire() -> Option<Self> {
        let (lock, _) = restore_gate();
        let mut free = lock.lock().unwrap();
        if *free == 0 {
            None
        } else {
            *free -= 1;
            Some(RestorePermit)
        }
    }
}

impl Drop for RestorePermit {
    fn drop(&mut self) {
        let (lock, cvar) = restore_gate();
        *lock.lock().unwrap() += 1;
        cvar.notify_one();
    }
}

// ---- live host readers ----------------------------------------------------

fn sysctl_u64(key: &str) -> Option<u64> {
    let out = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", key])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

fn memory_pressure_free_pct() -> Option<u32> {
    let out = std::process::Command::new("/usr/bin/memory_pressure")
        .arg("-Q")
        .output()
        .ok()?;
    parse_free_pct(&String::from_utf8_lossy(&out.stdout))
}

fn parse_free_pct(s: &str) -> Option<u32> {
    s.lines()
        .find(|l| l.contains("percentage"))
        .and_then(|l| l.split(':').nth(1))
        .and_then(|v| v.trim().trim_end_matches('%').parse().ok())
}

fn swap_used_mb() -> Option<u64> {
    let out = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "vm.swapusage"])
        .output()
        .ok()?;
    parse_swap_used_mb(&String::from_utf8_lossy(&out.stdout))
}

/// Parse the `used = N.NNM` field of `vm.swapusage` into MB (handles K/M/G).
fn parse_swap_used_mb(s: &str) -> Option<u64> {
    let field = s.split("used =").nth(1)?.split_whitespace().next()?;
    let (num, unit) = field.split_at(field.len().checked_sub(1)?);
    let n: f64 = num.parse().ok()?;
    Some(match unit {
        "G" => (n * 1024.0) as u64,
        "K" => (n / 1024.0) as u64,
        _ => n as u64, // "M"
    })
}

/// Convenience: read the live host and plan in one call. Kept thin so the pure
/// [`plan`] stays the tested surface.
pub fn recommend(instances: &[InstanceState], policy: &DensityPolicy) -> SchedulePlan {
    plan(instances, &MemFacts::read_live(), policy)
}

/// Poll interval a background scheduler loop would use (not run here). Exposed
/// so a future integration and its tests agree on cadence.
pub const RECOMMEND_INTERVAL: Duration = Duration::from_secs(15);

#[cfg(test)]
mod tests {
    use super::*;

    fn mem(total: u64, free_pct: u32, swap: u64) -> MemFacts {
        MemFacts {
            total_mb: total,
            free_mb: total * free_pct as u64 / 100,
            free_pct,
            swap_used_mb: swap,
            pressure: if free_pct < 10 {
                Pressure::Critical
            } else if free_pct < 25 {
                Pressure::Warn
            } else {
                Pressure::Normal
            },
        }
    }

    #[test]
    fn capacity_scales_with_ram() {
        let p = DensityPolicy::default(); // reserve 4096, per_vm 235
                                          // 24 GB: (24576-4096)/235 = 87
        assert_eq!(hot_set_capacity(&mem(24_576, 90, 0), &p), 87);
        // 16 GB: (16384-4096)/235 = 52
        assert_eq!(hot_set_capacity(&mem(16_384, 90, 0), &p), 52);
        // 8 GB: (8192-4096)/235 = 17
        assert_eq!(hot_set_capacity(&mem(8_192, 90, 0), &p), 17);
    }

    #[test]
    fn capacity_is_at_least_one() {
        let p = DensityPolicy::default();
        // A machine smaller than the reserve still reports capacity 1, not 0.
        assert_eq!(hot_set_capacity(&mem(2_048, 50, 0), &p), 1);
    }

    #[test]
    fn governor_blocks_under_pressure_or_swap() {
        let p = DensityPolicy::default();
        assert!(can_promote(&mem(24_576, 40, 0), &p));
        assert!(!can_promote(&mem(24_576, 20, 0), &p)); // free% below floor
        assert!(!can_promote(&mem(24_576, 40, 11_000), &p)); // swap over ceiling
        assert!(!can_promote(&mem(24_576, 8, 0), &p)); // critical pressure
    }

    #[test]
    fn plan_parks_coldest_idle_over_capacity() {
        // Force capacity 3: budget/per_vm = 3 → per_vm 100, reserve 0, total 300.
        let p = DensityPolicy {
            host_reserve_mb: 0,
            per_vm_mb: 100,
            ..Default::default()
        };
        let m = mem(300, 90, 0);
        assert_eq!(hot_set_capacity(&m, &p), 3);
        let insts = vec![
            InstanceState {
                id: "a".into(),
                tier: Tier::LiveIdle,
                idle_secs: 10,
            },
            InstanceState {
                id: "b".into(),
                tier: Tier::LiveIdle,
                idle_secs: 300,
            }, // coldest
            InstanceState {
                id: "c".into(),
                tier: Tier::LiveIdle,
                idle_secs: 50,
            },
            InstanceState {
                id: "d".into(),
                tier: Tier::LiveIdle,
                idle_secs: 120,
            },
        ];
        let plan = plan(&insts, &m, &p);
        // 4 idle, capacity 3 → park the coldest 1 (b).
        assert_eq!(plan.park, vec!["b".to_string()]);
        assert_eq!(plan.live_after, 3);
    }

    #[test]
    fn plan_never_parks_active_even_over_capacity() {
        let p = DensityPolicy {
            host_reserve_mb: 0,
            per_vm_mb: 100,
            ..Default::default()
        };
        let m = mem(200, 90, 0); // capacity 2
        let insts = vec![
            InstanceState {
                id: "act1".into(),
                tier: Tier::Active,
                idle_secs: 0,
            },
            InstanceState {
                id: "act2".into(),
                tier: Tier::Active,
                idle_secs: 0,
            },
            InstanceState {
                id: "act3".into(),
                tier: Tier::Active,
                idle_secs: 0,
            },
            InstanceState {
                id: "idle".into(),
                tier: Tier::LiveIdle,
                idle_secs: 5,
            },
        ];
        let plan = plan(&insts, &m, &p);
        // 3 Active already exceed capacity 2; idle budget saturates to 0, so the
        // one LiveIdle is parked, but no Active is ever listed.
        assert_eq!(plan.park, vec!["idle".to_string()]);
        assert!(!plan.park.iter().any(|id| id.starts_with("act")));
        assert_eq!(plan.live_after, 3); // the 3 Active remain live (overcommit)
    }

    #[test]
    fn plan_parks_nothing_when_under_capacity() {
        let p = DensityPolicy::default();
        let m = mem(24_576, 90, 0); // capacity 87
        let insts = vec![
            InstanceState {
                id: "a".into(),
                tier: Tier::LiveIdle,
                idle_secs: 999,
            },
            InstanceState {
                id: "b".into(),
                tier: Tier::Active,
                idle_secs: 0,
            },
        ];
        assert!(plan(&insts, &m, &p).park.is_empty());
    }

    #[test]
    fn parses_free_pct() {
        assert_eq!(
            parse_free_pct("System-wide memory free percentage: 73%"),
            Some(73)
        );
        assert_eq!(parse_free_pct("nothing here"), None);
    }

    #[test]
    fn parses_swap_used() {
        assert_eq!(
            parse_swap_used_mb("total = 2048.00M  used = 803.50M  free = 1244.50M"),
            Some(803)
        );
        assert_eq!(
            parse_swap_used_mb("total = 6.00G  used = 2.50G  free = 3.50G"),
            Some(2560)
        );
        assert_eq!(parse_swap_used_mb("garbage"), None);
    }

    #[test]
    fn restore_permit_caps_concurrency() {
        // Drain the pool, confirm the next try fails, then a drop refills a slot.
        let mut held = Vec::new();
        for _ in 0..MAX_CONCURRENT_RESTORES {
            held.push(RestorePermit::try_acquire().expect("slot free"));
        }
        assert!(RestorePermit::try_acquire().is_none());
        drop(held.pop());
        assert!(RestorePermit::try_acquire().is_some());
    }
}
