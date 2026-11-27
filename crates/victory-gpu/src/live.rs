//! Live telemetry & on-the-fly hot-reload optimizer (inspired by Fritchii's
//! `nx2_debug_control.cpp` live switches).
//!
//! - Reads `%LOCALAPPDATA%\victory\live_tune.txt` once per second (1 `stat`
//!   call when unchanged; zero hot-path overhead) and updates lock-free
//!   `AtomicU64` overrides immediately without restarting or rebuilding.
//! - Writes a compact live snapshot every 2 seconds to
//!   `%LOCALAPPDATA%\victory\ram_census.txt` with FPS, frame breakdown, RAM,
//!   DXGI Local VRAM & Shared GPU memory, ReBAR status, per-owner memory
//!   buckets, zero-page trim stats, and active live overrides.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime};

/// Sentinel meaning "not overridden by `live_tune.txt` (use env/default)".
const UNSET: u64 = u64::MAX;

/// Live hot-reloadable overrides (lock-free relaxed reads on hot paths).
static TEXTURE_ROOM_PERCENT: AtomicU64 = AtomicU64::new(UNSET);
static TEXTURE_MAX: AtomicU64 = AtomicU64::new(UNSET);
static TEXTURE_BUDGET_MB: AtomicU64 = AtomicU64::new(UNSET);
static WINDOW_BUDGET_MB: AtomicU64 = AtomicU64::new(UNSET);
static WINDOWS_BAR_MB: AtomicU64 = AtomicU64::new(UNSET);
static CARD_WINDOWS_MB: AtomicU64 = AtomicU64::new(UNSET);
static BURY_LAG: AtomicU64 = AtomicU64::new(UNSET);
static RAM_IDLE_MS: AtomicU64 = AtomicU64::new(UNSET);
static PREFETCH_CAP_MB: AtomicU64 = AtomicU64::new(UNSET);
static VRAM_TARGET_PERCENT: AtomicU64 = AtomicU64::new(UNSET);
static BAR_VRAM_PERCENT: AtomicU64 = AtomicU64::new(UNSET);
static WIDE_SPIN_US: AtomicU64 = AtomicU64::new(UNSET);
static LAND_SPIN_US: AtomicU64 = AtomicU64::new(UNSET);
static GUARD_REST_US: AtomicU64 = AtomicU64::new(UNSET);
static GUARD_HOT_MS: AtomicU64 = AtomicU64::new(UNSET);
static LAND_SKIP: AtomicU64 = AtomicU64::new(UNSET);
static JOIN_PARTS: AtomicU64 = AtomicU64::new(UNSET);
static ASK_SPREAD: AtomicU64 = AtomicU64::new(UNSET);
static ASK_NORESET: AtomicU64 = AtomicU64::new(UNSET);
static ASK_EXACT: AtomicU64 = AtomicU64::new(UNSET);
static RELAY_KEEP_SNAPS: AtomicU64 = AtomicU64::new(UNSET);
static READ_ORACLE: AtomicU64 = AtomicU64::new(UNSET);
static SLOT_RECLAIM: AtomicU64 = AtomicU64::new(UNSET);
static BAR_BUFFERS_MB: AtomicU64 = AtomicU64::new(UNSET);
static PIPELINE_WORLD_WAIT_MS: AtomicU64 = AtomicU64::new(UNSET);
static UP_QUEUE_MODE: AtomicU64 = AtomicU64::new(UNSET);
/// Count of 1-second telemetry beats with active 3D rendering (`draws >= 1000`).
/// Once `>= 5`, initial loading and frame-0 lighting-table bakes have completed.
static WORLD_SETTLED_BEATS: AtomicU64 = AtomicU64::new(0);
/// Port #16: Hysteresis state for adaptive `VICTORY_UP_QUEUE=auto` (engages only
/// when `gpu_wait_ms >= 2.5 ms` for 3s so CPU-bound frames pay zero fence cost).
static GPU_BOUND_ACTIVE: AtomicBool = AtomicBool::new(false);
static GPU_BOUND_STREAK: AtomicU64 = AtomicU64::new(0);
static CPU_BOUND_STREAK: AtomicU64 = AtomicU64::new(0);

