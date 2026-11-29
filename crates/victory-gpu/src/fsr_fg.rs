//! AMD FidelityFX FSR 3 Frame Generation (2x) via the FidelityFX SDK 2.x
//! frame interpolation swap chain (`amd_fidelityfx_loader_dx12.dll` +
//! `amd_fidelityfx_framegeneration_dx12.dll`).
//!
//! Ported and adapted from `trustno1-coder/VIctory-NVIDIA` (GPL-3.0-or-later)
//! for AMD Radeon GPUs (RX 9070 XT / RX 7900 XTX and other DX12 cards).
//!
//! - Enable via `VICTORY_FSR_FRAMEGEN=1` or the in-game `F1` settings menu.
//! - Place AMD's signed `amd_fidelityfx_loader_dx12.dll` and
//!   `amd_fidelityfx_framegeneration_dx12.dll` (from AMD FidelityFX SDK 2.x
//!   `Kits/FidelityFX/signedbin`) in `VICTORY_FIDELITYFX_DIR`,
//!   `<data_dir>/fidelityfx` (XSEmu: `{runnerDir}\data\fidelityfx`),
//!   `%LOCALAPPDATA%\victory\fidelityfx`, or `fidelityfx\` beside `victory.exe`.
//! - Anything missing (DLLs, signature, swap chain) falls back cleanly to plain
//!   DXGI presentation with a warning in the log.

use std::ffi::{CStr, c_void};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::*};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

const LOADER: &str = "amd_fidelityfx_loader_dx12.dll";
const FRAMEGEN: &str = "amd_fidelityfx_framegeneration_dx12.dll";

// FidelityFX SDK 2.x structure types (ffx_api.h / ffx_framegeneration.h / ffx_api_dx12.h).
const CREATE_BACKEND_DX12: u64 = 0x0000_0002;
const CREATE_FRAMEGENERATION: u64 = 0x0002_0001;
const CONFIGURE_FRAMEGENERATION: u64 = 0x0002_0002;
const DISPATCH_PREPARE_V2: u64 = 0x0002_000c;
const CREATE_FRAMEGENERATION_VERSION: u64 = 0x0002_000e;
const CREATE_FRAMEGENERATION_HUDLESS: u64 = 0x0002_0009;
const CREATE_SWAPCHAIN_FOR_HWND_DX12: u64 = 0x0003_0006;
const CREATE_SWAPCHAIN_VERSION_DX12: u64 = 0x0003_000b;
const DISPATCH_WAIT_FOR_PRESENTS_DX12: u64 = 0x0003_0007;

const FRAMEGENERATION_VERSION: u32 = (4 << 22) | 2;
const SWAPCHAIN_VERSION: u32 = 4 << 22;

// Upscaler creation flags (from the title's `CreateUpscale.flags`).
pub const FFX_DISPLAY_RESOLUTION_MOTION_VECTORS: u32 = 1 << 1;
pub const FFX_MOTION_VECTORS_JITTER_CANCELLATION: u32 = 1 << 2;
pub const FFX_DEPTH_INVERTED: u32 = 1 << 3;
pub const FFX_DEPTH_INFINITE: u32 = 1 << 4;

// Frame generation context creation flags.
const FG_DISPLAY_RESOLUTION_MV: u32 = 1 << 1;
const FG_MV_JITTER_CANCELLATION: u32 = 1 << 2;
const FG_DEPTH_INVERTED: u32 = 1 << 3;
const FG_DEPTH_INFINITE: u32 = 1 << 4;
const FG_HIGH_DYNAMIC_RANGE: u32 = 1 << 5;
const FG_DRAW_DEBUG_TEAR_LINES: u32 = 1 << 0;
const FG_DRAW_DEBUG_PACING_LINES: u32 = 1 << 4;

// FidelityFX resource states and types.
const STATE_COMMON: u32 = 1 << 0;
const STATE_UNORDERED_ACCESS: u32 = 1 << 1;
const STATE_COMPUTE_READ: u32 = 1 << 2;
const STATE_PIXEL_READ: u32 = 1 << 3;
const STATE_COPY_SRC: u32 = 1 << 4;
const STATE_COPY_DEST: u32 = 1 << 5;
const STATE_RENDER_TARGET: u32 = 1 << 8;
const STATE_DEPTH_ATTACHMENT: u32 = 1 << 9;
const TYPE_TEXTURE2D: u32 = 2;
const USAGE_UAV: u32 = 1 << 1;
const USAGE_DEPTHTARGET: u32 = 1 << 2;
const USAGE_STENCILTARGET: u32 = 1 << 5;

const OK: u32 = 0;

macro_rules! once {
    ($level:ident, $($arg:tt)*) => {{
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| tracing::$level!($($arg)*));
    }};
}

/// Camera and upscaler dispatch metadata captured from the title's FidelityFX
/// upscaler dispatch so FSR 3 Frame Generation can interpolate between frames.
#[derive(Clone, Copy, Debug)]
pub struct Camera {
    pub render: [u32; 2],
    pub output: [u32; 2],
    pub jitter: [f32; 2],
    pub motion_scale: [f32; 2],
    pub near: f32,
    pub far: f32,
    pub fov_y: f32,
    pub reset: bool,
    pub flags: u32,
}

/// Depth and motion vector host textures recorded for the next present.
struct Inputs {
    depth: (ID3D12Resource, u32),
    motion: (ID3D12Resource, u32),
    camera: Camera,
    frame_ms: f32,
}

// SAFETY: D3D12 resources are free-threaded COM interfaces.
unsafe impl Send for Inputs {}

