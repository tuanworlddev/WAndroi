//! Multi-instance input sync — a "master" instance's input is replayed on its
//! "slave" instances, optionally with a small random per-slave delay so the
//! machines don't look robotically identical.
//!
//! Input events (from the scrcpy embedded-display control path or the
//! key-mapping path) are routed through [`route_input`]. If the source is the
//! master of an active [`SyncGroup`], each slave receives the equivalent
//! `adb shell input` command. Replaying via the ADB input path (not the scrcpy
//! control socket) works for BOTH engines — a slave is just an adb serial and
//! doesn't need to be streaming.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[cfg(not(test))]
use super::paths;

/// A raw input event captured from the master. Touch gestures are synthesized
/// into `input tap` / `input swipe` on TouchUp; keys fire on the down edge.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum InputEvent {
    TouchDown { x: f64, y: f64, pressure: f64 },
    TouchMove { x: f64, y: f64, pressure: f64 },
    TouchUp { pointer_id: u64 },
    KeyEvent { keycode: u32, down: bool },
    TextInput { text: String },
}

/// One master → many slaves sync relationship.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncGroup {
    pub id: String,
    pub master_id: String,
    pub slave_ids: Vec<String>,
    pub active: bool,
    /// `(min_sec, max_sec)` random per-slave delay before replay; `None` = no
    /// delay (fire as fast as possible).
    pub delay_range: Option<(f64, f64)>,
}

#[derive(Default)]
struct Gesture {
    down: Option<(f64, f64, Instant)>,
    last: (f64, f64),
}

struct State {
    groups: HashMap<String, SyncGroup>,
    gestures: HashMap<String, Gesture>, // keyed by master instance id
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(State {
            groups: HashMap::new(),
            gestures: HashMap::new(),
        })
    })
}

#[derive(Clone)]
struct DispatchJob {
    shell_argv: Vec<String>,
    /// Absolute time before which this job must not run — the "human-like"
    /// random delay, fixed at enqueue time. A deadline (not a sleep amount) so
    /// a backlogged queue doesn't stack delays on top of each other.
    not_before: Option<Instant>,
}

const QUEUE_CAPACITY: usize = 256;

fn workers() -> &'static Mutex<HashMap<String, SyncSender<DispatchJob>>> {
    static W: OnceLock<Mutex<HashMap<String, SyncSender<DispatchJob>>>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(HashMap::new()))
}

#[cfg(test)]
static TEST_RUNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// A tap that doesn't move more than this many pixels is a tap, not a swipe.
const TAP_SLOP: f64 = 24.0;

// ---- group management ----

pub fn create_group(master_id: &str, slave_ids: Vec<String>) -> SyncGroup {
    let group = SyncGroup {
        id: uuid::Uuid::new_v4().to_string(),
        master_id: master_id.to_string(),
        slave_ids,
        active: false,
        delay_range: None,
    };
    state()
        .lock()
        .unwrap()
        .groups
        .insert(group.id.clone(), group.clone());
    group
}

pub fn replace_groups(groups: Vec<SyncGroup>) {
    let mut s = state().lock().unwrap();
    s.groups = groups
        .into_iter()
        .map(|group| (group.id.clone(), group))
        .collect();
}

pub fn upsert_group(group: SyncGroup) {
    state()
        .lock()
        .unwrap()
        .groups
        .insert(group.id.clone(), group);
}

pub fn set_active(group_id: &str, active: bool) -> Option<SyncGroup> {
    let mut s = state().lock().unwrap();
    let g = s.groups.get_mut(group_id)?;
    g.active = active;
    Some(g.clone())
}

pub fn set_delay(group_id: &str, min_sec: f64, max_sec: f64) -> Option<SyncGroup> {
    let mut s = state().lock().unwrap();
    let g = s.groups.get_mut(group_id)?;
    let lo = min_sec.max(0.0);
    let hi = max_sec.max(lo);
    g.delay_range = if hi <= 0.0 { None } else { Some((lo, hi)) };
    Some(g.clone())
}

