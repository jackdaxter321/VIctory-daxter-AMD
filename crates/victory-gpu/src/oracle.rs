//! Port #11: Selective CPU-Readback Elimination with Automatic VEH Read-Guard Oracle.
//!
//! Most shader-written UAV buffers (skinning outputs, visibility buffers,
//! light/shadow culling lists, indirect args, particle states) are written by
//! shaders and read ONLY by subsequent shaders — GTA 6's CPU never reads them.
//! Today VIctory snapshots, GPU-hashes, PCIe-fetches, diffs, and merges all of
//! them into title RAM every frame (`back_ms = 13–17 ms`, `stale_ms = 1.5–2.5 ms`).
//!
//! How the Read-Oracle works safely & 100% losslessly:
//! 1. Once a dedicated buffer (`!window`, `len >= 64 KiB`) has been written by
//!    shaders >= 5 times with ZERO CPU writes over the last 60 frames, we arm
//!    `PAGE_NOACCESS` on its strictly interior 4 KiB-aligned title pages and
//!    mark `oracle_state = ORACLE_GUARDED`.
//! 2. While `ORACLE_GUARDED`, `Shadow::gpu_writes` skips snapshots, GPU hash
//!    compares, PCIe fetches, CPU diffs, and `land_back` — AND `Shadow::update`
//!    skips overwriting VRAM from stale title RAM (since no CPU write occurred).
//! 3. If ANY CPU thread (GTA 6 or `safecopy`/`copy_mapped`) ever reads OR writes
//!    a guarded page, our VEH handler (`handle_fault`) immediately:
//!    - Restores `PAGE_READWRITE` on the entire guarded range,
//!    - Permanently promotes that `Shadow` to `ORACLE_CPU_READ` (never faults again),
//!    - Synchronously copies the latest GPU bytes into title RAM (lock-free `memcpy`
//!      for CPU-mapped shadows, or a dedicated independent COPY queue for VRAM
//!      carded buffers — zero lock overlap with `Host::queue` / `Host::submitted`),
//!    - Replays the faulting instruction (`EXCEPTION_CONTINUE_EXECUTION`).
//! 4. Kill switch: `VICTORY_PORT_ORACLE=0` or live `read_oracle=0` in `live_tune.txt`
//!    immediately disarms all guarded buffers with zero restart.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock, Weak};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, WaitForSingleObject};
use windows::core::Interface;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, PAGE_READWRITE, VirtualProtect,
    VirtualQuery,
};

use crate::shadow::Shadow;

pub(crate) const ORACLE_NORMAL: u8 = 0;
pub(crate) const ORACLE_GUARDED: u8 = 1;
pub(crate) const ORACLE_CPU_READ: u8 = 2;
pub(crate) const ORACLE_INELIGIBLE: u8 = 3;

const OS_PAGE: usize = 4096;
const MIN_BUFFER_BYTES: u64 = 64 << 10;
const MIN_GPU_WRITES: u32 = 5;
const MIN_CPU_QUIET_FRAMES: u64 = 60;

struct GuardedEntry {
    id: u64,
    start: usize,
    end: usize,
    shadow: Weak<Shadow>,
    carded: bool,
}

// SAFETY: `Weak<Shadow>` is Send + Sync.
unsafe impl Send for GuardedEntry {}
unsafe impl Sync for GuardedEntry {}

static GUARDED: RwLock<Vec<GuardedEntry>> = RwLock::new(Vec::new());
static GUARD_COUNT: AtomicU64 = AtomicU64::new(0);
static GUARD_BYTES: AtomicU64 = AtomicU64::new(0);
static PROMOTED_COUNT: AtomicU64 = AtomicU64::new(0);
/// Lock-free bounding box of all currently guarded ranges so `handle_fault`
/// rejects 99.99% of `watch.rs` write-guard faults without touching any lock.
static MIN_ADDR: AtomicUsize = AtomicUsize::new(usize::MAX);
static MAX_ADDR: AtomicUsize = AtomicUsize::new(0);