#[repr(C)]
struct Header {
    kind: u64,
    next: *mut Header,
}

impl Header {
    fn new(kind: u64) -> Self {
        Header {
            kind,
            next: std::ptr::null_mut(),
        }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Dims {
    width: u32,
    height: u32,
}

impl From<[u32; 2]> for Dims {
    fn from([width, height]: [u32; 2]) -> Self {
        Dims { width, height }
    }
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Floats {
    x: f32,
    y: f32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    width: i32,
    height: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ResourceDescription {
    kind: u32,
    format: u32,
    width: u32,
    height: u32,
    depth: u32,
    mip_count: u32,
    flags: u32,
    usage: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct Resource {
    resource: *mut c_void,
    description: ResourceDescription,
    state: u32,
}

impl Resource {
    const NONE: Resource = Resource {
        resource: std::ptr::null_mut(),
        description: ResourceDescription {
            kind: 0,
            format: 0,
            width: 0,
            height: 0,
            depth: 0,
            mip_count: 0,
            flags: 0,
            usage: 0,
        },
        state: STATE_COMMON,
    };

    fn texture(texture: &ID3D12Resource, state: u32) -> Resource {
        // SAFETY: live D3D12 resource.
        let desc = unsafe { texture.GetDesc() };
        let usage = match desc.Format {
            DXGI_FORMAT_D16_UNORM | DXGI_FORMAT_D32_FLOAT => USAGE_DEPTHTARGET,
            DXGI_FORMAT_D24_UNORM_S8_UINT | DXGI_FORMAT_D32_FLOAT_S8X24_UINT => {
                USAGE_DEPTHTARGET | USAGE_STENCILTARGET
            }
            _ => 0,
        } | if desc
            .Flags
            .contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
        {
            USAGE_UAV
        } else {
            0
        };
        Resource {
            resource: texture.as_raw(),
            description: ResourceDescription {
                kind: TYPE_TEXTURE2D,
                format: surface_format(desc.Format),
                width: desc.Width as u32,
                height: desc.Height,
                depth: u32::from(desc.DepthOrArraySize),
                mip_count: u32::from(desc.MipLevels),
                flags: 0,
                usage,
            },
            state: ffx_state(state),
        }
    }
}

#[repr(C)]
struct CreateSwapChainForHwnd {
    header: Header,
    swap_chain: *mut *mut c_void,
    hwnd: HWND,
    desc: *const DXGI_SWAP_CHAIN_DESC1,
    fullscreen: *const c_void,
    factory: *mut c_void,
    queue: *mut c_void,
}

#[repr(C)]
struct Version {
    header: Header,
    version: u32,
}

#[repr(C)]
struct CreateFrameGeneration {
    header: Header,
    flags: u32,
    display_size: Dims,
    max_render_size: Dims,
    back_buffer_format: u32,
}

#[repr(C)]
struct CreateBackend {
    header: Header,
    device: *mut c_void,
}

type FrameGenerationCallback = unsafe extern "C" fn(params: *mut Header, user: *mut c_void) -> u32;

#[repr(C)]
struct ConfigureFrameGeneration {
    header: Header,
    swap_chain: *mut c_void,
    present_callback: *const c_void,
    present_callback_user: *mut c_void,
    frame_generation_callback: Option<FrameGenerationCallback>,
    frame_generation_callback_user: *mut c_void,
    frame_generation_enabled: bool,
    allow_async_workloads: bool,
    hudless_color: Resource,
    flags: u32,
    only_present_generated: bool,
    generation_rect: Rect,
    frame_id: u64,
}

#[repr(C)]
struct PrepareV2 {
    header: Header,
    frame_id: u64,
    flags: u32,
    command_list: *mut c_void,
    render_size: Dims,
    jitter_offset: Floats,
    motion_vector_scale: Floats,
    frame_time_delta: f32,
    reset: bool,
    camera_near: f32,
    camera_far: f32,
    camera_fov_angle_vertical: f32,
    view_space_to_meters_factor: f32,
    depth: Resource,
    motion_vectors: Resource,
    camera_position: [f32; 3],
    camera_up: [f32; 3],
    camera_right: [f32; 3],
    camera_forward: [f32; 3],
}

type Context = *mut c_void;
type Create =
    unsafe extern "C" fn(context: *mut Context, desc: *mut Header, memory: *const c_void) -> u32;
type Destroy = unsafe extern "C" fn(context: *mut Context, memory: *const c_void) -> u32;
type Configure = unsafe extern "C" fn(context: *mut Context, desc: *const Header) -> u32;
type Dispatch = unsafe extern "C" fn(context: *mut Context, desc: *const Header) -> u32;

struct Library(windows_sys::Win32::Foundation::HMODULE);

// SAFETY: HMODULE is process-wide and stays loaded until dropped.
unsafe impl Send for Library {}
unsafe impl Sync for Library {}

impl Drop for Library {
    fn drop(&mut self) {
        // SAFETY: loaded via LoadLibraryExW.
        unsafe { windows_sys::Win32::Foundation::FreeLibrary(self.0) };
    }
}

struct Ffx {
    _framegen: Library,
    _loader: Library,
    create: Create,
    destroy: Destroy,
    configure: Configure,
    dispatch: Dispatch,
}

// SAFETY: function pointers into loaded process-wide DLLs.
unsafe impl Send for Ffx {}
unsafe impl Sync for Ffx {}

static FFX: OnceLock<Option<Ffx>> = OnceLock::new();
static SWAP_CHAIN: AtomicBool = AtomicBool::new(false);
static WANTED: AtomicBool = AtomicBool::new(false);
static ACTIVE: AtomicBool = AtomicBool::new(false);
static PRESENTS_ON: AtomicU64 = AtomicU64::new(0);
static PRESENTS_OFF: AtomicU64 = AtomicU64::new(0);
static FAILED: AtomicU64 = AtomicU64::new(0);
static LATEST: Mutex<Option<Inputs>> = Mutex::new(None);
static STATUS_REASON: Mutex<Option<String>> = Mutex::new(None);
static EXTRA_DIRS: OnceLock<Vec<PathBuf>> = OnceLock::new();

/// Registers configured search folders from `victory.toml` (`[paths].fidelityfx_dir`
/// and `<data_dir>/fidelityfx`) before initialization.
pub fn set_search_dirs(fidelityfx_dir: Option<&Path>, data_dir: &Path) {
    let mut extra = Vec::new();
    if let Some(dir) = fidelityfx_dir {
        extra.push(dir.to_path_buf());
    }
    extra.push(data_dir.join("fidelityfx"));
    let _ = EXTRA_DIRS.set(extra);
}

struct Live {
    swap_chain_context: Box<Context>,
    swap_chain: *mut c_void,
    framegen: Option<(Box<Context>, [u32; 2], [u32; 2], DXGI_FORMAT, u32, DXGI_FORMAT)>,
    frame_id: u64,
    refused: Option<([u32; 2], [u32; 2])>,
}

// SAFETY: FidelityFX contexts accessed under `LIVE`'s mutex.
unsafe impl Send for Live {}

static LIVE: Mutex<Option<Live>> = Mutex::new(None);

fn live() -> std::sync::MutexGuard<'static, Option<Live>> {
    LIVE.lock().unwrap_or_else(|e| e.into_inner())
}

/// True when `VICTORY_FSR_FRAMEGEN=1` is requested in the environment.
pub fn asked() -> bool {
    std::env::var("VICTORY_FSR_FRAMEGEN").is_ok_and(|v| v.trim() == "1")
}

/// Candidate folders searched for AMD's signed FidelityFX DLLs.
pub fn candidate_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(d) = std::env::var_os("VICTORY_FIDELITYFX_DIR").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(d));
    }
    if let Some(extra) = EXTRA_DIRS.get() {
        dirs.extend(extra.iter().cloned());
    }
    if let Some(d) = std::env::var_os("VICTORY_DATA_DIR").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(d).join("fidelityfx"));
    }
    if let Some(d) = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()) {
        dirs.push(PathBuf::from(d).join("victory").join("fidelityfx"));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(parent) = exe.parent()
    {
        dirs.push(parent.join("fidelityfx"));
    }
    dirs
}