/// One-shot trigger requested via `zero_trim_now=1`, consumed by `xmem`.
static ZERO_TRIM_REQUESTED: AtomicBool = AtomicBool::new(false);
/// Cumulative bytes trimmed by `xmem`'s zero-page trimmer.
static ZERO_TRIMMED_BYTES: AtomicU64 = AtomicU64::new(0);

/// Latest frame-rate telemetry published by `Meter::frame` (scaled ×10 for
/// 0.1 precision without floats in atomics).
static LAST_FPS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_FRAME_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_DRAWS: AtomicU64 = AtomicU64::new(0);
static LAST_CPU_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_GPU_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_COPY_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_TEX_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_BACK_MS_X10: AtomicU64 = AtomicU64::new(0);
/// Per-stage X-ray breakdown of `cpu_prep_ms` (×10 ms/frame) + submissions/frame (×10).
static LAST_ASK_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_STALE_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_FRONT_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_SNAP_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_CARD_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_HEAPS_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_SUBS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_SNAP_MB_X10: AtomicU64 = AtomicU64::new(0);
static LAST_SNAP_BAR_MB_X10: AtomicU64 = AtomicU64::new(0);
static LAST_COPY_MB_X10: AtomicU64 = AtomicU64::new(0);
static LAST_REF_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_DEF_MS_X10: AtomicU64 = AtomicU64::new(0);
static LAST_PRE_MS_X10: AtomicU64 = AtomicU64::new(0);

static START_TIME: OnceLock<Instant> = OnceLock::new();
static LAST_MTIME: Mutex<Option<SystemTime>> = Mutex::new(None);
static TUNE_REVISION: AtomicU64 = AtomicU64::new(0);

fn victory_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("victory"))
}

fn opt(atom: &AtomicU64) -> Option<u64> {
    let v = atom.load(Ordering::Relaxed);
    (v != UNSET).then_some(v)
}

pub(crate) fn texture_room_percent() -> Option<u64> {
    opt(&TEXTURE_ROOM_PERCENT).map(|v| v.clamp(50, 97))
}

pub(crate) fn texture_max() -> Option<u64> {
    opt(&TEXTURE_MAX)
}

pub(crate) fn texture_budget_bytes() -> Option<u64> {
    opt(&TEXTURE_BUDGET_MB).filter(|&v| v > 0).map(|v| v << 20)
}

pub(crate) fn window_budget_override() -> Option<Option<u64>> {
    opt(&WINDOW_BUDGET_MB).map(|v| (v > 0).then_some(v << 20))
}

pub(crate) fn windows_bar_bytes() -> Option<u64> {
    opt(&WINDOWS_BAR_MB).map(|v| v << 20)
}

pub(crate) fn card_windows_bytes() -> Option<u64> {
    opt(&CARD_WINDOWS_MB).map(|v| v << 20)
}

pub(crate) fn bury_lag() -> Option<u64> {
    opt(&BURY_LAG).map(|v| v.min(128))
}

pub(crate) fn ram_idle_ms() -> Option<u64> {
    opt(&RAM_IDLE_MS).map(|v| v.clamp(500, 300_000))
}

pub(crate) fn prefetch_cap_bytes() -> Option<u64> {
    opt(&PREFETCH_CAP_MB).filter(|&v| v > 0).map(|v| v << 20)
}

pub(crate) fn vram_target_percent() -> Option<u64> {
    opt(&VRAM_TARGET_PERCENT).map(|v| v.clamp(55, 92))
}

pub(crate) fn bar_vram_percent() -> Option<u64> {
    opt(&BAR_VRAM_PERCENT).map(|v| v.clamp(60, 96))
}

pub(crate) fn wide_spin_us() -> Option<u64> {
    opt(&WIDE_SPIN_US).map(|v| v.min(2000))
}

pub(crate) fn land_spin_us() -> Option<u64> {
    opt(&LAND_SPIN_US).map(|v| v.min(2000))
}

pub(crate) fn guard_rest_us() -> Option<u64> {
    opt(&GUARD_REST_US).map(|v| v.min(500_000))
}

