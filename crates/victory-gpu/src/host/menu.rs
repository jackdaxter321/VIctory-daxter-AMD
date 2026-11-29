//! In-game `F1` settings menu: rendered directly onto the swap chain back buffer
//! so it works identically in XSEmu and standalone launches (Windowed, Borderless,
//! and Exclusive Fullscreen).
//!
//! Adapted from `trustno1-coder/VIctory-NVIDIA`'s in-game menu design
//! (GPL-3.0-or-later) for `VIctory-daxter-AMD`.
//!
//! - `F1`: open / close the settings menu
//! - `Up` / `Down`: select a setting or action
//! - `Left` / `Right`: cycle values (auto-saves to `<data_dir>/settings.txt`)
//! - `Enter`: cycle value or run selected action (`SAVE AND RESTART` / `RESET` / `CLOSE`)
//! - `Esc`: close menu

use std::path::PathBuf;
use std::sync::atomic::Ordering;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    GetAsyncKeyState, VK_DOWN, VK_ESCAPE, VK_F1, VK_LEFT, VK_RETURN, VK_RIGHT, VK_UP,
};

use super::panel::{self, Canvas};
use super::{Host, HostList, transition};

const MENU_W: u32 = 560;
const MENU_H: u32 = 444;
const UPLOADS: usize = 4;

// Palette matching `panel.rs`.
const BG: [u8; 3] = [16, 18, 24];
const HEADER_BG: [u8; 3] = [26, 32, 44];
const ROW_SEL_BG: [u8; 3] = [36, 52, 76];
const BORDER: [u8; 3] = [74, 86, 108];
const DIVIDER: [u8; 3] = [48, 54, 68];
const ACCENT: [u8; 3] = [108, 178, 252];
const CYAN: [u8; 3] = [88, 212, 232];
const WHITE: [u8; 3] = [242, 245, 250];
const MUTED: [u8; 3] = [162, 172, 188];
const GREEN: [u8; 3] = [138, 236, 72];
const YELLOW: [u8; 3] = [245, 208, 66];
const ORANGE: [u8; 3] = [246, 134, 54];

#[derive(Clone, Copy)]
struct Choice {
    value: &'static str,
    label: &'static str,
}

#[derive(Clone, Copy)]
struct SettingSpec {
    env: &'static str,
    label: &'static str,
    default_index: usize,
    choices: &'static [Choice],
    help: &'static str,
}

const PRESET_CHOICES: &[Choice] = &[
    Choice { value: "", label: "AUTO (XSEMU)" },
    Choice { value: "min", label: "MIN (1080P)" },
    Choice { value: "med", label: "MED (1440P)" },
    Choice { value: "max", label: "MAX (4K)" },
];

const FSR_4K_CHOICES: &[Choice] = &[
    Choice { value: "", label: "OFF" },
    Choice { value: "quality", label: "QUALITY" },
    Choice { value: "balanced", label: "BALANCED" },
    Choice { value: "performance", label: "PERFORMANCE" },
];

const FSR_FG_CHOICES: &[Choice] = &[
    Choice { value: "", label: "OFF" },
    Choice { value: "1", label: "ON (2X)" },
];

const FPS_CAP_CHOICES: &[Choice] = &[
    Choice { value: "16.667", label: "60 FPS" },
    Choice { value: "8.333", label: "120 FPS" },
    Choice { value: "33.333", label: "30 FPS" },
    Choice { value: "0", label: "UNLIMITED" },
];

const ON_OFF_CHOICES: &[Choice] = &[
    Choice { value: "", label: "OFF" },
    Choice { value: "1", label: "ON" },
];

const AMBIENT_CHOICES: &[Choice] = &[
    Choice { value: "0.8", label: "0.8 (DEFAULT)" },
    Choice { value: "0.5", label: "0.5 (DARKER)" },
    Choice { value: "1.0", label: "1.0 (BRIGHT)" },
    Choice { value: "0", label: "OFF" },
];