/// Finds the first candidate folder containing `file`.
pub fn find_dll_dir(file: &str) -> Option<PathBuf> {
    candidate_dirs().into_iter().find(|d| d.join(file).is_file())
}

/// True when both FSR 3 Frame Generation DLLs are present in a search folder.
pub fn fg_dlls_present() -> bool {
    candidate_dirs()
        .into_iter()
        .any(|d| d.join(LOADER).is_file() && d.join(FRAMEGEN).is_file())
}

/// True when the PC FSR upscaler DLL (`amd_fidelityfx_upscaler_dx12.dll`) is present.
pub fn upscaler_dll_present() -> bool {
    find_dll_dir("amd_fidelityfx_upscaler_dx12.dll").is_some()
}

/// Initializes AMD FSR 3 Frame Generation DLLs if requested by `VICTORY_FSR_FRAMEGEN=1`.
pub fn init_if_asked() -> bool {
    if !asked() {
        return false;
    }
    WANTED.store(true, Release);
    ffx().is_some()
}

fn ffx() -> Option<&'static Ffx> {
    FFX.get_or_init(|| {
        if !asked() {
            return None;
        }
        let Some(dir) = candidate_dirs()
            .into_iter()
            .find(|d| d.join(LOADER).is_file() && d.join(FRAMEGEN).is_file())
        else {
            let msg = format!(
                "missing {LOADER} / {FRAMEGEN} (place AMD FidelityFX SDK 2.x signed DLLs in <data_dir>/fidelityfx or VICTORY_FIDELITYFX_DIR)"
            );
            tracing::warn!("FSR 3 frame generation: {msg}");
            *STATUS_REASON.lock().unwrap_or_else(|e| e.into_inner()) = Some(msg);
            return None;
        };
        match load(&dir) {
            Ok(loaded) => {
                tracing::info!(
                    folder = %dir.display(),
                    "FSR 3 frame generation: AMD FidelityFX DLLs loaded (signatures valid)"
                );
                Some(loaded)
            }
            Err(why) => {
                tracing::warn!(folder = %dir.display(), "FSR 3 frame generation: {why}; staying off");
                *STATUS_REASON.lock().unwrap_or_else(|e| e.into_inner()) = Some(why);
                None
            }
        }
    })
    .as_ref()
}

/// Whether `fidelityfx` should tap upscaler dispatches for FSR 3 Frame Gen.
pub fn noting() -> bool {
    asked() && ffx().is_some()
}

/// Whether the FidelityFX interpolation swap chain is live (can toggle on/off live).
pub fn live_swap_chain() -> bool {
    SWAP_CHAIN.load(Acquire)
}

/// Whether FSR 3 Frame Generation ran on the most recent present.
pub fn active() -> bool {
    SWAP_CHAIN.load(Relaxed) && ACTIVE.load(Relaxed)
}