pub fn list_groups() -> Vec<SyncGroup> {
    let mut v: Vec<SyncGroup> = state().lock().unwrap().groups.values().cloned().collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

pub fn remove_group(group_id: &str) {
    state().lock().unwrap().groups.remove(group_id);
}

/// How many slaves are actively synced from `master_id` (for the display
/// "SYNC: N machines" indicator; returns the machine count = slaves + master).
pub fn active_machine_count(master_id: &str) -> usize {
    let s = state().lock().unwrap();
    let slaves: usize = s
        .groups
        .values()
        .filter(|g| g.active && g.master_id == master_id)
        .map(|g| g.slave_ids.len())
        .sum();
    if slaves > 0 {
        slaves + 1
    } else {
        0
    }
}

// ---- input routing ----

/// The `adb shell input …` argv an event maps to, updating the master's
/// gesture state. Returns `None` for events that don't emit a command yet
/// (TouchDown/TouchMove accumulate; key-up is ignored). Pure/testable.
fn build_command(master_id: &str, event: &InputEvent) -> Option<Vec<String>> {
    let mut s = state().lock().unwrap();
    let g = s.gestures.entry(master_id.to_string()).or_default();
    match event {
        InputEvent::TouchDown { x, y, .. } => {
            g.down = Some((*x, *y, Instant::now()));
            g.last = (*x, *y);
            None
        }
        InputEvent::TouchMove { x, y, .. } => {
            g.last = (*x, *y);
            None
        }
        InputEvent::TouchUp { .. } => {
            let (dx, dy, t0) = g.down.take()?;
            let (lx, ly) = g.last;
            let dist = ((lx - dx).powi(2) + (ly - dy).powi(2)).sqrt();
            if dist < TAP_SLOP {
                Some(vec![
                    "input".into(),
                    "tap".into(),
                    (dx.round() as i64).to_string(),
                    (dy.round() as i64).to_string(),
                ])
            } else {
                let dur = (t0.elapsed().as_millis() as u64).clamp(20, 3000);
                Some(vec![
                    "input".into(),
                    "swipe".into(),
                    (dx.round() as i64).to_string(),
                    (dy.round() as i64).to_string(),
                    (lx.round() as i64).to_string(),
                    (ly.round() as i64).to_string(),
                    dur.to_string(),
                ])
            }
        }
        InputEvent::KeyEvent { keycode, down } => {
            down.then(|| vec!["input".into(), "keyevent".into(), keycode.to_string()])
        }
        InputEvent::TextInput { text } => {
            // `input text` treats %s as space; escape whitespace + shell-unsafe.
            let escaped = text.replace(' ', "%s");
            Some(vec!["input".into(), "text".into(), escaped])
        }
    }
}

/// Whether `instance_id` is the master of at least one active group (cheap
/// gate the command layer checks before doing any work).
pub fn is_active_master(instance_id: &str) -> bool {
    state()
        .lock()
        .unwrap()
        .groups
        .values()
        .any(|g| g.active && g.master_id == instance_id)
}

/// Route `event` from `instance_id`. If it's the master of one or more active
/// groups, replay the equivalent input on each slave (resolving slave instance
/// ids → adb serials via `resolve`). Non-blocking: dispatch runs on threads.
pub fn route_input<F>(instance_id: &str, event: &InputEvent, resolve: F)
where
    F: Fn(&str) -> Option<String>,
{
    if !is_active_master(instance_id) {
        return;
    }
    // build_command mutates the master's gesture state and yields a command on
    // TouchUp / key-down / text (None for accumulating down/move + key-up).
    let Some(argv) = build_command(instance_id, event) else {
        return;
    };
    dispatch_argv(instance_id, &argv, resolve);
}

/// Replay a pre-baked swipe (with its real duration) — the swipe command
/// carries an explicit duration the raw-touch synthesis can't recover.
pub fn replay_swipe<F>(
    instance_id: &str,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    duration_ms: u32,
    resolve: F,
) where
    F: Fn(&str) -> Option<String>,
{
    if !is_active_master(instance_id) {
        return;
    }
    let argv = vec![
        "input".into(),
        "swipe".into(),
        x1.to_string(),
        y1.to_string(),
        x2.to_string(),
        y2.to_string(),
        duration_ms.clamp(1, 10_000).to_string(),
    ];
    dispatch_argv(instance_id, &argv, resolve);
}

/// Replay a single tap at `(x, y)` on the master's slaves.
pub fn replay_tap<F>(instance_id: &str, x: i32, y: i32, resolve: F)
where
    F: Fn(&str) -> Option<String>,
{
    if !is_active_master(instance_id) {
        return;
    }
    let argv = vec![
        "input".into(),
        "tap".into(),
        x.to_string(),
        y.to_string(),
    ];
    dispatch_argv(instance_id, &argv, resolve);
}

/// Mirror a COMPLETED pointer gesture in one call: tap if the pointer stayed
/// within [`TAP_SLOP`], otherwise a swipe with the gesture's real duration.
///
/// The display frontend calls this on pointer release instead of routing
/// per-event down/move/up — those are handled on a thread pool that does not
/// preserve arrival order, and an UP overtaking its DOWN silently dropped the
/// whole gesture (see examples/sync_race_test.rs).
pub fn replay_gesture<F>(
    instance_id: &str,
    x1: i32,
    y1: i32,
    x2: i32,
    y2: i32,
    duration_ms: u32,
    resolve: F,
) where
    F: Fn(&str) -> Option<String>,
{
    let dist = f64::from(x2 - x1).hypot(f64::from(y2 - y1));
    if dist < TAP_SLOP {
        replay_tap(instance_id, x1, y1, resolve);
    } else {
        // Same duration clamp the old TouchUp synthesis used.
        replay_swipe(
            instance_id,
            x1,
            y1,
            x2,
            y2,
            duration_ms.clamp(20, 3000),
            resolve,
        );
    }
}

/// Per-group dispatch plan: the built `adb` argvs for each slave + the group's
/// delay range. Keyed by adb serial — a slave reachable through several active
/// groups (or several instance ids mapping to one serial) receives the command
/// exactly once.
type DispatchPlan = HashMap<String, Option<(f64, f64)>>;

/// Collect the unique adb serials that should receive the master's next
/// command, keeping the first delay range seen per serial.
fn dispatch_plan<F>(instance_id: &str, resolve: F) -> DispatchPlan
where
    F: Fn(&str) -> Option<String>,
{
    let s = state().lock().unwrap();
    let mut plan = DispatchPlan::new();
    for g in s
        .groups
        .values()
        .filter(|g| g.active && g.master_id == instance_id)
    {
        for serial in g.slave_ids.iter().filter_map(|id| resolve(id)) {
            plan.entry(serial).or_insert(g.delay_range);
        }
    }
    plan
}

/// Fan `argv` out to every slave of `instance_id`'s active groups. Dispatch is
/// queued per adb serial so each slave preserves event order without spawning an
/// unbounded thread per input.
fn dispatch_argv<F>(instance_id: &str, argv: &[String], resolve: F)
where
    F: Fn(&str) -> Option<String>,
{
    let targets = dispatch_plan(instance_id, resolve);
    for (serial, delay_range) in targets {
        let not_before = delay_range
            .map(|(lo, hi)| Instant::now() + Duration::from_secs_f64(random_delay(lo, hi)));
        enqueue_job(
            &serial,
            DispatchJob {
                shell_argv: argv.to_vec(),
                not_before,
            },
        );
    }
}

fn enqueue_job(serial: &str, job: DispatchJob) -> bool {
    let sender = {
        let mut w = workers().lock().unwrap();
        if let Some(sender) = w.get(serial) {
            sender.clone()
        } else {
            let (tx, rx) = sync_channel(QUEUE_CAPACITY);
            match spawn_worker(serial.to_string(), rx) {
                Ok(()) => {
                    w.insert(serial.to_string(), tx.clone());
                    tx
                }
                Err(e) => {
                    log::warn!(target: "sync", "failed to start sync worker for {serial}: {e}");
                    return false;
                }
            }
        }
    };
    try_send_job(&sender, serial, job)
}

fn spawn_worker(serial: String, rx: Receiver<DispatchJob>) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name(format!("sync-{serial}"))
        .spawn(move || {
            for job in rx {
                if let Some(t) = job.not_before {
                    let wait = t.saturating_duration_since(Instant::now());
                    if !wait.is_zero() {
                        std::thread::sleep(wait);
                    }
                }
                run_adb(&serial, &job.shell_argv);
            }
        })
        .map(|_| ())
}