const RUMBLE_CHOICES: &[Choice] = &[
    Choice { value: "1.4", label: "1.4 (DEFAULT)" },
    Choice { value: "1.0", label: "1.0 (NORMAL)" },
    Choice { value: "0", label: "OFF" },
];

const PANEL_CHOICES: &[Choice] = &[
    Choice { value: "", label: "OFF" },
    Choice { value: "fps", label: "COMPACT FPS" },
    Choice { value: "1", label: "FULL HUD" },
];

const AUTO_WARM_CHOICES: &[Choice] = &[
    Choice { value: "", label: "ON (DEFAULT)" },
    Choice { value: "1", label: "OFF" },
];

const SETTINGS: &[SettingSpec] = &[
    SettingSpec {
        env: "VICTORY_PRESET",
        label: "PRESET",
        default_index: 0,
        choices: PRESET_CHOICES,
        help: "SERIES X VISUALS AT 1080P (MIN), 1440P (MED), OR 4K (MAX). RESTART TO APPLY.",
    },
    SettingSpec {
        env: "VICTORY_FSR_4K",
        label: "FSR 4K UPSCALER",
        default_index: 0,
        choices: FSR_4K_CHOICES,
        help: "PC FSR 4K UPSCALER (NEEDS AMD_FIDELITYFX_UPSCALER_DX12.DLL). RESTART TO APPLY.",
    },
    SettingSpec {
        env: "VICTORY_FSR_FRAMEGEN",
        label: "FSR 3 FRAME GEN",
        default_index: 0,
        choices: FSR_FG_CHOICES,
        help: "AMD FSR 3 2X FRAME GEN (NEEDS SIGNED FIDELITYFX SDK 2.X DLLS). LIVE IF STARTED ON.",
    },
    SettingSpec {
        env: "VICTORY_FRAME_INTERVAL_MS",
        label: "FRAME RATE CAP",
        default_index: 0,
        choices: FPS_CAP_CHOICES,
        help: "TARGET FPS CAP WITH 1.00X GAME SPEED. RESTART TO APPLY.",
    },
    SettingSpec {
        env: "VICTORY_BVH_BUILDER",
        label: "RAY TRACING",
        default_index: 0,
        choices: ON_OFF_CHOICES,
        help: "HARDWARE RAY-TRACED REFLECTIONS/GI (HEAVY ON GPU). RESTART TO APPLY.",
    },
    SettingSpec {
        env: "VICTORY_AMBIENT",
        label: "AMBIENT LIGHT",
        default_index: 0,
        choices: AMBIENT_CHOICES,
        help: "STAND-IN AMBIENT LIGHTING STRENGTH FOR SHADED AREAS. RESTART TO APPLY.",
    },
    SettingSpec {
        env: "VICTORY_KBM_GTA",
        label: "GTA KB+M",
        default_index: 0,
        choices: ON_OFF_CHOICES,
        help: "GTA V PC-STYLE KEYBOARD AND MOUSE LOOK (F2/TILDE TOGGLES LOCK). RESTART TO APPLY.",
    },
    SettingSpec {
        env: "VICTORY_TRIGGER_RUMBLE",
        label: "TRIGGER RUMBLE",
        default_index: 0,
        choices: RUMBLE_CHOICES,
        help: "BLENDS XBOX TRIGGER RUMBLE INTO BODY MOTORS FOR PS4/XBOX PADS. RESTART TO APPLY.",
    },
    SettingSpec {
        env: "VICTORY_PANEL",
        label: "FPS OVERLAY",
        default_index: 0,
        choices: PANEL_CHOICES,
        help: "ON-SCREEN PERFORMANCE OVERLAY (ALSO F8 FOR FPS / F3 FOR FULL HUD). APPLIED LIVE.",
    },
    SettingSpec {
        env: "VICTORY_SAFE",
        label: "SAFE MODE",
        default_index: 0,
        choices: ON_OFF_CHOICES,
        help: "DISABLES EXPERIMENTAL RENDERER PORTS IF YOU HIT STABILITY ISSUES. RESTART TO APPLY.",
    },
    SettingSpec {
        env: "VICTORY_NO_WARM",
        label: "AUTO WARM PSOS",
        default_index: 0,
        choices: AUTO_WARM_CHOICES,
        help: "AUTO-RUNS VICTORY WARM --USED ON LAUNCH TO REDUCE STUTTER. RESTART TO APPLY.",
    },
];