pub(crate) fn guard_hot_ms() -> Option<u64> {
    opt(&GUARD_HOT_MS).map(|v| v.min(1000))
}

pub(crate) fn land_skip() -> Option<bool> {
    opt(&LAND_SKIP).map(|v| v != 0)
}

pub(crate) fn join_parts() -> Option<usize> {
    opt(&JOIN_PARTS).map(|v| (v as usize).clamp(1, 32))
}

pub(crate) fn ask_spread() -> Option<bool> {
    opt(&ASK_SPREAD).map(|v| v != 0)
}

pub(crate) fn ask_noreset() -> Option<bool> {
    opt(&ASK_NORESET).map(|v| v != 0)
}

pub(crate) fn ask_exact() -> Option<bool> {
    opt(&ASK_EXACT).map(|v| v != 0)
}

pub(crate) fn relay_keep_snaps() -> Option<bool> {
    opt(&RELAY_KEEP_SNAPS).map(|v| v != 0)
}

pub(crate) fn read_oracle() -> Option<bool> {
    opt(&READ_ORACLE).map(|v| v != 0)
}

pub(crate) fn slot_reclaim() -> Option<bool> {
    opt(&SLOT_RECLAIM).map(|v| v != 0)
}

pub(crate) fn bar_buffers_bytes() -> Option<u64> {
    opt(&BAR_BUFFERS_MB).map(|v| v << 20)
}

pub(crate) fn pipeline_world_wait_ms() -> Option<u64> {
    opt(&PIPELINE_WORLD_WAIT_MS).map(|v| v.min(5000))
}

/// Port #16: Live override for `VICTORY_UP_QUEUE`: `Some(0)` = off, `Some(1)` = force on,
/// `Some(2)` = auto-enable only when GPU-bound (`gpu_wait_ms >= 2.5 ms`).
pub(crate) fn up_queue_mode() -> Option<u64> {
    opt(&UP_QUEUE_MODE).map(|v| v.min(2))
}

/// Port #16: True when the hysteresis detector sees sustained GPU wait (`>= 2.5 ms`).
pub(crate) fn gpu_bound() -> bool {
    GPU_BOUND_ACTIVE.load(Ordering::Relaxed)
}

/// True once the title has rendered at least 5 seconds of 3D scenes/world
/// (`draws >= 1000`), safely past initial loading and frame-0 lighting bakes.
pub(crate) fn world_settled() -> bool {
    WORLD_SETTLED_BEATS.load(Ordering::Relaxed) >= 5
}

/// Called by `victory-hle::modules::xmem` whenever zero-page trimming finishes.
pub fn note_zero_trimmed(total_bytes: u64) {
    ZERO_TRIMMED_BYTES.store(total_bytes, Ordering::Relaxed);
}

/// Called by `victory-hle::modules::xmem` to check whether `live_tune.txt`
/// requested an immediate zero-page trim pass.
pub fn take_zero_trim_request() -> bool {
    ZERO_TRIM_REQUESTED.swap(false, Ordering::AcqRel)
}

