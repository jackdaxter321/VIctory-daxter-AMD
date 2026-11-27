//! Stateless hot-reloadable policy & SIMD kernel DLL (`victory_hot.dll`).
//!
//! All live D3D12 resources, locks, and worker threads remain safely inside
//! `victory.exe`. This crate holds ONLY pure stateless functions exported via a
//! versioned C-ABI `HotVTable`, allowing ~2-second rebuilds and lock-free live
//! swaps while GTA 6 is actively running in-game.

pub const HOT_MAGIC: u32 = 0x5648_4F54; // "VHOT"
pub const HOT_ABI_VERSION: u32 = 1;
/// Increment on each live algorithm experiment to verify swap in `ram_census.txt`.
pub const HOT_REVISION: u32 = 6;

#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VramPolicy {
    pub idle_ms: u64,
    pub evict_bytes: u64,
}

#[repr(C)]
pub struct HotVTable {
    pub magic: u32,
    pub abi_version: u32,
    pub revision: u32,
    pub _pad: u32,
    pub vram_keep_policy: extern "C" fn(budget: u64, used: u64, bar_used: u64, rebar: u8, target_pct: u64) -> VramPolicy,
    pub ram_band_policy: extern "C" fn(
        prev_band: u8,
        working: u64,
        private: u64,
        free_phys: u64,
        commit_headroom: u64,
        total_phys: u64,
        commit_limit: u64,
    ) -> u8,
    pub ram_idle_policy: extern "C" fn(avail_phys: u64, has_avail: u8, keep: u8) -> u64,
    pub bar_admit_policy: extern "C" fn(vram_budget: u64, vram_used: u64, bar_used: u64, bar_most: u64, req_size: u64, bar_pct: u64) -> u8,
    pub prefetch_policy: extern "C" fn(bytes: u64, pressure: u8, critical: u8, limited: u8, staging: u64) -> u64,
    pub first_diff: unsafe extern "C" fn(a: *const u8, b: *const u8, len: usize) -> usize,
    pub last_diff: unsafe extern "C" fn(a: *const u8, b: *const u8, len: usize) -> usize,
    pub merge_piece: unsafe extern "C" fn(now: *const u8, held: *mut u8, title: *mut u8, len: usize) -> u8,
    pub is_page_zero: unsafe extern "C" fn(ptr: *const u8, len: usize) -> u8,
    pub spin_policy: extern "C" fn(base_spin_us: u64) -> u64,
}

static VTABLE: HotVTable = HotVTable {
    magic: HOT_MAGIC,
    abi_version: HOT_ABI_VERSION,
    revision: HOT_REVISION,
    _pad: 0,
    vram_keep_policy,
    ram_band_policy,
    ram_idle_policy,
    bar_admit_policy,
    prefetch_policy,
    first_diff,
    last_diff,
    merge_piece,
    is_page_zero,
    spin_policy,
};

#[unsafe(no_mangle)]
pub extern "C" fn victory_hot_vtable() -> *const HotVTable {
    &raw const VTABLE
}

extern "C" fn vram_keep_policy(
    budget: u64,
    used: u64,
    _bar_used: u64,
    rebar: u8,
    target_pct: u64,
) -> VramPolicy {
    const KEPT_MS: u64 = 600_000;
    const IDLE_MS: u64 = 5_000;
    const SHORT_MS: u64 = 3_000;
    if budget == 0 {
        return VramPolicy { idle_ms: IDLE_MS, evict_bytes: u64::MAX };
    }
    let share = |percent: u64| budget / 100 * percent;
    // Match original Belobug's safe 85% / 93% VRAM texture retention unless
    // explicitly overridden in live_tune.txt, preventing black/missing textures.
    if target_pct != 0 {
        let target = target_pct.clamp(55, 92);
        let high = (target + 5).min(95);
        return if used < share(high) {
            VramPolicy { idle_ms: KEPT_MS, evict_bytes: u64::MAX }
        } else {
            VramPolicy { idle_ms: SHORT_MS, evict_bytes: used.saturating_sub(share(target)) }
        };
    }
    let _ = rebar;
    if used < share(85) {
        VramPolicy { idle_ms: KEPT_MS, evict_bytes: u64::MAX }
    } else if used < share(93) {
        VramPolicy { idle_ms: IDLE_MS, evict_bytes: used.saturating_sub(share(80)) }
    } else {
        VramPolicy { idle_ms: SHORT_MS, evict_bytes: used.saturating_sub(share(84)) }
    }
}

