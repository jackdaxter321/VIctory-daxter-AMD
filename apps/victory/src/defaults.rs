//! Fork runtime defaults and preset resolution.
//!
//! When `victory.exe` is launched directly (for example as an XSEmu custom
//! runner, without `scripts/play.ps1`), it still applies this fork's tested
//! visual fixes (such as `VICTORY_SWEEP_PER_HEAP=1`), renderer ports, memory
//! caps, 60 FPS clock, and pipeline book recording by default.
//!
//! Every default respects explicit environment overrides: any variable already
//! present in the process environment is left untouched. Set `VICTORY_SAFE=1`
//! to disable the newer/experimental performance paths (matching `play.ps1 -Safe`).

use std::path::Path;

use clap::ValueEnum;

use crate::Console;

/// Visual / output resolution preset (`min` = 1080p, `med` = 1440p, `max` = native 4K),
/// all using the Xbox Series X visual profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Preset {
    Min,
    Med,
    Max,
}

impl Preset {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "min" | "1080p" | "1920x1080" => Some(Self::Min),
            "med" | "medium" | "1440p" | "2560x1440" => Some(Self::Med),
            "max" | "4k" | "2160p" | "3840x2160" => Some(Self::Max),
            _ => None,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Min => "min (Series X 1920x1080)",
            Self::Med => "med (Series X 2560x1440)",
            Self::Max => "max (Series X native 4K)",
        }
    }

    pub const fn output(self) -> Option<&'static str> {
        match self {
            Self::Min => Some("1920x1080"),
            Self::Med => Some("2560x1440"),
            Self::Max => None,
        }
    }
}

/// True when `VICTORY_SAFE=1` is set in the environment.
pub fn is_safe_mode() -> bool {
    std::env::var_os("VICTORY_SAFE").is_some_and(|v| v == "1")
}

/// True when `VICTORY_NO_WARM=1` is set in the environment.
pub fn no_warm() -> bool {
    std::env::var_os("VICTORY_NO_WARM").is_some_and(|v| v == "1")
}

/// Shader-translation defaults shared across `run`, `shaders`, and `warm` so
/// precompiled DXIL shaders and pipeline fingerprints always match.
///
/// # Safety
/// Must be called on the main thread before spawning worker threads.
pub unsafe fn apply_shader_defaults() {
    if !is_safe_mode() {
        // SAFETY: forwarded to caller's startup invariant.
        unsafe { set_default("VICTORY_PORT_CBV", "1") };
    }
}

