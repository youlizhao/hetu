//! Adaptive cache shutdown. Every cache call site has a gate that switches its cache off when
//! the measured hit rate stays below the break-even rate h* (the rate at which caching costs as
//! much as it saves), and keeps probing a hash-sampled subset of keys while off so it can switch
//! the cache back on.
//!
//! States: WARMUP -> ON <-> OFF. WARMUP and ON use the cache for every key; OFF bypasses it
//! except for probe keys, which keep using it so the subset's hit rate estimates the full one.

use crossbeam::utils::CachePadded;
use once_cell::sync::Lazy;
use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::Mutex;

pub const GATES: usize = 8;

/// Gate per cache call site, in the order of `layer_cache::CACHE_NAMES` (index = hit counter index).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Gate {
    L1,
    L2Encode,
    L2CalHit,
    L2Merge,
    L3AndRelevance,
    L3And,
    L3Or,
    /// L3_NOT cache plus the global-table insert of NOT results (see `LayerCache::l2_cal_hit`).
    NotMode,
}

pub const ALL: [Gate; GATES] = [
    Gate::L1,
    Gate::L2Encode,
    Gate::L2CalHit,
    Gate::L2Merge,
    Gate::L3AndRelevance,
    Gate::L3And,
    Gate::L3Or,
    Gate::NotMode,
];

pub const GATE_NAMES: [&str; GATES] = [
    "L1_COMPLETE_RULE",
    "L2_ENCODE_RULE",
    "L2_CAL_HIT",
    "L2_MERGE_PORT_SPACE",
    "L3_AND_RELEVANCE",
    "L3_AND",
    "L3_OR",
    "L3_NOT",
];

const WARMUP: u8 = 0;
const ON: u8 = 1;
const OFF: u8 = 2;

/// How one call uses its cache.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Use {
    /// Gate on: look up and put as usual.
    Full,
    /// Gate off, but the key is in the probe subset: look up and put to keep estimating.
    Probe,
    /// Gate off: compute directly, never touch the cache.
    Bypass,
}

impl Use {
    pub fn cached(self) -> bool {
        self != Use::Bypass
    }
}

/// Per-call costs sampled for the break-even rate.
#[derive(Clone, Copy)]
pub enum Cost {
    Lookup,
    /// Serving a hit after the lookup (reading the result back from the table).
    Hit,
    /// A miss with the cache on (for NotMode: NOT plus the global-table insert).
    Compute,
    Put,
    /// One call with the cache off. Same as `Compute` except for NotMode (temporary `not()`).
    Off,
}

const COSTS: usize = 5;
/// Samples needed before a cost average is trusted.
const MIN_SAMPLES: u64 = 8;
const EWMA_WEIGHT: f64 = 0.3;
/// Consecutive windows a condition must hold before switching.
const CONFIRM_WINDOWS: u32 = 2;
const WARMUP_WINDOWS: u32 = 2;
/// One call in this many is timed.
const SAMPLE_EVERY: u32 = 1024;

struct Config {
    enabled: bool,
    window: u64,
    flush: u64,
    probe: u64,
    probe_window: u64,
    alpha_off: f64,
    alpha_on: f64,
    forced: [Option<u8>; GATES],
}

fn env_or<T: std::str::FromStr>(name: &str, default: T) -> T {
    std::env::var(name)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(default)
}