const IDX_FSR_4K: usize = 1;
const IDX_FSR_FG: usize = 2;
const IDX_PANEL: usize = 8;

const ACTION_RESTART: usize = SETTINGS.len();
const ACTION_RESET: usize = SETTINGS.len() + 1;
const ACTION_CLOSE: usize = SETTINGS.len() + 2;
const TOTAL_ROWS: usize = SETTINGS.len() + 3;

struct Buffers {
    scale: u32,
    format: DXGI_FORMAT,
    pitch: u32,
    card: ID3D12Resource,
    uploads: [(ID3D12Resource, *mut u8); UPLOADS],
    turn: usize,
    fresh: bool,
    uploaded: bool,
}

// SAFETY: only touched under Presenter's mutex on the present path.
unsafe impl Send for Buffers {}

#[derive(Default)]
struct Keys {
    f1: bool,
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    enter: bool,
    esc: bool,
}

struct Pressed {
    f1: bool,
    up: bool,
    down: bool,
    left: bool,
    right: bool,
    enter: bool,
    esc: bool,
}

impl Keys {
    fn poll(&mut self) -> Pressed {
        if !panel::window_focused() {
            *self = Keys::default();
            return Pressed {
                f1: false,
                up: false,
                down: false,
                left: false,
                right: false,
                enter: false,
                esc: false,
            };
        }
        let edge = |vk: u16, prev: &mut bool| -> bool {
            // SAFETY: plain async key query.
            let down = unsafe { GetAsyncKeyState(i32::from(vk)) } < 0;
            let pressed = down && !*prev;
            *prev = down;
            pressed
        };
        Pressed {
            f1: edge(VK_F1, &mut self.f1),
            up: edge(VK_UP, &mut self.up),
            down: edge(VK_DOWN, &mut self.down),
            left: edge(VK_LEFT, &mut self.left),
            right: edge(VK_RIGHT, &mut self.right),
            enter: edge(VK_RETURN, &mut self.enter),
            esc: edge(VK_ESCAPE, &mut self.esc),
        }
    }
}

pub(super) struct Menu {
    open: bool,
    selected: usize,
    indices: [usize; SETTINGS.len()],
    keys: Keys,
    dirty: bool,
    needs_restart: bool,
    status: String,
    buffers: Option<Buffers>,
}

impl Menu {
    pub(super) fn new() -> Self {
        let mut indices = [0usize; SETTINGS.len()];
        for (slot, spec) in indices.iter_mut().zip(SETTINGS) {
            *slot = match_env_choice(spec);
        }
        Menu {
            open: false,
            selected: 0,
            indices,
            keys: Keys::default(),
            dirty: true,
            needs_restart: false,
            status: String::from("READY - CHANGES AUTO-SAVE TO SETTINGS.TXT"),
            buffers: None,
        }
    }

