//! Performance profile, engine thread/hash budget and the lease manager that shares the
//! thread budget between simultaneously running engines.

use crate::hw::{self, HwInfo};
use std::cell::Cell;
use std::sync::{Arc, Condvar, Mutex, OnceLock, RwLock};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Profile {
    Light,
    Balanced,
    Max,
    Custom,
}

impl Profile {
    pub fn as_str(self) -> &'static str {
        match self {
            Profile::Light => "light",
            Profile::Balanced => "balanced",
            Profile::Max => "max",
            Profile::Custom => "custom",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Profile::Light => "Light",
            Profile::Balanced => "Balanced",
            Profile::Max => "Max",
            Profile::Custom => "Custom",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "light" => Some(Profile::Light),
            "balanced" => Some(Profile::Balanced),
            "max" => Some(Profile::Max),
            "custom" => Some(Profile::Custom),
            _ => None,
        }
    }
}

/// User-chosen performance settings (persisted by the app in its settings table).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PerfSettings {
    pub profile: Profile,
    pub custom_threads: usize,
    pub gpu_enabled: bool,
    /// lc0 backend override (`None` = automatic).
    pub gpu_backend: Option<String>,
}

impl Default for PerfSettings {
    fn default() -> Self {
        Self {
            profile: Profile::Balanced,
            custom_threads: 4,
            gpu_enabled: false,
            gpu_backend: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Total Stockfish search threads all engines together may use.
    pub threads: usize,
    /// Total hash (MiB) all engines together may use.
    pub hash_mb: usize,
}

/// Highest thread count any profile may use: all logical cores but one (kept for the UI).
pub fn max_threads(logical_cores: usize) -> usize {
    logical_cores.saturating_sub(1).max(1)
}

/// Pure budget computation.
pub fn compute_budget(
    logical_cores: usize,
    available_ram_mb: u64,
    profile: Profile,
    custom_threads: usize,
) -> Budget {
    let cap = max_threads(logical_cores);
    let threads = match profile {
        Profile::Light => {
            if logical_cores >= 4 {
                2
            } else {
                1
            }
        }
        Profile::Balanced => (logical_cores / 2).max(1),
        Profile::Max => cap,
        Profile::Custom => custom_threads.max(1),
    }
    .min(cap);
    // (fraction of available RAM, hard cap in MiB)
    let (div, cap_mb) = match profile {
        Profile::Light => (32, 64),
        Profile::Balanced => (16, 512),
        Profile::Max => (8, 2048),
        Profile::Custom => (12, 1024),
    };
    let hash_mb = ((available_ram_mb / div).min(cap_mb) / 16 * 16).max(16) as usize;
    Budget { threads, hash_mb }
}

pub fn budget_for(hw: &HwInfo, s: &PerfSettings, ram_mb: u64) -> Budget {
    compute_budget(hw.logical_cores, ram_mb, s.profile, s.custom_threads)
}

/// What an engine is used for; decides how much of the thread budget it asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineRole {
    /// Short one-off checks (endgame/puzzle validation, quick eval refresh).
    Quick,
    /// Long-lived live analysis.
    Analysis,
    /// Reviewing one game while you wait: asks for the whole budget (the pool still
    /// only grants what other engines leave free).
    Review,
    /// The opponent bot during a game.
    Bot,
    /// One worker of a parallel batch analysis, with its exact thread count.
    Batch { threads: usize },
}

impl EngineRole {
    /// Threads this role asks for out of a total budget of `cap`.
    pub fn wanted_threads(self, cap: usize) -> usize {
        let cap = cap.max(1);
        match self {
            EngineRole::Analysis => (cap * 3).div_ceil(5),
            EngineRole::Review => cap,
            EngineRole::Bot | EngineRole::Quick => cap.div_ceil(4),
            EngineRole::Batch { threads } => threads.max(1),
        }
        .clamp(1, cap)
    }

    /// Batch workers leave this many threads free for interactive engines.
    fn reserve(self, cap: usize) -> usize {
        match self {
            EngineRole::Batch { .. } => cap / 2,
            _ => 0,
        }
    }
}

/// Number of parallel batch workers and the threads each should use.
pub fn plan_batch_workers(cap_threads: usize, games: usize, max_workers: usize) -> (usize, usize) {
    let cap = cap_threads.max(1);
    let workers = cap.min(games.max(1)).min(max_workers.max(1));
    (workers, (cap / workers).max(1))
}

#[derive(Debug)]
struct PoolState {
    cap: usize,
    in_use: usize,
}

/// Counting pool of engine threads; the global instance is [`global_pool`].
pub struct ThreadPool {
    state: Mutex<PoolState>,
    cv: Condvar,
}

impl ThreadPool {
    pub fn new(cap: usize) -> Self {
        Self {
            state: Mutex::new(PoolState {
                cap: cap.max(1),
                in_use: 0,
            }),
            cv: Condvar::new(),
        }
    }

