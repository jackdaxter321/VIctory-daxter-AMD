# Starts the title with clean Belobug RX 9070 XT visuals + zero-glitch RAM/CPU/ReBAR optimizations.
#   scripts\play.ps1 -Exe <path of your own copy's executable> [-Preset min|med|max]
# -Preset min   Series X visuals at 1920x1080 output (highest FPS, exact Belobug visuals)
# -Preset med   Series X visuals at 2560x1440 output (balanced quality & speed)
# -Preset max   Series X native 4K (3840x2160) (highest quality)
# -Safe         without the newer, faster ways (the first thing to try when something is wrong)
# -RayTracing   the title's own ray-traced indirect light: lit interiors, about a third slower
# -Fsr4K        PC FidelityFX at 3840x2160 (quality, balanced or performance): FSR 4.1.2 where AMD's SDK offers it for the card, FSR 3.1 otherwise
# -Build        target\release (default, LTO, fastest) or target\diag (diagnostics)
#               Light DRED is requested by default for diag and requires --features diagnostics.
# -NoWarm       skip automatic `victory warm --used` PSO pre-warming before launch
# -More         other settings: -More @{VICTORY_PANEL='1'; VICTORY_KBM_GTA='1'}
# Run it from a normal window, not as administrator: the driver then keeps its shader cache elsewhere.
param(
    [Parameter(Mandatory)][string]$Exe,
    [ValidateSet('min', 'med', 'max')][string]$Preset = 'med',
    [switch]$Safe,
    [switch]$RayTracing,
    [ValidateSet('quality', 'balanced', 'performance')][string]$Fsr4K,
    [ValidateSet('release', 'diag')][string]$Build = 'release',
    [switch]$NoWarm,
    [hashtable]$More = @{}
)
$console = 'series-x'
$settings = @{
    # Exact original Belobug visual & pipeline flags (zero graphical regressions)
    VICTORY_TEXTURE_NO_WAIT = '1'; VICTORY_RELAY = '2'; VICTORY_WIDE_BACK = '1'; VICTORY_CARD_REHASH_RUNS = '1'
    VICTORY_JOIN_COPIES = '1'; VICTORY_INDIRECT_WINDOW = '1'; VICTORY_RELAY_COPY = '1'; VICTORY_CARD_STEPS = '2'
    VICTORY_INDIRECT_BATCH = '2'; VICTORY_MAP_THREADS = '1'; VICTORY_TITLE_PRIORITIES = '0'; VICTORY_CARD_AWAKE = '1'
    VICTORY_SHOW_AFTER = '1'; VICTORY_AMBIENT = '0.8'
    # Pure memory/CPU/ReBAR optimizations (zero visual changes) + head-fix per-heap stride sweep
    # Keep ReBAR & loose window caps at 2048 MiB so 16 GB VRAM always has 3+ GB headroom for world textures!
    VICTORY_RESIDENCY = '1'; VICTORY_ZERO_TRIM = '1'; VICTORY_WINDOW_BUDGET_MB = '2048'; VICTORY_WINDOWS_BAR_MB = '2048'
    VICTORY_CARD_BUFFERS_MIN_KB = '256'; VICTORY_CARD_BUFFERS_MB = '1536'
    VICTORY_DSTORAGE_STAGING_MB = '256'; VICTORY_SWEEP_PER_HEAP = '1'; VICTORY_XMA_REFILL = '1'
    VICTORY_WIDE_SPIN = '0'; VICTORY_LAND_SPIN = '0'; VICTORY_BURY_LAG = '24'
    VICTORY_GUARD_HOT = '50'; VICTORY_GUARD_REST = '10000'
    # Unlock 60 FPS cap (game clock stays 1.00x)
    VICTORY_FRAME_INTERVAL_MS = '16.667'
    # Enhanced trigger-to-body rumble feel for PS4/DS4Windows controllers (0.0-2.0, screen-blended)
    VICTORY_TRIGGER_RUMBLE = '1.4'
    VICTORY_TRIGGER_RUMBLE_MIX = 'screen'
    # Balanced thread pools for 8C/16T CPUs (avoids starving game threads)
    VICTORY_THIN_THREADS = '6'; VICTORY_WIDE_THREADS = '6'; VICTORY_LAND_THREADS = '4'; VICTORY_UNDER_THREADS = '4'; VICTORY_VIEW_THREADS = '4'
    # Record created pipelines on a background thread during loading so `victory warm --used` eliminates traversal stutters
    VICTORY_PIPELINE_BOOK = '1'
    VICTORY_LOG = 'warn'
}
if ($Build -eq 'diag') {
    $settings.VICTORY_D3D12_DRED = 'light'
    $settings.VICTORY_LOG = 'info'
}
if ($Safe) {
    $settings.VICTORY_UNDER_WIDE = '0'; $settings.VICTORY_LAND_ECHO = '0'
    $settings.VICTORY_PORT_ORACLE = '0'; $settings.VICTORY_PORT_HIGH_MB = '0'
    $settings.VICTORY_PORT_BAR_BUFFERS_MB = '0'; $settings.VICTORY_PORT_XMEM_COMMIT = '0'
    $settings.VICTORY_PORT_DIRECT_DYNAMIC = '0'; $settings.VICTORY_PORT_FRAME_VIEWS = '0'
    $settings.VICTORY_PORT_VB_CACHE = '0'; $settings.VICTORY_PORT_PIPELINE = '0'
    $settings.VICTORY_PIPELINE_WORLD_WAIT_MS = '500'; $settings.VICTORY_PORT_MAPPED_COALESCE = '0'
    $settings.VICTORY_PORT_VIEW_CACHE = '0'; $settings.VICTORY_PORT_SPAN_CACHE = '0'; $settings.VICTORY_PORT_UPLOAD_POOL = '0'
    $settings.VICTORY_PORT_SLOT_RECLAIM = '0'; $settings.VICTORY_PORT_GPU_DETILE = '0'
    $settings.VICTORY_COPY_BESIDE = '0'; $settings.VICTORY_STORE_BESIDE = '0'
    $settings.Remove('VICTORY_WINDOWS_BAR_MB')
    $settings.Remove('VICTORY_CARD_BUFFERS_MIN_KB')
    $settings.VICTORY_UP_QUEUE = '0'
} else {
    $settings.VICTORY_THIN = '1'; $settings.VICTORY_JOIN_PARTS = '8'; $settings.VICTORY_REFRESH_FRONT = '1'
    $settings.VICTORY_UPLOAD_AHEAD = '1'; $settings.VICTORY_JOIN_BARRIERS = '1'
    $settings.VICTORY_RELAY_KEEP_SNAPS = '1'; $settings.VICTORY_UP_QUEUE = 'auto'
    # Built-in 100%-lossless GTA 6 renderer ports (#1, #2, #5, #6, #7, #8B/8C, #9, #10, #11, #24, #25)
    $settings.VICTORY_PORT_CONSTANTS = '1'
    $settings.VICTORY_PORT_DESCRIPTORS = '1'
    $settings.VICTORY_PORT_CBV = '1'
    $settings.VICTORY_PORT_GUARD = '1'
    $settings.VICTORY_PORT_JOURNAL = '1'
    $settings.VICTORY_PORT_HIGH_MB = '1024'
    $settings.VICTORY_COPY_BESIDE = '1'
    $settings.VICTORY_STORE_BESIDE = '1'
    $settings.VICTORY_WRITE_SITES = (Join-Path $env:LOCALAPPDATA 'victory\write-sites.txt')
}
switch ($Preset) {
    'min' {
        $console = 'series-x'
        $settings.VICTORY_OUTPUT = '1920x1080'
    }
    'med' {
        $console = 'series-x'
        $settings.VICTORY_OUTPUT = '2560x1440'
    }
    'max' {
        $console = 'series-x'
    }
}
if ($RayTracing) { $settings.VICTORY_BVH_BUILDER = '1' }
if ($Fsr4K) {
    $console = 'series-x'
    $settings.Remove('VICTORY_OUTPUT')
    $settings.VICTORY_FSR_4K = $Fsr4K.ToLowerInvariant()
}
foreach ($k in $More.Keys) { $settings[$k] = $More[$k] }