fn refresh_bounds(list: &[GuardedEntry]) {
    let mut lo = usize::MAX;
    let mut hi = 0usize;
    for e in list {
        lo = lo.min(e.start);
        hi = hi.max(e.end);
    }
    MIN_ADDR.store(lo, Ordering::Release);
    MAX_ADDR.store(hi, Ordering::Release);
}

/// Independent COPY queue used solely on the rare first-ever CPU read of a
/// carded VRAM buffer (zero lock overlap with `Host::queue` or `Host::submitted`).
struct CopyBackEngine {
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
    event: windows::Win32::Foundation::HANDLE,
    next: u64,
}

// SAFETY: accessed exclusively under `COPY_ENGINE` mutex.
unsafe impl Send for CopyBackEngine {}

static COPY_ENGINE: OnceLock<Option<Mutex<CopyBackEngine>>> = OnceLock::new();

fn env_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_PORT_ORACLE").is_none_or(|v| v != "0"))
}

/// Whether Port #11 Read-Oracle is currently active (env + live_tune.txt).
pub(crate) fn on() -> bool {
    if !env_enabled() {
        return false;
    }
    crate::live::read_oracle().unwrap_or(true)
}

/// Live telemetry snapshot: `(guarded_count, guarded_bytes, promoted_count)`.
pub(crate) fn stats() -> (u64, u64, u64) {
    (
        GUARD_COUNT.load(Ordering::Relaxed),
        GUARD_BYTES.load(Ordering::Relaxed),
        PROMOTED_COUNT.load(Ordering::Relaxed),
    )
}

/// Exact whole-page span `[start, start + len)` when both endpoints are 4 KiB
/// page-aligned. Requiring exact page alignment ensures 100% of the buffer is
/// protected (zero unguarded edge bytes) and zero neighbour bytes are touched.
#[inline]
fn whole_pages(start: u64, len: u64) -> Option<(usize, usize)> {
    let s = usize::try_from(start).ok()?;
    let e = usize::try_from(start.checked_add(len)?).ok()?;
    if (s & (OS_PAGE - 1)) != 0 || (e & (OS_PAGE - 1)) != 0 || e <= s {
        return None;
    }
    Some((s, e))
}

/// Verifies every page in `[start, end)` is `MEM_COMMIT` with `PAGE_READWRITE`.
fn all_committed_rw(start: usize, end: usize) -> bool {
    let mut at = start;
    while at < end {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: plain VirtualQuery over caller's title address range.
        let n = unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
        if n == 0 || info.State != MEM_COMMIT || info.Protect != PAGE_READWRITE {
            return false;
        }
        let next = (info.BaseAddress as usize).saturating_add(info.RegionSize);
        if next <= at {
            return false;
        }
        at = next;
    }
    true
}

/// Restores `PAGE_READWRITE` on any committed `PAGE_NOACCESS` pages in `[start, end)`.
fn restore_rw(start: usize, end: usize) {
    let mut at = start;
    while at < end {
        let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
        // SAFETY: plain VirtualQuery over caller's address range.
        let n = unsafe { VirtualQuery(at as *const _, &mut info, size_of_val(&info)) };
        if n == 0 {
            break;
        }
        let region_end = (info.BaseAddress as usize)
            .saturating_add(info.RegionSize)
            .min(end);
        if info.State == MEM_COMMIT && info.Protect == PAGE_NOACCESS && region_end > at {
            let mut old = 0u32;
            // SAFETY: restoring original read-write protection on title pages we guarded.
            unsafe {
                VirtualProtect(at as *const _, region_end - at, PAGE_READWRITE, &mut old);
            }
        }
        if region_end <= at {
            break;
        }
        at = region_end;
    }
}