    pub fn set_cap(&self, cap: usize) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.cap = cap.max(1);
        self.cv.notify_all();
    }

    pub fn cap(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).cap
    }

    pub fn in_use(&self) -> usize {
        self.state.lock().unwrap_or_else(|e| e.into_inner()).in_use
    }

    /// Take up to `want` threads while leaving `reserve` free. Waits up to `timeout` for at
    /// least one. If nothing frees up the caller still gets one thread (`over_cap`), so the
    /// UI never deadlocks; this can exceed the cap by one thread per starved engine.
    pub fn acquire(
        self: &Arc<Self>,
        want: usize,
        reserve: usize,
        timeout: Duration,
    ) -> ThreadLease {
        let want = want.max(1);
        let deadline = Instant::now() + timeout;
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let free = s.cap.saturating_sub(s.in_use).saturating_sub(reserve);
            if free >= 1 {
                let granted = free.min(want);
                s.in_use += granted;
                return ThreadLease {
                    pool: Some(self.clone()),
                    granted,
                    over_cap: false,
                };
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return ThreadLease {
                    pool: None,
                    granted: 1,
                    over_cap: true,
                };
            }
            let (guard, _) = self
                .cv
                .wait_timeout(s, left)
                .unwrap_or_else(|e| e.into_inner());
            s = guard;
        }
    }

    fn release(&self, n: usize) {
        let mut s = self.state.lock().unwrap_or_else(|e| e.into_inner());
        s.in_use = s.in_use.saturating_sub(n);
        self.cv.notify_all();
    }
}

/// Threads reserved from the pool; released on drop.
pub struct ThreadLease {
    pool: Option<Arc<ThreadPool>>,
    granted: usize,
    over_cap: bool,
}

impl ThreadLease {
    pub fn threads(&self) -> usize {
        self.granted
    }
    pub fn over_cap(&self) -> bool {
        self.over_cap
    }
}

impl Drop for ThreadLease {
    fn drop(&mut self) {
        if let Some(p) = self.pool.take() {
            p.release(self.granted);
        }
    }
}

impl std::fmt::Debug for ThreadLease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ThreadLease({})", self.granted)
    }
}

static POOL: OnceLock<Arc<ThreadPool>> = OnceLock::new();
static SETTINGS: RwLock<Option<PerfSettings>> = RwLock::new(None);

pub fn global_pool() -> &'static Arc<ThreadPool> {
    POOL.get_or_init(|| Arc::new(ThreadPool::new(current_budget().threads)))
}

pub fn settings() -> PerfSettings {
    SETTINGS
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()
}

/// Apply new settings (also resizes the global thread pool).
pub fn set_settings(s: PerfSettings) {
    *SETTINGS.write().unwrap_or_else(|e| e.into_inner()) = Some(s);
    if let Some(pool) = POOL.get() {
        pool.set_cap(current_budget().threads);
    }
}

/// Budget for the current settings. Blocks on hardware detection the first time; use
/// [`current_budget_nonblocking`] from UI code.
pub fn current_budget() -> Budget {
    let hw = hw::get_blocking();
    budget_for(hw, &settings(), hw::available_ram_now_mb())
}

/// Same as [`current_budget`] but uses the CPU-only fallback until detection finishes.
pub fn current_budget_nonblocking() -> Budget {
    match hw::cached() {
        Some(hw) => budget_for(hw, &settings(), hw::available_ram_now_mb()),
        None => {
            let hw = HwInfo::fallback();
            budget_for(&hw, &settings(), hw.available_ram_mb)
        }
    }
}

thread_local! {
    static ROLE_OVERRIDE: Cell<Option<EngineRole>> = const { Cell::new(None) };
}

/// Run `f` with every `StockfishEngine::new` on this thread using `role`.
pub fn with_role<T>(role: EngineRole, f: impl FnOnce() -> T) -> T {
    struct Reset(Option<EngineRole>);
    impl Drop for Reset {
        fn drop(&mut self) {
            ROLE_OVERRIDE.with(|c| c.set(self.0));
        }
    }
    let prev = ROLE_OVERRIDE.with(|c| c.replace(Some(role)));
    let _reset = Reset(prev);
    f()
}

pub fn role_override() -> Option<EngineRole> {
    ROLE_OVERRIDE.with(|c| c.get())
}

/// Lease threads for `role` from the global pool and compute the Hash (MiB) to use.
pub fn lease_for(role: EngineRole) -> (ThreadLease, usize) {
    let budget = current_budget();
    let pool = global_pool();
    let lease = pool.acquire(
        role.wanted_threads(budget.threads),
        role.reserve(budget.threads),
        Duration::from_millis(1500),
    );
    let hash = hash_for(budget, lease.threads());
    (lease, hash)
}