impl Config {
    fn from_env() -> Self {
        let mut forced = [None; GATES];
        // e.g. HETU_GATE_FORCE=NOT=off,L3_AND=on
        if let Ok(spec) = std::env::var("HETU_GATE_FORCE") {
            for item in spec.split(',').filter(|s| !s.is_empty()) {
                let (name, value) = item
                    .split_once('=')
                    .expect("HETU_GATE_FORCE: expected NAME=on|off");
                let name = if name == "NOT" { "L3_NOT" } else { name };
                let gate = GATE_NAMES
                    .iter()
                    .position(|&n| n == name)
                    .unwrap_or_else(|| panic!("HETU_GATE_FORCE: unknown gate {}", name));
                forced[gate] = Some(match value {
                    "on" => ON,
                    "off" => OFF,
                    _ => panic!("HETU_GATE_FORCE: {} must be on or off", name),
                });
            }
        }
        let window: u64 = env_or("HETU_GATE_WINDOW", 8192);
        Config {
            enabled: std::env::var("HETU_GATE").map_or(true, |v| v != "0"),
            window,
            flush: env_or("HETU_GATE_FLUSH", 128),
            probe: env_or("HETU_GATE_PROBE", 256),
            probe_window: env_or("HETU_GATE_PROBE_WINDOW", 2048),
            alpha_off: env_or("HETU_GATE_ALPHA_OFF", 0.7),
            alpha_on: env_or("HETU_GATE_ALPHA_ON", 1.5),
            forced,
        }
    }

    fn miss_streak_limit(&self) -> u64 {
        3 * self.window
    }
}

static CONFIG: Lazy<Config> = Lazy::new(Config::from_env);

/// Totals flushed from the threads. Lookups made while on and probe lookups are kept apart
/// because each feeds a different window.
struct Shared {
    lookups: AtomicU64,
    hits: AtomicU64,
    probe_lookups: AtomicU64,
    probe_hits: AtomicU64,
    bypassed: AtomicU64,
    miss_streak: AtomicU64,
    cost_ns: [AtomicU64; COSTS],
    cost_n: [AtomicU64; COSTS],
}

impl Shared {
    const fn new() -> Self {
        Shared {
            lookups: AtomicU64::new(0),
            hits: AtomicU64::new(0),
            probe_lookups: AtomicU64::new(0),
            probe_hits: AtomicU64::new(0),
            bypassed: AtomicU64::new(0),
            miss_streak: AtomicU64::new(0),
            cost_ns: [const { AtomicU64::new(0) }; COSTS],
            cost_n: [const { AtomicU64::new(0) }; COSTS],
        }
    }
}

/// Window bookkeeping, touched only by the thread that evaluates the gate.
struct Eval {
    seen_lookups: u64,
    seen_hits: u64,
    seen_probe_lookups: u64,
    seen_probe_hits: u64,
    seen_cost_ns: [u64; COSTS],
    seen_cost_n: [u64; COSTS],
    cost_samples: [u64; COSTS],
    ewma: [Option<f64>; COSTS],
    warmup_left: u32,
    below: u32,
    above: u32,
    h_star: Option<f64>,
}

impl Eval {
    const fn new() -> Self {
        Eval {
            seen_lookups: 0,
            seen_hits: 0,
            seen_probe_lookups: 0,
            seen_probe_hits: 0,
            seen_cost_ns: [0; COSTS],
            seen_cost_n: [0; COSTS],
            cost_samples: [0; COSTS],
            ewma: [None; COSTS],
            warmup_left: WARMUP_WINDOWS,
            below: 0,
            above: 0,
            h_star: None,
        }
    }
}

static STATE: [AtomicU8; GATES] = [const { AtomicU8::new(WARMUP) }; GATES];
static SHARED: [CachePadded<Shared>; GATES] = [
    CachePadded::new(Shared::new()),
    CachePadded::new(Shared::new()),
    CachePadded::new(Shared::new()),
    CachePadded::new(Shared::new()),
    CachePadded::new(Shared::new()),
    CachePadded::new(Shared::new()),
    CachePadded::new(Shared::new()),
    CachePadded::new(Shared::new()),
];
static EVAL: [Mutex<Eval>; GATES] = [
    Mutex::new(Eval::new()),
    Mutex::new(Eval::new()),
    Mutex::new(Eval::new()),
    Mutex::new(Eval::new()),
    Mutex::new(Eval::new()),
    Mutex::new(Eval::new()),
    Mutex::new(Eval::new()),
    Mutex::new(Eval::new()),
];
/// Bumped by `reset`, so counts a thread still holds from the previous run are dropped.
static EPOCH: AtomicU64 = AtomicU64::new(0);
/// Clears the cache behind a gate when it switches off.
static ON_OFF: Mutex<Option<fn(Gate)>> = Mutex::new(None);