extern "C" fn ram_band_policy(
    prev_band: u8,
    working: u64,
    private: u64,
    free_physical: u64,
    commit_headroom: u64,
    total_physical: u64,
    commit_limit: u64,
) -> u8 {
    const GIB: u64 = 1024 * 1024 * 1024;
    const CALM: u8 = 0;
    const WATCH: u8 = 1;
    const HIGH: u8 = 2;

    // Goldilocks 32 GB thresholds:
    // - Calm (< 20 GB WS & >= 5.5 GB free): zero eviction overhead.
    // - Watch (20..24 GB WS or 3.5..5.5 GB free): smooth LRU window_budget_mb cap
    //   (no panic keep=0 eviction, so front_ms stays low!).
    // - High (>= 24 GB WS or < 3.5 GB free): aggressive keep=0 eviction BEFORE
    //   Windows starts paging out GTA 6 (which caused 1.5 FPS).
    let high = private * 10 >= commit_limit * 8
        || working * 100 >= total_physical * 75
        || free_physical < 3 * GIB + (GIB / 2)
        || commit_headroom < 3 * GIB;
    let watch = private * 10 >= commit_limit * 7
        || working * 100 >= total_physical * 62
        || free_physical < 5 * GIB + (GIB / 2)
        || commit_headroom < 5 * GIB;
    let wanted = if high {
        HIGH
    } else if watch {
        WATCH
    } else {
        CALM
    };
    let safe_high = private * 10 <= commit_limit * 7
        && working * 100 <= total_physical * 70
        && free_physical >= 4 * GIB + (GIB / 2)
        && commit_headroom >= 5 * GIB;
    let safe_watch = private * 10 <= commit_limit * 6
        && working * 100 <= total_physical * 58
        && free_physical >= 6 * GIB
        && commit_headroom >= 6 * GIB;
    match (prev_band, wanted) {
        (HIGH, CALM) if !safe_high => WATCH,
        (WATCH, CALM) if !safe_watch => WATCH,
        _ => wanted,
    }
}

extern "C" fn ram_idle_policy(avail_phys: u64, has_avail: u8, keep: u8) -> u64 {
    const GIB: u64 = 1024 * 1024 * 1024;
    const KEPT_MS: u64 = 300_000;
    const CALM_MS: u64 = 15_000;
    const MODERATE_MS: u64 = 4_000;
    const HIGH_MS: u64 = 1_500;
    if has_avail == 0 {
        return CALM_MS;
    }
    if keep != 0 && avail_phys >= 10 * GIB {
        return KEPT_MS;
    }
    if avail_phys < 4 * GIB {
        HIGH_MS
    } else if avail_phys < 6 * GIB {
        MODERATE_MS
    } else {
        CALM_MS
    }
}

extern "C" fn bar_admit_policy(
    vram_budget: u64,
    vram_used: u64,
    bar_used: u64,
    bar_most: u64,
    req_size: u64,
    bar_pct: u64,
) -> u8 {
    if bar_most == 0 || bar_used.saturating_add(req_size) > bar_most {
        return 0;
    }
    let pct = if bar_pct != 0 { bar_pct.clamp(60, 96) } else { 90 };
    if vram_budget > 0 && vram_used.saturating_add(req_size) > vram_budget / 100 * pct {
        return 0;
    }
    1
}

extern "C" fn prefetch_policy(
    bytes: u64,
    pressure: u8,
    critical: u8,
    limited: u8,
    staging: u64,
) -> u64 {
    const GIB: u64 = 1 << 30;
    if critical != 0 {
        bytes.min(16 << 20)
    } else if pressure != 0 || (limited != 0 && staging >= GIB) {
        bytes.min(64 << 20)
    } else {
        bytes
    }
}

extern "C" fn spin_policy(base_spin_us: u64) -> u64 {
    base_spin_us
}