/// Live toggle from the in-game `F1` menu when started with the FG swap chain.
pub fn set_enabled(on: bool) {
    WANTED.store(on, Release);
}

/// Current live-toggle state.
pub fn enabled() -> bool {
    WANTED.load(Acquire)
}

/// Human-readable status reason when FSR 3 FG could not initialize.
pub fn status_reason() -> Option<String> {
    STATUS_REASON.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Records the latest depth + motion-vector textures and camera parameters from
/// the title's FidelityFX upscaler dispatch.
pub fn note_upscale(
    depth: ID3D12Resource,
    depth_state: u32,
    motion: ID3D12Resource,
    motion_state: u32,
    camera: Camera,
    frame_ms: f32,
) {
    if !SWAP_CHAIN.load(Acquire) {
        return;
    }
    let frame_ms = if frame_ms.is_finite() && frame_ms > 0.0 {
        frame_ms
    } else {
        16.667
    };
    *LATEST.lock().unwrap_or_else(|e| e.into_inner()) = Some(Inputs {
        depth: (depth, depth_state),
        motion: (motion, motion_state),
        camera,
        frame_ms,
    });
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain([0]).collect()
}

/// Verifies the Windows Authenticode signature on `path` via `wintrust.dll!WinVerifyTrust`.
fn verify_signature(path: &Path) -> Result<(), String> {
    use windows_sys::Win32::Foundation::FreeLibrary;
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
    };

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct WinTrustFileInfo {
        cb_struct: u32,
        file_path: *const u16,
        file_handle: *mut c_void,
        known_subject: *mut Guid,
    }

    #[repr(C)]
    struct WinTrustData {
        cb_struct: u32,
        policy_callback_data: *mut c_void,
        sip_client_data: *mut c_void,
        ui_choice: u32,
        revocation_checks: u32,
        union_choice: u32,
        file_info: *mut WinTrustFileInfo,
        state_action: u32,
        state_data: *mut c_void,
        url_reference: *const u16,
        prov_flags: u32,
        ui_context: u32,
        signature_settings: *mut c_void,
    }

    type WinVerifyTrustFn = unsafe extern "system" fn(HWND, *mut Guid, *mut c_void) -> i32;

    // WINTRUST_ACTION_GENERIC_VERIFY_V2
    let mut action = Guid {
        data1: 0x00aa_c56b,
        data2: 0xcd44,
        data3: 0x11d0,
        data4: [0x8c, 0xc2, 0x00, 0xc0, 0x4f, 0xc2, 0x95, 0xee],
    };
    const WTD_UI_NONE: u32 = 2;
    const WTD_REVOKE_NONE: u32 = 0;
    const WTD_CHOICE_FILE: u32 = 1;
    const WTD_STATEACTION_VERIFY: u32 = 1;
    const WTD_STATEACTION_CLOSE: u32 = 2;
    const WTD_CACHE_ONLY_URL_RETRIEVAL: u32 = 0x0000_1000;

    let dll: Vec<u16> = "wintrust.dll\0".encode_utf16().collect();
    // SAFETY: loading System32 wintrust.dll by explicit flag.
    let module = unsafe { LoadLibraryExW(dll.as_ptr(), std::ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
    if module.is_null() {
        return Err(format!("wintrust.dll failed to load ({})", std::io::Error::last_os_error()));
    }
    let result = (|| -> Result<(), String> {
        // SAFETY: querying WinVerifyTrust from loaded wintrust.dll.
        let proc = unsafe { GetProcAddress(module, c"WinVerifyTrust".as_ptr().cast()) }
            .ok_or_else(|| String::from("wintrust.dll missing WinVerifyTrust"))?;
        // SAFETY: WinVerifyTrust ABI matches WinVerifyTrustFn.
        let verify: WinVerifyTrustFn = unsafe { std::mem::transmute(proc) };
        let file = wide(path);
        let mut info = WinTrustFileInfo {
            cb_struct: size_of::<WinTrustFileInfo>() as u32,
            file_path: file.as_ptr(),
            file_handle: std::ptr::null_mut(),
            known_subject: std::ptr::null_mut(),
        };
        let mut data = WinTrustData {
            cb_struct: size_of::<WinTrustData>() as u32,
            policy_callback_data: std::ptr::null_mut(),
            sip_client_data: std::ptr::null_mut(),
            ui_choice: WTD_UI_NONE,
            revocation_checks: WTD_REVOKE_NONE,
            union_choice: WTD_CHOICE_FILE,
            file_info: &raw mut info,
            state_action: WTD_STATEACTION_VERIFY,
            state_data: std::ptr::null_mut(),
            url_reference: std::ptr::null(),
            prov_flags: WTD_CACHE_ONLY_URL_RETRIEVAL,
            ui_context: 0,
            signature_settings: std::ptr::null_mut(),
        };
        // SAFETY: WinVerifyTrust with initialized WinTrustData + WinTrustFileInfo.
        let status = unsafe { verify(HWND::default(), &raw mut action, (&raw mut data).cast()) };
        data.state_action = WTD_STATEACTION_CLOSE;
        // SAFETY: release WinVerifyTrust state handle.
        unsafe { verify(HWND::default(), &raw mut action, (&raw mut data).cast()) };
        if status == 0 {
            Ok(())
        } else {
            Err(format!("{} failed Authenticode verification ({status:#x})", path.display()))
        }
    })();
    // SAFETY: freeing module loaded above.
    unsafe { FreeLibrary(module) };
    result
}

fn load(dir: &Path) -> Result<Ffx, String> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetProcAddress, LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR, LOAD_LIBRARY_SEARCH_SYSTEM32,
        LoadLibraryExW,
    };
    let open = |name: &str| -> Result<Library, String> {
        let path = std::path::absolute(dir.join(name)).map_err(|e| e.to_string())?;
        if !path.is_file() {
            return Err(format!("{} is missing", path.display()));
        }
        verify_signature(&path)?;
        let file = wide(&path);
        // SAFETY: NUL-terminated absolute path, searching only its own folder and System32.
        let module = unsafe {
            LoadLibraryExW(
                file.as_ptr(),
                std::ptr::null_mut(),
                LOAD_LIBRARY_SEARCH_DLL_LOAD_DIR | LOAD_LIBRARY_SEARCH_SYSTEM32,
            )
        };
        if module.is_null() {
            return Err(format!("{name} did not load ({})", std::io::Error::last_os_error()));
        }
        Ok(Library(module))
    };
    // Load the framegen effect DLL first by full path so the loader finds it in-process.
    let framegen = open(FRAMEGEN)?;
    let loader = open(LOADER)?;
    let module = loader.0;
    let find = |name: &CStr| {
        // SAFETY: loaded module and NUL-terminated export name.
        unsafe { GetProcAddress(module, name.as_ptr().cast()) }
            .map(|f| f as *const c_void)
            .ok_or_else(|| format!("{LOADER} has no {}", name.to_string_lossy()))
    };
    macro_rules! get {
        ($name:literal, $t:ty) => {
            // SAFETY: export matches FidelityFX SDK 2.x ABI.
            unsafe { std::mem::transmute::<*const c_void, $t>(find($name)?) }
        };
    }
    Ok(Ffx {
        create: get!(c"ffxCreateContext", Create),
        destroy: get!(c"ffxDestroyContext", Destroy),
        configure: get!(c"ffxConfigure", Configure),
        dispatch: get!(c"ffxDispatch", Dispatch),
        _loader: loader,
        _framegen: framegen,
    })
}