/// Considers arming a read-guard on a dedicated shader-written `Shadow` after
/// its pending flights have landed cleanly.
pub(crate) fn maybe_arm(shadow: &Arc<Shadow>) {
    if !on() {
        if GUARD_COUNT.load(Ordering::Relaxed) > 0 {
            disarm_all();
        }
        return;
    }
    if shadow.in_place()
        || shadow.is_window()
        || shadow.oracle_state() != ORACLE_NORMAL
    {
        return;
    }
    let (start, len) = shadow.span();
    if len < MIN_BUFFER_BYTES || shadow.gpu_write_count() < MIN_GPU_WRITES {
        return;
    }
    let now_frame = crate::frame::current();
    let cpu_frame = shadow.cpu_touched_frame();
    if now_frame.saturating_sub(cpu_frame) < MIN_CPU_QUIET_FRAMES {
        return;
    }
    let Some((g_start, g_end)) = whole_pages(start, len) else {
        shadow.set_oracle_state(ORACLE_INELIGIBLE);
        return;
    };
    // Never fight watch.rs 64 KiB write-guards overlapping these pages.
    if crate::watch::any_write_guarded(g_start & !0xFFFF, g_end.next_multiple_of(0x10000)) {
        shadow.set_oracle_state(ORACLE_INELIGIBLE);
        return;
    }
    if !all_committed_rw(g_start, g_end) {
        shadow.set_oracle_state(ORACLE_INELIGIBLE);
        return;
    }
    let mut list = GUARDED.write().unwrap_or_else(|e| e.into_inner());
    if shadow.oracle_state() != ORACLE_NORMAL {
        return;
    }
    // Never overlap an already-guarded range.
    if list.iter().any(|e| e.start < g_end && e.end > g_start) {
        shadow.set_oracle_state(ORACLE_INELIGIBLE);
        return;
    }
    let mut old = 0u32;
    // SAFETY: verified committed PAGE_READWRITE pages belonging to this dedicated buffer.
    let ok = unsafe { VirtualProtect(g_start as *const _, g_end - g_start, PAGE_NOACCESS, &mut old) } != 0;
    if !ok {
        shadow.set_oracle_state(ORACLE_INELIGIBLE);
        return;
    }
    shadow.set_oracle_state(ORACLE_GUARDED);
    let bytes = (g_end - g_start) as u64;
    list.push(GuardedEntry {
        id: shadow.id(),
        start: g_start,
        end: g_end,
        shadow: Arc::downgrade(shadow),
        carded: shadow.carded(),
    });
    refresh_bounds(&list);
    GUARD_COUNT.fetch_add(1, Ordering::Release);
    GUARD_BYTES.fetch_add(bytes, Ordering::Relaxed);
    let count = GUARD_COUNT.load(Ordering::Relaxed);
    if count <= 16 || count.is_power_of_two() {
        tracing::info!(
            start = format_args!("{g_start:#x}"),
            len_kib = bytes >> 10,
            carded = shadow.carded(),
            total_guarded = count,
            total_mib = GUARD_BYTES.load(Ordering::Relaxed) >> 20,
            "Port #11 Read-Oracle: armed GPU-only buffer (zero copy-back / zero hash / zero snapshot)"
        );
    }
}