/// Published once per second by `host::Meter::frame`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn note_frame_stats(
    fps: f64,
    frame_ms: f64,
    draws: f64,
    cpu_ms: f64,
    gpu_ms: f64,
    copy_ms: f64,
    tex_ms: f64,
    back_ms: f64,
    stages: [f64; 13],
) {
    let x10 = |v: f64| if v.is_finite() && v >= 0.0 { (v * 10.0).round() as u64 } else { 0 };
    LAST_FPS_X10.store(x10(fps), Ordering::Relaxed);
    LAST_FRAME_MS_X10.store(x10(frame_ms), Ordering::Relaxed);
    let draws_u = if draws.is_finite() && draws >= 0.0 { draws.round() as u64 } else { 0 };
    LAST_DRAWS.store(draws_u, Ordering::Relaxed);
    if draws_u >= 1000 {
        WORLD_SETTLED_BEATS.fetch_add(1, Ordering::Relaxed);
    }
    LAST_CPU_MS_X10.store(x10(cpu_ms), Ordering::Relaxed);
    let gpu_x10 = x10(gpu_ms);
    LAST_GPU_MS_X10.store(gpu_x10, Ordering::Relaxed);
    if gpu_x10 >= 25 {
        CPU_BOUND_STREAK.store(0, Ordering::Relaxed);
        if GPU_BOUND_STREAK.fetch_add(1, Ordering::Relaxed) + 1 >= 3 {
            GPU_BOUND_ACTIVE.store(true, Ordering::Relaxed);
        }
    } else if gpu_x10 <= 5 {
        GPU_BOUND_STREAK.store(0, Ordering::Relaxed);
        if CPU_BOUND_STREAK.fetch_add(1, Ordering::Relaxed) + 1 >= 5 {
            GPU_BOUND_ACTIVE.store(false, Ordering::Relaxed);
        }
    }
    LAST_COPY_MS_X10.store(x10(copy_ms), Ordering::Relaxed);
    LAST_TEX_MS_X10.store(x10(tex_ms), Ordering::Relaxed);
    LAST_BACK_MS_X10.store(x10(back_ms), Ordering::Relaxed);
    LAST_ASK_MS_X10.store(x10(stages[0]), Ordering::Relaxed);
    LAST_STALE_MS_X10.store(x10(stages[1]), Ordering::Relaxed);
    LAST_FRONT_MS_X10.store(x10(stages[2]), Ordering::Relaxed);
    LAST_SNAP_MS_X10.store(x10(stages[3]), Ordering::Relaxed);
    LAST_CARD_MS_X10.store(x10(stages[4]), Ordering::Relaxed);
    LAST_HEAPS_MS_X10.store(x10(stages[5]), Ordering::Relaxed);
    LAST_SUBS_X10.store(x10(stages[6]), Ordering::Relaxed);
    LAST_SNAP_MB_X10.store(x10(stages[7]), Ordering::Relaxed);
    LAST_SNAP_BAR_MB_X10.store(x10(stages[8]), Ordering::Relaxed);
    LAST_COPY_MB_X10.store(x10(stages[9]), Ordering::Relaxed);
    LAST_REF_MS_X10.store(x10(stages[10]), Ordering::Relaxed);
    LAST_DEF_MS_X10.store(x10(stages[11]), Ordering::Relaxed);
    LAST_PRE_MS_X10.store(x10(stages[12]), Ordering::Relaxed);
}

const DEFAULT_TUNE_HEADER: &str = "\
# VIctory live hot-reload tuning (reloaded automatically every 1s while running).\n\
# Uncomment or edit any key=value and save — takes effect on the next frame with NO restart.\n\
# Delete or comment out a line to return that setting to its startup default.\n\
#\n\
# texture_room_percent = 82   # 50..97 (% of VRAM budget for streamed textures)\n\
# texture_max = 1024          # 0=uncapped, or 256/512/1024/2048 max texture side\n\
# texture_budget_mb = 0       # 0=use percent, or fixed MiB cap for streamed textures\n\
# window_budget_mb = 1024     # 0=disable cap, or MiB cap for loose buffer windows\n\
# windows_bar_mb = 2048       # MiB cap for ReBAR (GPU_UPLOAD) loose windows in VRAM\n\
# card_windows_mb = 1024      # MiB cap for non-ReBAR VRAM loose windows\n\
# bury_lag = 16               # 0..128 submissions to delay freeing retired objects\n\
# ram_idle_ms = 5000          # 500..300000 ms idle timeout for system-RAM caches\n\
# prefetch_cap_mb = 64        # 0=auto, or MiB/frame cap for texture prefetch\n\
# vram_target_percent = 78    # 55..92 (% of VRAM budget that texture eviction targets)\n\
# bar_vram_percent = 90       # 60..96 (% of VRAM budget up to which ReBAR windows allocate)\n\
# wide_spin_us = 30           # 0..2000 us spin wait on copy/compare worker threads\n\
# land_spin_us = 25           # 0..2000 us spin wait on land/under/view worker pools\n\
# guard_rest_us = 3000        # 0..500000 us rest after write-guard fault before re-arming\n\
# guard_hot_ms = 0            # 0..1000 ms adaptive hot-block guard rest (lossless!)\n\
# land_skip = 0               # 0|1 skip unchanged pieces during landing (lossless!)\n\
# join_parts = 8              # 1..32 submission parts joined per host prepare\n\
# reclaim_now = 1             # one-shot: immediately flush idle GPU/staging caches\n\
# zero_trim_now = 1           # one-shot: immediately trigger xmem zero-page pass\n";