/// Creates FidelityFX's frame interpolation swap chain if `VICTORY_FSR_FRAMEGEN=1`
/// and the signed AMD DLLs loaded; returns `None` to fall back to plain DXGI.
pub(crate) fn swap_chain(
    factory: &IDXGIFactory2,
    queue: &ID3D12CommandQueue,
    hwnd: HWND,
    desc: &DXGI_SWAP_CHAIN_DESC1,
) -> Option<IDXGISwapChain3> {
    let ffx = ffx()?;
    WANTED.store(true, Release);
    let mut made: *mut c_void = std::ptr::null_mut();
    let mut version = Version {
        header: Header::new(CREATE_SWAPCHAIN_VERSION_DX12),
        version: SWAPCHAIN_VERSION,
    };
    let mut create = CreateSwapChainForHwnd {
        header: Header::new(CREATE_SWAPCHAIN_FOR_HWND_DX12),
        swap_chain: &mut made,
        hwnd,
        desc,
        fullscreen: std::ptr::null(),
        factory: factory.as_raw(),
        queue: queue.as_raw(),
    };
    create.header.next = (&raw mut version).cast();
    let mut context: Box<Context> = Box::new(std::ptr::null_mut());
    // SAFETY: valid descriptors living through ffxCreateContext.
    let code = unsafe { (ffx.create)(&mut *context, (&raw mut create).cast(), std::ptr::null()) };
    if code != OK || made.is_null() {
        tracing::warn!(
            code,
            "FSR 3 frame generation: FidelityFX did not make the swap chain; falling back to plain DXGI"
        );
        return None;
    }
    // SAFETY: ownership transferred from FidelityFX swap chain creation.
    let swap_chain = unsafe { IDXGISwapChain4::from_raw(made) };
    let swap_chain = match swap_chain.cast::<IDXGISwapChain3>() {
        Ok(s) => s,
        Err(e) => {
            tracing::warn!(error = %e, "FSR 3 frame generation: swap chain lacks IDXGISwapChain3");
            return None;
        }
    };
    *live() = Some(Live {
        swap_chain_context: context,
        swap_chain: swap_chain.as_raw(),
        framegen: None,
        frame_id: 0,
        refused: None,
    });
    SWAP_CHAIN.store(true, Release);
    tracing::info!(
        width = desc.Width,
        height = desc.Height,
        format = desc.Format.0,
        "FSR 3 frame generation: active on FidelityFX interpolation swap chain"
    );
    Some(swap_chain)
}

/// Retires the frame generation context before `ResizeBuffers` / fullscreen transitions.
pub(crate) fn resizing() {
    let Some(ffx) = FFX.get().and_then(Option::as_ref) else {
        return;
    };
    let mut guard = live();
    if let Some(live) = guard.as_mut()
        && retire(ffx, live)
    {
        tracing::info!("FSR 3 frame generation: context retired for swap chain resize");
    }
}

