//! Auto Farm Management — an opt-in background loop that "hibernates" idle
//! Android instances to disk when the host is under memory pressure, and wakes
//! them (sub-second, from their snapshot) on demand. This turns the density
//! research (docs/research/ram-density-50.md) into automatic behavior: a farm
//! larger than physical RAM stays responsive because only a hot set runs while
//! the rest are parked at zero RAM.
//!
//! Policy (approved):
//! - Three tiers: **Active** (display open or recent foreground adb — NEVER
//!   parked), **Idle** (running, no recent interaction — parkable), **Parked**
//!   (snapshotted + stopped, 0 RAM, wakes in <1 s).
//! - The loop ticks every 30 s. While the toggle is on AND memory used > 80 %
//!   (free < 20 %), it parks the least-recently-interacted Idle instance, then
//!   re-checks, stopping when used < 70 % (free > 30 %) or no Idle remains.
//! - Waking checks [`density_scheduler::can_promote`] first; if the host can't
//!   take it, wake is refused with a friendly message instead of thrashing.
//!
//! The tier/selection logic is PURE and unit-tested ([`pick_park_victim`],
//! [`tier_of`]); the loop, DB writes, and snapshot calls are the OS-touching
//! shell around it. Parking a running instance ALWAYS snapshots first — if the
//! snapshot fails the instance is left running (never parked without a way back).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::Serialize;

use super::density_scheduler::{self, DensityPolicy, MemFacts};

/// Loop cadence.
pub const TICK: Duration = Duration::from_secs(30);
/// An instance counts as Active for this long after its last interaction.
pub const ACTIVE_WINDOW: Duration = Duration::from_secs(90);
/// Host "used %" (100 − free%) at/above which the loop starts parking.
pub const PARK_ABOVE_USED_PCT: u32 = 80;
/// Stop parking once used% drops below this (hysteresis vs PARK_ABOVE).
pub const RELIEVE_BELOW_USED_PCT: u32 = 70;

/// The tier the UI badges and the loop acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum FarmTier {
    Active,
    Idle,
    Parked,
}

/// Process-wide farm state: the toggle + per-instance last-interaction clock.
/// A single instance (like `container_android`'s boot gate) shared by the loop,
/// the commands, and the interaction hooks.
pub struct FarmManager {
    enabled: AtomicBool,
    last_interaction: Mutex<HashMap<String, Instant>>,
}

impl FarmManager {
    fn new() -> Self {
        Self {
            enabled: AtomicBool::new(false),
            last_interaction: Mutex::new(HashMap::new()),
        }
    }
}

fn manager() -> &'static FarmManager {
    static M: OnceLock<FarmManager> = OnceLock::new();
    M.get_or_init(FarmManager::new)
}

/// Turn auto-management on/off (from the UI). Off by default — opt-in.
pub fn set_enabled(on: bool) {
    manager().enabled.store(on, Ordering::Relaxed);
}

pub fn is_enabled() -> bool {
    manager().enabled.load(Ordering::Relaxed)
}

/// Record that `id` was just interacted with (display opened/streaming, adb
/// shell/push/pull, key input, sync dispatch, or a fresh start). Keeps the
/// instance in the Active tier for [`ACTIVE_WINDOW`].
pub fn mark_interaction(id: &str) {
    if let Ok(mut m) = manager().last_interaction.lock() {
        m.insert(id.to_string(), Instant::now());
    }
}

/// Forget an instance's interaction record (on delete/stop).
pub fn forget(id: &str) {
    if let Ok(mut m) = manager().last_interaction.lock() {
        m.remove(id);
    }
}

/// Seconds since `id` was last interacted with, or `None` if never.
fn idle_secs(id: &str, now: Instant) -> Option<u64> {
    manager().last_interaction.lock().ok().and_then(|m| {
        m.get(id)
            .map(|t| now.saturating_duration_since(*t).as_secs())
    })
}

// ---- pure tier + selection logic (unit-tested) ----------------------------

/// A running instance's tier from its interaction recency. `display_open`
/// forces Active regardless of recency (an open display is Active even if the
/// picture is static). A parked instance is classified by status, not here.
pub fn tier_of(last_idle_secs: Option<u64>, display_open: bool) -> FarmTier {
    if display_open {
        return FarmTier::Active;
    }
    match last_idle_secs {
        Some(s) if s < ACTIVE_WINDOW.as_secs() => FarmTier::Active,
        _ => FarmTier::Idle,
    }
}

/// One candidate the parker considers.
#[derive(Debug, Clone)]
pub struct Candidate {
    pub id: String,
    pub tier: FarmTier,
    /// Seconds since last interaction (u64::MAX = never), for LRU ordering.
    pub idle_secs: u64,
}

/// Pick the single best instance to park: the **Idle** candidate idle the
/// longest (LRU). Active and Parked are never chosen. `None` if nothing is
/// parkable.
pub fn pick_park_victim(candidates: &[Candidate]) -> Option<String> {
    candidates
        .iter()
        .filter(|c| c.tier == FarmTier::Idle)
        .max_by_key(|c| c.idle_secs)
        .map(|c| c.id.clone())
}

/// Host used% = 100 − free%.
fn used_pct(m: &MemFacts) -> u32 {
    100u32.saturating_sub(m.free_pct)
}

// ---- live status ----------------------------------------------------------

/// Snapshot of farm state for the UI.
#[derive(Debug, Clone, Serialize)]
pub struct FarmStatus {
    pub enabled: bool,
    pub active_count: usize,
    pub idle_count: usize,
    pub parked_count: usize,
    /// Host memory used %, the loop's trigger metric.
    pub memory_pressure: u32,
    pub free_pct: u32,
}

