# PRD: Deep Architectural Changes for 60 FPS+ (100% Lossless Series X Visuals)

- **Project:** VIctory-Belobug-AMD (`game_scarlett_master.exe` Xbox Series X compatibility layer)
- **Target Hardware Baseline:** AMD Ryzen 7 5700X (8C / 16T), 32 GB DDR4 RAM, AMD Radeon RX 9070 XT (16 GB VRAM, ReBAR enabled)
- **Visual Constraint:** **100% lossless Series X visual fidelity** (zero resolution/LOD/texture-quality regressions, fixed character heads via `SLOT_TABLE_STRIDES` + `VICTORY_SWEEP_PER_HEAP=1`, zero black-texture eviction)
- **Performance Goal:**
  - **Milestone 1 (30 FPS Locked):** `<= 33.3 ms` p95 frame time across cutscenes, driving, and heavy 6,000–9,000 draw open-world districts
  - **Milestone 2 (60 FPS+ Target):** `<= 16.6 ms` p95 frame time (`cpu_prep_ms <= 12.0 ms`, `gpu_ms <= 14.0 ms`, `gap <= 3.0 ms`) with `VICTORY_FRAME_INTERVAL_MS=16.667` (game clock locked at `1.00x`)

---

## 1. Measured Live Baseline & Frame-Time X-Ray

Across 30+ minutes of live telemetry (`%LOCALAPPDATA%\victory\ram_census.txt`), the RX 9070 XT is **not** the primary bottleneck at 1080p (`gpu_wait_ms = 0.0 ms` in steady state, `12.0 / 14.4 GB` VRAM with `4.7–5.0 GB` sharp world textures resident). Almost 100% of frame time is **CPU overhead from emulating unified console memory over split PC CPU/GPU memory**.

### 1.1 Measured Progression So Far (Series X 1080p, 100% Lossless)

| Scene Type | Baseline (No Ports) | Ports #1,#2,#5,#6,#7 + Hot Rev 6 | **Current Rebased Build** *(Fused `ask_once`, `wide_each_ref`, `relay_keep_snaps=1`, Parallel Preludes, `ask_spread=0`, `join_parts=8`, RDNA4 v2)* | Remaining Gap to 30 FPS (`33.3 ms`) | Remaining Gap to 60 FPS (`16.6 ms`) |
|---|---:|---:|---:|---:|---:|
| **Scene / Light World (`~3.2k draws`)** | `60.6 ms` (`16.5 FPS`) | `42.2 ms` (`23.7 FPS`) | **`34.2 ms` (`29.2 FPS`, `prep=25.8 ms`)** | **`-0.9 ms`** | `-17.6 ms` |
| **Open World (`~4.6k–5.0k draws`)** | `65.7 ms` (`15.2 FPS`) | `48.5 ms` (`20.6 FPS`) | **`40.0 ms` (`25.0 FPS`, `prep=27.8 ms`)** | **`-6.7 ms`** | `-23.4 ms` |
| **Heavy City (`~5.7k–5.9k draws`)** | `64.5 ms` (`15.5 FPS`) | `53.3 ms` (`18.8 FPS`) | **`41.8 ms` (`23.9 FPS`, `prep=26.9 ms`)** | **`-8.5 ms`** | `-25.2 ms` |

### 1.2 Live Per-Stage X-Ray (Current Build, `ask_spread=0`, `join_parts=8`, `relay_keep_snaps=1`, `gpu_wait_ms=0.0 ms`)

| Stage | Light World (`3.2k draws`: `34.2 ms`) | Heavy World (`5.7k draws`: `41.8 ms`) | Primary Root Cause |
|---|---:|---:|---|
| **`front_ms`** (`copy_ms` `9.4–10.6` + prelude/deferred `5.0–5.4`) | **`14.5 ms`** | **`15.8 ms`** | Copying dirty >4 GiB title shadow buffers (`copy_ms`) + D3D12 prelude/deferred recording |
| **`gap`** (`frame_ms - cpu_prep_ms`) | **`8.4 ms`** | **`14.9 ms`** | **Scales `+6.5 ms` with draw count (`3.2k → 5.7k`)**: 36k–67k list calls hitting `HostList` mutexes/HashMaps + `back_ms` core contention + 11k/s transition faults |
| **`ask_ms`** (`watch::ask_once`, `ask_spread=0`) | **`5.3 ms`** | **`5.3 ms`** | Kernel `GetWriteWatch(RESET)` page-table walks & cross-core TLB shootdowns |
| **`card_ms`** (`card_before` + `send::take`) | **`2.1 ms`** | **`2.1 ms`** | Staging dirty CPU→VRAM card uploads + GPU hash passes |
| **`stale_ms`** (`stale_under_flights`) | **`1.5 ms`** | **`1.7 ms`** | Merging CPU writes into buffers under in-flight shader writes |
| **`heaps_ms`** (`SyncedHeaps` + `make_waiting`) | **`1.4 ms`** | **`1.1 ms`** | Waiting for `victory-heap-sync` + descriptor mirroring |
| **`snap_ms`** (`take_snapshots`, `snap_mb=4.9 MB`) | **`0.6 ms`** | **`0.8 ms`** | **Crushed `-90%` by `relay_keep_snaps=1`** (was `7.1–8.9 ms` / `30+ MB`!) |
| *(Async)* **`back_ms`** (`relay_worker` + `land` + `wide`) | *`12.0 ms`* | *`14.6 ms`* | Burns 4+ cores on 8C/16T 5700X, inflating `gap` and `front_ms` |

### 1.3 Already Implemented in Current Build (Foundation)
1. **Renderer Ports #1, #2, #5, #6, #7 enabled:** In-place 174 MB 32-bit constants heap (`VICTORY_PORT_CONSTANTS=1`), byte-checked descriptor store hooks (`VICTORY_PORT_DESCRIPTORS=1`), raw 16-byte in-place CBVs (`VICTORY_PORT_CBV=1`), shared `GUARDS` `RwLock` + per-block atomic claims (`VICTORY_PORT_GUARD=1`), early heap sync + 64-shard journal (`VICTORY_PORT_JOURNAL=1`).
2. **Fused Single-Pass Parallel `watch::ask_once()` + In-Place Skip:** Eliminated `ask_rest`, O(N²) `alone_ranges` scan, 3 of 4 `journal_mut()` locks per submission, and redundant `GetWriteWatch` on Port #1 in-place shadows.
3. **Zero-Boxing Lock-Free `wide_each_ref` Pool:** Replaced `Box<dyn FnOnce>` per-thread allocations and queue mutex pops with scoped atomic work-stealing `EachBatch` across `refresh_front`, `refresh_spans`, `fill`, `flush_all`, `take_snapshots`, `take_all`, `copy_all`, `find_pieces`, and `prelude`.
4. **Relay-Compatible Parallel Incremental Snapshots (`relay_keep_snaps=1`) + `VICTORY_CARD_BUFFERS_MIN_MB=1`:** Keeps `self.before` attached across submissions with 64 KiB piece dirty tracking + offloads `1–4 MiB` shader-written buffers to idle VRAM.
5. **Parallel D3D12 `HostList::prelude()` Recording + Zero-HashMap Barrier Planning + `WIDE_PLAN_STEPS=512`.**
6. **AVX2 Kernels (`safecopy.rs`, `victory_hot.dll`, `find_pieces`, `vmovntdqa` WC streaming reads) + Lock-Free `land::Pool` + Zero-Page Working-Set Trimmer + Safe 2 GB ReBAR/Window VRAM Caps.**

---

## 2. Why `<= 16.6 ms` (60 FPS+) Requires Deeper Architectural Porting

To cross from **~20–30 FPS (`33–50 ms`)** to **60 FPS+ (`<= 16.6 ms`)**, micro-optimizing memory copies is mathematically insufficient:
- Even at 40 GB/s DDR4 bandwidth, watching, copying, snapshotting, comparing, and landing **hundreds of MB/frame** across 17–20 serial submissions on one `victory-submit` thread hits a hard floor around **`~22–28 ms`**.
- **Core Architectural Principle:** Stop emulating unified memory via copy-watch-diff-merge; **port the remaining memory heaps, dirty tracking, submission pipeline, and command recording so the GPU reads/writes title memory directly and work runs fully pipelined.**

### Target 60 FPS Budget (`<= 16.6 ms` Frame)
- `cpu_prep_ms` (critical path on `victory-submit`): **`<= 10.0 ms`**
  - `front_ms` (`copy_ms` + deferred + prelude): `<= 4.5 ms`
  - `ask_ms`: `<= 1.0 ms`
  - `snap_ms`: `<= 0.3 ms`
  - `card_ms`: `<= 1.2 ms`
  - `stale_ms`: `<= 0.5 ms`
  - `heaps_ms`: `<= 0.5 ms`
  - D3D12 `ExecuteCommandLists` + lock overhead: `<= 2.0 ms`
- `back_ms` (async `relay_worker` CPU load): **`<= 4.0 ms`** (minimal core contention with game threads)
- `gap` (game threads + `VICTORY_THIN` translation + present): **`<= 3.0 ms`**
- GPU execution (`RX 9070 XT` at 1080p/1440p): **`<= 14.0 ms`** (overlapped with CPU)

### 2.1 What Is Actually Required for 60 FPS (The Real Holdups — Pre-Profile Analysis)

Live telemetry (`PID 300`, `4,500–5,800 draws`, `40.7–42.8 ms` / `23.4–24.6 FPS`, `gpu_wait_ms = 0.0 ms`) proved that **the RX 9070 XT GPU is NOT the bottleneck**, and **no single port** takes open world from `24 → 60 FPS`. Every millisecond of the `41 ms` open-world frame sits in **4 distinct CPU buckets**, and reaching `<= 16.6 ms` (60 FPS) requires cutting **all four**:

| Bucket | Measured Cost (`5.5k draws`) | Root Cause (Measured Evidence) | Which Ports Actually Cut It |
|---|---:|---|---|
| **1. `gap`** *(biggest unknown!)* | **`~16.0 ms`** | GTA 6 game threads + `VICTORY_THIN` command recording + **`60k–83k/sec` Windows page faults** stalling game threads + `back_ms` (`10–12 ms`) fighting for Ryzen 5700X cores. *Alone is nearly the entire `16.6 ms` 60 FPS budget!* | **Port #11 (VEH lock fixed)** frees cores (`-2 to -4 ms`), **Port #9** kills 80k/s write-guard faults (`-3 to -6 ms`), **Port #12B** removes per-draw table cloning, **Port #10** overlaps `submit` with `gap`. *(Needs `VICTORY_PROFILE` flamegraph to verify exact functions!)* |
| **2. `copy_ms`** | **`~9.0 ms`** | Copying `~30 MB/frame` (`350–500 MB/s`) into >4 GiB shadow buffers. `hot_copies.txt` proved **19 of the top 20 hottest copy buffers** are `cover=Scattered`, `cover=None` (private `VirtualAlloc`), or `cover=Holes` — NOT contiguous `Cover::Run` — so naive `OpenExistingHeap` (Port #20) hit `0` of them! | **Port #8B / #8C** — change `xmem.rs` to back non-sparse dynamic pools with contiguous `SEC_COMMIT` sections, or patch GTA 6's top upload allocators directly into ReBAR `GPU_UPLOAD` rings. |
| **3. `ask_ms`** | **`~5.5 ms`** | Windows kernel `GetWriteWatch` page-table walks & cross-core TLB shootdowns. | **Port #8** (in-place buffers are never watched) + **Port #9** (patched dirty-write tracking replaces `GetWriteWatch` with a 3-instruction atomic bitmap). |
| **4. `def + pre + stale + card + heaps + snap`** | **`~10.5 ms`** | Serial `run_deferred()` (`3.8 ms`), preludes (`1.8 ms`), stale merges (`1.6 ms`), card hash/upload (`1.5 ms`), heap sync (`1.5 ms`), snaps (`0.7 ms`). | **Port #11 (VEH lock fixed)** already proved **`-5 ms` `cpu_prep` + `-50%` `back_ms`**, **Port #23 (fixed)** cuts `def_ms`, **Port #10** overlaps `pre`/`card`/`heaps`. |

**Realistic Honesty-First Milestones (pre-profile — see Section 2.2 for post-profile corrections):**
- **Milestone A (`~30–35 FPS` locked in open world):** Fix Port #11's VEH lock bug (`-5 ms` prep + `-5.5 ms` async `back_ms`) + fix Port #23 (`def_ms`).
- **Milestone B (`~45–50 FPS` in open world):** **Port #8B/8C** (kills `9 ms` `copy_ms`) + **Port #9** (kills `5.5 ms` `ask_ms` + 80k/s page-fault `gap`).
- **Milestone C (`60 FPS+` / `<= 16.6 ms`):** **Port #10** (pipelined submit overlapping `gap`) + **Port #12B** (native bindless descriptors) + whatever hidden hotspots `VICTORY_PROFILE` reveals inside `gap`.

### 2.2 Post-Profile Re-Analysis (`VICTORY_PROFILE` 10s Boat Open-World Capture — `PID 5488`, `35.6–41.9 ms`)

A live 500 Hz symbolized `VICTORY_PROFILE` capture (`%LOCALAPPDATA%\victory\profile_live.txt`, symbolized against `target\release\victory.pdb`) during 10 seconds of open-world boat driving (`3,734–4,543 draws`, **`27.1–28.1 FPS`** with fixed Port #11 + Port #23, `cpu_prep_ms = 21.5–25.3 ms`, `gap = 14.0–16.6 ms`) **fundamentally overturned our pre-profile assumptions about `gap`**:

#### Measured CPU Consumption Across the Entire Process (10,000 ms Wall Clock)
| Thread Group | CPU Time (10s) | Equivalent Full Cores | Active % | Top Symbolized Hotspots |
|---|---:|---:|---:|---|
| **`victory-list-0..5` (`VICTORY_THIN`)** | **`37,466 ms`** | **`3.75 cores` (#1!)** | **`74.4%`** | **`76.8%` `draw::State::bind`**, **`65.2%` `draw::State::tables`**, **`57.7%` `list::execute_indirect`**, **`43.1%` `draw::State::prepare_for`**, `16.3%` `draw::readable`, `9.2%` `make_twinned`, **`7.7%` leaf `HostHeap::keep`**, `23.4%` `D3D12Core.dll`, `13.8%` `amdxc64.dll`, `6.1%` `win32u.dll` |
| **`GAME_THREAD` (~15 GTA 6 threads)** | `34,692 ms` | `3.47 cores` | **`15.1%`** *(84.9% asleep!)* | **`79.3%` waiting in `NtWaitForSingleObject`** (waiting for `victory-list` / `victory-submit`!). Active samples: `16.2%` title loop `+0x4fb0c03`, `4.1%` `XApuEnqueueCommand`/`OpusDecoder`, `4.1%` `create_placed_srv`. **`~0%` in `watch.rs` VEH handler!** |
| **`victory-wide-0..5`** | `7,138 ms` | `0.71 cores` | `13.2%` | **`28.6%` `texture::Staging::refresh` (`11.9%` leaf `texture::digest`!)**, `19.0%` `Shadow::nothing_new`, `14.3%` `refresh_spans`, `11.9%` `Shadow::update_free`, `11.9%` `find_pieces` |
| **`victory-submit`** | `5,843 ms` | `0.58 cores` | **`61.7%`** *(38.3% = `14 ms` `gap` waiting!)* | `18.3%` `wide_each_ref` / `refresh_spans`, `17.1%` `watch::ask_once` (`13.4%` `kernel_written`), **`11.0%` `RawVecInner::finish_grow` (heap allocs!)**, `8.5%` `Host::card_steps`, `7.3%` `Staging::refresh` |
| **`victory-aside` + `victory-views`** | **`6,077 ms`** | **`0.61 cores`** | `16%` / `9%` | **`100%` inside `draw::heap_buffer_pass`** (`HostHeap::mirror`, `make_twinned`, `shadow::lookup`, `view_at`, `RawVec::finish_grow`) |
| **`victory-relay`** | `3,078 ms` | `0.31 cores` | `29.1%` | `97.1%` `Host::relay_land` (`relay_card_back`, `Layout::tile`, `release_dynamic`, `tables_done`, `victory_safe_copy/merge`) |
| **`victory-heap-sync`** | `2,031 ms` | `0.20 cores` | `15.4%` | `88.9%` `descriptor::sync_heaps` (`50%` `HostHeap::mirror`, `16.7%` `RawVec::finish_grow`, `16.7%` `clear_twin`) |
| **`victory-late-wait`** | `1,484 ms` | `0.15 cores` | `30.7%` | `24.8%` `D3D12Core.dll` / `23.8%` `amdxc64.dll` / `19.8%` `win32u.dll` |

#### Audit: What Section 2.1 Got Right vs. Wrong
- **CONFIRMED RIGHT:**
  1. `gpu_wait_ms = 0.0 ms` — RX 9070 XT is completely idle waiting on CPU.
  2. `victory-submit` (`cpu_prep_ms = 21.5–25.3 ms`) is dominated by `copy_ms` (`7.1–8.4 ms`), `ask_ms` (`4.9–5.3 ms` — `13.4%` `kernel_written` syscall), and `def_ms` (`3.1–3.7 ms`).
  3. **Port #11 (with VEH lock bug fixed)** is a **confirmed real win**: `cpu_prep_ms` dropped from `26.5–27.5 ms → 21.5–23.6 ms` (`-4 to -5 ms`), `back_ms` dropped from `10.8–11.8 ms → 7.7–8.7 ms`, `heaps_ms` dropped to `0.5–1.2 ms`, lifting open-world FPS to **`27.1–28.1 FPS`** even while the 500 Hz profiler was running!
- **PROVED WRONG (Huge Course Correction!):**
  1. **We blamed `gap = 14–16 ms` on GTA 6 game threads + 80k/s write-guard page faults — WRONG!** `GAME_THREAD` has **`~0%` samples in `watch.rs` VEH** and is **`84.9%` ASLEEP**. Meanwhile **`victory-submit` is waiting `38.3%` of wall time (`~14 ms` = the ENTIRE `gap`!)** for **`victory-list-0..5`** to finish translating command lists!
  2. **The #1 CPU bottleneck in the entire emulator (`37.5 CPU-seconds = 3.75 FULL CORES!`) is `victory-list-0..5` -> `draw::State::bind` (`76.8%`) -> `draw::State::tables` (`65.2%`) -> `list::execute_indirect` (`57.7%`) -> `draw::State::prepare_for` (`43.1%`) + `HostHeap::keep` (`7.7%` leaf) + D3D12/AMD descriptor calls (`23.4%` `D3D12Core` + `13.8%` `amdxc64` + `6.1%` `win32u`)!** We had mistakenly ranked `Port #12B` down at `#9` — **it is actually #1 by a landslide!**
  3. **Three brand-new hotspots surfaced that weren't in Section 2.1 at all:**
     - **`victory-submit` `RawVecInner::finish_grow` = `11.0%` of `victory-submit` (`~2.4 ms/frame`!)** — dynamic `Vec` allocations/re-allocations happening every submission!
     - **`draw::heap_buffer_pass` = `6.1 CPU-seconds` (`0.61 cores`)** across `victory-aside` + `victory-views`!
     - **`texture::Staging::refresh` / `texture::digest` = `28.6%` of `victory-wide` (`#1 leaf` at `11.9%`!)** — CPU-hashing/detiling title-written textures on `victory-wide` every frame!

#### Corrected 60 FPS Path (Profile-Backed!)
1. **#1 — Port #24 (`victory-list` `State::tables` + `execute_indirect` + `prepare_for` + `HostHeap::keep` — attacks `3.75 cores` & `14 ms` `gap`!):** Cut `victory-list` CPU by 60–80% via direct table reuse/caching, zero-copy `execute_indirect` fast path, and avoiding per-draw `CreateShaderResourceView` / `CopyDescriptorsSimple` / `HostHeap::keep` churn (`D3D12Core` + `amdxc64` + `win32u`) → **`-8 to -12 ms` off `gap` + `-2 ms` from freed cores (`28 → 40–45 FPS`)**!
2. **#2 — Port #25 (`victory-submit` zero-alloc `RawVec` reuse `11%` + `heap_buffer_pass` `0.61 cores` + AVX2/skip `texture::digest` `28.6%` of `victory-wide`):** **`-3 to -5 ms` off `cpu_prep_ms` (`45 → 50–55 FPS`)**!
3. **#3 — Port #8B/8C (`copy_ms = 7.1–8.4 ms` on `Scattered`/`None` buffers) + Port #9 (`ask_ms = 5.1 ms` `kernel_written`) + Port #10 (pipelined submit):** Cuts the remaining `~12 ms` of `victory-submit` down to `~5–7 ms` → **locked `60+ FPS` (`<= 16.6 ms`) in heavy open world!**

---

## 3. Detailed Architectural Engineering Specifications (Ports #8–#22)

### 3.0 Quick Risk-vs-Reward Matrix (All 15 Improvements)

| Port | Status | Improvement | Predicted Boost (`ms` / `FPS`) | Complexity | Risk of Perf / Stability Regression | Risk of Graphical Glitches |
|---|---|---|---|---|---|---|
| **Port #17** | **DONE & TESTED (WIN)** | Exact `GetWriteWatch` Span Collection (`ask_exact=1`, kills bounding-box over-asking) | **Measured `-0.7 to -1.5 ms`** `ask_ms` (`5.3–5.4 ms → 4.5–4.7 ms`, even at 2× draws!) | **Low** | **Very Low** (verified live via `ask_exact=0|1`) | **None** |
| **Port #18** | **DONE & FAILED (REVERTED)** | 8C/16T Thread-Priority Scheduling (`victory-relay` & `victory-land` `BELOW_NORMAL`) | **REGRESSED (`-8 FPS` in heavy world!)**: `back_ms` doubled `14 → 27.5 ms`, `stale_ms` doubled `1.5 → 2.9 ms` → caused `settle_stale` stalls! **Reverted to `NORMAL` default.** | **Very Low** | **High (Confirmed)** — `victory-relay` is latency-critical for `settle_stale`/`late_blocked`; starving it stalls `Host::submit()`! | **None** |
| **Port #19** | **DONE & TESTED (WIN)** | `front_ms` Sub-Stage X-Ray (`ref_ms`/`def_ms`/`pre_ms`/`copy_mb`) & Hidden `5.3 ms` Cut | **Measured:** `refresh_front` planning overhead crushed to **`0.3–0.4 ms`** (`ref_ms 7.6` vs `copy_ms 7.2`), `pre_ms` down to **`1.1–1.5 ms`** (`SCENE 30.4–34.9 FPS`!), `def_ms=2.4–3.4 ms`, `copy_mb=35–83 MB/frame` exposed! | **Low–Medium** | **Low** (verified clean live) | **None** |
| **Port #20** | **DONE & TESTED (PROFILER GOLD / PROMO 0 HITS)** | "Port #8 Lite" — Top-20 `copy_ms` Hot-Buffer Profiler (`hot_copies.txt`) + Surgical In-Place Promotion (`64 KiB..=32 MiB`, `VICTORY_PORT_HIGH_MB=512`) | **Measured `0 ms` from promotion** — `hot_copies.txt` proved 19/20 hottest copy buffers are `Scattered`/`None`/`Holes` (only #13 `50 MiB` was `Cover::Run`, >32 MiB cap). | **Medium** | **Low** (verified clean) | **None** |
| **Port #21** | **INVESTIGATED** | 32 GB Working-Set Transition Fault (`11.4k/s`) & Hard Page-In (`2.5k/s`) Elimination | **`-1 to -3 ms`** + smoother pacing | **Low** *(diagnosis)* / **Med** *(via Port #13)* | **Low** (confirmed `ZERO_TRIM` only unlocks all-zero pages safely; root cause is 20.6 GB WS soft-trimming -> fixed by Port #13) | **None** |
| **Port #22** | **DONE & TESTED (GOLDMINE!)** | Live On-Demand `VICTORY_PROFILE` in `--release` (`profile_now.txt` → `profile_live.txt` symbolized against `victory.pdb`) | **Exposed the real #1 bottleneck:** `victory-list-0..5` burning **3.75 full cores (`37.5 CPU-s`)** inside `draw::State::tables` (`65.2%`) + `execute_indirect` (`57.7%`) + `HostHeap::keep`, stalling `victory-submit` (`gap = 14 ms`)! | **Very Low** | **None** (verified clean live in open world) | **None** |
| **Port #23** | **DONE & TESTED (SMALL WIN)** | `def_ms` Serial `run_deferred()` + `prepare_prelude()` Fast Path (per-shadow `written_shadows` skip + `written_ranges` `GpuWrite` dedup) | **Measured `-0.4 to -0.6 ms`** (`def_ms` `3.7–4.1 → 3.1–3.6 ms`) | **Low–Medium** | **Low** (verified clean live) | **None** |
| **Port #24** | **24A–G DONE & TESTED (HUGE WIN!)** | `victory-list` Overhaul *(24A–E + 24F + 24G: direct dynamic writes, batched retire, `ListViews`, `VB_CACHE`, `RwLock` `hosted`, TLS `VIEW_CACHE` + `SHAPE_CACHE` + `SPAN_CACHE` + `LOOSE_SPAN`, dense `HeapRanges`, `HostList::upload` pool, lock-free `kept_raw`)* | **Verified live (`PID 424`, `~4.1k` draws):** **`31.2–31.4 FPS`** (`31.9 ms`, **`gap = 10.5–10.7 ms`** down from `14.5 ms`!), `view_at` cut `5.3%→2.9%`, `State::tables` `16.0%→13.7%`, `victory-aside` `33%→5.2%–10.4%`, `HostHeap::keep`/`make_twinned`/`D3D12Core` eliminated! | **Medium–High** | **Low** (verified clean live; kill switches in `-Safe`) | **None observed** |
| **Port #25** | **DONE & TESTED (WIN)** | `victory-submit` Zero-Alloc `RawVec` Reuse (`Batch::ask_ranges` + `Batch::fill` `wide_each_ref`) + `draw::heap_buffer_pass` pre-sizing + AVX2 `texture::digest` | **Measured (`PID 8284`):** **100% eliminated** `RawVecInner::finish_grow` from BOTH `victory-submit` (`11.0% → 0%`) and `victory-aside` (`21.1% → 0%`); `Staging::refresh` on `victory-wide` dropped `28.6% → 19.4%`; `cpu_prep_ms` down to **`20.3–21.4 ms`**! | **Low–Medium** | **Low** (verified clean live) | **None** |
| **Port #8** | **8B TESTED (HUGE RAM WIN!) / 8C FAILED (REVERTED)** | **8B:** `xmem` `SEC_COMMIT` (`<= 128 MiB`) + `OpenExistingHeapFromFileMapping` (`HIGH_MAX_BUF=64 MiB`, `VICTORY_PORT_HIGH_MB=1024`). **8C (FAILED & REVERTED):** ReBAR direct `GPU_UPLOAD` on dedicated buffers stalled UAV snapshots (`0.7 FPS`, reverted to `0`). | **Measured (`PID 8284`):** `band=Calm` steady-state, **`free_phys_mib` jumped `+1.3 GB` (`4.8 → 6.1 GB`)**, `shadow_total_mib` dropped **`-1.5 GB` (`4.5 → 3.0 GB`)**, `copy_ms` down to **`6.3–6.7 ms`** (`copy_mb=21 MB`)! | **High** | **Low (8B verified clean)** / **High (8C reverted)** | **None (8B)** |
| **Port #9** | **DONE & TESTED (LEARNING ACTIVE)** | Auto-Learning `VICTORY_WRITE_SITES` (`27` hot redundant stores learned into `write-sites.txt`!) + `COPY_BESIDE`/`STORE_BESIDE` + flag-preserving `byte_imm_stub` (`0xC6 /0`) | **Measured:** `27` redundant write sites automatically learned (auto-patched on launch) with zero visual/stability issues (`5/5` unit tests pass). | **High** | **Low** (verified clean live) | **None observed** |
| **Port #10** | **DONE & TESTED (WIN)** | Pipelined Submit Overlap (`VICTORY_PORT_PIPELINE=1`): fuses parallel D3D12 `record_prelude()` + constant-buffer `batch.fills` into ONE `wide_each_ref` wave | **Measured:** `front_ms` dropped from `13–14 ms → 11.2–11.8 ms`, `def_ms` down to **`2.9–3.0 ms`**, zero glitches! | **Medium** | **Low** (verified clean live) | **None** |
| **Port #11** | **DONE & TESTED (WIN — AFTER VEH FIX)** | Selective CPU-Readback Elimination with Lock-Free VEH Read-Guard Oracle (`oracle.rs`, `VICTORY_PORT_ORACLE`, live `read_oracle=0|1`) | **Measured `-4.5 to -5.0 ms` `cpu_prep_ms`** (`27.0 → 21.5–22.2 ms`), **`-3 to -4 ms` `back_ms`**, `heaps_ms` `0.5 ms`, open world jumped to **`27.1–28.1 FPS`** (`oracle_gpu=25`, `41 MB`, `9` promoted) after fixing `GUARDED.write()` VEH contention! | **Medium–High** | **Low** (verified clean live with lock-free bounds check + `read()` lock) | **None observed** |
| **Port #12** | **12A DONE & TESTED / 12B PROMOTED TO PORT #24** | Direct Lock-Free Recording (**12A DONE & TESTED**) & `State::tables` / Bindless (**promoted to Port #24 #1 Priority!**) | **12A Tested:** `SCENE` `30.4–34.9 FPS`; **12B/Port #24** confirmed as the **#1 bottleneck in the entire emulator (`37.5 CPU-s` = 3.75 cores!)** | **Med** *(12A)* / **Med–High** *(Port #24)* | **Low** *(12A verified clean)* / **Medium** *(Port #24)* | **None** *(12A verified)* / **Medium** *(Port #24)* |
| **Port #13** | **13C DONE & TESTED (WORKING!)** | Descriptor-Slot Weak Reference Reclamation (**13B + 13C:** free dynamic slots + unmapped/stale tabled title slots + `BufferSweep` unlink + **`find_quiet` / `buffer_copy_quiet`** so `heap_buffer_pass` stops resetting `Shadow::used` every 0.5s!) | **Verified live (`PID 424`):** `reclaimed_slots` jumped **`0 → 37,530`** in < 3 minutes! `free_phys_mib` rose `+1.5 GB` (`2.5 → 4.0 GB`) with zero visual glitches! | **Medium** | **Low** (verified clean live) | **None observed** |
| **Port #14** | **14A + 14B DONE & TESTED (WIN)** | Offline `PORT_CBV` Shader Pre-Translation (`25,790` cached) + Auto `warm --used` + **14B (`33be725`):** Post-Load PSO Wait Cap (`VICTORY_PIPELINE_WORLD_WAIT_MS=8`, live `pipeline_world_wait_ms`) | **Verified live (`PID 10088` / `PID 424`):** zero multi-second open-world driving freezes after initial settle window! | **Low** | **Low** (verified clean live) | **None** |
| **Port #15** | **DONE & TESTED (WIN)** | Async GPU Compute Texture Detiling (`gpu_detile.rs` `cc596cd`, `VICTORY_PORT_GPU_DETILE=1`) + Zero-Alloc Bounds-Check-Free CPU Detiler (`victory-formats`, `41/41` unit tests pass) | **Verified live (`PID 10088` / `PID 424`):** `tex_ms` dropped to **`0.7–0.9 ms`**, `victory-wide` active samples down to `7.3–7.6%`, 100% clean lossless textures! | **Medium** | **Low** (verified clean live) | **None observed** |
| **Port #16** | **DONE & TESTED (READY FOR GPU-BOUND)** | GPU-Side 60 FPS+ Readiness (`655a61a`): Adaptive Auto-Gated `VICTORY_UP_QUEUE=auto` (engages only when `gpu_wait_ms >= 2.5 ms` for 3s, live `up_queue=0|1|2`) + `VICTORY_CARD_BUFFERS_MIN_KB=256` | **Verified live (`PID 10088` / `PID 424`):** zero CPU penalty while `gpu_wait_ms = 0.0 ms`, auto-engages copy-queue offload once GPU-bound (`1440p`/`4K FSR 4`/`60+ FPS`)! | **Low–Medium** | **Low** (verified clean live) | **None** |

---

### Port #8: Generalized In-Place Zero-Copy Memory Above 4 GiB (The #1 Win: `-15 to -25 ms` CPU + `-3 to -5 GB` RAM)
- **Problem:** Port #1 (`crates/victory-gpu/src/port.rs`) only maps the 185 MB 32-bit graphics heap (`at < 4 GiB`) in-place via `MapViewOfFile` + `OpenExistingHeapFromAddress1`. Every buffer and loose window above 4 GiB (`4–6.5 GB` of `shadow_total_mib`) still goes through host shadow copies, `GetWriteWatch`/write-guards, `copy_ms` (`10–18 ms`), `snap_ms`, and `back_ms`.
- **Root Cause Limiting Extension Today:**
  1. `xmem` creates physical page pool sections with `SEC_RESERVE` (which `OpenExistingHeapFromFileMapping` refuses), and dynamically remaps 64 KiB views via `CopyPageMappingsBatchX`.
  2. `OpenExistingHeapFromAddress1` locks pages in the kernel and causes `VirtualFree`/`VirtualProtect` on the opened view to fail with `ERROR_INVALID_PARAMETER (87)` — which Port #1 already solved cleanly by opening the heap on **our own private alias view** (`MapViewOfFile(section, ...)`), leaving the title's views free to unmap/remap!
- **Architectural Design:**
  1. **Phase 8A — Static Contiguous Section Stretches Above 4 GiB (Read-Only Loose Windows & Vertex/Index Pools):**
     - Extend `port.rs::wanted(at, len)` beyond `LOW (4 GiB)` for any view stretch (`inplace::stretch`) that:
       - Is backed by a single contiguous section run (`Cover::Run`),
       - Has not been remapped/scattered since creation (track a per-section `remapped_count` in `inplace::Views`),
       - Is NOT tile-mapped (`CopyPageMappings` / sparse texture backing — tile mappings into an opened heap remove the device!).
     - Open the stretch via **our own alias `MapViewOfFile`** + `OpenExistingHeapFromAddress1` (capped by a dedicated budget, e.g., `VICTORY_PORT_HIGH_MB=2048`, prioritizing the highest-churn dirty ranges measured by `Shadow::copy` byte counters!).
     - Hook `xmem::title_memory_remapped` and `xmem::title_virtual_free` to call `inplace::title_memory_freeing(at, len)` + `port::forget(at, len)` *before* unmapping/freeing (and sync/drain in-flight GPU work referencing that region before unmapping our alias view).
  2. **Phase 8B — `SEC_COMMIT` Sub-Heaps for Non-Sparse Physical Allocations:**
     - In `crates/victory-hle/src/modules/xmem.rs`, classify `XMemAllocatePhysicalPages` / `XMemVirtualAlloc` calls that allocate contiguous non-tiled buffer pools (`flags` without tiled/sparse bits) and back them with `SEC_COMMIT` sections so `OpenExistingHeapFromFileMapping` opens them with **0.2 ms latency and zero working-set page-locking** (verified in `inplace.rs:22-27`!).
  3. **Phase 8C — Explicit PC Upload-Ring Patches on GTA 6's GPU Allocators:**
     - Beyond OS-level section mapping, identify and patch GTA 6's own dynamic GPU ring/frame allocators to allocate directly out of persistent `D3D12_HEAP_TYPE_GPU_UPLOAD` (ReBAR) or mapped `OpenExistingHeap` rings — eliminating the shadow-duplication layer at the source rather than mirroring 4–6 GB of loose windows.
  4. **Phase 8D — Smart L0 vs. L1 Placement (ReBAR / VRAM Fast Path):**
     - Note: `OpenExistingHeapFromAddress1` / `FromFileMapping` creates a `MEMORY_POOL_L0` (system RAM) heap read over PCIe. For high-bandwidth static geometry/textures read thousands of times per frame, keep **ReBAR `GPU_UPLOAD` (`L1` VRAM)**; use **In-Place `L0`** specifically for **CPU-written per-frame dynamic buffers** (uniforms, skinning inputs, instance arrays, particle/culling upload rings) where eliminating `copy_ms` + `ask_ms` + `snap_ms` + `back_ms` yields massive net wins!
- **Predicted Boost:** **`-15 to -25 ms`** combined across `copy_ms`, `ask_ms`, `snap_ms`, `stale_ms`, `card_ms`, and `back_ms` (**`+8 to +18 FPS`** from our current `~22 FPS` baseline, and **`+20 to +30 FPS`** compounded once below 30 ms); `-3 to -5 GB` working set & private commit; eliminates the `15,000+` page-faults/sec RAM thrash on 32 GB systems.
- **Complexity:** **Very High** (requires tight coordination between `xmem.rs` virtual/physical section lifecycles, `inplace.rs` alias views, GPU fence draining before `VirtualFree`/`CopyPageMappings`, and reverse-engineering GTA 6's allocator rings for Phase 8C).
- **Risk of Making Things Worse:** **High**
  - *Stability:* Passing any sparse/tile-mapped section into `OpenExistingHeapFromAddress1` or freeing an active alias view while GPU commands are in flight causes immediate **`DXGI_ERROR_DEVICE_REMOVED` / TDR crashes**.
  - *Performance:* Placing static high-bandwidth geometry/textures in `MEMORY_POOL_L0` (system RAM over PCIe) instead of `L1` VRAM/ReBAR can **double GPU frame time** (`+8 to +15 ms` GPU wait). *Mitigation:* Strictly restrict L0 in-place to CPU-written per-frame dynamic rings (Phase 8D) and drain GPU fences before unmapping.
- **Risk of Graphical Glitches:** **Medium**
  - Missing a CPU-write/GPU-read synchronization boundary on an in-place ring can cause **1-frame vertex explosions, flickering decals, or stale instance transforms** if the CPU overwrites a slice still being read by an in-flight frame. *Mitigation:* Validate ring triple-buffering lifetimes and keep `VICTORY_PORT_HIGH_MB` kill-switchable.
- **Files:** `crates/victory-gpu/src/port.rs`, `crates/victory-gpu/src/inplace.rs`, `crates/victory-gpu/src/shadow.rs`, `crates/victory-hle/src/modules/xmem.rs`, `crates/victory-loader/src/`.

---

### Port #9: Binary-Patched Dirty-Write Tracking for Remaining Dynamic Buffers (`-3 to -6 ms` `ask_ms` + `-10 to -25 ms` Game-Thread Fault Stalls)
- **Problem:** Even with fused parallel `ask_once()`, `GetWriteWatch` walks kernel page tables (`~3–6 ms/frame`), and guarded view memory triggers hundreds of SEH `PAGE_READONLY` access-violation faults per frame on GTA 6's game threads (each fault enters the Windows kernel, runs VEH, calls `VirtualProtect`, and causes a TLB shootdown across all 16 logical CPUs!).
- **Architectural Design (Extending Port #2's `descriptor_sites.rs` Model):**
  1. **Fault-Site Profiler (`VICTORY_FAULT_PROFILE=1`):** Add a lightweight ring/histogram inside `watch.rs`'s VEH handler that records `(RIP - image_base, fault_count, bytes_touched, target_region)` for the top 32 write-fault instruction addresses in `game_scarlett_master.exe`.
  2. **Byte-Checked Store Instrumentation (`crates/victory-loader/src/write_sites.rs`):**
     - Just like `descriptor_sites.rs` patched the 6 descriptor-table stores (`+0x4d9efd0`, `+0x4eec8e0`), identify the top 10–20 hot buffer/ring/staging writers (typically `rep movsb`, `vmovups`/`vmovdqu` memcpy loops, or frame-allocator bump stores).
     - Patch each verified instruction site to mark a lock-free atomic **4 KiB / 64 KiB dirty bitmap** (`DIRTY_MAP[addr >> 16] = 1`) in 3–5 instructions — **zero kernel transition, zero `VirtualProtect`, zero TLB shootdowns, zero `GetWriteWatch`**!
  3. **Safety Fallback:** Retain Port #2's periodic background verification (checking a rotating budget of pages per frame via write-watch/guards to catch any unpatched writer automatically and log its RIP).
- **Predicted Boost:** **`-6 to -11 ms`** total (`-3 to -5 ms` directly on `ask_ms` + `-3 to -6 ms` on `gap` & `copy_ms` from eliminating cross-core TLB shootdowns; **`+3 to +7 FPS`** from current baseline).
- **Complexity:** **High** (x86-64 disassembly/trampoline patching of `game_scarlett_master.exe` store loops, register preservation across SIMD/AVX/string-rep instructions, and atomic bitmap integration with `watch.rs`).
- **Risk of Making Things Worse:** **Medium**
  - *Stability:* Any register clobber or misaligned jump patch crashes `game_scarlett_master.exe` immediately (mitigated by exact byte-pattern assertions like `descriptor_sites.rs`).
  - *Performance:* Instrumenting an ultra-tight inner per-byte/per-dword loop (instead of the outer block/memcpy wrapper) can slow down game threads more than `GetWriteWatch` cost. *Mitigation:* Only patch coarse block writers (`>= 64 B` per call) or outer copy functions.
- **Risk of Graphical Glitches:** **Medium**
  - Any unpatched secondary writer that modifies a watched buffer without setting `DIRTY_MAP` causes **frozen animations, missing newly spawned props, or stale lighting uniforms** until a background audit catches it. *Mitigation:* Mandatory rotating background checksum/guard verifier that auto-detects and logs missed RIPs.
- **Files:** `crates/victory-loader/src/write_sites.rs` (new), `crates/victory-gpu/src/watch.rs`, `apps/victory/src/main.rs`.

---

### Port #10: Pipelined Dual-Stage Submission Engine (`-4 to -7 ms` Critical-Path Overlap)
- **Problem:** `Host::submit()` (`crates/victory-gpu/src/host.rs:5834`) holds `self.submitted.lock()` across **the entire submission lifecycle** (watch ask → stale merge → refresh → deferred steps → prelude → snapshots → card_before → heap wait → `ExecuteCommandLists`). While `victory-submit` is waiting on D3D12 `ExecuteCommandLists` or `card_before` or `heaps_synced`, submission `N+1` sits completely idle in `queue::behind::Lane`!
- **Architectural Design:**
  1. **Speculative Ahead-of-Time Watch & Refresh Prep (`Stage 1` Thread: `victory-prep`):**
     - Peek the next ready submission (`N+1`) in `Lane` while submission `N` is finishing `card_before` + `ExecuteCommandLists`.
     - Overlap `N+1`'s `refresh_front` planning (`list_front` + `join_fronts`), `watch::ask_once` (for non-overlapping ranges), and `prepare_prelude` with `N`'s `take_snapshots` / `card_before` / `ExecuteCommandLists`.
  2. **Asynchronous `send::take` Staging:**
     - Run `send::take` (copying dirty CPU→staging runs and building `[offset, word]` scatter pairs) concurrently with `HostList::record_prelude` and `take_snapshots` using separate worker batches instead of sequentially one after another!
  3. **Adaptive Submission Coalescing (`join_parts` Auto-Tuner & Hazard-Free Merging):**
     - Right now `join_parts=4` is static; cutscenes (`~16 subs/frame`) and heavy city (`~20 subs/frame`) have different wait/barrier patterns. Coalesce greedily across all immediately-ready entries in `Lane` without ever stalling to wait for future entries (`join_ready_now`), minimizing submission count with **zero added `gap` latency** — and once Ports #8 and #11 remove shadow-memory CPU/GPU ordering hazards, merge across even wider submission groups!
- **Predicted Boost:** **`-4 to -7 ms`** off `cpu_prep_ms` critical path via overlapping independent stages (`prelude` || `take_snapshots` || `send::take` || `heaps_synced`) (**`+2 to +5 FPS`** from 22 FPS, scaling to **`+8 to +12 FPS`** when total frame time is near 20–25 ms).
- **Complexity:** **High** (splitting `Host::submit()` out of `self.submitted.lock()` requires strict lock-ordering invariants across `Shadow`, `Journal`, `HostHeap`, and D3D12 command allocators).
- **Risk of Making Things Worse:** **Medium**
  - *Performance:* Adding another active thread (`victory-prep`) on an 8C/16T Ryzen 7 5700X can starve GTA 6's game threads and swell `heaps_ms`/`gap` if it uses spin-waits or steals `victory-wide` workers during `ExecuteCommandLists`. *Mitigation:* Event/condvar sleep (`spin_us=0`) + strict thread-budget cap.
  - *Stability:* Subtle lock-order inversion between Stage 1 and Stage 2 could deadlock the submit pipeline.
- **Risk of Graphical Glitches:** **Medium**
  - Speculatively refreshing submission `N+1` while submission `N` is still uploading or writing overlapping ranges can cause **1-frame ordering races (flickering shadows, broken skinning for a frame, or stale buffer contents)** if range-overlap checks miss an alias. *Mitigation:* Conservative address-range conflict check that forces serial fallback on any overlapping range.
- **Files:** `crates/victory-gpu/src/host.rs`, `crates/victory-gpu/src/queue/behind.rs`, `crates/victory-gpu/src/host/send.rs`.

---

### Port #11: Selective CPU-Readback Whitelisting, Read-Oracle & GPU Diff-and-Pack (`-10 to -20 ms` Async `back_ms` + Zero Core Contention)
- **Problem:** `back_ms` still consumes **`15–31 ms` per frame** on `relay_worker` + 4 `victory-land` threads + `victory-wide` threads (`find_pieces`). Every shader-written UAV buffer is mirrored, snapshotted, GPU-hashed, read back, and dword-merged just in case the CPU might read unified console memory. On an 8C/16T CPU, burning 4–6 cores continuously on `relay_worker` directly starves `victory-submit` and GTA 6's game threads (increasing `front_ms`, `heaps_ms`, and `gap`!).
- **Architectural Design:**
  1. **Selective CPU-Readback Whitelisting (Zero CPU Mirror for Pure GPU-to-GPU Buffers):**
     - Only a handful of buffers (occlusion/culling readbacks, auto-exposure metering, ocean buoyancy/physics readbacks, skinning/indirect counts, fence values) are actually read by GTA 6's CPU.
     - Tag/whitelist those exact CPU-readback buffers via **title allocator hooks or shader-write provenance** (paired with the automatic VEH Read-Guard Oracle below so nothing is ever missed).
     - Leave all **pure GPU-to-GPU UAV buffers 100% resident in VRAM (`DEFAULT` heap) with ZERO CPU mirror allocation, ZERO `snap_ms`, ZERO GPU hash/compare pass, ZERO PCIe fetch, ZERO `find_pieces`, ZERO `land_back`, and ZERO `stale_ms`**!
  2. **Automatic VEH Read-Guard Oracle (Safety Net & Discovery):**
     - For any unclassified shader-written range, keep title memory pages marked `PAGE_NOACCESS` (or read-guarded via VEH) after a shader writes them *without* copying them back.
     - If GTA 6's CPU **actually reads** a guarded page, the VEH read-fault handler performs an on-demand synchronous copy-back of that buffer, logs its allocator/shader provenance, and permanently promotes it into the CPU-readback whitelist so physics/boats/exposure/occlusion stay 100% lossless!
  3. **GPU Compute Diff-and-Pack Shader for Genuine CPU-Read Buffers:**
     - For the small remaining whitelisted set of buffers the CPU actually reads, instead of fetching entire 64 KiB pieces over PCIe and scanning them on the CPU, run a compute shader that compares `card` vs `before` on the GPU and appends ONLY changed `(u32 offset, u32 value)` pairs into a compact ring buffer (`< 1 MB` per frame). `relay_worker` simply scatters those exact dwords into title memory in `< 0.5 ms`!
- **Predicted Boost:** Eliminates **80–95% of `back_ms` (`20–30 ms → ~1–2 ms`)**, **`snap_ms` (`→ ~0.1 ms`)**, **`stale_ms` (`→ ~0.3 ms`)**, and GPU hash pass overhead; deletes CPU shadow mirrors for pure GPU UAVs; frees 4+ CPU cores on Ryzen 7 5700X for `victory-submit` and GTA 6's game threads (**`-5 to -10 ms` wall-time drop = `+4 to +9 FPS`** from current baseline, and **`+12 to +18 FPS`** compounded!).
- **Complexity:** **Medium–High** (VEH read-guard oracle + permanent promotion table is straightforward in `watch.rs`/`shadow.rs`; GPU compute diff-and-pack shader + allocator provenance hooks are medium complexity).
- **Risk of Making Things Worse:** **Low–Medium**
  - *Performance:* If a hot CPU-read buffer repeatedly faults before being promoted, synchronous GPU readback stalls inside VEH will cause severe hitches (`50–200 ms` spikes). *Mitigation:* Promote a buffer to the permanent CPU-read whitelist on its **very first** read fault (so each real CPU-read buffer faults at most once per session!) and pre-seed known buffers (occlusion, exposure, ocean, fences).
  - *Stability:* Guarding a page shared by both a shader UAV and an unrelated CPU struct on the same 4 KiB page could trigger spurious faults — solved by 4 KiB page-granularity promotion.
- **Risk of Graphical Glitches:** **Low–Medium**
  - *With VEH Oracle enabled:* **Very Low** — any genuine CPU read automatically triggers synchronous readback before the CPU instruction completes, preserving 100% lossless behavior.
  - *With static whitelist ONLY (if oracle disabled):* Missing a CPU-read buffer causes **auto-exposure brightness lock/pops, broken water/boat buoyancy physics, or wrong occlusion culling (disappearing buildings)**. *Mitigation:* Always keep the VEH Read-Guard Oracle active as the safety net!
- **Files:** `crates/victory-gpu/src/shadow.rs`, `crates/victory-gpu/src/host.rs`, `crates/victory-gpu/src/watch.rs`, `crates/victory-gpu/src/land.rs`, `crates/victory-gpu/src/host/card_steps.rs`.

---

### Port #12: Direct Lock-Free Command Recording & Native PC Bindless Descriptors (`-5 to -12 ms` on `gap` + 8-Core CPU Saturation)
- **Problem:** Per [findings.md](file:///C:/Users/russe/Documents/VIctory-Belobug-AMD/docs/findings.md#L20), GTA 6 issues **36,000–67,000 command list calls/frame** (`230–430 ms` total thread time across 5–8 recording threads), saturating an 8-core Ryzen 7 5700X at 80–90%. Inside `list.rs`, `draw.rs`, and `host.rs`, **every single draw call** pays translation overhead, locks `HostList::deferred`, `list.states`, `list.twins`, and `list.scratch`, and clones/patches descriptor tables per draw (`fresh_tables` `HashMap`).
- **Architectural Design:**
  1. **Direct Lock-Free Thread-Local Recording Fast Path:**
     - By D3D12 API contract, only **one thread** records into a command list between `Reset()` and `Close()`. Replace `Mutex<Deferred>`, `Mutex<HashMap<usize, State>>`, `Mutex<HashMap<usize, TwinUse>>`, and `Mutex<Scratch>` with exclusive thread-local recording ownership that writes **directly into D3D12 command lists** (handed off cleanly at `Close()` / `detach()`), eliminating **~150,000–250,000 mutex lock/unlock atomic RMWs per frame**!
  2. **Native PC Bindless Descriptor Heap Alignment & Patching (Eliminate `fresh_tables` Per-Draw Cloning):**
     - Align/patch GTA 6's console descriptor layout directly onto **native PC D3D12 bindless heaps** (SM 6.6 `ResourceDescriptorHeap` / `SamplerDescriptorHeap` or unified descriptor-heap base offsets in translated DXIL shaders) so descriptor heaps/tables are **bound ONCE per command list** rather than cloned, remapped, and patched on every single draw call (`fresh_tables` deleted from the hot draw path)!
  3. **Flat Cache-Friendly State Tables & Fused `VICTORY_THIN` v2:**
     - Replace `HashMap` in `HostList::states`, `HostList::twins`, `Deferred::refreshed`, and `Deferred::gpu_written` with small open-addressed `FxHash` / `SmallVec` tables (reused via `.clear()` across list recycles — zero per-frame heap allocations).
     - Increase `VICTORY_THIN` (`list/thin.rs`) chunk granularity and keep lists core-affine so L1/L2 caches stay hot.
- **Predicted Boost:** `-40 to -60%` CPU time on GTA 6's recording & `victory-list-*` translation threads (**`-5 to -12 ms`** wall time on `gap` in 6,000–9,000 draw city scenes = **`+3 to +8 FPS`** from baseline, or **`+12 to +20 FPS`** when breaking past 45 FPS, dramatically relieving 5700X 8-core saturation!).
- **Complexity:** **Medium** *(Part 1 & 3: Lock-free `HostList` + flat tables)* / **Very High** *(Part 2: Native PC Bindless Descriptors — requires coordinated root-signature, descriptor-heap, and DXIL shader rewrites across all ~25,790 shaders)*.
- **Risk of Making Things Worse:** **Low–Medium**
  - *Stability:* Removing `HostList` mutexes is safe per D3D12 spec, *except* if a background helper thread (`victory-submit` / `HostHeap`) inspects a list before `Close()` — mitigated by strict state-machine handoff (`Recording` -> `Closed`) with debug atomic assertions.
  - *Shader Cache:* Bindless DXIL changes invalidate the existing shader cache and require a one-time offline rebuild (Port #14).
- **Risk of Graphical Glitches:** **Low** *(Lock-free recording)* / **High** *(Native Bindless Descriptors)*
  - Any off-by-one descriptor heap index, root-constant offset mismatch, or wrong `SLOT_TABLE_STRIDES` stride in bindless mode causes **scrambled textures, black/rainbow materials, missing character heads, or GPU page faults (TDR)**. *Mitigation:* Ship Parts 1 & 3 independently first (near-zero visual risk), then gate Part 2 (Bindless) behind `VICTORY_PORT_BINDLESS=1` with frame-capture parity tests.
- **Files:** `crates/victory-gpu/src/host.rs`, `crates/victory-gpu/src/list.rs`, `crates/victory-gpu/src/list/thin.rs`, `crates/victory-gpu/src/draw.rs`, `crates/victory-gpu/src/descriptor/host.rs`, `crates/victory-gpu/src/root.rs`.

---

### Port #13: Descriptor-Slot Weak Reference Reclamation & Bounded 32 GB Memory (`Zero 30-Min Bloat / Zero Transition Faults`)
- **Problem:** In our 30-minute open-world session (`uptime_s=1828`), `loose_windows_mib` climbed to `4,084–6,480 MiB` (`shared_gpu_used_mib = 7.0 GB`, `priv_mib = 31.0 GB`, `free_phys = 1.5 GB`, `Transition Faults/sec = 15,500/s`) even with `window_budget_mb=2048`. Root cause: `HostHeap::kept` (`descriptor/host.rs:164`) pins `ID3D12Resource` references for every old buffer view ever written into a descriptor slot, keeping `references(&s.buffer) > 1` so `shadow::let_go_idle()` can never evict dead windows!
- **Architectural Design:**
  1. **Frame-Epoch Descriptor Slot Sweeper:** Track `last_used_frame` per `Shadow` and periodically null out (and release `ID3D12Resource` references from) `HostHeap::kept` slots pointing to loose windows untouched for `> 300` frames (`~10s`) while under `Watch`/`High` RAM pressure — immediately dropping `references(&s.buffer)` back to `1` so `let_go_idle()` reclaims gigabytes cleanly!
  2. **Re-Materialize on Access:** If a draw later references a nulled slot through a table or bindless index, re-create the window and mirror the slot transparently on demand (zero visual artifacts).
  3. **Result:** Keeps `ws_mib <= 19–21 GB`, `priv_mib <= 25–27 GB`, `free_phys_mib >= 6 GB`, and `Transition Faults/sec ≈ 0` indefinitely on 32 GB PCs!
- **Predicted Boost:** **`-2 to -4 ms`** continuous reduction in Windows transition-fault drag (`15,500/s → ~0/s`), and **`+10 to +18 FPS` saved during 20–60+ minute sessions** by preventing the 32 GB RAM thrash collapse (`20 FPS → 1–5 FPS` paging storms).
- **Complexity:** **Medium** (epoch timestamps on `Shadow`, lock-safe sweep of `HostHeap::kept`, and lazy re-materialization path when a previously evicted slot is referenced again).
- **Risk of Making Things Worse:** **Low**
  - *Performance:* If the idle epoch threshold is too aggressive (e.g., `< 60` frames), active-but-intermittent world buffers will get evicted and immediately re-created/re-uploaded every few seconds ("re-materialization thrash"). *Mitigation:* Only sweep when `Watch`/`High` RAM pressure is active AND `age > 300` frames (`~10s`).
- **Risk of Graphical Glitches:** **Low–Medium**
  - If a bindless shader indexes a descriptor slot that was nulled out and the draw-time check fails to detect & re-materialize it before GPU execution, that draw reads a null descriptor (**momentarily black/missing surface or vanished prop for 1 frame**). *Mitigation:* Only sweep non-bindless or tracked table slots first, and log every re-materialization hit in telemetry.
- **Files:** `crates/victory-gpu/src/descriptor/host.rs`, `crates/victory-gpu/src/shadow.rs`.

---

### Port #14: Offline `PORT_CBV` Shader Pre-Translation & Async PSO Compilation (`Zero Traversal Stutters`)
- **Problem:** Entering new open-world districts triggered **44–49 live shader translations/minute** for `VICTORY_PORT_CBV=1` + D3D12 PSO compiles, causing 1–5 FPS hitches (`192–668 ms` single-frame spikes).
- **Architectural Design:**
  1. **Offline Pre-Translation Command (`victory shaders --port-cbv`):** Run `VICTORY_PORT_CBV=1 target\release\victory.exe shaders <game_archives>` + `VICTORY_PORT_CBV=1 target\release\victory.exe warm --used` so all ~25,790 shaders and all ~4,800 used PSOs are pre-compiled in `%LOCALAPPDATA%\victory\cache\` before gameplay!
  2. **Non-Blocking Background PSO Compilation (`pipeline/make.rs`):** When an uncached PSO is encountered mid-frame during gameplay, queue its compilation onto background low-priority workers instead of stalling the draw/submit thread (skipping only that single draw for 1–2 frames until the PSO is ready, eliminating 200–500 ms traversal stutters completely).
- **Predicted Boost:** **`+0 ms`** steady-state average, but **eliminates `192–668 ms` single-frame traversal stutters** (`1–5 FPS` hitches when entering new districts → completely smooth frame pacing!).
- **Complexity:** **Low** (offline `shaders` + `warm` CLI flags already exist in `apps/victory/src/main.rs`; non-blocking background PSO queue in `pipeline/make.rs` is small and self-contained).
- **Risk of Making Things Worse:** **Low**
  - *Performance:* Offline pre-warming has **zero runtime downside** (just a one-time ~5–15 min offline build + ~200–500 MB disk cache). Background async PSO compilation could momentarily consume CPU cores if uncapped — *Mitigation:* Cap async PSO threads to `1–2` low-priority workers (`THREAD_PRIORITY_BELOW_NORMAL`).
- **Risk of Graphical Glitches:** **None** *(Offline pre-warming)* / **Low** *(Async PSO compile)*
  - With async PSO compilation, a brand-new unseen shader/PSO skips its draw call for **1–2 frames (`~30–60 ms`)** while compiling in the background (tiny pop-in of a single prop/effect on first-ever sighting, then cached forever). With offline pre-warming run first, nearly zero draws are ever skipped.
- **Files:** `crates/victory-gpu/src/pipeline/make.rs`, `apps/victory/src/main.rs`.

---

### Port #15: Async GPU Compute Texture Detiling (`Zero CPU Streaming Contention on 8-Core CPUs`)
- **Problem:** When streaming world textures while driving or moving between districts, VIctory currently detiles Xbox Series X tiled/swizzled textures (`64KB_S` / `64KB_D` / RDNA micro-tile layouts) on **CPU cores** (`crates/victory-formats/src/texture.rs`, `crates/victory-gpu/src/texture.rs`, `crates/victory-gpu/src/texture/ahead.rs`). During fast traversal, CPU detiling steals heavy cycles and L3 cache bandwidth from GTA 6's own game/render threads and `victory-submit` on the 5700X's 8 cores!
- **Architectural Design:**
  1. **Raw Tiled Upload Straight to GPU:** Copy the console-tiled texture bytes linearly (zero CPU swizzle math — straight `memcpy` / DMA or in-place `OpenExistingHeap` read!) into a compact upload ring buffer.
  2. **Async Compute Detile Shader (`D3D12_COMMAND_LIST_TYPE_COMPUTE`):** Dispatch an RDNA 4 compute shader on an **Async Compute queue** that computes the exact console micro/macro tile address transform on the RX 9070 XT and scatters/packs linear texels or BC1–BC7 blocks into a GPU-local linear staging buffer (followed by `CopyTextureRegion` into the final VRAM texture, or direct UAV write for uncompressed formats).
  3. **Zero Main-Queue Stall:** Synchronize with a lightweight queue fence so newly streamed textures appear seamlessly on the very next frame with **~0% CPU detiling cost** and zero Direct-queue stall.
- **Predicted Boost:** **`-2 to -6 ms`** p99 frame-time reduction while driving/streaming across open-world districts (**`+1 to +4 FPS`** during traversal, plus faster texture streaming thanks to RX 9070 XT's `640 GB/s` VRAM bandwidth vs DDR4).
- **Complexity:** **Medium** (porting `crates/victory-formats/src/texture.rs` console `64KB_S`/`64KB_D`/RDNA micro-tile address math into HLSL compute shaders covering uncompressed + BC1–BC7 block formats, mip tails, 2D arrays, and 3D volumes, plus async compute queue/fence plumbing).
- **Risk of Making Things Worse:** **Low**
  - *Performance:* On an idle RX 9070 XT (currently CPU-bound), GPU compute detiling is essentially free (`< 0.1 ms` per batch). Once we reach 60+ FPS and become GPU-bound, unthrottled compute detiling could compete slightly for GPU CUs — *Mitigation:* Rate-limit per-frame detile bytes (`<= 16–32 MB/frame`) on low-priority Async Compute.
- **Risk of Graphical Glitches:** **Medium**
  - Any bug in the HLSL tile-swizzle bit-interleaving formula for a specific format (e.g., BC7 vs BC5 normal maps, non-power-of-two mips, mip-tail packing, cube/array slices) produces **corrupted, striped, or scrambled textures** on specific assets. *Mitigation:* Automated bit-exact unit verification comparing GPU compute detile output byte-for-byte against the existing CPU detiler across every format & mip size!
- **Files:** `crates/victory-formats/src/texture.rs`, `crates/victory-gpu/src/texture.rs`, `crates/victory-gpu/src/texture/ahead.rs`, `crates/victory-gpu/src/upload.rs`.

---

### Port #16: GPU-Side 60 FPS+ Optimization (Once CPU Prep Drops Below `16.6 ms`)
Once Ports #8–#15 bring CPU frame time below **`16.6 ms`**, the RX 9070 XT GPU (~14–22 ms at 1080p/1440p Series X) becomes the next wall to break 60 FPS+:
1. **Dead Ray-Tracing Pass Culling (when `-RayTracing` is off):** Skip BVH build/refit and RT probe passes that produce unused outputs when RT is disabled (`docs/findings.md:89`, estimated `-3 to -5 ms` GPU time, zero visual change).
2. **Async Copy Queue (`VICTORY_UP_QUEUE=1`) & Async Compute Overlap:** Once GPU-bound, enable `VICTORY_UP_QUEUE=1` (`host/upq.rs`, already implemented!) to move PCIe buffer uploads off the Direct queue (`-3 to -5 ms` GPU time), and route independent compute passes (skinning, culling, card hash/compare, detiling) onto Async Compute queues (`D3D12_COMMAND_LIST_TYPE_COMPUTE`).
3. **PC FidelityFX FSR 4.1.2 (`-Fsr4K`) / Dynamic Native Scaling:** Combine native 1080p/1440p internal render with AMD's signed FSR 4.1.2 DX12 upscaler (`cd8dfc0`) for razor-sharp 4K output at 60 FPS+ GPU frame times.
- **Predicted Boost:** **`-5 to -10 ms` GPU frame time** (`+0 FPS` while CPU-bound today, but **`+15 to +30 FPS`** once CPU prep drops below `16.6 ms`, pushing 1080p/1440p/4K FSR 4 from `~50 FPS` to **`65–90+ FPS`**!).
- **Complexity:** **Low–Medium** (`VICTORY_UP_QUEUE=1` and FSR 4.1.2 already exist in the codebase; dead-RT pass identification & Async Compute barrier scheduling are medium).
- **Risk of Making Things Worse:** **Low–Medium**
  - *Performance:* Enabling `VICTORY_UP_QUEUE=1` while still CPU-bound adds `~0.5–1.5 ms` of extra cross-queue fence/CPU overhead (net negative until GPU-bound!). *Mitigation:* Keep OFF until `gpu_wait_ms > 2 ms`.
- **Risk of Graphical Glitches:** **Low–Medium**
  - *Dead RT Culling:* Skipping a BVH/probe pass that an outdoor/indoor GI shader still indirectly samples can cause **flat/dark ambient lighting or missing reflections** — must verify via frame captures.
  - *Async Compute:* Missing a cross-queue fence between Async Compute and Direct queue causes **1-frame flicker/tearing**.
  - *FSR 4.1.2:* Minimal temporal ghosting on fast thin wires/fences compared to native 4K (zero impact on native 1080p).
- **Files:** `crates/victory-gpu/src/host/upq.rs`, `crates/victory-gpu/src/host.rs`, `crates/victory-gpu/src/dxgi.rs`, `crates/victory-gpu/src/compose.rs`.

---

### Port #17: Exact `GetWriteWatch` Span Collection (`ask_exact=1`, Kills Bounding-Box Over-Asking) — **DONE & TESTED (WIN)**
- **Live Test Verdict (`PID 17644`):** **CONFIRMED WIN!** Clean apples-to-apples live A/B at `~3,100 draws` proved `ask_exact=0` = `5.23 ms` (`5.0–5.6 ms`) vs `ask_exact=1` = **`4.55 ms` (`4.3–4.8 ms`)** (`4.85 ms` even at `5,626 draws`!) — saving **`-0.7 to -1.5 ms`** with zero glitches.

---

### Port #18: 8C/16T Thread-Priority Scheduling (`victory-relay` & `victory-land` `BELOW_NORMAL`) — **DONE & FAILED (REVERTED)**
- **Live Test Verdict (`PID 17644`):** **CONFIRMED REGRESSION — REVERTED TO `NORMAL` DEFAULT!**
  - **Measured failure:** Lowering `victory-relay` and `victory-land` to `THREAD_PRIORITY_BELOW_NORMAL` starved `relay` behind GTA 6's `NORMAL` threads during streaming/heavy scenes: `stale_ms` rose from **`1.4–1.6 ms` → `2.0–3.5 ms`** and `back_ms` spiked to **`18–27.5 ms`** during world transitions/streaming.
  - **How to actually solve this:** Do **NOT** throttle `victory-relay` — **delete its workload** via **Port #11** (Selective CPU-Readback Whitelisting + Read-Oracle) so `back_ms` drops from `13–14 ms → ~1–2 ms` while staying at `NORMAL` priority! (`VICTORY_RELAY_LOW_PRIO=1` kept opt-in only.)

---

### Port #19: `front_ms` Sub-Stage X-Ray (`ref_ms` / `def_ms` / `pre_ms` / `copy_mb`) & Hidden `5.3 ms` Elimination — **DONE & TESTED (WIN + NEW BOTTLENECK FOUND)**
- **Live Test Verdict (`PID 17644`):** **CONFIRMED WIN + EXPOSED `def_ms = 3.6–4.3 ms`!**
  - `refresh_front` planning overhead crushed to **`0.4–1.1 ms`** (`ref_ms` vs `copy_ms`).
  - `pre_ms` (`record_prelude` + `fill` + `flush`) crushed to **`1.1–1.6 ms`**!
  - **New Bottleneck Exposed:** **`def_ms` (`list.run_deferred()` + `prepare_prelude()`) is `3.6–4.3 ms/frame` serially on `victory-submit`**, AND **`copy_mb = 35–43 MB/frame` steady-state (`80+ MB` during streaming)** — giving us two crystal-clear targets (`run_deferred` fast-path + Port #20 "Port #8 Lite")!
  - **Additional Live Bug Caught & Fixed (`hot_rev=7`):** Observed `band=High` oscillating every ~3s at `free_phys = 3,580 MiB` (just below `3.5 GB` floor), wiping all scratch buffers (`scratch_live 83 → 31 MiB`, `scratch_spare = 0`) and causing mid-frame D3D12 heap reallocs! Lowered `High` free floor to `2.0 GB` (exit `3.0 GB`) live via `victory_hot.dll`.
- **Files:** `crates/victory-gpu/src/host.rs`, `crates/victory-gpu/src/live.rs`, `crates/victory-hot/src/lib.rs`.

---

### Port #20: "Port #8 Lite" — Top-10 Hottest `copy_ms` Dynamic Buffers Surgical In-Place Promotion
- **Problem:** `copy_ms` stays almost constant (`9.4–10.6 ms`) across both 3.2k-draw and 5.7k-draw scenes, indicating a tiny handful (5–15) of large per-frame dynamic buffers cause 70–85% of all `copy_ms`.
- **Architectural Fix:** Profile the top-20 `Shadow` addresses by copied bytes/frame, verify which ones are contiguous non-sparse dynamic upload rings, and promote ONLY those ~10 buffers in-place via alias `OpenExistingHeap` before attempting full generalized >4 GiB in-place (Port #8).
- **Predicted Boost:** **`-5 to -8 ms` on `copy_ms` (`+4 to +7 FPS`)** at ~1/10th the complexity/risk of full Port #8.
- **Complexity:** **Medium**.
- **Risk of Making Things Worse:** **Low–Medium**.
- **Risk of Graphical Glitches:** **Low–Medium** (small, verifiable set of dynamic buffers).
- **Files:** `crates/victory-gpu/src/port.rs`, `crates/victory-gpu/src/shadow.rs`, `crates/victory-gpu/src/inplace.rs`.

---

### Port #21: 32 GB Working-Set Transition Fault (`11.4k/s`) & Hard Page-In (`2.5k/s`) Elimination
- **Problem:** Even with `4.3 GB` free RAM, Windows fires `11,366` transition faults/sec and `2,471` hard page-ins/sec (`Memory Compression = 512 MB`) once `victory.exe` crosses `~20.5 GB` working set.
- **Root Cause Verified:** Audited `xmem.rs:2050` — `VICTORY_ZERO_TRIM=1` ONLY unlocks verified 100% all-zero pages every 15–60s (safe and beneficial!). The continuous 11k/s transition faults come from Windows' working-set manager soft-trimming `victory.exe` at ~20.6 GB due to `3.4+ GB` of pinned dead loose windows — directly solved by **Port #13** (Descriptor-Slot Weak Reference Reclamation) + **Port #20 / Port #8** (eliminating shadow mirrors).
- **Predicted Boost:** **`-1 to -3 ms`** + eliminates late-session micro-stutters.
- **Complexity:** **Low** (audit done; fix delivered by Port #13).
- **Risk of Making Things Worse:** **Low**.
- **Risk of Graphical Glitches:** **None**.

---

### Port #22: Live `VICTORY_PROFILE` Flamegraph Capture (Now Crash-Free via PR #343)
- **Problem:** Even with per-stage X-ray timers, `gap` (`8.4–14.9 ms`) hides exact per-function CPU hot spots inside GTA 6 and `victory-list-*` / `draw.rs` / `watch.rs`.
- **Architectural Fix:** Run a 10-second `VICTORY_PROFILE` capture in heavy open world (safe now after upstream PR #343 fixed stack-walk memory checks) to rank the exact top 15 Rust and title functions by self-time and validate/update the PRD ranking before starting deep ports.
- **Predicted Boost:** **Discovery multiplier** (prevents wasted effort on low-impact code paths).
- **Complexity:** **Very Low**.
- **Risk of Making Things Worse / Glitches:** **None**.

---

### Port #23: `def_ms` (`3.6–4.4 ms`) Serial `run_deferred()` + `prepare_prelude()` Fast Path
- **Problem:** Port #19's new `def_ms` X-ray exposed **`3.6–4.4 ms/frame`** spent serially on `victory-submit` inside `list.run_deferred()` + `list.prepare_prelude()` — even though `refresh_front` already refreshed the front copies! Root cause: `run_deferred()` iterates over **~20,000 `Step::Refresh` + ~13,000 `Step::Fill` steps per frame**, hashing `Arc::as_ptr(shadow)` into `batch.ahead` 20,000 times and pushing 13,000 fills one-by-one.
- **Architectural Fix:**
  1. Skip `Step::Refresh` hashing when `batch.front` is true and no `Step::GpuWrite` or `Step::Copy` occurred in this list (fast boolean flag on `Deferred`!), turning 20,000 `HashMap` lookups into a direct skip!
  2. Store `Step::Fill` in a separate compact `fills: Vec<(usize, usize, usize)>` when no ordering barrier separates them so `run_deferred` appends them via one `extend_from_slice()` instead of 13,000 enum matches!
  3. Cache/reuse `PreludePlan` vectors across submissions.
- **Predicted Boost:** **`-2 to -3 ms`** directly off `cpu_prep_ms` (`+1.5 to +3 FPS`).
- **Complexity:** **Low–Medium**.
- **Risk of Making Things Worse:** **Low**.
- **Risk of Graphical Glitches:** **Low** (must preserve exact ordering whenever a list contains `Step::Copy`, `Step::GpuWrite`, `Step::Run`, or `Step::Placed`).
- **Files:** `crates/victory-gpu/src/host.rs`.

---

## 4. Data-Driven Priority Ranking & Phased Roadmap

Ranked strictly by **measured live ms saved ÷ (complexity + regression/glitch risk)** from Section 1.2's live X-ray:

| Priority | Status | Port | Why This Rank (Measured Evidence) | Target Milestone |
|---:|---|---|---|---|
| **Q1** | **DONE & TESTED (WIN)** | **Port #17** *(Exact `GetWriteWatch` Spans — `ask_exact=1`)* | Live A/B proved `-0.7 to -1.5 ms` on `ask_ms` (`5.3–5.4 → 4.5–4.7 ms`, even at 2× draws!) with zero glitches. | **Verified win** |
| **Q2** | **DONE & FAILED (REVERTED)** | **Port #18** *(8C/16T `relay`/`land` `BELOW_NORMAL`)* | **Failed live:** starved `victory-relay` (`back_ms` `14 → 27.5 ms`, `stale_ms` `1.5 → 2.9 ms`), triggering `settle_stale` stalls! **Reverted to `NORMAL`; solve via Port #11 instead.** | **Reverted** |
| **Q3** | **DONE & TESTED (WIN)** | **Port #19** *(`front_ms` Sub-Stage X-Ray & Zero-Alloc Cuts)* | `refresh_front` planning down to `0.3–0.4 ms`, `pre_ms` `1.1–1.5 ms` steady-state, exposed `copy_mb = 35–83 MB/frame` & `def_ms = 2.4–3.4 ms`. | **30–35 FPS `SCENE`** |
| **Q4** | **DONE & TESTED (GOLDMINE)** | **Port #22** *(Live On-Demand `VICTORY_PROFILE` in `--release`)* | **Completed & symbolized!** Proved `victory-list-0..5` (`37.5 CPU-s` = 3.75 cores!) is the #1 bottleneck in the entire emulator, NOT VEH faults! | **Zero-guesswork roadmap** |
| **#1** | **DONE & TESTED (HUGE WIN)** | **Port #24F + 24G** *(`victory-list` Phase 2 `265940a` + `f642f4c`: `RwLock` `hosted`, TLS `VIEW_CACHE`/`SHAPE_CACHE`/`SPAN_CACHE`/`LOOSE_SPAN`, 1-mul `RecordHash`, dense `HeapRanges`, `HostList::upload` pool, lock-free `kept_raw`)* | **Verified live (`PID 424`):** **`31.2–31.4 FPS`** (`31.9 ms`, `gap = 10.5–10.7 ms` down from `14.5 ms`), `view_at` `5.3%→2.9%`, `State::tables` `16.0%→13.7%`, `victory-aside` `33%→5.2%–10.4%`. | **Verified big win (`31.4 FPS`)** |
| **#2** | **DONE & TESTED (WIN)** | **Port #14B** *(Post-Load Non-Blocking PSO Compile Cap `33be725`)* | **Verified live (`PID 10088` / `PID 424`):** zero multi-second driving freezes after initial world settle window while keeping frame-0 lighting bake 100% lossless. | **Zero traversal freezes** |
| **#3** | **DONE — TIER 2B REGRESSION CAUGHT (UNBUILT FIX STAGED)** | **Port #13B + 13C** *(Descriptor-Slot Reclamation `6dd45d6` + `f642f4c`: Free Dynamic Slots + Unmapped/Stale Tabled Title Slots + `BufferSweep` Unlink + Quiet Heap Sweep)* | **Initial (`PID 424`):** `reclaimed_slots` `0 → 37,530`, `free_phys +1.5 GB`. **Long-soak regression (`PID 9560`, 38 min):** Tier 2b live-nulled still-mapped title slots (`reclaimed_slots = 1,052,135`), causing live bindless slot zeroing & 4 MiB loose-window thrash (`6.5 FPS`, `copy_mb = 78.2 MB/f`). Flipping `slot_reclaim=0` live immediately recovered `6.5 → 21.0 FPS`. Fix restricting Tier 2 to `unmapped == true` only is staged (unbuilt) in `descriptor/host.rs` (see Section 7.1). | **Needs rebuild & soak re-test** |
| **#4** | **DONE & TESTED (WIN)** | **Port #15** *(Async GPU Compute Texture Detiling `cc596cd` + Zero-Alloc CPU Detiler)* | **Verified live (`PID 10088` / `PID 424`):** `tex_ms` down to `0.7–0.9 ms`, `victory-wide` active `7.3–7.6%`, 100% lossless textures (`41/41` `victory-formats` unit tests pass). | **Verified win** |
| **#5** | **DONE & TESTED (READY)** | **Port #16** *(GPU-Side Readiness `655a61a`: Adaptive Auto-Gated `VICTORY_UP_QUEUE=auto` + `VICTORY_CARD_BUFFERS_MIN_KB=256`)* | **Verified live (`PID 10088` / `PID 424`):** zero CPU penalty while `gpu_wait_ms = 0.0 ms`, auto-engages copy-queue offload once GPU-bound (`1440p`/`4K FSR 4`/`60+ FPS`). | **GPU-ready** |
| *(Done)* | **DONE & TESTED (BIG WIN)** | **Port #24 (24A–24E)** *(`victory-list` Direct Dynamic Writes + Batched Retire + `ListViews` + `VB_CACHE` + Lock-Free `found`)* | **Verified live (`PID 8284`):** Eliminated `HostHeap::keep` (`7.7%→0%`), `make_twinned` (`9.2%→<3.5%`), `D3D12Core` (`23.4%→<3.5%`); `SCENE` `38.2 FPS`, `WORLD` `28.6–30.3 FPS` (`+4–6 FPS`). | **Verified big win** |
| *(Done)* | **DONE & TESTED (WIN)** | **Port #25** *(AVX2 `texture::digest` + `Batch::ask_ranges` Reuse + `heap_buffer_pass` Pre-Size)* | **Verified live (`PID 8284`):** Eliminated `RawVecInner::finish_grow` (`11.0%→0%` in `submit`, `21.1%→0%` in `aside`), cut `Staging::refresh` `28.6%→19.4%`. | **Verified win** |
| *(Done)* | **8B BIG WIN / 8C FAILED (REVERTED)** | **Port #8B/8C** *(8B: `xmem` `SEC_COMMIT` + `OpenExistingHeapFromFileMapping`; 8C REVERTED: ReBAR direct buffers stalled UAV snapshots at `0.7 FPS`)* | **8B verified live (`PID 8284`):** `band=Calm`, `free_phys +1.3 GB` (`4.8→6.1 GB`), `shadow_total -1.5 GB` (`4.5→3.0 GB`), `hot_copies -65%` (`673→232 MB/2s`)! **8C reverted to `0`.** | **8B verified big win** |
| *(Done)* | **DONE & TESTED (WIN)** | **Port #10** *(Pipelined Submit — Fused `record_prelude` + `batch.fills` Parallel Wave)* | **Verified live (`PID 8284`):** Clean `pre_ms = 1.4–1.7 ms`, zero glitches. | **Verified win** |
| *(Done)* | **DONE & TESTED (WIN)** | **Port #9** *(Auto-Learning `VICTORY_WRITE_SITES` + `COPY_BESIDE`/`STORE_BESIDE` + `byte_imm_stub`)* | **Verified live (`PID 8284`):** Auto-learned **`27`** hot redundant write sites into `write-sites.txt` (auto-patched on next launch). | **Verified win** |
| *(Done)* | **DONE & TESTED (WIN)** | **Port #11** *(Lock-Free VEH Read-Guard Oracle)* | **Verified live (`PID 5488`):** `-4.5 to -5.0 ms` `cpu_prep_ms` (`27 → 21.5–22.2 ms`), `-3 to -4 ms` `back_ms`, `heaps_ms=0.5 ms`, `27.1–28.1 FPS` in open world! | **Verified win** |
| *(Done)* | **DONE & TESTED (WIN)** | **Port #12A** *(Lock-Free `RecLock` Recording + `AddressHash` + `Deferred` Reuse)* | Verified clean live (`30.4–34.9 FPS` in `SCENE`, `gap=6.2 ms`, zero crashes/glitches). | **Verified win** |
| *(Done)* | **DONE & TESTED (SMALL WIN)** | **Port #23** *(`def_ms` `run_deferred()` Fast Path)* | Verified clean live (`-0.4 to -0.6 ms` on `def_ms`). | **Verified minor win** |
| *(Done)* | **DONE & TESTED (PROFILER GOLD)** | **Port #20** *(`hot_copies.txt` + >4 GiB `Cover::Run` In-Place)* | `hot_copies.txt` proved 19/20 hot buffers are `Scattered`/`None`/`Holes` → redirected directly to Port #8B/8C! | **Diagnostic win** |
| *(Done)* | **DONE & TESTED (NEEDS FOLLOW-UP)** | **Port #13** *(Descriptor-Slot Weak Reference Reclamation)* | Only reclaimed `0–2` slots (`loose_windows_mib` still `~3.9–4.1 GiB`); needs follow-up on dynamic slots / `strong_count` owners. | **Needs follow-up** |
| *(Done)* | **PARTIAL DONE** | **Port #14** *(Offline `PORT_CBV` Shader Pre-Translation + Auto `warm --used`)* | **`25,790` shaders pre-translated & auto `warm --used` active in `play.ps1`!** Only non-blocking background PSO compilation (`pipeline/make.rs`) remains optional. | **Zero traversal hitches** |

### Cumulative Phased Targets

| Phase | Ports Included | Target `cpu_prep_ms` (World) | Projected Scene / Light World FPS | Projected Heavy Open-World FPS |
|---|---|---:|---:|---:|
| **Measured Today** | Ports #1,#2,#5,#6,#7 + Fused `ask_once` + `wide_each_ref` + `relay_keep_snaps=1` + Parallel Preludes + `ask_spread=0` + `join_parts=8` | **`25.8–27.8 ms`** | **`29.2 FPS` (`34.2 ms`)** | **`23.9–25.0 FPS` (`40.0–41.8 ms`)** |
| **Phase 1 (Locked 35–42 FPS Everywhere)** | **#1 Port #12A** (Lock-Free `HostList`) + **#2 Port #11** (Read-Oracle & Selective UAV Whitelisting) + **#3 Port #13** (Descriptor Reclamation) | **`~18–21 ms`** | **`~42–50 FPS`** | **`~34–40 FPS`** |
| **Phase 2 (50–60 FPS Open World)** | **#4 Port #8** (In-Place Zero-Copy >4 GiB) + **#5 Port #10** (Pipelined Submit) + **#6 Port #15** (Async Compute Detiling) | **`~10–14 ms`** | **`~60+ FPS`** | **`~48–58 FPS`** |
| **Phase 3 (60–90+ FPS Everywhere)** | **#7 Port #9** (Patched Writers) + **#8 Port #12B** (Native Bindless) + **#9 Port #16** (GPU Dead RT Cull + `UP_QUEUE` + FSR 4.1.2) | **`<= 8–10 ms`** | **`70–90+ FPS`** | **`60–75+ FPS`** |

---

## 5. Verification, Safety & Rollback Criteria

Every port MUST satisfy all five gates before being defaulted ON in `scripts/play.ps1`:
1. **100% Lossless Visual Parity:** Side-by-side frame capture verification (Series X 1080p & 4K) — zero black surfaces, zero missing geometry/particles, intact character heads, intact water/boat buoyancy, intact indoor/outdoor ambient lighting.
2. **Independent Kill Switch + Live A/B Toggle:** Every port ships behind a dedicated `VICTORY_PORT_*` env var (disabled by `scripts/play.ps1 -Safe`) and where feasible a live `live_tune.txt` toggle for 1-second live A/B measurement.
3. **30-Minute Open-World Soak Test (32 GB RAM / 16 GB VRAM):** Zero crashes/device removals, `ws_mib <= 22 GB`, `priv_mib <= 28 GB`, `vram_used_mib <= 85%` of budget, `Pages Output/sec == 0`, `gpu_textures_mib >= 3,500 MiB`.
4. **State-Aware Telemetry Verification:** Measured independently across `[MENU]` (`draws < 100`), `[SCENE]` (`100..3500`), and `[WORLD]` (`>= 3500`) using `ram_census.txt` X-ray stage breakdowns (`ask_ms`, `stale_ms`, `front_ms`, `snap_ms`, `snap_mb`, `card_ms`, `heaps_ms`, `back_ms`).
5. **Hardware Note (Ryzen 7 5700X vs. 16-Core CPUs):** On 8C/16T CPUs, every new async stage MUST respect the total active thread budget (`<= 14–16` runnable threads combined with GTA 6's ~6–8 threads, with `spin_us = 0`) so helper threads never starve game threads.

---

## 6. Phase 2 Roadmap: Breaking `31.4 FPS` → `45–60 FPS` (Post-Sprint Audit & Ports #26–#30)

All original Phase 1 ports (**#8B, #9, #10, #11, #12A, #13B/C, #14A/B, #15, #16, #17, #19, #20, #22, #23, #24A–G, #25**) are now **DONE & LIVE-TESTED** (`PID 424`, commit `f642f4c`).

### 6.1 Measured `PID 424` Baseline (`31.2–31.4 FPS`, 100% Lossless, `~4,000–4,374` Draws)
- **Progress Achieved:** Open-world FPS jumped from **`23.4–24.6 FPS` (`40.7–42.8 ms`) → `31.2–31.4 FPS` (`31.9–32.0 ms`)** (**`+7 to +8 FPS`**, `-9 to -11 ms`), `gap` dropped `14.5 → 10.5 ms`, `cpu_prep_ms` dropped `27.0 → 20.8–21.5 ms`, `reclaimed_slots` jumped `0 → 37,530` (`free_phys` `+1.5 GB`), `tex_ms` dropped to `0.7–0.9 ms`, and `gpu_wait_ms` remains **`0.0 ms`** (still 100% CPU-bound on Ryzen 7 5700X).
- **Exact Remaining `31.9 ms` Wall-Clock Budget (to reach `16.6 ms` = 60 FPS, we must shave `~15.3 ms`):**
  1. **`cpu_prep_ms = 21.2 ms` (`victory-submit`, 66% of frame time):**
     - `copy_ms = 6.5 ms` (`~20 MB/frame` copied from 9 `Scattered` dynamic buffers in `hot_copies.txt`)
     - `ask_ms = 4.8 ms` (`ntdll+0x168454` `GetWriteWatch` kernel syscalls = **`27.5%`** of `victory-submit` self time)
     - `def_ms = 3.0 ms` (`run_deferred` + `prepare_prelude`)
     - `pre_ms = 1.6 ms`, `card_ms = 1.5 ms`, `heaps_ms = 1.3 ms`, `stale_ms = 1.2 ms`, `tex_ms = 0.9 ms`, `snap_ms = 0.4 ms`
  2. **`gap = 10.7 ms` (`victory-list` + GTA 6 title threads, 34% of frame time):**
     - `victory-list-*` (`36.4 CPU-s` across 6 threads, `65.4%` active): `State::tables` (`13.7%`), `win32u+0x60e4` (`8.0%`), `shadow::lookup_ex` (`5.3%`), `keep_ref` (`3.3%`), `d3d12+0x2419` (`3.1%`), `resource::hosted` (`3.1%`)
     - `(title-thread)` (`37.1 CPU-s`): GTA 6 hot spin/loop at `+0x4fb0c03` (`15.4%`) + software Opus audio decode `opus_pure` (`9.2%`)

---

### 6.2 Phase 2 Risk-vs-Reward Matrix (Ports #26–#30)

| Priority | Status | Port | Improvement | Predicted Boost (`ms` / `FPS`) | Complexity | Risk of Perf / Stability Regression | Risk of Graphical Glitches |
|---:|---|---|---|---|---|---|---|
| **P2-#1** | **PENDING** | **Port #28** | Parallel `GetWriteWatch` (`ask_once`) + Adaptive Watch Skipping (`ask_ms = 4.8 ms`) | **`-2.0 to -3.5 ms`** (`+2.5 to +4 FPS` → **`34–35 FPS`**) | **Low–Medium** | **Low** (parallel kernel queries on disjoint VAD ranges; kill-switchable & live-tunable) | **None** |
| **P2-#2** | **PENDING** | **Port #27** | `victory-list` Phase 3: Eliminate `win32u+0x60e4` (`8.0%`) + Cached `FreshTable` Views + AVX2 `RecordHash` (`gap = 10.7 ms`) | **`-2.5 to -4.5 ms`** (`+3 to +5 FPS` → **`37–40 FPS`**) | **Medium** | **Low–Medium** (localized to `victory-list`, no cross-submission races) | **Very Low** |
| **P2-#3** | **PENDING** | **Port #30** | Async `victory-apu` Opus Audio Thread + Title `+0x4fb0c03` Spin Audit (`(title-thread)` `37.1 CPU-s`) | **`-1.0 to -2.5 ms`** (`+1 to +3 FPS` → **`39–43 FPS`**) | **Low–Medium** | **Low** (isolated to `victory-hle::modules::apu`, zero GPU state touched) | **None** |
| **P2-#4** | **PENDING** | **Port #26** | **2-Stage Pipelined `victory-submit`** (Overlap Stage 1 `ask_once` + `refresh_front` of Sub `N+1` behind Stage 2 `prelude` + `card_before` + `Execute` of Sub `N`) | **`-4.0 to -7.0 ms`** (`+6 to +11 FPS` → **`45–52 FPS`**) | **High** | **Medium–High** (strict Stage 1→Stage 2 shadow-buffer & `GetWriteWatch` ordering; must prevent `N+1` clobbering `N`'s staging bytes) | **Medium** (torn/stale uniform or vertex reads if `N+1` refresh races `N` send; mitigated via `SEND_OWN` + shadow handoff fences) |
| **P2-#5** | **PENDING** | **Port #29** | Top-9 `Scattered` Dynamic Buffer Contiguity / Zero-Copy (`copy_ms = 6.5 ms` / `20 MB/frame`) | **`-4.0 to -5.5 ms`** (`+8 to +12 FPS` → **`54–62+ FPS`**) | **Very High** | **High** (touches `xmem` `CopyPageMappingsBatchX` / GTA 6 ring allocator; risk of `DXGI_ERROR_DEVICE_REMOVED` if sparse pages enter `OpenExistingHeap`) | **Medium–High** (ring-buffer overwrite races if triple-buffering fence isn't exact) |

---

### 6.3 Detailed Engineering Specifications (Ports #26–#30)

#### Port #28: Parallel `GetWriteWatch` (`ask_ms = 4.8 ms`, `27.5%` of `victory-submit`)
- **Problem:** `ntdll.dll+0x168454` (`GetWriteWatch`) is now the single largest self-time leaf on `victory-submit` (`27.5%` self, **`4.8–5.2 ms/frame`** serially across ~18 submissions/frame).
- **Architectural Design:**
  1. Partition `batch.ask_ranges` into 2–4 disjoint virtual-address chunks (by `xmem` region / 256 MiB boundary) and issue `GetWriteWatch` in parallel across `victory-wide` workers (disjoint VADs parallelize cleanly in the Windows kernel).
  2. Skip `GetWriteWatch` on shadows already promoted to `oracle` GPU-only or `in_place`, and batch adjacent ranges within the same `VirtualAlloc` region into one syscall.
- **Predicted Boost:** **`-2.0 to -3.5 ms`** off `cpu_prep_ms` (`+2.5 to +4 FPS`).
- **Complexity:** **Low–Medium** (self-contained in `crates/victory-gpu/src/watch.rs`, 1–2 hours).
- **Risk of Making Things Worse:** **Low** (if Windows kernel serializes VAD locks on one region, falls back to 1 thread cleanly; live A/B via `ask_parallel=0|1`).
- **Risk of Graphical Glitches:** **None** (exact same dirty-page set collected).
- **Files:** `crates/victory-gpu/src/watch.rs`, `crates/victory-gpu/src/live.rs`.

#### Port #27: `victory-list` Phase 3 — Eliminate `win32u+0x60e4` (`8.0%`) + `State::tables` (`13.7%`) + `lookup_ex` (`5.3%`)
- **Problem:** Even after Port #24A–G dropped `gap` from `14.5 → 10.5 ms`, `victory-list-*` still burns `36.4 CPU-s` (`65.4%` active) with `State::tables` (`13.7%`), `win32u+0x60e4` (`8.0%`), `lookup_ex` (`5.3%`), `keep_ref` (`3.3%`), and `d3d12+0x2419` (`3.1%`).
- **Architectural Design:**
  1. **Eliminate remaining `win32u+0x60e4` (`8.0%`):** Pool `shadow::exact` buffers and oversized `HostList::scratch` chunks so `victory-list` stops calling `CreateCommittedResource` + `MakeResident` mid-frame.
  2. **Cache decoded `(ResourceType, View)` entries inside `FreshTable`:** When `fresh_tables.get_mut(&key)` hits but `list.epoch()` changed, iterate cached views directly instead of re-reading descriptor memory and calling `descriptor::view()` + `placed_texture()` per slot.
  3. **Fast-path `defer_refresh` dedup (`HashMap::insert` `2.0%`):** Keep a small 8-entry MRU array on `Deferred` before probing `deferred.refreshed` `HashMap` (most draws in a batch touch the exact same 4–8 buffers!).
  4. **Extend `LOOSE_SPAN` to handle unsized/sub-4 MiB hits** and audit why `lookup_ex` still took `5.3%` (e.g. `found_loose_span` cache-line misses or `overlaps_buf` false positives on large buffer-adjacent windows).
- **Predicted Boost:** **`-2.5 to -4.5 ms`** off `gap` (`10.7 → 6.5–8.0 ms`, `+3 to +5 FPS`).
- **Complexity:** **Medium** (localized to `draw.rs`, `shadow.rs`, `host.rs`; zero cross-submission ordering changes).
- **Risk of Making Things Worse:** **Low–Medium** (pool caps prevent RAM bloat; kill-switchable).
- **Risk of Graphical Glitches:** **Very Low** (`FreshTable` key already hashes all `n` descriptor words; cached views are immutable for that key).
- **Files:** `crates/victory-gpu/src/draw.rs`, `crates/victory-gpu/src/shadow.rs`, `crates/victory-gpu/src/host.rs`.

#### Port #30: Async `victory-apu` Software Opus Audio Offload & Title `+0x4fb0c03` Audit
- **Problem:** `(title-thread)` burns **`37.1 CPU-s`** on the 5700X's 8 cores — **`9.2%`** of all title-thread CPU is pure software `opus_pure::decoder::OpusDecoder::decode_native` running synchronously inside `XApuEnqueueCommand`, and **`15.4%`** is concentrated at a single title instruction `victory-image-b99f876b74d4a77f.dll+0x4fb0c03`!
- **Architectural Design:**
  1. Offload `opus_pure` packet decoding in `crates/victory-hle/src/modules/apu.rs` to a dedicated low-latency `victory-apu` worker thread (or pool of 2) so GTA 6's audio submission thread returns immediately instead of burning CPU decoding CELT/MDCT/SILK frames inline.
  2. Disassemble `victory-image-b99f876b74d4a77f.dll+0x4fb0c03` live to determine whether it is a busy-wait spin loop (missing `SwitchToThread`/wait yielding), an unpatched redundant write site (`Port #9`), or genuine game simulation.
- **Predicted Boost:** **`-1.0 to -2.5 ms`** off `gap` on 8C/16T CPUs (`+1 to +3 FPS`, plus more CPU headroom for `victory-list` / `victory-submit`).
- **Complexity:** **Low–Medium** (self-contained in `victory-hle/src/modules/apu.rs`).
- **Risk of Making Things Worse:** **Low** (must keep APU completion flags/ring pointers ordered so audio never crackles or stalls).
- **Risk of Graphical Glitches:** **None** (audio-only subsystem).
- **Files:** `crates/victory-hle/src/modules/apu.rs`.

#### Port #26: 2-Stage Pipelined `victory-submit` (`cpu_prep_ms = 21.2 ms` Wall-Breaker)
- **Problem:** Even with every individual stage optimized, `victory-submit` (`Lane::serve` → `Host::submit`) is a **single serial thread** executing 7 stages back-to-back (~18 times/frame = `21.2 ms/frame`):
  - **Stage 1 (CPU Memory / Watch):** `ask_once` (`4.8 ms`) + `stale_under_flights` (`1.2 ms`) + `refresh_front` (`7.0 ms`) = **`~13.0 ms`**
  - **Stage 2 (Deferred / D3D12 / GPU Send):** `run_deferred` (`3.0 ms`) + `record_prelude` & `batch.fills` (`1.6 ms`) + `snapshots` (`0.4 ms`) + `card_before` (`1.5 ms`) + `heaps` (`1.3 ms`) + `ExecuteCommandLists` (`~0.5 ms`) = **`~8.3 ms`**
- **Architectural Design:**
  1. Split `Lane::serve` (`queue/behind.rs`) + `Host::submit` (`host.rs`) into two pipelined threads connected by a bounded 1-deep handoff channel (`PreparedSub`):
     - **Thread A (`victory-submit-watch` — Stage 1):** Runs `ask_once` + `refresh_front` for submission **`N+1`** *while* Thread B is recording preludes, building `card_before`, waiting for heaps, and calling `ExecuteCommandLists` for submission **`N`**!
     - **Thread B (`victory-submit-exec` — Stage 2):** Consumes `PreparedSub` in exact order and runs `run_deferred`, `record_prelude`, `snapshots`, `card_before`, `make_waiting`, and `ExecuteCommandLists`.
  2. **Strict Correctness Barriers (Mandatory):**
     - `N+1` Stage 1 may ONLY overlap `N` Stage 2 when `N+1` has no `late_blocked` / `WHY_SYNC` / `Present` barrier AND `N`'s `send::take` (`VICTORY_SEND_OWN=1`) has already copied out any overlapping `Shadow` CPU-side bytes (or `N+1` defers refreshing any `Shadow` still referenced by `N`'s pending `card_before` until Stage 2 signals `send_taken`!).
     - `ask_once` remains strictly ordered on Thread A (`N` before `N+1`), so `GetWriteWatch` dirty pages are never misattributed.
- **Predicted Boost:** **`-4.0 to -7.0 ms`** directly off `cpu_prep_ms` (`21.2 → 14.5–17.0 ms`, **`+6 to +11 FPS`** → **`38–44 FPS`** alone, **`45–52 FPS`** stacked with Ports #27/#28!).
- **Complexity:** **High** — requires carefully splitting the ~400-line `Host::submit()` state machine (`host.rs:6150–6560`), guarding `Shadow` CPU staging buffers against `N+1` overwriting `N`'s dirty ranges before `send::take` / `take_snapshots` completes, and handling `Present` / `drain` / `settle` flushes without deadlocks.
- **Risk of Making Things Worse:** **Medium–High**
  - *Stability:* Any missed sync on `drain()` / `settle()` / `Present` or lock inversion between Thread A (`victory-submit-watch`) and Thread B (`victory-submit-exec`) can cause deadlocks or frame-order corruption.
  - *CPU Contention (8C/16T):* Adds 1 active thread, but `victory-submit` only uses 0.60 cores today, so splitting `13 ms` + `8 ms` across 2 threads stays well within 16 hardware threads.
- **Risk of Graphical Glitches:** **Medium**
  - If `N+1`'s `refresh_front` overwrites a `Shadow`'s CPU staging buffer before `N`'s `take_snapshots()` or `card_before()` reads it, `N`'s draw sees `N+1`'s newer constants/matrices (1-frame jitter, flickering props, or corrupted UAV diff). *Mitigation:* Track `active_shadows` in `N` Stage 2 and hold `N+1`'s refresh of any colliding shadow until `N` signals `snapshots_and_send_done` (or double-buffer `card_before` handoff); gate behind `VICTORY_PORT_SUBMIT_PIPE=1` (`0` in `-Safe`).
- **Files:** `crates/victory-gpu/src/host.rs`, `crates/victory-gpu/src/queue/behind.rs`, `crates/victory-gpu/src/shadow.rs`.

#### Port #29: Top-9 `Scattered` Dynamic Buffer Contiguity / Zero-Copy (`copy_ms = 6.5 ms`)
- **Problem:** `hot_copies.txt` shows 9 dynamic buffers (`36 MiB`, `25 MiB`, `12 MiB`, `11.6 MiB × 3`, `8 MiB`, `1.5 MiB × 2`) account for ~70% of the remaining `copy_ms = 6.5 ms` (`~20 MB/frame`). All 9 report `cover=Scattered` or `cover=None`, meaning `xmem` mapped them from non-contiguous physical pages via `CopyPageMappingsBatchX`, so `OpenExistingHeapFromFileMapping` cannot open them in-place.
- **Architectural Design:**
  1. Instrument `xmem::CopyPageMappingsBatchX` for those exact 9 buffer sizes/addresses to determine whether GTA 6 allocates them as one contiguous physical range (fragmented only by `xmem`'s 64 KiB physical-pool chunking!) or genuinely sparse virtual tables.
  2. If fragmented by `xmem`'s allocator: add a **contiguous `SEC_COMMIT` slab fast-path** in `xmem.rs` for matching contiguous `XMemAllocatePhysicalPages` + `MapPhysicalPages` runs (`<= 64 MiB`), allowing Port #8B (`OpenExistingHeapFromFileMapping`) to promote them directly to zero-copy in-place!
- **Predicted Boost:** **`-4.0 to -5.5 ms`** off `copy_ms` (`6.5 → ~1.5 ms`), pushing total frame time below **`16.6 ms` (`60 FPS`!)** when combined with Ports #26–#28!
- **Complexity:** **Very High** (deep `xmem` virtual/physical allocator surgery + GPU residency safety).
- **Risk of Making Things Worse:** **High** (`DXGI_ERROR_DEVICE_REMOVED` if a remapped/sparse page enters an opened heap without draining GPU fences first).
- **Risk of Graphical Glitches:** **Medium–High** (same CPU/GPU ring-buffer overwrite hazards as Port #8).
- **Files:** `crates/victory-hle/src/modules/xmem.rs`, `crates/victory-gpu/src/inplace.rs`, `crates/victory-gpu/src/port.rs`.

---

### 6.4 Recommended Execution Order (Best Difficulty-to-FPS Path)
1. **Quick Wins First (Low–Medium Difficulty, ~1–2 hours each, `+6 to +10 FPS` combined → `37–42 FPS`):**
   - **Port #28** *(Parallel `GetWriteWatch`)* → **Port #27** *(`victory-list` Phase 3: `win32u` + `FreshTable` view cache)* → **Port #30** *(Async Opus audio + `+0x4fb0c03` audit)*.
2. **Heavy Architectural Push (High / Very High Difficulty → `45–60+ FPS`):**
   - **Port #26** *(2-Stage Pipelined `victory-submit`)* → **Port #29** *(Top-9 `Scattered` buffer contiguity)* → **Port #16** auto-engages `VICTORY_UP_QUEUE` once GPU-bound!

---

## 7. Live Soak & Gameplay Issues Backlog (`PID 9560`, 58-Minute Open-World Session — Pending Investigation / Not Yet Fixed)

Captured from an extended **58-minute live open-world session (`PID 9560`, commit `e332c9b`, 1080p Min, Grassrivers swamp boating + combat shootouts, fullscreen + FPS overlay active)**.

### 7.0 Measured `PID 9560` Long-Session & Shootout Telemetry (`ram_census.txt`)

| Timestamp / Event | `uptime_s` | `fps` (`frame_ms`) | `draws` | `cpu_prep_ms` | `ref_ms` / `copy_ms` (`copy_mb`) | `ask_ms` / `stale_ms` / `back_ms` | `gpu_wait_ms` | `vram_used / budget` (`shared`) | `priv_mib` / `free_phys` (`loose_win`) | `reclaimed_slots` (`slot_reclaim`) |
|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| Swamp boating (Tier 2b thrashing) | `1932s` (32m) | **`12.7`** (`78.8 ms`) | `5,857` | `40.6 ms` | `15.0` / `10.2 ms` (`52.9 MB`) | `6.1` / `2.4` / `18.4 ms` | `22.7 ms` | `13,997 / 14,236` (`8,100`) | `36,363` / `302` (`4,400`) | `1,038,538` (`=1`) |
| Heavy swamp (peak Tier 2b thrash) | `2311s` (38m) | **`6.5`** (`154.2 ms`) | `4,507` | `89.1 ms` | `41.0` / `20.9 ms` (`78.2 MB`) | `15.7` / `12.9` / `25.8 ms` | `17.8 ms` | `14,040 / 14,236` (`7,597`) | `38,577` / `538` (`3,736`) | `1,052,135` (`=1`) |
| 5s after live `slot_reclaim=0` | `2347s` (39m) | **`21.0`** (`47.7 ms`) | `5,406` | `32.2 ms` | `12.4` / `8.9 ms` (`31.0 MB`) | `6.1` / `3.4` / `12.4 ms` | `1.5 ms` | `14,036 / 14,236` (`8,058`) | `39,319` / `704` (`4,320`) | `1,052,927` (`=0`) |
| Combat shootout / 58m soak | `3516s` (58m) | **`10.9`** (`91.7 ms`) | `5,280` | **`67.0 ms`** | **`30.8`** / **`17.3 ms`** (**`65.8 MB`**) | **`10.6`** / **`8.3`** / **`21.5 ms`** | `0.0 ms` | **`14,278 / 14,191`** (`8,886`) | **`46,020`** / `1,062` (`4,892`) | `1,052,927` (`=0`) |

---

### 7.1 Issue #1: Tree & Foliage Flickering, White Checkerboard Bushes, & Floating Sky Leaf Quads (Status: Partial Root Cause Found / Full Investigation Pending)

- **User-Observed Symptoms (with Grassrivers swamp screenshot):**
  1. **Trees and foliage flicker continuously** in outdoor / dense vegetation zones.
  2. **Bright white/light-gray 4×4 screen-door checkerboard grid** conforming to the exact silhouette of mid-ground bushes/trees (visible even in front of dark structures such as wooden huts, proving bright/white pixels are being drawn rather than background bleed-through).
  3. **Scattered tiny rectangular leaf/tree quads floating in the sky** above the treeline on the left side.
  4. **Other minor graphical glitches** persisting even after disabling `slot_reclaim=0` live (user left the swamp area shortly after toggle, so exact delta on bushes needs a controlled A/B in the same spot).

- **Verified Findings & Root-Cause Candidates:**
  1. **Confirmed Bug #1A — Port #13B/13C `reclaim_idle_kept` Tier 2b (`crates/victory-gpu/src/descriptor/host.rs`):**
     - *What happened:* Tier 2b live-nulled (`null_raw_at(slot)`) **still-mapped** title descriptor slots whenever `tabled_raw != 0 && age >= 300` frames while `s.used` was >8s old. Because Port #13C (`buffer_copy_quiet()` in `draw.rs`) stopped bindless heap sweeps from refreshing `s.used`, bindless-read buffers that had once been tabled were live-nulled on the shader-visible GPU heap (`reclaimed_slots` hit **`1,052,135`**!) and evicted/re-copied continuously.
     - *Status:* Live workaround `slot_reclaim=0` applied in `%LOCALAPPDATA%\victory\live_tune.txt` (immediately jumped FPS `6.5 → 21.0 FPS`). Code fix restricting Tier 2 strictly to `unmapped == true` is staged (unbuilt, uncommitted) in `crates/victory-gpu/src/descriptor/host.rs`.
  2. **Suspect #1B — Upstream Belobug Known Distant-Tree & Wind-Volume Imposter Issue (`README.md:78`, commit `cf62e1a`, `71652a2`):**
     - Upstream `README.md:78` explicitly documents: *"Trees, signs and far objects flicker in the distance in some places."*
     - Commit `cf62e1a` documented `VS_Octa*Wind*` / `MS_VS_OctaSLODWind*` throwing octahedral tree imposter quads across the sky when wind volume data is missing/corrupt — matching the floating leaf rectangles in the user's screenshot.
     - *Verification already run:* Extracted all **195** tree/foliage/wind/octa shader containers from `known-shaders.bin` (including all 10 `CS_*WindField*`, 8 `VS_Octa*Wind*`, 4 `MS_VS_OctaSLOD*`, and all `PS_PropFoliage*` / `PS_Octa*`) and ran `victory translate` — **195/195 translated cleanly with 0 translation errors** (`warm-bad.txt` only has 1 unnamed compute shader `f16876929fa64f9f`).
     - *Open question:* Why are wind-volume / octahedral tree imposters still misbehaving if all 195 shaders translate? Likely causes to inspect: (a) wind-field 3D texture/volume resource state, barrier, or aliasing (`CS_CopyLatestWindFieldForRendering` → `VS_Octa*Wind*`), (b) `neutral()` 1×1 gray stand-in texture appearing on dithered LOD cross-fade bushes under 100.6% VRAM saturation (`14,278 / 14,191 MiB`) or `VICTORY_SHOW_AFTER=1` flips, or (c) screen-door dither (`PS_PropFoliageDeferredLodTo_GBuffer` / `PS_Octa_*`) interacting with `VICTORY_AMBIENT=0.8` or missing LOD companion pass.
  3. **Suspect #1C — Port #15 (`VICTORY_PORT_GPU_DETILE=1`) & Port #24F/24G Caches (`VIEW_CACHE`, `SHAPE_CACHE`, `SPAN_CACHE`, `LOOSE_SPAN`) A/B Audit:**
     - Must run a clean same-location A/B in Grassrivers comparing:
       1. `play.ps1 -Safe` (vanilla Belobug baseline) vs normal build — proves immediately whether the white checkerboard bushes & floating quads are upstream Belobug or introduced by one of our ports.
       2. If introduced by our ports, bisect via individual kill switches: `VICTORY_PORT_GPU_DETILE=0`, `VICTORY_PORT_SLOT_RECLAIM=0`, `VICTORY_PORT_VIEW_CACHE=0`, `VICTORY_PORT_SPAN_CACHE=0`, `VICTORY_PIPELINE_WORLD_WAIT_MS=500`, `VICTORY_INDIRECT_REST=1`.
       3. Inspect `VICTORY_INDIRECT_REST` (flipped to `0` in `indirect.rs` vs upstream `1` — check `docs/findings.md:93` outdoor flicker notes) and `hoist_mode() == 7`.

- **Investigation & Fix Plan (When Scheduled):**
  1. Reproduce in Grassrivers swamp (or save near the huts/river) with `-Safe` vs normal to separate upstream Belobug bugs from local port regressions.
  2. If local port regression: bisect with kill switches above and fix root cause (e.g., mip-tail / array subresource handling in `gpu_detile.rs`, cache invalidation in `descriptor.rs`/`shadow.rs`, or `reclaim_idle_kept` Tier 2b rebuild).
  3. If upstream `VS_Octa*Wind*` / dithered foliage LOD bug: capture a `VICTORY_CAPTURE` frame + `walls_trace` + shader/descriptor dump on one flickering bush/tree draw to see whether the bush is sampling `neutral()`, reading bad wind-volume UV/3D-texture data, or losing its companion LOD draw to indirect clamping / `VRAM > 100%` eviction.
- **Estimated Difficulty:** **Medium** (1–3 hours if a local port bisect; **High** if deep upstream RAGE wind-volume / foliage shader or TAA-dither fix).
- **Files:** `crates/victory-gpu/src/descriptor/host.rs`, `crates/victory-gpu/src/texture/gpu_detile.rs`, `crates/victory-gpu/src/texture/ahead.rs`, `crates/victory-gpu/src/indirect.rs`, `crates/victory-gpu/src/ambient.rs`, `crates/victory-gpu/src/pipeline.rs`.

---

### 7.2 Issue #2: Severe Slowdowns During Shootouts & Long-Session Memory/VRAM Degradation (`31 FPS → 10.9 FPS`) (Status: Pending)

- **User-Observed Symptom:** The game slows down heavily during combat shootouts (and degrades over extended 30–60 minute open-world sessions).
- **Measured Evidence (`PID 9560` at `3516s` during shootout vs `PID 424` at `350s` calm world):**
  - `fps`: **`31.4 FPS` → `10.9 FPS`** (`31.9 ms → 91.7 ms`, **2.9× slower!**) while `gpu_wait_ms = 0.0 ms` (100% CPU-bound!).
  - **`cpu_prep_ms`**: **`21.2 ms → 67.0 ms` (`+45.8 ms`!)**
    - **`ref_ms` (shadow refresh)**: `7.0 ms → 30.8 ms` (**`+23.8 ms`**)
    - **`copy_ms` / `copy_mb`**: `6.5 ms (20 MB/f) → 17.3 ms (65.8 MB/f)` (**`3.3×` more dynamic bytes copied per frame** — gunfights spawn massive burst VFX, bullet/shell/decal/particle/ragdoll/skinning/AI constant & vertex buffers!)
    - **`ask_ms` (`GetWriteWatch`)**: `4.8 ms → 10.6 ms` (**`2.2×` slower** — far more watched/guarded loose windows to query!)
    - **`stale_ms` (`settle_stale` waiting for `victory-relay`)**: `1.2 ms → 8.3 ms` (**`7×` worse!**) because `back_ms` jumped `11 → 21.5 ms`!
    - **`def_ms`**: `3.0 ms → 6.6 ms`, **`card_ms`**: `1.5 ms → 4.9 ms`, **`heaps_ms`**: `1.3 ms → 3.3 ms`.
  - **Long-Session Memory / VRAM Bloat (`58 min`):**
    - `vram_used_mib = 14,278 / 14,191 MiB` (**100.6% over local VRAM budget!**) + `shared_gpu_used_mib = 8,886 MiB` (nearly **9 GB** spilled to system RAM!).
    - `priv_mib = 46,020 MiB` (`46 GB` private commit!) and `loose_windows_mib = 4,892 MiB` (`4.9 GB` of loose windows — well over our `2,048 MiB` target because `slot_reclaim=0` left dead unmapped title slots pinning loose windows, and even before that, `4.4 GB` of windows accumulated!).
    - `free_phys_mib` dropped to `302–1,062 MiB` (`band = High`), causing Windows memory pressure and extra `GetWriteWatch` / page-fault overhead across `4,892 MiB` of shadows.

- **Root Causes (Combined):**
  1. **Burst Dynamic Buffer Explosion in Combat (`copy_mb = 65.8 MB/frame`, `ref_ms = 30.8 ms`):** Shootouts touch dozens of transient VFX/particle/ragdoll/decal/skinning buffers that currently map as `Scattered` loose windows rather than zero-copy in-place, tripling `copy_mb` and quadrupling `ref_ms`.
  2. **Relay/Land Backlog Stalling Submit (`back_ms = 21.5 ms` → `stale_ms = 8.3 ms`):** Under combat load (more UAV shader writes for particles/decals/physics + higher CPU contention on 8C/16T), `victory-relay` falls behind, forcing `victory-submit` to block `8.3 ms/frame` inside `stale_under_flights`.
  3. **Unbounded Loose-Window & Shared-VRAM Growth Over 30–60 Min (`loose_windows = 4.9 GB`, `vram = 100.6%`, `shared_gpu = 8.9 GB`, `priv = 46 GB`):**
     - Without safe Tier 1 + Tier 2a (`unmapped == true` ONLY) slot reclamation, dead unmapped loose windows stay pinned forever (`4.9 GB`), inflating `ask_ms` (`4.8 → 10.6 ms`) and pushing `priv_mib` to `46 GB`.
     - `gpu_textures_mib` stays ~`4.2 GB`, yet total process VRAM + shared GPU reaches `14.3 GB local + 8.9 GB shared = 23.2 GB` (command allocators, render targets, driver caches, and pinned buffers — needs a `VICTORY_MEMORY_MAP=1` breakdown!).
  4. **Un-warmed Combat/VFX Pipelines:** First-time muzzle flash, blood, bullet-impact, glass-shatter, and explosion PSOs trigger background compilation spikes on the 5700X's 8 cores (competing directly with `victory-list`, `victory-submit`, `victory-relay`, and audio!).

- **Proposed Fix Plan (When Scheduled):**
  1. **Rebuild & enable safe Port #13D** (Tier 1 free dynamic slots + Tier 2a `unmapped == true` ONLY, zero mapped-slot nulling) + run a `VICTORY_MEMORY_MAP=1` audit at 30–60 min to find what owns the `8.9 GB` shared GPU / `46 GB` private commit (likely command-list allocators / un-evicted RTs / dead buffers).
  2. **Capture `hot_copies.txt` + `VICTORY_PROFILE` specifically during a shootout** to identify which new combat buffers drive `copy_mb` from `20 → 65.8 MB/frame` and why `back_ms` hits `21.5 ms` (candidates for Port #11 oracle promotion, Port #28 parallel `GetWriteWatch`, Port #29 contiguous slab zero-copy, and Port #26 pipelined submit).
  3. **Run `victory warm --used` after a shootout session** so all combat/VFX/explosion PSOs are pre-compiled in the driver cache.
  4. **Cap background PSO worker thread count (`1–2` threads at `BELOW_NORMAL` after world settle)** so new combat PSO compilations never starve `victory-submit`, `victory-relay`, or audio on 8C/16T CPUs.
- **Estimated Difficulty:** **Medium–High** (quick partial relief from safe Port #13D + `warm --used` + PSO worker throttling; full shootout 30+ FPS lock ties directly into Phase 2 Ports #28, #27, #26, and #29).
- **Files:** `crates/victory-gpu/src/descriptor/host.rs`, `crates/victory-gpu/src/shadow.rs`, `crates/victory-gpu/src/watch.rs`, `crates/victory-gpu/src/pipeline/make.rs`, `crates/victory-gpu/src/host.rs`.

---

### 7.3 Issue #3: Stuttery / Crackling Audio (Status: Pending)

- **User-Observed Symptom:** Audio is noticeably stuttery/choppy during gameplay (especially worsened when CPU load rises in dense areas, swamps, or shootouts).
- **Root Causes Found in Codebase (`crates/victory-hle/src/modules/audio.rs`, `scripts/play.ps1`, `PID 424` profile):**
  1. **`VICTORY_TITLE_PRIORITIES = '0'` Starves GTA 6's Time-Critical Audio Mixer Thread (`scripts/play.ps1:29`):**
     - `play.ps1` currently sets `VICTORY_TITLE_PRIORITIES = '0'`, which ignores GTA 6's `SetThreadPriority(THREAD_PRIORITY_TIME_CRITICAL / HIGHEST)` calls on **every** title thread — including its real-time audio mixer / WASAPI submission thread!
     - On an 8C/16T CPU (Ryzen 7 5700X), when `victory-list-0..5` (6 threads) + `victory-wide-0..5` (6 threads) + `victory-land-0..3` (4 threads) + `victory-submit` + `victory-relay` + PSO compile workers burst to 100% CPU, GTA 6's audio mixer thread gets preempted at `NORMAL` priority → **WASAPI ring underruns / audio stutters!**
  2. **Single `NORMAL`-Priority `victory XMA decoder` Thread with 2 ms `park_timeout` (`crates/victory-hle/src/modules/audio.rs:700-716`):**
     - All active hardware XMA2 voices (gunshots, ambience, dialogue, vehicle engines, SFX) are decoded sequentially on **one single thread** (`"victory XMA decoder"`) running at default `NORMAL` priority, sleeping with `park_timeout(Duration::from_millis(2))` (note: Windows default timer resolution can turn a 2 ms sleep into 2–15.6 ms under load if `timeBeginPeriod(1)` isn't active!).
     - Comment at line 709 explicitly notes: *"A 256-byte output block lasts 2.7 ms at 48 kHz mono."* Any >2.7 ms scheduler delay or burst of simultaneous combat voices (e.g., 20–40 gunfire/explosion XMA voices in a shootout) immediately underruns the voice output rings!
  3. **Synchronous Software Opus Decoding on Title Audio Thread (`PID 424` Profile: `9.2%` of `(title-thread)` CPU in `opus_pure`):**
     - Software `opus_pure::decoder::OpusDecoder::decode_native` runs inline on GTA 6's audio thread; during heavy frame-time spikes or shootouts (where many speech/music/ambient Opus streams decode concurrently), it eats ~10% of title CPU and delays audio buffer submission.
  4. **Memory / Pagefile Pressure Spikes (`free_phys = 302–1,062 MiB`, `priv_mib = 46 GB`):**
     - When `band=High` and `free_phys` dips below 500 MiB, page-in stalls and kernel working-set trims hit audio buffers alongside GPU buffers, amplifying crackles/dropouts.

- **Proposed Fix Plan (When Scheduled — Mostly Low–Medium Difficulty, Zero Visual Risk):**
  1. **Selective Audio Thread Priority Preservation:** Instead of blanket `VICTORY_TITLE_PRIORITIES=0` demoting *all* title threads, allow `THREAD_PRIORITY_TIME_CRITICAL` / `THREAD_PRIORITY_HIGHEST` on real-time audio threads (or bump `"victory XMA decoder"` + WASAPI/audio-client threads to `THREAD_PRIORITY_ABOVE_NORMAL` / `MMCSS "Pro Audio"` via `AvSetMmThreadCharacteristicsW`) while keeping heavy game worker threads capped at `NORMAL`.
  2. **Boost & Parallelize `victory XMA decoder` (`crates/victory-hle/src/modules/audio.rs:700-716`):**
     - Set `"victory XMA decoder"` priority to `THREAD_PRIORITY_HIGHEST` (or `ABOVE_NORMAL`), ensure `timeBeginPeriod(1)` / high-res waitable timer (`CREATE_WAITABLE_TIMER_HIGH_RESOLUTION`) so `2 ms` wakeups never slip to `15.6 ms`, and optionally parallelize voice decoding across 2 threads when `active_voices > 8` (especially during shootouts).
     - Audit `VICTORY_XMA_REFILL=1` (`audio.rs:521-576`) for any voice ring stalls or missed wakeups (`wake_decoder()`).
  3. **Port #30 — Async Opus Decode Pool:** Offload `opus_pure` packet decoding off the title's mixer thread onto a dedicated high-priority audio worker pool so Opus bursts never block WASAPI buffer fills.
  4. **WASAPI Output Buffer Headroom Audit:** Check if GTA 6 requests a tight 10 ms / 20 ms WASAPI shared-mode buffer; increasing the host WASAPI period/buffer slightly (e.g., 30–40 ms) absorbs CPU micro-spikes cleanly with imperceptible latency.
- **Estimated Difficulty:** **Low–Medium** (1–2 hours for priority + high-res timer + XMA wakeup fix; +1–2 hours for multi-threaded XMA / async Opus).
- **Risk of Graphical Glitches:** **None** (100% isolated to `victory-hle` audio & thread scheduling).
- **Files:** `crates/victory-hle/src/modules/audio.rs`, `crates/victory-hle/src/modules/threads.rs` (priority handling), `scripts/play.ps1`.

---

### 7.4 Issue #4: Person on the Other End of Phone Calls Cannot Be Heard (Status: Pending)

- **User-Observed Symptom:** During in-game phone calls, the remote caller ("the person on the other side of the phone") is completely silent / cannot be heard (while local dialogue / ambient audio still plays).
- **Root-Cause Candidates to Audit (Exact Code Paths):**
  1. **Controller Speaker / Communications Audio Endpoint Routing (Most Likely on PS4/DS4Windows + Windows):**
     - Rockstar/RAGE titles (GTA V / GTA 6) often route remote phone-call dialogue to a **secondary audio endpoint** — either the controller speaker / headset (`GameInput` audio endpoint) or Windows' **`eCommunications` / `AudioCategory_Communications`** WASAPI role instead of the main `eConsole` / `eMultimedia` render device.
     - With a PS4 controller connected via USB/Bluetooth + DS4Windows, Windows frequently exposes a `Headset Earphone (Wireless Controller)` endpoint that can silently swallow `eCommunications` / controller-routed voice streams if the user isn't listening through the controller jack, OR VIctory's HLE stubs for controller/headset audio endpoints may return silence/unconnected.
  2. **Unimplemented SHAPE Audio Coprocessor Filter/EQ/SRC Units (`crates/victory-hle/src/modules/audio.rs:231, 886`):**
     - `acphal.dll` currently executes only XMA contexts (`ENABLE_XMA` / `ADVANCE_XMA_READ`). All other SHAPE hardware units (**rate conversion, EQ/compression, filter/volume — e.g., a hardware telephone bandpass/EQ filter — and DMA**) are acknowledged without executing (`audio.rs:886`).
     - If GTA 6 routes remote phone voices through a SHAPE bandpass/EQ/SRC context or flowgraph, its output ring stays all zeros (silent).
  3. **`xapu.dll` Processing Kind or Voice-Band Opus/SILK Edge Case (`crates/victory-hle/src/modules/apu.rs:35`):**
     - `apu.rs` currently implements only `DECODE_OPUS = 1` (other `XApuConnect` process kinds return `E_NOTIMPL`). Phone voice banks may use a different `XApu` process kind, narrowband/SILK Opus packet mode, or channel/sample-rate layout (`DEINTERLEAVED_OUTPUT` / mono voice) that is rejected or decoded as silence.
  4. **XMA Context / Sample-Rate / Refill Edge Case (`crates/victory-hle/src/modules/audio.rs`):**
     - Phone voice streams may use a distinct XMA context bitfield, sample rate, or refill sequence that stops advancing or produces silent blocks.

- **Investigation & Fix Plan (When Scheduled):**
  1. Reproduce an in-game phone call with `VICTORY_LOG=info` (or `debug`) and check:
     - Does `audio.rs:871` log `"first coprocessor command of this kind"` for any non-XMA SHAPE command during a phone call?
     - Does `apu.rs` log any `E_NOTIMPL` / `BAD_PACKET` / `E_INVALIDARG` errors during a phone call?
     - Does GTA 6 open a second WASAPI `IAudioClient` (e.g. `eCommunications` or controller speaker device) or query `IGameInputDevice::GetAudioEndpointId`?
  2. Check Windows Sound Control Panel for whether a PS4 `Wireless Controller` audio device is active as Default Communications Device.
  3. Fix whichever layer swallows the voice stream: redirect `eCommunications`/controller-speaker audio to the primary render endpoint (or mix it in), implement the missing SHAPE pass-through/filter or `xapu` mode, or fix the voice codec decode.
- **Estimated Difficulty:** **Low** (if Windows/WASAPI endpoint routing or pass-through) to **Medium** (if missing SHAPE filter/SRC unit or `xapu`/XMA codec edge case).
- **Risk of Graphical Glitches:** **None** (audio-only subsystem).
- **Files:** `crates/victory-hle/src/modules/audio.rs`, `crates/victory-hle/src/modules/apu.rs`, `crates/victory-hle/src/modules/gameinput.rs`.

---

### 7.5 Summary Priority & Difficulty Table (New Backlog Items)

| Item | Issue | Impact | Difficulty | Visual Risk | Recommended Order |
|---|---|---|---|---|---|
| **7.3** | **Stuttery / Crackling Audio** (`XMA` single thread + `2 ms` timer + `TITLE_PRIORITIES=0` + sync Opus) | High QoL win (clean audio even in shootouts) | **Low–Medium** | **None** | **1st** (quickest, zero visual risk) |
| **7.4** | **Silent Remote Phone Caller** (WASAPI `eCommunications`/controller speaker routing vs SHAPE filter vs `xapu`/XMA) | High QoL win (hear full story/mission phone calls) | **Low–Medium** | **None** | **1st** (diagnose alongside 7.3 audio pass) |
| **7.1A** | **Port #13D Safe Slot Reclamation Rebuild** (`unmapped == true` only — already staged in `descriptor/host.rs`) | Fixes `6.5 FPS` thrash & live bindless slot nulling | **Trivial** (already written, just build) | **None** (fixes a regression) | **1st (bundle with build)** |
| **7.1B/C** | **Tree Flickering & White Checkerboard Bushes** (Grassrivers `-Safe` bisect + `VS_Octa*Wind*` / `gpu_detile` / `VRAM` audit) | Restores 100% clean outdoor foliage | **Medium–High** | **Fixes glitches** | **2nd** |
| **7.2** | **Shootout Slowdowns & 58m RAM/VRAM Bloat** (`copy_mb = 65.8 MB`, `back_ms = 21.5 ms`, `vram = 100.6%`, `priv = 46 GB`) | Restores smooth combat & long-session stability | **Medium–High** | **Low** | **3rd** (pairs with Phase 2 Ports #28/#27/#26) |