fn retire(ffx: &Ffx, live: &mut Live) -> bool {
    let Some((mut context, ..)) = live.framegen.take() else {
        return false;
    };
    live.frame_id += 1;
    let mut off = ConfigureFrameGeneration {
        header: Header::new(CONFIGURE_FRAMEGENERATION),
        swap_chain: live.swap_chain,
        present_callback: std::ptr::null(),
        present_callback_user: std::ptr::null_mut(),
        frame_generation_callback: None,
        frame_generation_callback_user: std::ptr::null_mut(),
        frame_generation_enabled: false,
        allow_async_workloads: false,
        hudless_color: Resource::NONE,
        flags: 0,
        only_present_generated: false,
        generation_rect: Rect::default(),
        frame_id: live.frame_id,
    };
    let mut wait = Header::new(DISPATCH_WAIT_FOR_PRESENTS_DX12);
    // SAFETY: contexts and descriptors are valid; no callback runs after wait.
    unsafe {
        (ffx.configure)(&mut *context, (&raw mut off).cast());
        (ffx.dispatch)(&mut *live.swap_chain_context, &raw mut wait);
        (ffx.destroy)(&mut *context, std::ptr::null());
    }
    live.refused = None;
    ACTIVE.store(false, Relaxed);
    true
}

unsafe extern "C" fn generate(params: *mut Header, user: *mut c_void) -> u32 {
    let Some(ffx) = FFX.get().and_then(Option::as_ref) else {
        return 1;
    };
    // SAFETY: `user` is the boxed FG context configured on the swap chain.
    unsafe { (ffx.dispatch)(user.cast(), params) }
}

/// Records the FSR 3 Frame Generation prepare dispatch and swap chain configuration
/// into `list` right before `Present`.
pub(crate) fn before_present(
    device: &ID3D12Device,
    swap_chain: &IDXGISwapChain3,
    list: &ID3D12GraphicsCommandList,
    size: [u32; 2],
    format: DXGI_FORMAT,
    base: (&ID3D12Resource, u32),
    two_planes: bool,
) {
    if !SWAP_CHAIN.load(Acquire) {
        return;
    }
    let Some(ffx) = FFX.get().and_then(Option::as_ref) else {
        return;
    };
    let hudless = two_planes.then(|| (base.0.clone(), base.1)).filter(|(t, _)| {
        // SAFETY: live texture.
        let desc = unsafe { t.GetDesc() };
        [desc.Width as u32, desc.Height] == size
    });
    let hudless_format = hudless.as_ref().map_or(DXGI_FORMAT_UNKNOWN, |(t, _)| {
        // SAFETY: live texture.
        unsafe { t.GetDesc() }.Format
    });
    let wanted = WANTED.load(Acquire);
    let fresh = LATEST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take()
        .filter(|_| wanted);

    let mut guard = live();
    let Some(live) = guard.as_mut() else {
        return;
    };

    if let Some(inputs) = &fresh {
        let render = inputs.camera.render;
        let made_for = live
            .framegen
            .as_ref()
            .map(|(_, s, r, f, flags, h)| (*s, *r, *f, *flags, *h));
        let flags = create_flags(&inputs.camera, format);
        let stale = made_for.is_some_and(|(s, r, f, fl, h)| {
            s != size
                || r[0] < render[0]
                || r[1] < render[1]
                || f != format
                || fl != flags
                || (hudless_format != DXGI_FORMAT_UNKNOWN && h != hudless_format)
        });
        if stale {
            crate::host::settle_for_fence();
            retire(ffx, live);
        }
        if live.framegen.is_none() && live.refused != Some((size, render)) {
            match create_context(ffx, device, size, render, format, flags, hudless_format) {
                Some(context) => {
                    tracing::info!(
                        display = ?size,
                        max_render = ?render,
                        format = format.0,
                        flags = format_args!("{flags:#x}"),
                        "FSR 3 frame generation: context created"
                    );
                    live.framegen = Some((context, size, render, format, flags, hudless_format));
                    live.refused = None;
                }
                None => live.refused = Some((size, render)),
            }
        }
    }

    let Some((context, ..)) = live.framegen.as_mut() else {
        PRESENTS_OFF.fetch_add(1, Relaxed);
        return;
    };
    live.frame_id += 1;
    let frame_id = live.frame_id;
    let debug = debug_flags();
    let mut prepared = false;
    if let Some(inputs) = &fresh {
        let camera = inputs.camera;
        let depth = Resource::texture(&inputs.depth.0, inputs.depth.1);
        let motion = Resource::texture(&inputs.motion.0, inputs.motion.1);
        let mut prepare = PrepareV2 {
            header: Header::new(DISPATCH_PREPARE_V2),
            frame_id,
            flags: debug,
            command_list: list.as_raw(),
            render_size: camera.render.into(),
            jitter_offset: Floats {
                x: camera.jitter[0],
                y: camera.jitter[1],
            },
            motion_vector_scale: Floats {
                x: camera.motion_scale[0],
                y: camera.motion_scale[1],
            },
            frame_time_delta: inputs.frame_ms,
            reset: camera.reset,
            camera_near: camera.near,
            camera_far: camera.far,
            camera_fov_angle_vertical: camera.fov_y,
            view_space_to_meters_factor: 1.0,
            depth,
            motion_vectors: motion,
            camera_position: [0.0; 3],
            camera_up: [0.0, 1.0, 0.0],
            camera_right: [1.0, 0.0, 0.0],
            camera_forward: [0.0, 0.0, 1.0],
        };
        // SAFETY: context and live depth/motion textures in their current D3D12 states.
        let code = unsafe { (ffx.dispatch)(&mut **context, (&raw mut prepare).cast()) };
        if code == OK {
            prepared = true;
            once!(
                info,
                render = ?camera.render,
                output = ?camera.output,
                back_buffer = ?size,
                "FSR 3 frame generation: first frame prepared (2x interpolation live)"
            );
        } else {
            FAILED.fetch_add(1, Relaxed);
            once!(warn, code, "FSR 3 frame generation: prepare dispatch failed");
        }
    }

    let on = prepared && wanted;
    let mut configure = ConfigureFrameGeneration {
        header: Header::new(CONFIGURE_FRAMEGENERATION),
        swap_chain: swap_chain.as_raw(),
        present_callback: std::ptr::null(),
        present_callback_user: std::ptr::null_mut(),
        frame_generation_callback: Some(generate),
        frame_generation_callback_user: (&raw mut **context).cast(),
        frame_generation_enabled: on,
        allow_async_workloads: false,
        hudless_color: match (&hudless, on) {
            (Some((texture, state)), true) => Resource::texture(texture, *state),
            _ => Resource::NONE,
        },
        flags: debug,
        only_present_generated: false,
        generation_rect: Rect {
            left: 0,
            top: 0,
            width: size[0] as i32,
            height: size[1] as i32,
        },
        frame_id,
    };
    // SAFETY: live FG context and initialized configure descriptor.
    let code = unsafe { (ffx.configure)(&mut **context, (&raw mut configure).cast()) };
    if code != OK {
        once!(warn, code, "FSR 3 frame generation: configure failed");
    }
    let on = on && code == OK;
    ACTIVE.store(on, Relaxed);
    if on {
        PRESENTS_ON.fetch_add(1, Relaxed);
    } else {
        PRESENTS_OFF.fetch_add(1, Relaxed);
    }
}