/// AVX2 32-byte SIMD forward first-difference scanner. Returns `len` if equal.
unsafe extern "C" fn first_diff(a: *const u8, b: *const u8, len: usize) -> usize {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 checked above; caller guarantees valid `[0..len)` slices.
        return unsafe { first_diff_avx2(a, b, len) };
    }
    // SAFETY: caller guarantees valid `[0..len)` slices.
    let (sa, sb) = unsafe { (std::slice::from_raw_parts(a, len), std::slice::from_raw_parts(b, len)) };
    sa.iter().zip(sb).position(|(x, y)| x != y).unwrap_or(len)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn first_diff_avx2(a: *const u8, b: *const u8, len: usize) -> usize {
    use std::arch::x86_64::*;
    let mut i = 0usize;
    // 128-byte (2 cache lines, 4× YMM) unrolled fast-skip with single branch.
    while i + 128 <= len {
        // SAFETY: `i + 128 <= len` and caller guarantees valid ranges.
        unsafe {
            let e0 = _mm256_cmpeq_epi8(_mm256_loadu_si256(a.add(i).cast()), _mm256_loadu_si256(b.add(i).cast()));
            let e1 = _mm256_cmpeq_epi8(_mm256_loadu_si256(a.add(i + 32).cast()), _mm256_loadu_si256(b.add(i + 32).cast()));
            let e2 = _mm256_cmpeq_epi8(_mm256_loadu_si256(a.add(i + 64).cast()), _mm256_loadu_si256(b.add(i + 64).cast()));
            let e3 = _mm256_cmpeq_epi8(_mm256_loadu_si256(a.add(i + 96).cast()), _mm256_loadu_si256(b.add(i + 96).cast()));
            let all = _mm256_and_si256(_mm256_and_si256(e0, e1), _mm256_and_si256(e2, e3));
            if _mm256_movemask_epi8(all) != -1 {
                for (off, eq) in [(0usize, e0), (32, e1), (64, e2), (96, e3)] {
                    let m = _mm256_movemask_epi8(eq) as u32;
                    if m != u32::MAX {
                        return i + off + (!m).trailing_zeros() as usize;
                    }
                }
            }
        }
        i += 128;
    }
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len` and caller guarantees valid ranges.
        let (va, vb) = unsafe {
            (
                _mm256_loadu_si256(a.add(i).cast()),
                _mm256_loadu_si256(b.add(i).cast()),
            )
        };
        let mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(va, vb)) as u32;
        if mask != u32::MAX {
            return i + (!mask).trailing_zeros() as usize;
        }
        i += 32;
    }
    while i < len {
        // SAFETY: `i < len`.
        if unsafe { *a.add(i) != *b.add(i) } {
            return i;
        }
        i += 1;
    }
    len
}

/// AVX2 32-byte SIMD reverse last-difference scanner. Returns `len` if equal.
unsafe extern "C" fn last_diff(a: *const u8, b: *const u8, len: usize) -> usize {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 checked above; caller guarantees valid `[0..len)` slices.
        return unsafe { last_diff_avx2(a, b, len) };
    }
    // SAFETY: caller guarantees valid `[0..len)` slices.
    let (sa, sb) = unsafe { (std::slice::from_raw_parts(a, len), std::slice::from_raw_parts(b, len)) };
    sa.iter().zip(sb).rposition(|(x, y)| x != y).unwrap_or(len)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn last_diff_avx2(a: *const u8, b: *const u8, len: usize) -> usize {
    use std::arch::x86_64::*;
    let mut end = len;
    // 128-byte reverse unrolled fast-skip.
    while end >= 128 {
        let i = end - 128;
        // SAFETY: `i + 128 <= len`.
        unsafe {
            let e3 = _mm256_cmpeq_epi8(_mm256_loadu_si256(a.add(i + 96).cast()), _mm256_loadu_si256(b.add(i + 96).cast()));
            let e2 = _mm256_cmpeq_epi8(_mm256_loadu_si256(a.add(i + 64).cast()), _mm256_loadu_si256(b.add(i + 64).cast()));
            let e1 = _mm256_cmpeq_epi8(_mm256_loadu_si256(a.add(i + 32).cast()), _mm256_loadu_si256(b.add(i + 32).cast()));
            let e0 = _mm256_cmpeq_epi8(_mm256_loadu_si256(a.add(i).cast()), _mm256_loadu_si256(b.add(i).cast()));
            let all = _mm256_and_si256(_mm256_and_si256(e0, e1), _mm256_and_si256(e2, e3));
            if _mm256_movemask_epi8(all) != -1 {
                for (off, eq) in [(96usize, e3), (64, e2), (32, e1), (0, e0)] {
                    let m = _mm256_movemask_epi8(eq) as u32;
                    if m != u32::MAX {
                        return i + off + (31 - (!m).leading_zeros() as usize);
                    }
                }
            }
        }
        end = i;
    }
    while end >= 32 {
        let i = end - 32;
        // SAFETY: `i + 32 <= len`.
        let (va, vb) = unsafe {
            (
                _mm256_loadu_si256(a.add(i).cast()),
                _mm256_loadu_si256(b.add(i).cast()),
            )
        };
        let mask = _mm256_movemask_epi8(_mm256_cmpeq_epi8(va, vb)) as u32;
        if mask != u32::MAX {
            let diff = !mask;
            return i + (31 - diff.leading_zeros() as usize);
        }
        end = i;
    }
    while end > 0 {
        end -= 1;
        // SAFETY: `end < len`.
        if unsafe { *a.add(end) != *b.add(end) } {
            return end;
        }
    }
    len
}

/// AVX2 branchless byte-wise 3-way merge: where `now[i] != held[i]`, writes
/// `now[i]` into both `held[i]` and `title[i]`. Returns 1 if `title` changed.
unsafe extern "C" fn merge_piece(now: *const u8, held: *mut u8, title: *mut u8, len: usize) -> u8 {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 checked above; caller guarantees valid disjoint buffers.
        return unsafe { merge_piece_avx2(now, held, title, len) };
    }
    let mut differs = 0u8;
    for i in 0..len {
        // SAFETY: `i < len`.
        unsafe {
            let n = *now.add(i);
            let h = *held.add(i);
            if n != h {
                let t = *title.add(i);
                differs |= n ^ t;
                *title.add(i) = n;
                *held.add(i) = n;
            }
        }
    }
    u8::from(differs != 0)
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn merge_piece_avx2(now: *const u8, held: *mut u8, title: *mut u8, len: usize) -> u8 {
    use std::arch::x86_64::*;
    let mut changed = 0u32;
    let mut i = 0usize;
    // 64-byte (full Zen 3 cache line) unrolled equal-skip: zero title reads
    // and zero writes on unchanged cache lines.
    while i + 64 <= len {
        // SAFETY: `i + 64 <= len`.
        unsafe {
            let vn0 = _mm256_loadu_si256(now.add(i).cast());
            let vh0 = _mm256_loadu_si256(held.add(i).cast());
            let eq0 = _mm256_cmpeq_epi8(vn0, vh0);
            let vn1 = _mm256_loadu_si256(now.add(i + 32).cast());
            let vh1 = _mm256_loadu_si256(held.add(i + 32).cast());
            let eq1 = _mm256_cmpeq_epi8(vn1, vh1);
            if _mm256_movemask_epi8(_mm256_and_si256(eq0, eq1)) != -1 {
                if _mm256_movemask_epi8(eq0) != -1 {
                    let vt0 = _mm256_loadu_si256(title.add(i).cast());
                    let m0 = _mm256_blendv_epi8(vn0, vt0, eq0);
                    changed |= !(_mm256_movemask_epi8(_mm256_cmpeq_epi8(m0, vt0)) as u32);
                    _mm256_storeu_si256(title.add(i).cast(), m0);
                    _mm256_storeu_si256(held.add(i).cast(), vn0);
                }
                if _mm256_movemask_epi8(eq1) != -1 {
                    let vt1 = _mm256_loadu_si256(title.add(i + 32).cast());
                    let m1 = _mm256_blendv_epi8(vn1, vt1, eq1);
                    changed |= !(_mm256_movemask_epi8(_mm256_cmpeq_epi8(m1, vt1)) as u32);
                    _mm256_storeu_si256(title.add(i + 32).cast(), m1);
                    _mm256_storeu_si256(held.add(i + 32).cast(), vn1);
                }
            }
        }
        i += 64;
    }
    while i + 32 <= len {
        // SAFETY: `i + 32 <= len`.
        unsafe {
            let vn = _mm256_loadu_si256(now.add(i).cast());
            let vh = _mm256_loadu_si256(held.add(i).cast());
            let eq = _mm256_cmpeq_epi8(vn, vh);
            if _mm256_movemask_epi8(eq) != -1 {
                let vt = _mm256_loadu_si256(title.add(i).cast());
                let merged = _mm256_blendv_epi8(vn, vt, eq);
                let same_t = _mm256_cmpeq_epi8(merged, vt);
                changed |= !(_mm256_movemask_epi8(same_t) as u32);
                _mm256_storeu_si256(title.add(i).cast(), merged);
                _mm256_storeu_si256(held.add(i).cast(), vn);
            }
        }
        i += 32;
    }
    let mut tail_diff = 0u8;
    while i < len {
        // SAFETY: `i < len`.
        unsafe {
            let n = *now.add(i);
            let h = *held.add(i);
            if n != h {
                let t = *title.add(i);
                tail_diff |= n ^ t;
                *title.add(i) = n;
                *held.add(i) = n;
            }
        }
        i += 1;
    }
    u8::from(changed != 0 || tail_diff != 0)
}

/// AVX2 `vptest` 256-bit all-zero page detector (1 = all zero, 0 = non-zero).
unsafe extern "C" fn is_page_zero(ptr: *const u8, len: usize) -> u8 {
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("avx2") {
        // SAFETY: AVX2 checked above; caller guarantees valid readable page.
        return unsafe { is_page_zero_avx2(ptr, len) };
    }
    // SAFETY: caller guarantees valid readable bytes.
    let bytes = unsafe { std::slice::from_raw_parts(ptr, len) };
    u8::from(bytes.iter().all(|&b| b == 0))
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn is_page_zero_avx2(ptr: *const u8, len: usize) -> u8 {
    use std::arch::x86_64::*;
    let mut i = 0usize;
    while i + 128 <= len {
        // SAFETY: `i + 128 <= len`.
        unsafe {
            let v0 = _mm256_loadu_si256(ptr.add(i).cast());
            let v1 = _mm256_loadu_si256(ptr.add(i + 32).cast());
            let v2 = _mm256_loadu_si256(ptr.add(i + 64).cast());
            let v3 = _mm256_loadu_si256(ptr.add(i + 96).cast());
            let acc = _mm256_or_si256(_mm256_or_si256(v0, v1), _mm256_or_si256(v2, v3));
            if _mm256_testz_si256(acc, acc) == 0 {
                return 0;
            }
        }
        i += 128;
    }
    while i < len {
        // SAFETY: `i < len`.
        if unsafe { *ptr.add(i) != 0 } {
            return 0;
        }
        i += 1;
    }
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn avx2_diff_and_merge_match_scalar() {
        let mut a = vec![0x11u8; 4096];
        let mut b = vec![0x11u8; 4096];
        assert_eq!(unsafe { first_diff(a.as_ptr(), b.as_ptr(), a.len()) }, a.len());
        assert_eq!(unsafe { last_diff(a.as_ptr(), b.as_ptr(), a.len()) }, a.len());

        a[37] = 0x22;
        a[4051] = 0x33;
        assert_eq!(unsafe { first_diff(a.as_ptr(), b.as_ptr(), a.len()) }, 37);
        assert_eq!(unsafe { last_diff(a.as_ptr(), b.as_ptr(), a.len()) }, 4051);

        let mut title = vec![0x99u8; 4096];
        let changed = unsafe { merge_piece(a.as_ptr(), b.as_mut_ptr(), title.as_mut_ptr(), a.len()) };
        assert_eq!(changed, 1);
        assert_eq!(title[37], 0x22);
        assert_eq!(title[4051], 0x33);
        assert_eq!(title[38], 0x99);
        assert_eq!(b[37], 0x22);
        assert_eq!(b[4051], 0x33);
        // Second merge with identical now/held reports no change.
        let changed2 = unsafe { merge_piece(a.as_ptr(), b.as_mut_ptr(), title.as_mut_ptr(), a.len()) };
        assert_eq!(changed2, 0);
    }

    #[test]
    fn avx2_zero_page_detects_single_nonzero_byte() {
        let mut page = vec![0u8; 4096];
        assert_eq!(unsafe { is_page_zero(page.as_ptr(), page.len()) }, 1);
        page[4095] = 1;
        assert_eq!(unsafe { is_page_zero(page.as_ptr(), page.len()) }, 0);
        page[4095] = 0;
        page[129] = 0x80;
        assert_eq!(unsafe { is_page_zero(page.as_ptr(), page.len()) }, 0);
    }
}