#[derive(Default, Clone, Copy)]
struct LocalGate {
    lookups: u64,
    hits: u64,
    probe_lookups: u64,
    probe_hits: u64,
    bypassed: u64,
    /// Misses since this thread's last hit made while on.
    trailing_misses: u64,
    cost_ns: [u64; COSTS],
    cost_n: [u64; COSTS],
}

impl LocalGate {
    fn pending(&self) -> u64 {
        self.lookups + self.probe_lookups + self.bypassed
    }
}

struct Local {
    epoch: u64,
    tick: u32,
    gates: [LocalGate; GATES],
}

thread_local! {
    static LOCAL: RefCell<Local> = RefCell::new(Local {
        epoch: 0,
        tick: 0,
        gates: [LocalGate::default(); GATES],
    });
}

fn with_local<R>(f: impl FnOnce(&mut Local) -> R) -> R {
    LOCAL.with(|local| {
        let mut local = local.borrow_mut();
        let epoch = EPOCH.load(Ordering::Relaxed);
        if local.epoch != epoch {
            local.epoch = epoch;
            local.gates = [LocalGate::default(); GATES];
        }
        f(&mut local)
    })
}

/// Starts a new run: every gate back to WARMUP (or its forced state), counters cleared.
/// `on_off` clears the cache behind a gate when it switches off.
pub fn reset(on_off: fn(Gate)) {
    EPOCH.fetch_add(1, Ordering::SeqCst);
    for g in 0..GATES {
        let state = CONFIG.forced[g].unwrap_or(WARMUP);
        STATE[g].store(state, Ordering::SeqCst);
        let shared = &SHARED[g];
        for counter in [
            &shared.lookups,
            &shared.hits,
            &shared.probe_lookups,
            &shared.probe_hits,
            &shared.bypassed,
            &shared.miss_streak,
        ] {
            counter.store(0, Ordering::SeqCst);
        }
        for c in 0..COSTS {
            shared.cost_ns[c].store(0, Ordering::SeqCst);
            shared.cost_n[c].store(0, Ordering::SeqCst);
        }
        *EVAL[g].lock().unwrap() = Eval::new();
    }
    *ON_OFF.lock().unwrap() = Some(on_off);
}

/// Decides how this call uses the cache. `key_hash` (the cache's own key hash) is only
/// computed while the gate is off, to pick probe keys.
#[inline]
pub fn decide(gate: Gate, key_hash: impl FnOnce() -> u64) -> Use {
    if !CONFIG.enabled {
        return Use::Full;
    }
    let g = gate as usize;
    if STATE[g].load(Ordering::Relaxed) != OFF {
        return Use::Full;
    }
    if CONFIG.forced[g].is_none() && (key_hash() >> 32) % CONFIG.probe == 0 {
        Use::Probe
    } else {
        Use::Bypass
    }
}

/// Counts one call; `hit` is ignored for `Bypass`.
#[inline]
pub fn record(gate: Gate, used: Use, hit: bool) {
    if !CONFIG.enabled {
        return;
    }
    let g = gate as usize;
    let flush = with_local(|local| {
        let lg = &mut local.gates[g];
        match used {
            Use::Full => {
                lg.lookups += 1;
                if hit {
                    lg.hits += 1;
                    lg.trailing_misses = 0;
                } else {
                    lg.trailing_misses += 1;
                }
            }
            Use::Probe => {
                lg.probe_lookups += 1;
                lg.probe_hits += u64::from(hit);
            }
            Use::Bypass => lg.bypassed += 1,
        }
        if lg.pending() < CONFIG.flush {
            return None;
        }
        let batch = *lg;
        *lg = LocalGate {
            trailing_misses: lg.trailing_misses,
            ..LocalGate::default()
        };
        Some(batch)
    });
    if let Some(batch) = flush {
        flush_batch(gate, batch);
    }
}