fn create_context(
    ffx: &Ffx,
    device: &ID3D12Device,
    size: [u32; 2],
    render: [u32; 2],
    format: DXGI_FORMAT,
    flags: u32,
    hudless_format: DXGI_FORMAT,
) -> Option<Box<Context>> {
    let mut backend = CreateBackend {
        header: Header::new(CREATE_BACKEND_DX12),
        device: device.as_raw(),
    };
    let mut hudless = Version {
        header: Header::new(CREATE_FRAMEGENERATION_HUDLESS),
        version: surface_format(hudless_format),
    };
    if hudless_format != DXGI_FORMAT_UNKNOWN && hudless_format != format {
        hudless.header.next = (&raw mut backend).cast();
    }
    let first_after_version: *mut Header =
        if hudless_format != DXGI_FORMAT_UNKNOWN && hudless_format != format {
            (&raw mut hudless).cast()
        } else {
            (&raw mut backend).cast()
        };
    let mut version = Version {
        header: Header::new(CREATE_FRAMEGENERATION_VERSION),
        version: FRAMEGENERATION_VERSION,
    };
    let mut create = CreateFrameGeneration {
        header: Header::new(CREATE_FRAMEGENERATION),
        flags,
        display_size: size.into(),
        max_render_size: render.into(),
        back_buffer_format: surface_format(format),
    };
    version.header.next = first_after_version;
    create.header.next = (&raw mut version).cast();
    let mut context: Box<Context> = Box::new(std::ptr::null_mut());
    // SAFETY: valid descriptors living through ffxCreateContext.
    let code = unsafe { (ffx.create)(&mut *context, (&raw mut create).cast(), std::ptr::null()) };
    if code != OK || context.is_null() {
        tracing::warn!(
            code,
            display = ?size,
            max_render = ?render,
            format = format.0,
            "FSR 3 frame generation: context creation failed; presents stay plain"
        );
        return None;
    }
    Some(context)
}

fn create_flags(camera: &Camera, format: DXGI_FORMAT) -> u32 {
    let mut flags = 0;
    if camera.flags & FFX_DISPLAY_RESOLUTION_MOTION_VECTORS != 0 {
        flags |= FG_DISPLAY_RESOLUTION_MV;
    }
    if camera.flags & FFX_MOTION_VECTORS_JITTER_CANCELLATION != 0 {
        flags |= FG_MV_JITTER_CANCELLATION;
    }
    if camera.flags & FFX_DEPTH_INVERTED != 0 {
        flags |= FG_DEPTH_INVERTED;
    }
    if camera.flags & FFX_DEPTH_INFINITE != 0 {
        flags |= FG_DEPTH_INFINITE;
    }
    if format == DXGI_FORMAT_R16G16B16A16_FLOAT {
        flags |= FG_HIGH_DYNAMIC_RANGE;
    }
    flags
}

fn debug_flags() -> u32 {
    static FLAGS: OnceLock<u32> = OnceLock::new();
    *FLAGS.get_or_init(|| {
        if std::env::var("VICTORY_FSR_FRAMEGEN_DEBUG").is_ok_and(|v| v.trim() == "1") {
            FG_DRAW_DEBUG_TEAR_LINES | FG_DRAW_DEBUG_PACING_LINES
        } else {
            0
        }
    })
}

fn ffx_state(state: u32) -> u32 {
    let s = D3D12_RESOURCE_STATES(state as i32);
    if s == D3D12_RESOURCE_STATE_COMMON {
        return STATE_COMMON;
    }
    let mut out = 0;
    if s.contains(D3D12_RESOURCE_STATE_UNORDERED_ACCESS) {
        out |= STATE_UNORDERED_ACCESS;
    }
    if s.contains(D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE) {
        out |= STATE_COMPUTE_READ;
    }
    if s.contains(D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE) {
        out |= STATE_PIXEL_READ;
    }
    if s.contains(D3D12_RESOURCE_STATE_COPY_SOURCE) {
        out |= STATE_COPY_SRC;
    }
    if s.contains(D3D12_RESOURCE_STATE_COPY_DEST) {
        out |= STATE_COPY_DEST;
    }
    if s.contains(D3D12_RESOURCE_STATE_RENDER_TARGET) {
        out |= STATE_RENDER_TARGET;
    }
    if s.contains(D3D12_RESOURCE_STATE_DEPTH_WRITE) || s.contains(D3D12_RESOURCE_STATE_DEPTH_READ) {
        out |= STATE_DEPTH_ATTACHMENT;
    }
    if out == 0 { STATE_COMMON } else { out }
}