/// A per-instance (id, tier) view for badging. `parked` ids come from the DB
/// status; running ids are tiered by interaction recency + `open_displays`.
pub fn tiers_for(
    running_ids: &[String],
    parked_ids: &[String],
    open_displays: &[String],
    now: Instant,
) -> Vec<(String, FarmTier)> {
    let mut out: Vec<(String, FarmTier)> = parked_ids
        .iter()
        .map(|id| (id.clone(), FarmTier::Parked))
        .collect();
    for id in running_ids {
        let display_open = open_displays.iter().any(|d| d == id);
        out.push((id.clone(), tier_of(idle_secs(id, now), display_open)));
    }
    out
}

/// Count tiers for [`FarmStatus`] given the current running/parked id sets.
pub fn status(
    running_ids: &[String],
    parked_ids: &[String],
    open_displays: &[String],
) -> FarmStatus {
    let now = Instant::now();
    let mem = MemFacts::read_live();
    let mut active = 0;
    let mut idle = 0;
    for id in running_ids {
        let display_open = open_displays.iter().any(|d| d == id);
        match tier_of(idle_secs(id, now), display_open) {
            FarmTier::Active => active += 1,
            FarmTier::Idle => idle += 1,
            FarmTier::Parked => {}
        }
    }
    FarmStatus {
        enabled: is_enabled(),
        active_count: active,
        idle_count: idle,
        parked_count: parked_ids.len(),
        memory_pressure: used_pct(&mem),
        free_pct: mem.free_pct,
    }
}

/// Build parking candidates for the running set (parked/active excluded by tier).
pub fn candidates(
    running_ids: &[String],
    open_displays: &[String],
    now: Instant,
) -> Vec<Candidate> {
    running_ids
        .iter()
        .map(|id| {
            let display_open = open_displays.iter().any(|d| d == id);
            let secs = idle_secs(id, now);
            Candidate {
                id: id.clone(),
                tier: tier_of(secs, display_open),
                idle_secs: secs.unwrap_or(u64::MAX),
            }
        })
        .collect()
}

/// Whether the host is over the parking trigger (used% ≥ 80).
pub fn should_park(mem: &MemFacts) -> bool {
    used_pct(mem) >= PARK_ABOVE_USED_PCT
}

/// Whether pressure has been relieved enough to stop parking (used% < 70).
pub fn relieved(mem: &MemFacts) -> bool {
    used_pct(mem) < RELIEVE_BELOW_USED_PCT
}

/// The governor verdict for a wake request.
pub fn can_wake() -> bool {
    density_scheduler::can_promote(&MemFacts::read_live(), &DensityPolicy::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(id: &str, tier: FarmTier, idle: u64) -> Candidate {
        Candidate {
            id: id.into(),
            tier,
            idle_secs: idle,
        }
    }

    #[test]
    fn test_park_lru_selects_oldest_idle() {
        let c = vec![
            cand("a", FarmTier::Idle, 40),
            cand("b", FarmTier::Idle, 300), // oldest
            cand("c", FarmTier::Idle, 120),
        ];
        assert_eq!(pick_park_victim(&c), Some("b".into()));
    }

    #[test]
    fn test_park_skips_active() {
        let c = vec![
            cand("act", FarmTier::Active, 9999), // most idle by clock, but Active
            cand("i1", FarmTier::Idle, 100),
            cand("i2", FarmTier::Idle, 50),
        ];
        // Active is never chosen even though its idle_secs is largest.
        assert_eq!(pick_park_victim(&c), Some("i1".into()));
    }

    #[test]
    fn test_park_none_when_no_idle() {
        let c = vec![
            cand("act", FarmTier::Active, 10),
            cand("p", FarmTier::Parked, 999),
        ];
        assert_eq!(pick_park_victim(&c), None);
    }

    #[test]
    fn test_tier_of_recency_and_display() {
        // Recent interaction → Active.
        assert_eq!(tier_of(Some(10), false), FarmTier::Active);
        // Stale interaction → Idle.
        assert_eq!(
            tier_of(Some(ACTIVE_WINDOW.as_secs() + 1), false),
            FarmTier::Idle
        );
        // Never interacted → Idle.
        assert_eq!(tier_of(None, false), FarmTier::Idle);
        // Display open forces Active even if stale.
        assert_eq!(tier_of(Some(9999), true), FarmTier::Active);
    }

    #[test]
    fn test_toggle_default_off_and_settable() {
        // Default is off (opt-in). set_enabled flips it.
        set_enabled(false);
        assert!(!is_enabled());
        set_enabled(true);
        assert!(is_enabled());
        set_enabled(false);
        assert!(!is_enabled());
    }

    #[test]
    fn test_mark_interaction_makes_active() {
        let now = Instant::now();
        mark_interaction("dev-x");
        // Just-marked → small idle_secs → Active.
        let secs = idle_secs("dev-x", now + Duration::from_secs(5));
        assert!(secs.is_some());
        assert_eq!(tier_of(secs, false), FarmTier::Active);
        forget("dev-x");
        assert_eq!(idle_secs("dev-x", now), None);
    }

    #[test]
    fn test_pressure_thresholds() {
        let mk = |free_pct: u32| MemFacts {
            total_mb: 24_576,
            free_mb: 24_576 * free_pct as u64 / 100,
            free_pct,
            swap_used_mb: 0,
            pressure: super::density_scheduler::Pressure::Normal,
        };
        assert!(should_park(&mk(15))); // used 85 ≥ 80
        assert!(!should_park(&mk(25))); // used 75 < 80
        assert!(relieved(&mk(35))); // used 65 < 70
        assert!(!relieved(&mk(25))); // used 75 ≥ 70
    }
}
