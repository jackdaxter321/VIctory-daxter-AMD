//! Lock-free RCU loader for the stateless hot-reloadable DLL (`victory_hot.dll`).
//!
//! Checks `%LOCALAPPDATA%\victory\hot\victory_hot.dll` once per second (1 `stat`
//! call when unchanged). When updated, shadow-copies it to `loaded_revN.dll`
//! (preventing Windows file locks on rebuild), loads it with `LoadLibraryW`,
//! validates `HOT_MAGIC` + `HOT_ABI_VERSION`, and atomically swaps `VTABLE`.
//! Old revisions stay mapped for the session (<64 KiB each), guaranteeing zero
//! use-after-unload crashes even across 8 active worker threads.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicPtr, AtomicU32, AtomicU64, Ordering};
use std::sync::{Mutex, Once};
use std::time::SystemTime;

pub const HOT_MAGIC: u32 = 0x5648_4F54;
pub const HOT_ABI_VERSION: u32 = 1;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VramPolicy {
    pub(crate) idle_ms: u64,
    pub(crate) evict_bytes: u64,
}

#[repr(C)]
pub(crate) struct HotVTable {
    pub(crate) magic: u32,
    pub(crate) abi_version: u32,
    pub(crate) revision: u32,
    pub(crate) _pad: u32,
    pub(crate) vram_keep_policy:
        extern "C" fn(budget: u64, used: u64, bar_used: u64, rebar: u8, target_pct: u64) -> VramPolicy,
    pub(crate) ram_band_policy: extern "C" fn(
        prev_band: u8,
        working: u64,
        private: u64,
        free_phys: u64,
        commit_headroom: u64,
        total_phys: u64,
        commit_limit: u64,
    ) -> u8,
    pub(crate) ram_idle_policy: extern "C" fn(avail_phys: u64, has_avail: u8, keep: u8) -> u64,
    pub(crate) bar_admit_policy:
        extern "C" fn(vram_budget: u64, vram_used: u64, bar_used: u64, bar_most: u64, req_size: u64, bar_pct: u64) -> u8,
    pub(crate) prefetch_policy:
        extern "C" fn(bytes: u64, pressure: u8, critical: u8, limited: u8, staging: u64) -> u64,
    pub(crate) first_diff: unsafe extern "C" fn(a: *const u8, b: *const u8, len: usize) -> usize,
    pub(crate) last_diff: unsafe extern "C" fn(a: *const u8, b: *const u8, len: usize) -> usize,
    pub(crate) merge_piece: unsafe extern "C" fn(now: *const u8, held: *mut u8, title: *mut u8, len: usize) -> u8,
    pub(crate) is_page_zero: unsafe extern "C" fn(ptr: *const u8, len: usize) -> u8,
    pub(crate) spin_policy: extern "C" fn(base_spin_us: u64) -> u64,
}

/// Active hot-reload vtable pointer (`null` = use built-in defaults).
static VTABLE: AtomicPtr<HotVTable> = AtomicPtr::new(std::ptr::null_mut());
static LOADED_REV: AtomicU32 = AtomicU32::new(0);
static LOAD_COUNT: AtomicU64 = AtomicU64::new(0);
static LAST_MTIME: Mutex<Option<SystemTime>> = Mutex::new(None);

#[inline]
pub(crate) fn vtable() -> Option<&'static HotVTable> {
    let ptr = VTABLE.load(Ordering::Acquire);
    // SAFETY: once published, every loaded DLL stays mapped for the lifetime
    // of the process and its `HotVTable` is a `'static` item inside that DLL.
    (!ptr.is_null()).then(|| unsafe { &*ptr })
}

pub(crate) fn revision() -> u32 {
    LOADED_REV.load(Ordering::Relaxed)
}

/// Hot-reloadable AVX2 zero-page detector exported for `victory-hle::modules::xmem`.
///
/// # Safety
/// `ptr` must point to `len` readable bytes.
#[inline]
pub unsafe fn is_page_zero(ptr: *const u8, len: usize) -> bool {
    if let Some(vt) = vtable() {
        // SAFETY: forwarded to validated C-ABI function in live DLL.
        return unsafe { (vt.is_page_zero)(ptr, len) != 0 };
    }
    // SAFETY: caller guarantees `ptr..ptr+len` is readable.
    let words = unsafe { std::slice::from_raw_parts(ptr.cast::<u64>(), len / size_of::<u64>()) };
    words.iter().all(|&w| w == 0)
}

fn hot_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("victory").join("hot"))
}

fn cleanup_old_shadows(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        if let Some(name) = entry.file_name().to_str()
            && name.starts_with("loaded_rev")
            && name.ends_with(".dll")
        {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Called once per second from `host::sweep()`. Does one `stat` call when
/// `victory_hot.dll` has not changed.
pub(crate) fn poll() {
    let Some(dir) = hot_dir() else {
        return;
    };
    static INIT: Once = Once::new();
    INIT.call_once(|| {
        let _ = std::fs::create_dir_all(&dir);
        cleanup_old_shadows(&dir);
    });
    let src = dir.join("victory_hot.dll");
    let Ok(meta) = std::fs::metadata(&src) else {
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
    load_dll(&src, &dir);
}

fn load_dll(src: &Path, dir: &Path) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};

    let seq = LOAD_COUNT.fetch_add(1, Ordering::Relaxed) + 1;
    let dst = dir.join(format!("loaded_rev{seq}_{}.dll", std::process::id()));
    if let Err(e) = std::fs::copy(src, &dst) {
        tracing::warn!(%e, "victory_hot.dll shadow copy failed (will retry on next update)");
        return;
    }
    let wide: Vec<u16> = dst.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: NUL-terminated UTF-16 path to our shadow-copied DLL.
    let module = unsafe { LoadLibraryW(wide.as_ptr()) };
    if module.is_null() {
        let e = std::io::Error::last_os_error();
        tracing::warn!(%e, path = %dst.display(), "LoadLibraryW failed for victory_hot.dll");
        return;
    }
    // SAFETY: `module` is a freshly loaded valid HMODULE; symbol name is NUL-terminated.
    let proc = unsafe { GetProcAddress(module, c"victory_hot_vtable".as_ptr().cast()) };
    let Some(proc) = proc else {
        tracing::warn!("victory_hot.dll missing victory_hot_vtable export");
        return;
    };
    // SAFETY: `victory_hot_vtable` has `extern "C" fn() -> *const HotVTable` ABI.
    let get_vtable: extern "C" fn() -> *const HotVTable = unsafe { std::mem::transmute(proc) };
    let ptr = get_vtable();
    if ptr.is_null() {
        tracing::warn!("victory_hot_vtable returned null");
        return;
    }
    // SAFETY: validated non-null pointer to `'static HotVTable` in `module`.
    let vt = unsafe { &*ptr };
    if vt.magic != HOT_MAGIC || vt.abi_version != HOT_ABI_VERSION {
        tracing::warn!(
            magic = format_args!("{:#x}", vt.magic),
            abi = vt.abi_version,
            "victory_hot.dll ABI mismatch; ignoring"
        );
        return;
    }
    VTABLE.store(ptr.cast_mut(), Ordering::Release);
    LOADED_REV.store(vt.revision, Ordering::Relaxed);
    tracing::warn!(
        rev = vt.revision,
        seq,
        "hot-reloaded victory_hot.dll live with zero restart"
    );
}