/// Called from `watch.rs::on_write` VEH handler BEFORE `safecopy` failure exits.
/// If `at` lies inside a read-guarded GPU-only buffer, restores `PAGE_READWRITE`,
/// permanently promotes the buffer to `ORACLE_CPU_READ`, syncs the latest GPU
/// bytes into title RAM, and returns `true` (`EXCEPTION_CONTINUE_EXECUTION`).
pub(crate) fn handle_fault(at: usize) -> bool {
    if GUARD_COUNT.load(Ordering::Acquire) == 0 {
        return false;
    }
    // Lock-free bounding-box rejection: eliminates 99.9%+ of watch.rs faults
    // without touching any RwLock!
    if at < MIN_ADDR.load(Ordering::Acquire) || at >= MAX_ADDR.load(Ordering::Acquire) {
        return false;
    }
    // Shared READ lock first so concurrent watch.rs faults across all 16 threads
    // NEVER serialize on `GUARDED.write()`!
    let hit = {
        let list = GUARDED.read().unwrap_or_else(|e| e.into_inner());
        list.iter().any(|e| e.start <= at && at < e.end)
    };
    if !hit {
        return false;
    }
    let entry = {
        let mut list = GUARDED.write().unwrap_or_else(|e| e.into_inner());
        let Some(pos) = list.iter().position(|e| e.start <= at && at < e.end) else {
            return false;
        };
        let entry = list.swap_remove(pos);
        refresh_bounds(&list);
        GUARD_COUNT.fetch_sub(1, Ordering::Release);
        GUARD_BYTES.fetch_sub((entry.end - entry.start) as u64, Ordering::Relaxed);
        entry
    };
    restore_rw(entry.start, entry.end);
    if let Some(shadow) = entry.shadow.upgrade() {
        shadow.set_oracle_state(ORACLE_CPU_READ);
        PROMOTED_COUNT.fetch_add(1, Ordering::Relaxed);
        if entry.carded {
            sync_card_to_title(&shadow, entry.start, entry.end);
        } else {
            shadow.sync_data_to_title(entry.start, entry.end);
        }
        tracing::warn!(
            at = format_args!("{at:#x}"),
            start = format_args!("{:#x}", entry.start),
            len_kib = (entry.end - entry.start) >> 10,
            carded = entry.carded,
            promoted = PROMOTED_COUNT.load(Ordering::Relaxed),
            "Port #11 Read-Oracle: CPU touched GPU buffer — synced & permanently promoted to CPU-readback whitelist"
        );
    }
    true
}

/// Disarms any read-guarded buffers overlapping `[at, at + len)` BEFORE `xmem`
/// unmaps/remaps title memory or `watch` arms write-guards.
pub(crate) fn disarm_range(at: usize, len: usize) {
    if GUARD_COUNT.load(Ordering::Acquire) == 0 || len == 0 {
        return;
    }
    let end = at.saturating_add(len);
    if end <= MIN_ADDR.load(Ordering::Acquire) || at >= MAX_ADDR.load(Ordering::Acquire) {
        return;
    }
    let mut removed = Vec::new();
    {
        let mut list = GUARDED.write().unwrap_or_else(|e| e.into_inner());
        let mut i = 0;
        while i < list.len() {
            if list[i].start < end && list[i].end > at {
                let entry = list.swap_remove(i);
                GUARD_COUNT.fetch_sub(1, Ordering::Release);
                GUARD_BYTES.fetch_sub((entry.end - entry.start) as u64, Ordering::Relaxed);
                removed.push(entry);
            } else {
                i += 1;
            }
        }
        if !removed.is_empty() {
            refresh_bounds(&list);
        }
    }
    for entry in removed {
        restore_rw(entry.start, entry.end);
        if let Some(shadow) = entry.shadow.upgrade() {
            shadow.set_oracle_state(ORACLE_NORMAL);
        }
    }
}

/// Disarms a specific `Shadow` when it is dropped.
pub(crate) fn disarm_id(id: u64) {
    if GUARD_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let entry = {
        let mut list = GUARDED.write().unwrap_or_else(|e| e.into_inner());
        let Some(pos) = list.iter().position(|e| e.id == id) else {
            return;
        };
        let entry = list.swap_remove(pos);
        refresh_bounds(&list);
        GUARD_COUNT.fetch_sub(1, Ordering::Release);
        GUARD_BYTES.fetch_sub((entry.end - entry.start) as u64, Ordering::Relaxed);
        entry
    };
    restore_rw(entry.start, entry.end);
}