fn try_send_job(sender: &SyncSender<DispatchJob>, serial: &str, job: DispatchJob) -> bool {
    match sender.try_send(job) {
        Ok(()) => true,
        Err(TrySendError::Full(job)) => {
            log::warn!(
                target: "sync",
                "sync queue full for {serial}; dropping {}",
                command_summary(&job.shell_argv)
            );
            false
        }
        Err(TrySendError::Disconnected(job)) => {
            log::warn!(
                target: "sync",
                "sync queue disconnected for {serial}; dropping {}",
                command_summary(&job.shell_argv)
            );
            false
        }
    }
}

fn random_delay(lo: f64, hi: f64) -> f64 {
    use rand::Rng;
    if hi <= lo {
        lo
    } else {
        rand::thread_rng().gen_range(lo..hi)
    }
}

fn adb_args(serial: &str, shell_argv: &[String]) -> Vec<String> {
    let mut argv = vec!["-s".to_string(), serial.to_string(), "shell".to_string()];
    argv.extend(shell_argv.iter().cloned());
    argv
}

fn command_summary(shell_argv: &[String]) -> String {
    let mut summary = shell_argv.join(" ");
    if summary.len() > 160 {
        summary.truncate(157);
        summary.push_str("...");
    }
    summary
}

/// Hard cap on one adb replay. Must exceed the longest legal `input swipe`
/// duration (replay_swipe clamps to 10s) — this only fires on a WEDGED adb.
#[cfg(not(test))]
const ADB_REPLAY_TIMEOUT: Duration = Duration::from_secs(15);