/// True for one call in `SAMPLE_EVERY`: the caller then times its costs with `add_cost`.
#[inline]
pub fn sample() -> bool {
    if !CONFIG.enabled {
        return false;
    }
    with_local(|local| {
        local.tick += 1;
        if local.tick >= SAMPLE_EVERY {
            local.tick = 0;
            true
        } else {
            false
        }
    })
}

/// Adds one timed sample; flushed together with the call counts.
pub fn add_cost(gate: Gate, cost: Cost, ns: u64) {
    if !CONFIG.enabled {
        return;
    }
    with_local(|local| {
        let lg = &mut local.gates[gate as usize];
        lg.cost_ns[cost as usize] += ns;
        lg.cost_n[cost as usize] += 1;
    });
}

fn flush_batch(gate: Gate, batch: LocalGate) {
    let g = gate as usize;
    let shared = &SHARED[g];
    let add = |counter: &AtomicU64, by: u64| {
        if by == 0 {
            counter.load(Ordering::Relaxed)
        } else {
            counter.fetch_add(by, Ordering::Relaxed) + by
        }
    };
    let window = CONFIG.window;
    let crossed = |total: u64, by: u64, every: u64| by > 0 && (total - by) / every != total / every;

    let lookups = add(&shared.lookups, batch.lookups);
    add(&shared.hits, batch.hits);
    let probe_lookups = add(&shared.probe_lookups, batch.probe_lookups);
    add(&shared.probe_hits, batch.probe_hits);
    add(&shared.bypassed, batch.bypassed);
    for c in 0..COSTS {
        add(&shared.cost_ns[c], batch.cost_ns[c]);
        add(&shared.cost_n[c], batch.cost_n[c]);
    }
    // Approximate global miss streak: a batch without hits extends it, otherwise it restarts
    // from the misses after this thread's last hit.
    let streak = if batch.lookups == 0 {
        shared.miss_streak.load(Ordering::Relaxed)
    } else if batch.hits == 0 {
        shared
            .miss_streak
            .fetch_add(batch.lookups, Ordering::Relaxed)
            + batch.lookups
    } else {
        shared
            .miss_streak
            .store(batch.trailing_misses, Ordering::Relaxed);
        batch.trailing_misses
    };

    let due = crossed(lookups, batch.lookups, window)
        || crossed(probe_lookups, batch.probe_lookups, CONFIG.probe_window)
        || streak >= CONFIG.miss_streak_limit();
    if due && CONFIG.forced[g].is_none() {
        // Whoever holds the lock is already evaluating; the next crossing retries.
        if let Ok(mut eval) = EVAL[g].try_lock() {
            evaluate(gate, &mut eval);
        }
    }
}

/// Folds the costs sampled since the last evaluation into the averages and recomputes h*:
/// caching wins when lookup + h·hit + (1−h)(compute + put) < off, i.e. h > h*.
fn update_costs(gate: Gate, eval: &mut Eval) {
    let shared = &SHARED[gate as usize];
    for c in 0..COSTS {
        let ns = shared.cost_ns[c].load(Ordering::Relaxed);
        let n = shared.cost_n[c].load(Ordering::Relaxed);
        let (dns, dn) = (ns - eval.seen_cost_ns[c], n - eval.seen_cost_n[c]);
        eval.seen_cost_ns[c] = ns;
        eval.seen_cost_n[c] = n;
        if dn == 0 {
            continue;
        }
        eval.cost_samples[c] += dn;
        let avg = dns as f64 / dn as f64;
        eval.ewma[c] = Some(match eval.ewma[c] {
            Some(prev) => (1.0 - EWMA_WEIGHT) * prev + EWMA_WEIGHT * avg,
            None => avg,
        });
    }
    let trusted = |c: Cost| {
        let c = c as usize;
        eval.ewma[c].filter(|_| eval.cost_samples[c] >= MIN_SAMPLES)
    };
    let off_cost = if gate == Gate::NotMode {
        Cost::Off
    } else {
        Cost::Compute
    };
    let (Some(lookup), Some(compute), Some(put), Some(off)) = (
        trusted(Cost::Lookup),
        trusted(Cost::Compute),
        trusted(Cost::Put),
        trusted(off_cost),
    ) else {
        return; // keep the previous h* until every cost has enough samples
    };
    let hit = trusted(Cost::Hit).unwrap_or(0.0);
    let saved_per_hit = compute + put - hit;
    eval.h_star = Some(if saved_per_hit <= 0.0 {
        1.0
    } else {
        ((lookup + put + compute - off) / saved_per_hit).clamp(0.0, 1.0)
    });
}