/// Base defaults always applied for `victory run --execute` (visual fixes,
/// head-fix stride sweep, residency/VRAM budgets, 60 FPS unlock, trigger
/// rumble, balanced 8C/16T thread counts, pipeline recording).
const BASE_RUN_DEFAULTS: &[(&str, &str)] = &[
    // Visual & pipeline stability flags
    ("VICTORY_TEXTURE_NO_WAIT", "1"),
    ("VICTORY_RELAY", "2"),
    ("VICTORY_WIDE_BACK", "1"),
    ("VICTORY_CARD_REHASH_RUNS", "1"),
    ("VICTORY_JOIN_COPIES", "1"),
    ("VICTORY_INDIRECT_WINDOW", "1"),
    ("VICTORY_RELAY_COPY", "1"),
    ("VICTORY_CARD_STEPS", "2"),
    ("VICTORY_INDIRECT_BATCH", "2"),
    ("VICTORY_MAP_THREADS", "1"),
    ("VICTORY_TITLE_PRIORITIES", "0"),
    ("VICTORY_CARD_AWAKE", "1"),
    ("VICTORY_SHOW_AFTER", "1"),
    ("VICTORY_AMBIENT", "0.8"),
    // Memory / CPU / ReBAR optimizations + head-fix per-heap stride sweep
    ("VICTORY_RESIDENCY", "1"),
    ("VICTORY_ZERO_TRIM", "1"),
    ("VICTORY_WINDOW_BUDGET_MB", "2048"),
    ("VICTORY_CARD_BUFFERS_MB", "1536"),
    ("VICTORY_DSTORAGE_STAGING_MB", "256"),
    ("VICTORY_SWEEP_PER_HEAP", "1"),
    ("VICTORY_XMA_REFILL", "1"),
    ("VICTORY_WIDE_SPIN", "0"),
    ("VICTORY_LAND_SPIN", "0"),
    ("VICTORY_BURY_LAG", "24"),
    ("VICTORY_GUARD_HOT", "50"),
    ("VICTORY_GUARD_REST", "10000"),
    // Unlock 60 FPS cap (title clock stays 1.00x)
    ("VICTORY_FRAME_INTERVAL_MS", "16.667"),
    // Screen-blended trigger-to-body rumble for PS4/DS4Windows pads
    ("VICTORY_TRIGGER_RUMBLE", "1.4"),
    ("VICTORY_TRIGGER_RUMBLE_MIX", "screen"),
    // Balanced thread pools for 8C/16T CPUs
    ("VICTORY_THIN_THREADS", "6"),
    ("VICTORY_WIDE_THREADS", "6"),
    ("VICTORY_LAND_THREADS", "4"),
    ("VICTORY_UNDER_THREADS", "4"),
    ("VICTORY_VIEW_THREADS", "4"),
    // Record created pipelines so `warm --used` eliminates traversal stutters
    ("VICTORY_PIPELINE_BOOK", "1"),
];

/// Faster renderer-port defaults applied for `victory run --execute` unless
/// `VICTORY_SAFE=1` is set.
const FAST_RUN_DEFAULTS: &[(&str, &str)] = &[
    ("VICTORY_WINDOWS_BAR_MB", "2048"),
    ("VICTORY_CARD_BUFFERS_MIN_KB", "256"),
    ("VICTORY_THIN", "1"),
    ("VICTORY_JOIN_PARTS", "8"),
    ("VICTORY_REFRESH_FRONT", "1"),
    ("VICTORY_UPLOAD_AHEAD", "1"),
    ("VICTORY_JOIN_BARRIERS", "1"),
    ("VICTORY_RELAY_KEEP_SNAPS", "1"),
    ("VICTORY_UP_QUEUE", "auto"),
    ("VICTORY_PORT_CONSTANTS", "1"),
    ("VICTORY_PORT_DESCRIPTORS", "1"),
    ("VICTORY_PORT_CBV", "1"),
    ("VICTORY_PORT_GUARD", "1"),
    ("VICTORY_PORT_JOURNAL", "1"),
    ("VICTORY_PORT_HIGH_MB", "1024"),
    ("VICTORY_COPY_BESIDE", "1"),
    ("VICTORY_STORE_BESIDE", "1"),
];

/// Applies saved key=value overrides from `<data_dir>/settings.txt` (managed by
/// the in-game `F1` settings menu) and records `VICTORY_SETTINGS_FILE` so the
/// menu saves back to the exact same path.
///
/// Precedence: explicit process environment > `settings.txt` > `preset.txt` >
/// built-in fork defaults.
///
/// # Safety
/// Must be called on the main thread before spawning worker threads.
pub unsafe fn apply_settings_file(data_dir: &Path) {
    let path = data_dir.join("settings.txt");
    if std::env::var_os("VICTORY_SETTINGS_FILE").is_none_or(|v| v.is_empty()) {
        // SAFETY: startup invariant upheld by caller.
        unsafe { std::env::set_var("VICTORY_SETTINGS_FILE", &path) };
    }
    let Ok(text) = std::fs::read_to_string(&path) else {
        return;
    };
    for (key, value) in parse_settings_file(&text) {
        if !value.is_empty() {
            // SAFETY: startup invariant upheld by caller.
            unsafe { set_default(key, value) };
        }
    }
}