/// An engine's share of the total hash, proportional to its threads.
pub fn hash_for(budget: Budget, threads: usize) -> usize {
    (budget.hash_mb * threads.max(1) / budget.threads.max(1)).clamp(16, budget.hash_mb.max(16))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profiles_on_16_threads() {
        let ram = 15_000;
        assert_eq!(compute_budget(16, ram, Profile::Light, 0).threads, 2);
        assert_eq!(compute_budget(16, ram, Profile::Balanced, 0).threads, 8);
        assert_eq!(compute_budget(16, ram, Profile::Max, 0).threads, 15);
        assert_eq!(compute_budget(16, ram, Profile::Custom, 6).threads, 6);
        assert_eq!(compute_budget(16, ram, Profile::Custom, 99).threads, 15);
        assert_eq!(compute_budget(16, ram, Profile::Custom, 0).threads, 1);
    }

    #[test]
    fn small_machines_keep_one_core_for_ui() {
        assert_eq!(compute_budget(1, 2000, Profile::Max, 0).threads, 1);
        assert_eq!(compute_budget(2, 2000, Profile::Max, 0).threads, 1);
        assert_eq!(compute_budget(2, 2000, Profile::Light, 0).threads, 1);
        assert_eq!(compute_budget(4, 2000, Profile::Balanced, 0).threads, 2);
        assert_eq!(compute_budget(4, 2000, Profile::Max, 0).threads, 3);
    }

    #[test]
    fn hash_scales_with_ram_and_is_capped() {
        assert_eq!(compute_budget(8, 15_000, Profile::Balanced, 0).hash_mb, 512);
        assert_eq!(compute_budget(8, 15_000, Profile::Light, 0).hash_mb, 64);
        assert_eq!(compute_budget(8, 15_000, Profile::Max, 0).hash_mb, 1872);
        assert_eq!(compute_budget(8, 64_000, Profile::Max, 0).hash_mb, 2048);
        assert_eq!(compute_budget(8, 500, Profile::Balanced, 0).hash_mb, 16);
    }

    #[test]
    fn role_shares() {
        assert_eq!(EngineRole::Analysis.wanted_threads(8), 5);
        assert_eq!(EngineRole::Review.wanted_threads(14), 14);
        assert_eq!(EngineRole::Bot.wanted_threads(8), 2);
        assert_eq!(EngineRole::Analysis.wanted_threads(1), 1);
        assert_eq!(EngineRole::Batch { threads: 99 }.wanted_threads(4), 4);
    }

    #[test]
    fn batch_worker_plan() {
        assert_eq!(plan_batch_workers(8, 20, 4), (4, 2));
        assert_eq!(plan_batch_workers(8, 2, 4), (2, 4));
        assert_eq!(plan_batch_workers(1, 10, 4), (1, 1));
        assert_eq!(plan_batch_workers(15, 100, 15), (15, 1));
    }

    #[test]
    fn pool_never_exceeds_cap_and_releases() {
        let pool = Arc::new(ThreadPool::new(8));
        let a = pool.acquire(5, 0, Duration::from_millis(10));
        let b = pool.acquire(5, 0, Duration::from_millis(10));
        assert_eq!((a.threads(), b.threads()), (5, 3));
        assert_eq!(pool.in_use(), 8);
        let c = pool.acquire(2, 0, Duration::from_millis(20));
        assert!(c.over_cap());
        assert_eq!(pool.in_use(), 8);
        drop(a);
        assert_eq!(pool.in_use(), 3);
        // batch workers leave `reserve` free
        let d = pool.acquire(8, 4, Duration::from_millis(10));
        assert_eq!(d.threads(), 1);
        drop((b, c, d));
        assert_eq!(pool.in_use(), 0);
    }

    #[test]
    fn pool_waiter_wakes_on_release() {
        let pool = Arc::new(ThreadPool::new(2));
        let a = pool.acquire(2, 0, Duration::from_millis(10));
        let p2 = pool.clone();
        let t = std::thread::spawn(move || p2.acquire(1, 0, Duration::from_secs(5)).threads());
        std::thread::sleep(Duration::from_millis(50));
        drop(a);
        assert_eq!(t.join().unwrap(), 1);
    }

    #[test]
    fn role_override_scopes() {
        assert_eq!(role_override(), None);
        with_role(EngineRole::Bot, || {
            assert_eq!(role_override(), Some(EngineRole::Bot));
        });
        assert_eq!(role_override(), None);
    }

    #[test]
    fn profile_parse_roundtrip() {
        for p in [
            Profile::Light,
            Profile::Balanced,
            Profile::Max,
            Profile::Custom,
        ] {
            assert_eq!(Profile::parse(p.as_str()), Some(p));
        }
        assert_eq!(Profile::parse("x"), None);
    }
}