    /// Polls `F1` / menu navigation keys and composites the settings menu onto
    /// `back` (which must be in `COPY_DEST` state) when open.
    pub(super) fn draw(
        &mut self,
        host: &Host,
        list: &HostList,
        back: &ID3D12Resource,
        (width, height): (u32, u32),
        format: DXGI_FORMAT,
    ) {
        let pressed = self.keys.poll();

        if pressed.f1 {
            self.set_open(!self.open);
            if self.open {
                self.sync_live_states();
                self.dirty = true;
            }
        }
        if !self.open {
            return;
        }
        if pressed.esc {
            self.set_open(false);
            return;
        }
        if pressed.up {
            self.selected = if self.selected == 0 {
                TOTAL_ROWS - 1
            } else {
                self.selected - 1
            };
            self.dirty = true;
        }
        if pressed.down {
            self.selected = (self.selected + 1) % TOTAL_ROWS;
            self.dirty = true;
        }

        if self.selected < SETTINGS.len() {
            let delta = if pressed.left {
                -1isize
            } else if pressed.right || pressed.enter {
                1isize
            } else {
                0isize
            };
            if delta != 0 {
                self.step_setting(self.selected, delta);
                self.dirty = true;
            }
        } else if pressed.enter {
            match self.selected {
                ACTION_RESTART => {
                    let _ = self.save_settings();
                    self.set_open(false);
                    crate::trigger_relaunch();
                    return;
                }
                ACTION_RESET => {
                    self.reset_defaults();
                    self.dirty = true;
                }
                ACTION_CLOSE => {
                    self.set_open(false);
                    return;
                }
                _ => {}
            }
        }

        let Some(bytes) = panel::bpp(format) else {
            return;
        };
        let scale = panel::scale(height);
        let (w, h) = (MENU_W * scale, MENU_H * scale);
        if w > width || h > height {
            return;
        }

        let recreate = self
            .buffers
            .as_ref()
            .is_none_or(|b| b.scale != scale || b.format != format);
        if recreate {
            self.buffers = allocate_buffers(host, w, h, bytes, scale, format);
            self.dirty = true;
        }
        let canvas = self.dirty.then(|| self.paint());
        let Some(buffers) = self.buffers.as_mut() else {
            return;
        };

        if let Some(canvas) = canvas {
            let packed = canvas.pack(scale, format, buffers.pitch as usize);
            buffers.turn = (buffers.turn + 1) % UPLOADS;
            let dst = buffers.uploads[buffers.turn].1;
            // SAFETY: upload buffer was allocated for `pitch * h` bytes.
            unsafe { std::ptr::copy_nonoverlapping(packed.as_ptr(), dst, packed.len()) };
            buffers.fresh = true;
            self.dirty = false;
        }

        let dst_x = (width - w) / 2;
        let dst_y = (height - h) / 2;
        let cmd = &list.list;
        // SAFETY: `list` is open, `back` is in `COPY_DEST`, and `(dst_x, dst_y, w, h)` fits.
        unsafe {
            if std::mem::take(&mut buffers.fresh) {
                if buffers.uploaded {
                    cmd.ResourceBarrier(&[transition(
                        &buffers.card,
                        D3D12_RESOURCE_STATE_COPY_SOURCE,
                        D3D12_RESOURCE_STATE_COPY_DEST,
                    )]);
                }
                let copy_bytes = u64::from(buffers.pitch) * u64::from(h);
                cmd.CopyBufferRegion(
                    &buffers.card,
                    0,
                    &buffers.uploads[buffers.turn].0,
                    0,
                    copy_bytes,
                );
                cmd.ResourceBarrier(&[transition(
                    &buffers.card,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                )]);
                buffers.uploaded = true;
            }
            let from = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&buffers.card),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: format,
                            Width: w,
                            Height: h,
                            Depth: 1,
                            RowPitch: buffers.pitch,
                        },
                    },
                },
            };
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(back),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            let part = D3D12_BOX {
                left: 0,
                top: 0,
                front: 0,
                right: w,
                bottom: h,
                back: 1,
            };
            cmd.CopyTextureRegion(&to, dst_x, dst_y, 0, &from, Some(&part));
        }
    }

    fn set_open(&mut self, open: bool) {
        self.open = open;
        crate::SETTINGS_MENU_OPEN.store(open, Ordering::Relaxed);
    }

    fn sync_live_states(&mut self) {
        let mode = panel::mode_u8() as usize;
        if mode < PANEL_CHOICES.len() {
            self.indices[IDX_PANEL] = mode;
        }
        if crate::fsr_fg::live_swap_chain() {
            self.indices[IDX_FSR_FG] = usize::from(crate::fsr_fg::enabled());
        }
    }

    fn step_setting(&mut self, row: usize, delta: isize) {
        let spec = &SETTINGS[row];
        let len = spec.choices.len() as isize;
        let next = (self.indices[row] as isize + delta).rem_euclid(len) as usize;
        self.indices[row] = next;

        // Live-applied settings.
        let mut applied_live = false;
        if row == IDX_PANEL {
            panel::set_mode_u8(next as u8);
            applied_live = true;
        } else if row == IDX_FSR_FG && crate::fsr_fg::live_swap_chain() {
            crate::fsr_fg::set_enabled(next == 1);
            applied_live = true;
        }

        let saved = self.save_settings();
        if !applied_live {
            self.needs_restart = true;
        }
        self.status = match (saved, applied_live) {
            (Ok(()), true) => String::from("APPLIED LIVE AND SAVED TO SETTINGS.TXT"),
            (Ok(()), false) => String::from("SAVED TO SETTINGS.TXT - RESTART TO APPLY"),
            (Err(e), _) => format!("SAVE FAILED: {e}"),
        };
    }

    fn reset_defaults(&mut self) {
        for (slot, spec) in self.indices.iter_mut().zip(SETTINGS) {
            *slot = spec.default_index;
        }
        panel::set_mode_u8(SETTINGS[IDX_PANEL].default_index as u8);
        if crate::fsr_fg::live_swap_chain() {
            crate::fsr_fg::set_enabled(false);
        }
        self.needs_restart = true;
        self.status = match self.save_settings() {
            Ok(()) => String::from("RESET TO DEFAULTS - SAVE AND RESTART TO APPLY"),
            Err(e) => format!("RESET SAVE FAILED: {e}"),
        };
    }

    fn save_settings(&self) -> Result<(), String> {
        let path = settings_file_path().ok_or_else(|| String::from("NO SETTINGS PATH"))?;
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let body = format_settings_file(&self.indices);
        let tmp = path.with_extension("txt.tmp");
        if std::fs::write(&tmp, &body).is_ok() && std::fs::rename(&tmp, &path).is_ok() {
            tracing::info!(path = %path.display(), "saved F1 settings");
            return Ok(());
        }
        let _ = std::fs::remove_file(&tmp);
        std::fs::write(&path, &body).map_err(|e| e.to_string())?;
        tracing::info!(path = %path.display(), "saved F1 settings");
        Ok(())
    }

    fn paint(&self) -> Canvas {
        let mut c = Canvas::new(MENU_W, MENU_H, BG);
        c.border(0, 0, MENU_W, MENU_H, BORDER);
        c.rect(1, 1, MENU_W - 2, 32, HEADER_BG);
        c.rect(1, 33, MENU_W - 2, 1, DIVIDER);

        c.text(14, 10, 2, ACCENT, "VICTORY SETTINGS (F1)");
        let badge = if crate::fsr_fg::active() {
            ("FSR 3 FG: 2X LIVE", GREEN)
        } else if crate::fsr_fg::live_swap_chain() {
            ("FSR 3 FG: STANDBY", YELLOW)
        } else {
            ("AMD EDITION", MUTED)
        };
        let badge_w = badge.0.len() as u32 * 12;
        c.text(MENU_W - 14 - badge_w, 10, 2, badge.1, badge.0);

        // Setting rows.
        let row_h = 24u32;
        let list_y = 40u32;
        for (i, spec) in SETTINGS.iter().enumerate() {
            let y = list_y + i as u32 * row_h;
            let sel = i == self.selected;
            if sel {
                c.rect(8, y, MENU_W - 16, row_h - 2, ROW_SEL_BG);
                c.rect(8, y, 3, row_h - 2, CYAN);
            }
            let label_col = if sel { WHITE } else { MUTED };
            c.text(18, y + 4, 2, label_col, spec.label);

            let choice = spec.choices[self.indices[i]];
            let val_text = if sel {
                format!("< {} >", choice.label)
            } else {
                choice.label.to_owned()
            };
            let val_col = if sel {
                CYAN
            } else if self.indices[i] != spec.default_index {
                GREEN
            } else {
                WHITE
            };
            let val_w = val_text.len() as u32 * 12;
            c.text(MENU_W - 18 - val_w, y + 4, 2, val_col, &val_text);
        }

        // Action rows.
        let sep_y = list_y + SETTINGS.len() as u32 * row_h + 4;
        c.rect(10, sep_y, MENU_W - 20, 1, DIVIDER);
        let actions: [(&str, [u8; 3]); 3] = [
            (
                if self.needs_restart {
                    "[ SAVE AND RESTART * ]"
                } else {
                    "[ SAVE AND RESTART ]"
                },
                GREEN,
            ),
            ("[ RESET TO DEFAULTS ]", YELLOW),
            ("[ CLOSE (ESC) ]", MUTED),
        ];
        for (offset, (text, color)) in actions.iter().enumerate() {
            let row = SETTINGS.len() + offset;
            let y = sep_y + 6 + offset as u32 * 22;
            let sel = row == self.selected;
            if sel {
                c.rect(8, y, MENU_W - 16, 20, ROW_SEL_BG);
                c.rect(8, y, 3, 20, *color);
            }
            let w = text.len() as u32 * 12;
            let x = (MENU_W - w) / 2;
            c.text(x, y + 3, 2, if sel { *color } else { WHITE }, text);
        }

        // Contextual help + status footer (px = 1, 6px step, ~88 chars fit).
        let foot_y = sep_y + 76;
        c.rect(10, foot_y, MENU_W - 20, 1, DIVIDER);
        let (help_line, help_col) = self.footer_help();
        c.text(14, foot_y + 7, 1, help_col, &help_line);
        c.text(
            14,
            foot_y + 20,
            1,
            MUTED,
            "UP/DOWN: MOVE | LEFT/RIGHT: CHANGE | ENTER: ACTION | F1/ESC: CLOSE",
        );
        let status_col = if self.status.starts_with("SAVE FAILED") || self.status.starts_with("RESET SAVE") {
            ORANGE
        } else if self.needs_restart {
            YELLOW
        } else {
            GREEN
        };
        c.text(14, foot_y + 33, 1, status_col, &self.status);
        c
    }

    fn footer_help(&self) -> (String, [u8; 3]) {
        if self.selected == IDX_FSR_FG && self.indices[IDX_FSR_FG] == 1 {
            if let Some(reason) = crate::fsr_fg::status_reason() {
                return (truncate_ascii(&reason.to_ascii_uppercase(), 88), ORANGE);
            }
            if !crate::fsr_fg::fg_dlls_present() {
                return (
                    String::from("PUT AMD FIDELITYFX SDK 2.X SIGNED DLLS IN DATA/FIDELITYFX/ THEN RESTART."),
                    ORANGE,
                );
            }
        }
        if self.selected == IDX_FSR_4K
            && self.indices[IDX_FSR_4K] != 0
            && !crate::fsr_fg::upscaler_dll_present()
        {
            return (
                String::from("PUT AMD_FIDELITYFX_UPSCALER_DX12.DLL IN DATA/FIDELITYFX/ THEN RESTART."),
                ORANGE,
            );
        }
        if self.selected < SETTINGS.len() {
            return (SETTINGS[self.selected].help.to_owned(), WHITE);
        }
        match self.selected {
            ACTION_RESTART => (
                String::from("SAVES SETTINGS.TXT, FLUSHES PIPELINE CACHE, AND RELAUNCHES THE GAME."),
                GREEN,
            ),
            ACTION_RESET => (
                String::from("RESTORES ALL OPTIONS ABOVE TO VICTORY-DAXTER-AMD DEFAULTS."),
                YELLOW,
            ),
            _ => (String::from("CLOSES THIS MENU AND RETURNS INPUT TO THE GAME."), MUTED),
        }
    }
}