/// Parses `KEY=VALUE` lines from `settings.txt`, ignoring comments, blank
/// lines, non-`VICTORY_` keys, and path/internal variables.
fn parse_settings_file(text: &str) -> Vec<(&str, &str)> {
    const FORBIDDEN: &[&str] = &[
        "VICTORY_CONFIG",
        "VICTORY_DATA_DIR",
        "VICTORY_CACHE_DIR",
        "VICTORY_GAME_DIR",
        "VICTORY_SETTINGS_FILE",
        "VICTORY_RELAUNCHED_FROM",
    ];
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        if !key.starts_with("VICTORY_")
            || !key
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
            || FORBIDDEN.contains(&key)
        {
            continue;
        }
        out.push((key, value));
    }
    out
}

/// Applies all runtime defaults for `victory run --execute`.
///
/// # Safety
/// Must be called on the main thread before spawning worker threads.
pub unsafe fn apply_run_defaults(data_dir: &Path) {
    for &(key, value) in BASE_RUN_DEFAULTS {
        // SAFETY: startup invariant upheld by caller.
        unsafe { set_default(key, value) };
    }
    if !is_safe_mode() {
        for &(key, value) in FAST_RUN_DEFAULTS {
            // SAFETY: startup invariant upheld by caller.
            unsafe { set_default(key, value) };
        }
        if std::env::var_os("VICTORY_WRITE_SITES").is_none() {
            let path = data_dir.join("write-sites.txt");
            // SAFETY: startup invariant upheld by caller.
            unsafe { std::env::set_var("VICTORY_WRITE_SITES", path) };
        }
    }
    // AMD FSR 3 Frame Generation needs the title's FidelityFX upscaler dispatch
    // for depth + motion vectors. When FSR 3 FG is requested without `-Fsr4K`
    // and without an explicit upscaler override, ask GTA 6 to use FidelityFX (7).
    if std::env::var("VICTORY_FSR_FRAMEGEN").is_ok_and(|v| v.trim() == "1")
        && std::env::var_os("VICTORY_FSR_4K").is_none_or(|v| v.is_empty())
    {
        // SAFETY: startup invariant upheld by caller.
        unsafe { set_default("VICTORY_UPSCALER", "7") };
    }
}

/// Writes a commented `preset.txt` template into `data_dir` if one does not
/// exist yet, so XSEmu users can easily switch between `min`, `med`, and `max`
/// without touching `victory.toml` (which XSEmu overwrites on every launch).
pub fn ensure_preset_template(data_dir: &Path) {
    if victory_core::ensure_outside_repo(data_dir).is_err() {
        return;
    }
    let path = data_dir.join("preset.txt");
    if path.exists() {
        return;
    }
    if std::fs::create_dir_all(data_dir).is_err() {
        return;
    }
    const TEMPLATE: &str = "\
# VIctory-daxter-AMD visual preset (used when --preset and VICTORY_PRESET are unset).\n\
# Uncomment ONE line below to choose a Series X resolution preset (persists across XSEmu runs):\n\
#   min   = Series X visuals at 1920x1080 (highest FPS)\n\
#   med   = Series X visuals at 2560x1440 (balanced)\n\
#   max   = Series X native 4K 3840x2160 (highest quality)\n\
#\n\
# Leave all lines commented to follow XSEmu's Console setting (Series X = max, Series S = Series S).\n\
#min\n\
#med\n\
#max\n";
    let _ = std::fs::write(path, TEMPLATE);
}

/// Reads a preset from `preset.txt` inside `data_dir` (e.g. XSEmu's
/// `{runnerDir}/data/preset.txt`), ignoring blank lines and `#` comments.
pub fn read_preset_file(data_dir: &Path) -> Option<Preset> {
    let text = std::fs::read_to_string(data_dir.join("preset.txt")).ok()?;
    parse_preset_file(&text)
}

fn parse_preset_file(text: &str) -> Option<Preset> {
    for line in text.lines() {
        let trimmed = line.split('#').next().unwrap_or("").trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(preset) = Preset::parse(trimmed) {
            return Some(preset);
        }
        eprintln!(
            "VIctory: ignoring unknown preset {trimmed:?} in preset.txt (expected min, med, or max)"
        );
        return None;
    }
    None
}