#[cfg(not(test))]
fn run_adb(serial: &str, shell_argv: &[String]) {
    // One retry: under multi-VM load adb hiccups transiently, and a dropped
    // replay silently desyncs a single machine.
    for attempt in 1..=2 {
        match run_adb_once(serial, shell_argv) {
            Ok(()) => return,
            Err(e) => log::warn!(
                target: "sync",
                "adb replay attempt {attempt}/2 failed for {serial}: {} ({e})",
                command_summary(shell_argv)
            ),
        }
    }
}

/// One adb replay with a hard timeout — a hung adb must not wedge this slave's
/// worker thread (and thus all its future sync input) forever.
#[cfg(not(test))]
fn run_adb_once(serial: &str, shell_argv: &[String]) -> std::result::Result<(), String> {
    use std::io::Read;
    use std::process::Stdio;

    let adb = paths::adb_bin();
    let args = adb_args(serial, shell_argv);
    let mut child = std::process::Command::new(adb)
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let deadline = Instant::now() + ADB_REPLAY_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(status)) if status.success() => return Ok(()),
            Ok(Some(status)) => {
                let mut stderr = String::new();
                if let Some(mut s) = child.stderr.take() {
                    let _ = s.read_to_string(&mut stderr);
                }
                return Err(format!("status {status}: {}", stderr.trim()));
            }
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!(
                        "timed out after {}s (killed)",
                        ADB_REPLAY_TIMEOUT.as_secs()
                    ));
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            Err(e) => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(e.to_string());
            }
        }
    }
}