fn truncate_ascii(s: &str, max: usize) -> String {
    if s.len() <= max {
        s.to_owned()
    } else {
        s.chars().take(max).collect()
    }
}

fn settings_file_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("VICTORY_SETTINGS_FILE").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    if let Some(d) = std::env::var_os("VICTORY_DATA_DIR").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(d).join("settings.txt"));
    }
    std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(|d| PathBuf::from(d).join("victory").join("data").join("settings.txt"))
}

fn match_env_choice(spec: &SettingSpec) -> usize {
    let raw = std::env::var(spec.env).unwrap_or_default();
    let trimmed = raw.trim();
    if let Some(idx) = spec
        .choices
        .iter()
        .position(|c| c.value.eq_ignore_ascii_case(trimmed))
    {
        return idx;
    }
    // Numeric equivalence (e.g., "0.0" == "0", "16.6667" == "16.667").
    if let Ok(val) = trimmed.parse::<f64>()
        && let Some(idx) = spec.choices.iter().position(|c| {
            c.value
                .parse::<f64>()
                .is_ok_and(|cv| (cv - val).abs() < 0.05)
        })
    {
        return idx;
    }
    spec.default_index
}

fn format_settings_file(indices: &[usize; SETTINGS.len()]) -> String {
    let mut out = String::from(
        "# VIctory-daxter-AMD settings (managed by the in-game F1 menu).\n\
         # Persists across XSEmu and standalone launches.\n",
    );
    for (spec, &idx) in SETTINGS.iter().zip(indices) {
        if idx != spec.default_index {
            out.push_str(spec.env);
            out.push('=');
            out.push_str(spec.choices[idx].value);
            out.push('\n');
        }
    }
    out
}