fn evaluate(gate: Gate, eval: &mut Eval) {
    let g = gate as usize;
    let shared = &SHARED[g];
    update_costs(gate, eval);
    let state = STATE[g].load(Ordering::Relaxed);
    let lookups = shared.lookups.load(Ordering::Relaxed);
    let hits = shared.hits.load(Ordering::Relaxed);
    let probe_lookups = shared.probe_lookups.load(Ordering::Relaxed);
    let probe_hits = shared.probe_hits.load(Ordering::Relaxed);
    let rate = |h: u64, l: u64| if l == 0 { 0.0 } else { h as f64 / l as f64 };

    match state {
        WARMUP | ON => {
            let (dl, dh) = (lookups - eval.seen_lookups, hits - eval.seen_hits);
            // The fast path still needs a break-even rate: early in a run a cache can miss for
            // a long stretch before its keys start repeating.
            let streak = shared.miss_streak.load(Ordering::Relaxed);
            if state == ON
                && streak >= CONFIG.miss_streak_limit()
                && eval.h_star.is_some_and(|h| h > 0.0)
            {
                switch(gate, eval, OFF);
                return;
            }
            if dl < CONFIG.window {
                return;
            }
            eval.seen_lookups = lookups;
            eval.seen_hits = hits;
            let h = rate(dh, dl);
            if state == WARMUP {
                eval.warmup_left = eval.warmup_left.saturating_sub(1);
                if eval.warmup_left == 0 {
                    switch(gate, eval, ON);
                }
                return;
            }
            let Some(h_star) = eval.h_star else { return };
            eval.below = if h < CONFIG.alpha_off * h_star {
                eval.below + 1
            } else {
                0
            };
            if eval.below >= CONFIRM_WINDOWS {
                switch(gate, eval, OFF);
            }
        }
        _ => {
            let (dl, dh) = (
                probe_lookups - eval.seen_probe_lookups,
                probe_hits - eval.seen_probe_hits,
            );
            if dl < CONFIG.probe_window {
                return;
            }
            eval.seen_probe_lookups = probe_lookups;
            eval.seen_probe_hits = probe_hits;
            let h = rate(dh, dl);
            let Some(h_star) = eval.h_star else { return };
            eval.above = if h > CONFIG.alpha_on * h_star {
                eval.above + 1
            } else {
                0
            };
            if eval.above >= CONFIRM_WINDOWS {
                // Back on through warmup: the cache only holds probe keys right now.
                switch(gate, eval, WARMUP);
            }
        }
    }
}

fn switch(gate: Gate, eval: &mut Eval, to: u8) {
    let g = gate as usize;
    let shared = &SHARED[g];
    // Restart every window from now so the next decision only sees the new state.
    eval.seen_lookups = shared.lookups.load(Ordering::Relaxed);
    eval.seen_hits = shared.hits.load(Ordering::Relaxed);
    eval.seen_probe_lookups = shared.probe_lookups.load(Ordering::Relaxed);
    eval.seen_probe_hits = shared.probe_hits.load(Ordering::Relaxed);
    eval.below = 0;
    eval.above = 0;
    if to == WARMUP {
        eval.warmup_left = WARMUP_WINDOWS;
    }
    shared.miss_streak.store(0, Ordering::Relaxed);
    STATE[g].store(to, Ordering::SeqCst);
    if to == OFF {
        if let Some(on_off) = *ON_OFF.lock().unwrap() {
            on_off(gate);
        }
    }
}