/// Resolves the active preset (`--preset` > `VICTORY_PRESET` > `<data_dir>/preset.txt`)
/// and applies its `VICTORY_OUTPUT` and `Console` choice.
///
/// When no preset is requested, `console` is kept as passed on the command line
/// (so `--console series-x` runs native 4K `max`, and `--console series-s`
/// honors XSEmu's Series S toggle).
///
/// # Safety
/// Must be called on the main thread before spawning worker threads.
pub unsafe fn apply_preset(
    cli_preset: Option<Preset>,
    console: Console,
    data_dir: &Path,
) -> (Console, Option<Preset>) {
    let preset = cli_preset
        .or_else(|| {
            let raw = std::env::var("VICTORY_PRESET").ok()?;
            let parsed = Preset::parse(&raw);
            if parsed.is_none() && !raw.trim().is_empty() {
                eprintln!(
                    "VIctory: ignoring VICTORY_PRESET={raw:?} (expected min, med, or max)"
                );
            }
            parsed
        })
        .or_else(|| read_preset_file(data_dir));

    let Some(preset) = preset else {
        return (console, None);
    };

    // Presets always target Series X visuals at the chosen output resolution.
    let has_fsr = std::env::var_os("VICTORY_FSR_4K").is_some_and(|v| !v.is_empty());
    if !has_fsr && let Some(output) = preset.output() {
        // SAFETY: startup invariant upheld by caller.
        unsafe { set_default("VICTORY_OUTPUT", output) };
    }
    (Console::SeriesX, Some(preset))
}

unsafe fn set_default(key: &str, value: &str) {
    if std::env::var_os(key).is_none_or(|v| v.is_empty()) {
        // SAFETY: caller guarantees single-threaded startup before workers spawn.
        unsafe { std::env::set_var(key, value) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preset_parsing_accepts_names_and_resolutions() {
        assert_eq!(Preset::parse("min"), Some(Preset::Min));
        assert_eq!(Preset::parse("  MED "), Some(Preset::Med));
        assert_eq!(Preset::parse("Max"), Some(Preset::Max));
        assert_eq!(Preset::parse("1080p"), Some(Preset::Min));
        assert_eq!(Preset::parse("1440p"), Some(Preset::Med));
        assert_eq!(Preset::parse("4k"), Some(Preset::Max));
        assert_eq!(Preset::parse("ultra"), None);
    }

    #[test]
    fn preset_file_ignores_comments_and_blank_lines() {
        let text = "\n# Set to min (1080p), med (1440p), or max (4K)\n  med  # balanced\n";
        assert_eq!(parse_preset_file(text), Some(Preset::Med));
        assert_eq!(parse_preset_file("# only a comment\n\n"), None);
        assert_eq!(parse_preset_file("invalid"), None);
    }

    #[test]
    fn preset_outputs_match_play_ps1() {
        assert_eq!(Preset::Min.output(), Some("1920x1080"));
        assert_eq!(Preset::Med.output(), Some("2560x1440"));
        assert_eq!(Preset::Max.output(), None);
    }

    #[test]
    fn settings_file_parser_filters_comments_and_forbidden_keys() {
        let text = "\
# comment
VICTORY_PRESET=med
VICTORY_FSR_FRAMEGEN=1
VICTORY_FRAME_INTERVAL_MS=0
VICTORY_CONFIG=C:\\evil.toml
VICTORY_DATA_DIR=C:\\evil
OTHER_KEY=1
MALFORMED_LINE
";
        assert_eq!(
            parse_settings_file(text),
            vec![
                ("VICTORY_PRESET", "med"),
                ("VICTORY_FSR_FRAMEGEN", "1"),
                ("VICTORY_FRAME_INTERVAL_MS", "0"),
            ]
        );
    }
}