/// Parses `key = value` lines (ignoring `#` comments and blank lines) and
/// applies them atomically. Returns `(reclaim_now, zero_trim_now)`.
fn apply_tune_text(text: &str) -> (bool, bool) {
    let mut tex_room = UNSET;
    let mut tex_max = UNSET;
    let mut tex_budget = UNSET;
    let mut win_budget = UNSET;
    let mut win_bar = UNSET;
    let mut card_win = UNSET;
    let mut bury = UNSET;
    let mut idle = UNSET;
    let mut prefetch = UNSET;
    let mut vram_target = UNSET;
    let mut bar_pct = UNSET;
    let mut spin_us = UNSET;
    let mut l_spin = UNSET;
    let mut g_rest = UNSET;
    let mut g_hot = UNSET;
    let mut l_skip = UNSET;
    let mut j_parts = UNSET;
    let mut a_spread = UNSET;
    let mut a_noreset = UNSET;
    let mut a_exact = UNSET;
    let mut r_keep = UNSET;
    let mut r_oracle = UNSET;
    let mut s_reclaim = UNSET;
    let mut b_bufs = UNSET;
    let mut p_world_wait = UNSET;
    let mut uq_mode = UNSET;
    let mut reclaim = false;
    let mut zero_trim = false;

    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let key = k.trim();
        let Ok(val) = v.trim().parse::<u64>() else {
            continue;
        };
        match key {
            "texture_room_percent" => tex_room = val,
            "texture_max" => tex_max = val,
            "texture_budget_mb" => tex_budget = val,
            "window_budget_mb" => win_budget = val,
            "windows_bar_mb" => win_bar = val,
            "card_windows_mb" => card_win = val,
            "bury_lag" => bury = val,
            "ram_idle_ms" => idle = val,
            "prefetch_cap_mb" => prefetch = val,
            "vram_target_percent" => vram_target = val,
            "bar_vram_percent" => bar_pct = val,
            "wide_spin_us" => spin_us = val,
            "land_spin_us" => l_spin = val,
            "guard_rest_us" => g_rest = val,
            "guard_hot_ms" => g_hot = val,
            "land_skip" => l_skip = val,
            "join_parts" => j_parts = val,
            "ask_spread" => a_spread = val,
            "ask_noreset" => a_noreset = val,
            "ask_exact" => a_exact = val,
            "relay_keep_snaps" => r_keep = val,
            "read_oracle" => r_oracle = val,
            "slot_reclaim" => s_reclaim = val,
            "bar_buffers_mb" => b_bufs = val,
            "pipeline_world_wait_ms" => p_world_wait = val,
            "up_queue" => uq_mode = val,
            "reclaim_now" if val != 0 => reclaim = true,
            "zero_trim_now" if val != 0 => zero_trim = true,
            _ => {}
        }
    }

    TEXTURE_ROOM_PERCENT.store(tex_room, Ordering::Relaxed);
    TEXTURE_MAX.store(tex_max, Ordering::Relaxed);
    TEXTURE_BUDGET_MB.store(tex_budget, Ordering::Relaxed);
    WINDOW_BUDGET_MB.store(win_budget, Ordering::Relaxed);
    WINDOWS_BAR_MB.store(win_bar, Ordering::Relaxed);
    CARD_WINDOWS_MB.store(card_win, Ordering::Relaxed);
    BURY_LAG.store(bury, Ordering::Relaxed);
    RAM_IDLE_MS.store(idle, Ordering::Relaxed);
    PREFETCH_CAP_MB.store(prefetch, Ordering::Relaxed);
    VRAM_TARGET_PERCENT.store(vram_target, Ordering::Relaxed);
    BAR_VRAM_PERCENT.store(bar_pct, Ordering::Relaxed);
    WIDE_SPIN_US.store(spin_us, Ordering::Relaxed);
    LAND_SPIN_US.store(l_spin, Ordering::Relaxed);
    GUARD_REST_US.store(g_rest, Ordering::Relaxed);
    GUARD_HOT_MS.store(g_hot, Ordering::Relaxed);
    LAND_SKIP.store(l_skip, Ordering::Relaxed);
    JOIN_PARTS.store(j_parts, Ordering::Relaxed);
    ASK_SPREAD.store(a_spread, Ordering::Relaxed);
    ASK_NORESET.store(a_noreset, Ordering::Relaxed);
    ASK_EXACT.store(a_exact, Ordering::Relaxed);
    RELAY_KEEP_SNAPS.store(r_keep, Ordering::Relaxed);
    READ_ORACLE.store(r_oracle, Ordering::Relaxed);
    SLOT_RECLAIM.store(s_reclaim, Ordering::Relaxed);
    BAR_BUFFERS_MB.store(b_bufs, Ordering::Relaxed);
    PIPELINE_WORLD_WAIT_MS.store(p_world_wait, Ordering::Relaxed);
    UP_QUEUE_MODE.store(uq_mode, Ordering::Relaxed);
    TUNE_REVISION.fetch_add(1, Ordering::Relaxed);
    (reclaim, zero_trim)
}