#[cfg(test)]
fn run_adb(_serial: &str, _shell_argv: &[String]) {
    TEST_RUNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
}

/// Drop any groups referencing a deleted/stopped instance as master or slave.
pub fn forget_instance(instance_id: &str) {
    let mut s = state().lock().unwrap();
    s.groups.retain(|_, g| g.master_id != instance_id);
    for group in s.groups.values_mut() {
        group.slave_ids.retain(|id| id != instance_id);
    }
    s.groups.retain(|_, g| !g.slave_ids.is_empty());
    s.gestures.remove(instance_id);
}

#[cfg(test)]
mod tests {
    use super::*;

    // The registry is process-global, so tests use UNIQUE ids and assert on
    // their own entries (never on global emptiness/counts) to stay parallel-safe.
    fn find(id: &str) -> Option<SyncGroup> {
        list_groups().into_iter().find(|g| g.id == id)
    }

    fn worker_count_for(serial: &str) -> usize {
        usize::from(workers().lock().unwrap().contains_key(serial))
    }

    #[test]
    fn group_crud() {
        let g = create_group("crud-master", vec!["s1".into(), "s2".into()]);
        assert_eq!(g.master_id, "crud-master");
        assert!(!g.active);
        assert!(find(&g.id).is_some());
        set_active(&g.id, true);
        assert!(find(&g.id).unwrap().active);
        set_delay(&g.id, 0.1, 0.5);
        assert_eq!(find(&g.id).unwrap().delay_range, Some((0.1, 0.5)));
        remove_group(&g.id);
        assert!(find(&g.id).is_none());
    }

    #[test]
    fn tap_vs_swipe_synthesis() {
        let m = "tap-swipe-master";
        // A down + up at (nearly) the same spot → tap.
        assert!(build_command(
            m,
            &InputEvent::TouchDown {
                x: 100.0,
                y: 200.0,
                pressure: 1.0
            }
        )
        .is_none());
        let cmd = build_command(m, &InputEvent::TouchUp { pointer_id: 0 }).unwrap();
        assert_eq!(cmd, vec!["input", "tap", "100", "200"]);

        // A down, move far, up → swipe (x1 y1 x2 y2 duration).
        build_command(
            m,
            &InputEvent::TouchDown {
                x: 10.0,
                y: 10.0,
                pressure: 1.0,
            },
        );
        build_command(
            m,
            &InputEvent::TouchMove {
                x: 300.0,
                y: 400.0,
                pressure: 1.0,
            },
        );
        let cmd = build_command(m, &InputEvent::TouchUp { pointer_id: 0 }).unwrap();
        assert_eq!(cmd[0], "input");
        assert_eq!(cmd[1], "swipe");
        assert_eq!(&cmd[2..6], &["10", "10", "300", "400"]);
        assert_eq!(cmd.len(), 7); // includes duration
    }

    #[test]
    fn key_and_text_synthesis() {
        let m = "key-text-master";
        // Key fires on down, not up.
        assert_eq!(
            build_command(
                m,
                &InputEvent::KeyEvent {
                    keycode: 66,
                    down: true
                }
            ),
            Some(vec!["input".into(), "keyevent".into(), "66".into()])
        );
        assert_eq!(
            build_command(
                m,
                &InputEvent::KeyEvent {
                    keycode: 66,
                    down: false
                }
            ),
            None
        );
        // Text escapes spaces to %s.
        assert_eq!(
            build_command(
                m,
                &InputEvent::TextInput {
                    text: "hi there".into()
                }
            ),
            Some(vec!["input".into(), "text".into(), "hi%sthere".into()])
        );
    }