$victory = Join-Path $PSScriptRoot "..\target\$Build\victory.exe"
if (-not (Test-Path $victory)) { Write-Host "No $victory. Build it first (README.md)."; exit 1 }
if (-not (Test-Path $Exe)) { Write-Host "No $Exe."; exit 1 }
# (Other settings left over in this window go; where your files are stays.)
$paths = 'VICTORY_CONFIG', 'VICTORY_GAME_DIR', 'VICTORY_CACHE_DIR', 'VICTORY_DATA_DIR', 'VICTORY_FIDELITYFX_DIR'
$inherited = @(Get-ChildItem Env:VICTORY_* | Where-Object { $_.Name -notin $paths })
foreach ($entry in $inherited) { Remove-Item "Env:$($entry.Name)" }
foreach ($k in $settings.Keys) { Set-Item "Env:$k" $settings[$k] }
$discarded = $inherited | Where-Object {
    $_.Name -notin $More.Keys -and -not $_.Value.Equals([Environment]::GetEnvironmentVariable($_.Name))
} | Sort-Object Name
if ($discarded) {
    Write-Host "Discarded inherited values for $($discarded.Name -join ', '). Use -More to pass them explicitly."
}
$Exe = (Resolve-Path $Exe).Path
Push-Location (Join-Path $PSScriptRoot '..')   # victory.toml is looked for here
try {
    if (-not $Safe -and -not $NoWarm) {
        $cacheDir = if ($env:VICTORY_CACHE_DIR) { $env:VICTORY_CACHE_DIR } else { Join-Path $env:LOCALAPPDATA 'victory\cache' }
        $bookFile = Join-Path $cacheDir 'pipelines\known-pipelines.bin'
        if (Test-Path $bookFile) {
            Write-Host "Checking PSO cache (victory warm --used)..."
            & $victory warm --used
        }
    }
    & $victory run $Exe --console $console --execute
} finally { Pop-Location }