fn surface_format(format: DXGI_FORMAT) -> u32 {
    match format {
        DXGI_FORMAT_R32G32B32A32_TYPELESS => 1,
        DXGI_FORMAT_R32G32B32A32_UINT => 2,
        DXGI_FORMAT_R32G32B32A32_FLOAT => 3,
        DXGI_FORMAT_R16G16B16A16_FLOAT => 4,
        DXGI_FORMAT_R32G32_FLOAT => 6,
        DXGI_FORMAT_R8_UINT
        | DXGI_FORMAT_X32_TYPELESS_G8X24_UINT
        | DXGI_FORMAT_X24_TYPELESS_G8_UINT => 7,
        DXGI_FORMAT_R32_UINT
        | DXGI_FORMAT_R24G8_TYPELESS
        | DXGI_FORMAT_D24_UNORM_S8_UINT
        | DXGI_FORMAT_R24_UNORM_X8_TYPELESS => 8,
        DXGI_FORMAT_R8G8B8A8_TYPELESS => 9,
        DXGI_FORMAT_R8G8B8A8_UNORM => 10,
        DXGI_FORMAT_R8G8B8A8_SNORM => 11,
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => 12,
        DXGI_FORMAT_B8G8R8A8_TYPELESS => 13,
        DXGI_FORMAT_B8G8R8A8_UNORM => 14,
        DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => 15,
        DXGI_FORMAT_R11G11B10_FLOAT => 16,
        DXGI_FORMAT_R10G10B10A2_UNORM => 17,
        DXGI_FORMAT_R16G16_FLOAT => 18,
        DXGI_FORMAT_R16G16_UINT => 19,
        DXGI_FORMAT_R16_FLOAT => 21,
        DXGI_FORMAT_R16_UINT => 22,
        DXGI_FORMAT_R16_UNORM | DXGI_FORMAT_D16_UNORM => 23,
        DXGI_FORMAT_R16_SNORM => 24,
        DXGI_FORMAT_R8_UNORM | DXGI_FORMAT_A8_UNORM => 25,
        DXGI_FORMAT_R8G8_UNORM => 26,
        DXGI_FORMAT_R8G8_UINT => 27,
        DXGI_FORMAT_R32_FLOAT
        | DXGI_FORMAT_D32_FLOAT
        | DXGI_FORMAT_R32G8X24_TYPELESS
        | DXGI_FORMAT_D32_FLOAT_S8X24_UINT
        | DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS => 28,
        DXGI_FORMAT_R9G9B9E5_SHAREDEXP => 29,
        DXGI_FORMAT_R16G16B16A16_TYPELESS => 30,
        DXGI_FORMAT_R32G32_TYPELESS => 31,
        DXGI_FORMAT_R10G10B10A2_TYPELESS => 32,
        DXGI_FORMAT_R16G16_TYPELESS => 33,
        DXGI_FORMAT_R16_TYPELESS => 34,
        DXGI_FORMAT_R8_TYPELESS => 35,
        DXGI_FORMAT_R8G8_TYPELESS => 36,
        DXGI_FORMAT_R32_TYPELESS => 37,
        DXGI_FORMAT_R8_SNORM => 39,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layouts_match_ffx_sdk_2_headers() {
        assert_eq!(size_of::<Header>(), 16);
        assert_eq!(size_of::<ResourceDescription>(), 32);
        assert_eq!(size_of::<Resource>(), 48);
        assert_eq!(size_of::<CreateFrameGeneration>(), 40);
        assert_eq!(size_of::<CreateSwapChainForHwnd>(), 64);
        assert_eq!(std::mem::offset_of!(ConfigureFrameGeneration, hudless_color), 64);
        assert_eq!(std::mem::offset_of!(ConfigureFrameGeneration, generation_rect), 120);
        assert_eq!(std::mem::offset_of!(ConfigureFrameGeneration, frame_id), 136);
        assert_eq!(size_of::<ConfigureFrameGeneration>(), 144);
        assert_eq!(std::mem::offset_of!(PrepareV2, command_list), 32);
        assert_eq!(std::mem::offset_of!(PrepareV2, frame_time_delta), 64);
        assert_eq!(std::mem::offset_of!(PrepareV2, camera_near), 72);
        assert_eq!(std::mem::offset_of!(PrepareV2, depth), 88);
        assert_eq!(std::mem::offset_of!(PrepareV2, camera_position), 184);
        assert_eq!(size_of::<PrepareV2>(), 232);
    }

    #[test]
    fn states_and_formats_map_correctly() {
        assert_eq!(ffx_state(0), STATE_COMMON);
        assert_eq!(ffx_state(0x8), STATE_UNORDERED_ACCESS);
        assert_eq!(ffx_state(0xC0), STATE_COMPUTE_READ | STATE_PIXEL_READ);
        assert_eq!(ffx_state(0x20), STATE_DEPTH_ATTACHMENT);
        assert_eq!(surface_format(DXGI_FORMAT_R8G8B8A8_UNORM), 10);
        assert_eq!(surface_format(DXGI_FORMAT_R10G10B10A2_UNORM), 17);
        assert_eq!(surface_format(DXGI_FORMAT_R32_TYPELESS), 37);
    }
}