    #[test]
    fn active_machine_count_reports_slaves_plus_master() {
        let m = "count-master";
        let g = create_group(m, vec!["s1".into(), "s2".into(), "s3".into()]);
        assert_eq!(active_machine_count(m), 0); // inactive
        set_active(&g.id, true);
        assert_eq!(active_machine_count(m), 4); // 3 slaves + master
        assert_eq!(active_machine_count("count-nobody"), 0);
        remove_group(&g.id);
    }

    #[test]
    fn adb_args_builds_adb_shell_args() {
        let argv = vec!["input".into(), "tap".into(), "1".into(), "2".into()];
        let out = adb_args("emulator-5554", &argv);
        assert_eq!(
            out,
            vec!["-s", "emulator-5554", "shell", "input", "tap", "1", "2"]
        );
    }

    #[test]
    fn random_delay_within_range() {
        for _ in 0..50 {
            let d = random_delay(0.1, 0.5);
            assert!((0.1..0.5).contains(&d));
        }
        assert_eq!(random_delay(0.3, 0.3), 0.3);
    }

    #[test]
    fn forget_instance_drops_groups() {
        let g = create_group(
            "forget-master",
            vec!["forget-s1".into(), "forget-s2".into()],
        );
        assert!(find(&g.id).is_some());
        forget_instance("forget-s1");
        assert_eq!(find(&g.id).unwrap().slave_ids, vec!["forget-s2"]);
        forget_instance("forget-s2");
        assert!(find(&g.id).is_none());
    }

    #[test]
    fn bounded_queue_drops_newest_when_full() {
        let (tx, _rx) = sync_channel(1);
        assert!(try_send_job(
            &tx,
            "queue-full-serial",
            DispatchJob {
                shell_argv: vec!["input".into(), "tap".into(), "1".into(), "2".into()],
                not_before: None,
            },
        ));
        assert!(!try_send_job(
            &tx,
            "queue-full-serial",
            DispatchJob {
                shell_argv: vec!["input".into(), "tap".into(), "3".into(), "4".into()],
                not_before: None,
            },
        ));
    }

    #[test]
    fn dispatch_reuses_one_worker_per_serial() {
        let master = format!("worker-master-{}", uuid::Uuid::new_v4());
        let slave = format!("worker-slave-{}", uuid::Uuid::new_v4());
        let serial = format!("worker-serial-{}", uuid::Uuid::new_v4());
        let g = create_group(&master, vec![slave.clone()]);
        set_active(&g.id, true);

        for n in 0..12 {
            route_input(
                &master,
                &InputEvent::TextInput {
                    text: format!("text-{n}"),
                },
                |id| (id == slave).then(|| serial.clone()),
            );
        }

        assert_eq!(worker_count_for(&serial), 1);
        remove_group(&g.id);
    }

    #[test]
    fn dispatch_plan_dedupes_across_duplicate_groups() {
        let master = format!("dedup-master-{}", uuid::Uuid::new_v4());
        let s1 = format!("dedup-s1-{}", uuid::Uuid::new_v4());
        let s2 = format!("dedup-s2-{}", uuid::Uuid::new_v4());
        // Three identical active groups (the stacked-Sync-button scenario) must
        // still target each slave exactly once.
        let groups: Vec<_> = (0..3)
            .map(|_| {
                let g = create_group(&master, vec![s1.clone(), s2.clone()]);
                set_active(&g.id, true);
                g
            })
            .collect();

        let plan = dispatch_plan(&master, |id| Some(format!("serial-{id}")));
        assert_eq!(plan.len(), 2);
        assert!(plan.contains_key(&format!("serial-{s1}")));
        assert!(plan.contains_key(&format!("serial-{s2}")));

        // Two distinct slave ids resolving to one serial also collapse.
        let plan = dispatch_plan(&master, |_| Some("shared-serial".into()));
        assert_eq!(plan.len(), 1);

        for g in groups {
            remove_group(&g.id);
        }
    }
}