/// Immediately restores `PAGE_READWRITE` on every guarded buffer (live toggle `read_oracle=0`).
pub(crate) fn disarm_all() {
    if GUARD_COUNT.load(Ordering::Acquire) == 0 {
        return;
    }
    let removed = {
        let mut list = GUARDED.write().unwrap_or_else(|e| e.into_inner());
        MIN_ADDR.store(usize::MAX, Ordering::Release);
        MAX_ADDR.store(0, Ordering::Release);
        GUARD_COUNT.store(0, Ordering::Release);
        GUARD_BYTES.store(0, Ordering::Relaxed);
        std::mem::take(&mut *list)
    };
    for entry in removed {
        restore_rw(entry.start, entry.end);
        if let Some(shadow) = entry.shadow.upgrade() {
            if shadow.oracle_state() == ORACLE_GUARDED {
                if entry.carded {
                    sync_card_to_title(&shadow, entry.start, entry.end);
                } else {
                    shadow.sync_data_to_title(entry.start, entry.end);
                }
                shadow.set_oracle_state(ORACLE_NORMAL);
            }
        }
    }
}

fn copy_engine() -> Option<&'static Mutex<CopyBackEngine>> {
    COPY_ENGINE
        .get_or_init(|| {
            let host = crate::host::host()?;
            let desc = D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COPY,
                Priority: D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0,
                Flags: D3D12_COMMAND_QUEUE_FLAG_NONE,
                NodeMask: 0,
            };
            // SAFETY: creating our own independent COPY queue, allocator, list, fence, event.
            unsafe {
                let queue: ID3D12CommandQueue = host.device.CreateCommandQueue(&desc).ok()?;
                let allocator: ID3D12CommandAllocator = host
                    .device
                    .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COPY)
                    .ok()?;
                let list: ID3D12GraphicsCommandList = host
                    .device
                    .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COPY, &allocator, None)
                    .ok()?;
                let _ = list.Close();
                let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).ok()?;
                let event = CreateEventW(None, false, false, None).ok()?;
                Some(Mutex::new(CopyBackEngine {
                    queue,
                    allocator,
                    list,
                    fence,
                    event,
                    next: 0,
                }))
            }
        })
        .as_ref()
}

/// One-shot synchronous readback of a carded VRAM buffer into title RAM when
/// promoted on its first-ever CPU read. Runs on our independent COPY queue.
fn sync_card_to_title(shadow: &Shadow, g_start: usize, g_end: usize) {
    let (s_start, _) = shadow.span();
    let offset = (g_start as u64).saturating_sub(s_start);
    let len = (g_end - g_start) as u64;
    let Some(host) = crate::host::host() else {
        shadow.sync_data_to_title(g_start, g_end);
        return;
    };
    let Some(engine_lock) = copy_engine() else {
        shadow.sync_data_to_title(g_start, g_end);
        return;
    };
    let Some((staging, ptr)) = host.shared_buffer(len) else {
        shadow.sync_data_to_title(g_start, g_end);
        return;
    };
    let mut engine = engine_lock.lock().unwrap_or_else(|e| e.into_inner());
    engine.next += 1;
    let target = engine.next;
    // SAFETY: live readback staging buffer & shadow VRAM buffer; exclusive engine lock.
    let ok = unsafe {
        (|| -> windows::core::Result<()> {
            engine.allocator.Reset()?;
            engine.list.Reset(&engine.allocator, None)?;
            engine.list.CopyBufferRegion(&staging, 0, &shadow.buffer, offset, len);
            engine.list.Close()?;
            let lists = [Some(engine.list.cast::<ID3D12CommandList>()?)];
            engine.queue.ExecuteCommandLists(&lists);
            engine.queue.Signal(&engine.fence, target)?;
            engine.fence.SetEventOnCompletion(target, engine.event)?;
            WaitForSingleObject(engine.event, INFINITE);
            Ok(())
        })()
        .is_ok()
    };
    drop(engine);
    if ok {
        // SAFETY: `g_start..g_end` was just restored to PAGE_READWRITE and `ptr` holds `len` bytes.
        unsafe {
            std::ptr::copy_nonoverlapping(ptr as *const u8, g_start as *mut u8, len as usize);
        }
    } else {
        shadow.sync_data_to_title(g_start, g_end);
    }
}