fn allocate_buffers(
    host: &Host,
    w: u32,
    h: u32,
    bytes: usize,
    scale: u32,
    format: DXGI_FORMAT,
) -> Option<Buffers> {
    let pitch = (w * bytes as u32).next_multiple_of(256);
    let total = u64::from(pitch) * u64::from(h);
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut card: Option<ID3D12Resource> = None;
    // SAFETY: creating a plain default-heap buffer for the menu pixels.
    unsafe {
        host.device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut card,
            )
            .ok()?;
    }
    let card = card?;
    let mut uploads = Vec::with_capacity(UPLOADS);
    for _ in 0..UPLOADS {
        uploads.push(host.upload_buffer(total)?);
    }
    let uploads: [(ID3D12Resource, *mut u8); UPLOADS] = uploads.try_into().ok()?;
    Some(Buffers {
        scale,
        format,
        pitch,
        card,
        uploads,
        turn: 0,
        fresh: false,
        uploaded: false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menu_paints_and_packs_cleanly_at_1x_and_2x() {
        let menu = Menu::new();
        let canvas = menu.paint();
        assert_eq!((canvas.w, canvas.h), (MENU_W as usize, MENU_H as usize));
        for scale in [1u32, 2] {
            let w = MENU_W * scale;
            let h = MENU_H * scale;
            let pitch = (w * 4).next_multiple_of(256) as usize;
            let packed = canvas.pack(scale, DXGI_FORMAT_R8G8B8A8_UNORM, pitch);
            assert_eq!(packed.len(), pitch * h as usize);
        }
    }

    #[test]
    fn format_settings_emits_only_non_default_overrides() {
        let mut indices = [0usize; SETTINGS.len()];
        for (slot, spec) in indices.iter_mut().zip(SETTINGS) {
            *slot = spec.default_index;
        }
        let default_txt = format_settings_file(&indices);
        assert!(!default_txt.contains("VICTORY_"));

        indices[0] = 2; // med
        indices[IDX_FSR_FG] = 1; // ON (2X)
        indices[3] = 3; // UNLIMITED ("0")
        let changed = format_settings_file(&indices);
        assert!(changed.contains("VICTORY_PRESET=med\n"), "{changed}");
        assert!(changed.contains("VICTORY_FSR_FRAMEGEN=1\n"), "{changed}");
        assert!(changed.contains("VICTORY_FRAME_INTERVAL_MS=0\n"), "{changed}");
    }
}