/// Checks `%LOCALAPPDATA%\victory\live_tune.txt` once per second (called from
/// `host::sweep`). Does one `stat` call when unchanged.
pub(crate) fn poll_tune() {
    let _ = START_TIME.get_or_init(Instant::now);
    let Some(dir) = victory_dir() else {
        return;
    };
    let path = dir.join("live_tune.txt");
    static INIT: std::sync::Once = std::sync::Once::new();
    INIT.call_once(|| {
        if !path.exists() {
            let _ = std::fs::create_dir_all(&dir);
            let _ = std::fs::write(&path, DEFAULT_TUNE_HEADER);
        }
    });
    let Ok(meta) = std::fs::metadata(&path) else {
        return;
    };
    let Ok(mtime) = meta.modified() else {
        return;
    };
    {
        let mut last = LAST_MTIME.lock().unwrap_or_else(|e| e.into_inner());
        if *last == Some(mtime) {
            return;
        }
        *last = Some(mtime);
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    let (reclaim, zero_trim) = apply_tune_text(&text);
    tracing::warn!(
        rev = TUNE_REVISION.load(Ordering::Relaxed),
        texture_room_percent = ?texture_room_percent(),
        texture_max = ?texture_max(),
        window_budget_mb = ?opt(&WINDOW_BUDGET_MB),
        windows_bar_mb = ?opt(&WINDOWS_BAR_MB),
        card_windows_mb = ?opt(&CARD_WINDOWS_MB),
        bury_lag = ?bury_lag(),
        ram_idle_ms = ?ram_idle_ms(),
        prefetch_cap_mb = ?opt(&PREFETCH_CAP_MB),
        reclaim,
        zero_trim,
        "applied live_tune.txt hot-reload overrides"
    );
    if reclaim {
        let _ = crate::host::emergency_reclaim();
    }
    if zero_trim {
        ZERO_TRIM_REQUESTED.store(true, Ordering::Release);
    }
    if read_oracle() == Some(false) {
        crate::oracle::disarm_all();
    }
}

/// Writes the live telemetry snapshot to `%LOCALAPPDATA%\victory\ram_census.txt`
/// (every 2 seconds) and logs a `RAM census` line every 30 seconds when in
/// Watch/High RAM pressure or when `VICTORY_MEM_CENSUS=1`.
pub(crate) fn telemetry_tick() {
    let start = START_TIME.get_or_init(Instant::now);
    static FORCE: OnceLock<bool> = OnceLock::new();
    let force = *FORCE.get_or_init(|| std::env::var_os("VICTORY_MEM_CENSUS").is_some_and(|v| v == "1"));
    static LAST_FILE: AtomicU64 = AtomicU64::new(0);
    static LAST_LOG: AtomicU64 = AtomicU64::new(0);
    let now = crate::host::now_ms();
    let last_file = LAST_FILE.load(Ordering::Relaxed);
    if now < last_file + 2_000 {
        return;
    }
    if LAST_FILE
        .compare_exchange(last_file, now, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    let Some((working, private, free, avail_commit, total, limit)) = crate::host::ram_sample() else {
        return;
    };
    let band = crate::host::ram_band(
        crate::host::RamBand::Calm,
        working,
        private,
        free,
        avail_commit,
        total,
        limit,
    );
    let (shadow_total, loose_windows, card_vram, bar_mapped) = crate::shadow::ram_census();
    let tex_staging = crate::texture::live_staging_bytes();
    let staging_pool = crate::pool::staging_pool_bytes();
    let scratch_live = crate::host::ALIVE[2].load(Ordering::Relaxed);
    let scratch_spare = crate::host::ALIVE[4].load(Ordering::Relaxed);
    let gpu_textures = crate::resource::KINDS[1].load(Ordering::Relaxed);
    let zero_trimmed = ZERO_TRIMMED_BYTES.load(Ordering::Relaxed);
    let (vram_budget, vram_used, shared_budget, shared_used, rebar) = crate::host::host()
        .map(|h| {
            let [own, shared] = h.video_memory_groups().unwrap_or([[0; 4]; 2]);
            (own[0], own[1], shared[0], shared[1], h.mapped_card_memory())
        })
        .unwrap_or((0, 0, 0, 0, false));

    let fps = LAST_FPS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let frame_ms = LAST_FRAME_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let draws = LAST_DRAWS.load(Ordering::Relaxed);
    let cpu_ms = LAST_CPU_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let gpu_ms = LAST_GPU_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let copy_ms = LAST_COPY_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let tex_ms = LAST_TEX_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let back_ms = LAST_BACK_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let ask_ms = LAST_ASK_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let stale_ms = LAST_STALE_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let front_ms = LAST_FRONT_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let snap_ms = LAST_SNAP_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let card_ms = LAST_CARD_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let heaps_ms = LAST_HEAPS_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let subs = LAST_SUBS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let snap_mb = LAST_SNAP_MB_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let snap_bar_mb = LAST_SNAP_BAR_MB_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let copy_mb = LAST_COPY_MB_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let ref_ms = LAST_REF_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let def_ms = LAST_DEF_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let pre_ms = LAST_PRE_MS_X10.load(Ordering::Relaxed) as f64 / 10.0;
    let state = if draws < 100 {
        "MENU"
    } else if draws < 3500 {
        "SCENE"
    } else {
        "WORLD"
    };

    if let Some(dir) = victory_dir() {
        let (oracle_gpu, oracle_bytes, oracle_prom) = crate::oracle::stats();
        let reclaimed_slots = crate::descriptor::reclaimed_slots();
        let path = dir.join("ram_census.txt");
        let line = format!(
            "pid={} uptime_s={} state={state} fps={fps:.1} frame_ms={frame_ms:.1} draws={draws} subs={subs:.1} \
             cpu_prep_ms={cpu_ms:.1} gpu_wait_ms={gpu_ms:.1} copy_ms={copy_ms:.1} copy_mb={copy_mb:.1} \
             tex_ms={tex_ms:.1} back_ms={back_ms:.1} \
             ask_ms={ask_ms:.1} stale_ms={stale_ms:.1} front_ms={front_ms:.1} \
             ref_ms={ref_ms:.1} def_ms={def_ms:.1} pre_ms={pre_ms:.1} \
             snap_ms={snap_ms:.1} snap_mb={snap_mb:.1} snap_bar_mb={snap_bar_mb:.1} \
             card_ms={card_ms:.1} heaps_ms={heaps_ms:.1} \
             band={band:?} rebar={rebar} \
             ws_mib={} priv_mib={} free_phys_mib={} avail_commit_mib={} \
             vram_used_mib={} vram_budget_mib={} shared_gpu_used_mib={} shared_gpu_budget_mib={} \
             shadow_total_mib={} loose_windows_mib={} bar_windows_mib={} card_vram_mib={} \
             tex_staging_mib={} staging_pool_mib={} scratch_live_mib={} scratch_spare_mib={} \
             gpu_textures_mib={} zero_trimmed_mib={} \
             oracle_gpu={oracle_gpu} oracle_mb={} oracle_prom={oracle_prom} reclaimed_slots={reclaimed_slots} \
             tune_rev={} hot_rev={}\n",
            std::process::id(),
            start.elapsed().as_secs(),
            working >> 20,
            private >> 20,
            free >> 20,
            avail_commit >> 20,
            vram_used >> 20,
            vram_budget >> 20,
            shared_used >> 20,
            shared_budget >> 20,
            shadow_total >> 20,
            loose_windows >> 20,
            bar_mapped >> 20,
            card_vram >> 20,
            tex_staging >> 20,
            staging_pool >> 20,
            scratch_live >> 20,
            scratch_spare >> 20,
            gpu_textures >> 20,
            zero_trimmed >> 20,
            oracle_bytes >> 20,
            TUNE_REVISION.load(Ordering::Relaxed),
            crate::hot::revision(),
        );
        let _ = std::fs::write(path, line);
        let _ = std::fs::write(dir.join("hot_copies.txt"), crate::shadow::hot_copy_report());
    }

    let last_log = LAST_LOG.load(Ordering::Relaxed);
    if (!force && band == crate::host::RamBand::Calm) || now < last_log + 30_000 {
        return;
    }
    if LAST_LOG
        .compare_exchange(last_log, now, Ordering::Relaxed, Ordering::Relaxed)
        .is_err()
    {
        return;
    }
    tracing::warn!(
        fps = format_args!("{fps:.1}"),
        frame_ms = format_args!("{frame_ms:.1}"),
        band = ?band,
        rebar,
        working_set_mib = working >> 20,
        private_commit_mib = private >> 20,
        free_phys_mib = free >> 20,
        vram_used_mib = vram_used >> 20,
        vram_budget_mib = vram_budget >> 20,
        shared_gpu_used_mib = shared_used >> 20,
        shadow_total_mib = shadow_total >> 20,
        loose_windows_mib = loose_windows >> 20,
        bar_windows_mib = bar_mapped >> 20,
        card_vram_mib = card_vram >> 20,
        tex_staging_mib = tex_staging >> 20,
        staging_pool_mib = staging_pool >> 20,
        gpu_textures_mib = gpu_textures >> 20,
        zero_trimmed_mib = zero_trimmed >> 20,
        "RAM census"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_tune_parses_overrides_and_clears_commented_keys() {
        let (reclaim, zero) = apply_tune_text(
            "# comment\n\
             texture_room_percent = 80 # inline\n\
             texture_max = 512\n\
             window_budget_mb = 768\n\
             windows_bar_mb = 2048\n\
             card_windows_mb = 512\n\
             bury_lag = 8\n\
             ram_idle_ms = 3000\n\
             prefetch_cap_mb = 32\n\
             reclaim_now = 1\n\
             zero_trim_now = 1\n",
        );
        assert!(reclaim);
        assert!(zero);
        assert_eq!(texture_room_percent(), Some(80));
        assert_eq!(texture_max(), Some(512));
        assert_eq!(window_budget_override(), Some(Some(768 << 20)));
        assert_eq!(windows_bar_bytes(), Some(2048 << 20));
        assert_eq!(card_windows_bytes(), Some(512 << 20));
        assert_eq!(bury_lag(), Some(8));
        assert_eq!(ram_idle_ms(), Some(3000));
        assert_eq!(prefetch_cap_bytes(), Some(32 << 20));

        // Commenting everything back out restores None (startup defaults).
        let (reclaim2, zero2) = apply_tune_text("# all disabled\n");
        assert!(!reclaim2);
        assert!(!zero2);
        assert_eq!(texture_room_percent(), None);
        assert_eq!(texture_max(), None);
        assert_eq!(window_budget_override(), None);
        assert_eq!(bury_lag(), None);
        assert_eq!(ram_idle_ms(), None);
        assert_eq!(prefetch_cap_bytes(), None);
    }
}
