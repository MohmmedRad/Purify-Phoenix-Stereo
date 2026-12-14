use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use std::collections::HashMap;

use purify_shared::{
    opus::{MAX_BITRATE_KBPS, MIN_BITRATE_KBPS},
    updater::{UpdateImportance, UpdateInfo},
    StereoConfig, DEFAULT_VOICE_WIDTH, MAX_GAIN_DB, MIN_GAIN_DB, SAMPLE_RATES_KHZ,
};

use crate::win32::*;

#[derive(Clone, Copy, Default)]
pub struct TelemetrySnapshot {
    pub active: bool,
    pub clipping: bool,
    pub true_stereo: bool,
    pub capture_ch: u32,
    pub frame_bytes: u32,
    pub toc: u8,
    pub peak_l: f32,
    pub peak_r: f32,
    pub apm_restored: u64,
    pub hooks_active: u32,
    pub hooks_total: u32,
    pub waiting_media: bool,
    pub hook_conflict: bool,
    pub encoder_epoch: u64,
}

static UI_RUNNING: AtomicBool = AtomicBool::new(false);
static UI_HWND: AtomicUsize = AtomicUsize::new(0);
static UI_HMODULE: AtomicUsize = AtomicUsize::new(0);

pub fn start_ui_thread(hmod: HMODULE) {
    if UI_RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    UI_HMODULE.store(hmod as usize, Ordering::Release);
    unsafe {
        let h = CreateThread(
            core::ptr::null_mut(),
            0,
            ui_thread_proc,
            core::ptr::null_mut(),
            0,
            core::ptr::null_mut(),
        );
        if !h.is_null() {
            CloseHandle(h);
        } else {
            UI_RUNNING.store(false, Ordering::Release);
        }
    }
}

pub fn stop_ui_thread() {
    let hwnd = UI_HWND.swap(0, Ordering::AcqRel) as HWND;
    if !hwnd.is_null() {
        unsafe {
            PostMessageW(hwnd, WM_CLOSE, 0, 0);
        }
    }
    UI_RUNNING.store(false, Ordering::Release);
}

const CLASS_NAME: &str = "PurifyOverlayWnd";
const TIMER_SYNC: usize = 1;
const TIMER_TELEMETRY: usize = 2;
const HOTKEY_TOGGLE_ID: i32 = 0x5354;

const BRAND: &str = match option_env!("STEREO_BRAND") {
    Some(name) => name,
    None => "Purify",
};

fn title() -> String {
    format!("{BRAND} stereo")
}

const PANEL_W: i32 = 260;
const PANEL_H: i32 = 607;
const HEADER_H: i32 = 41;
const UPDATE_H: i32 = 252;

const PAD_L: i32 = 15;
const PAD_R: i32 = 245;
const TITLE_X: i32 = 39;

const DIV_METERS: i32 = 89;
const DIV_TABS: i32 = 144;
const DIV_BODY: i32 = 174;
const TOGGLE_Y0: i32 = 179;
const DIV_SLIDERS: i32 = 363;
const DIV_APM: i32 = 523;
const DIV_FOOTER: i32 = 574;
const ROW_H: i32 = 30;
const SLIDER_H: i32 = 40;

const APM_TOGGLE: usize = 6;
const VOICE_TOGGLE: usize = 7;
const TOGGLE_LABELS: [&str; 6] = [
    "CBR mode",
    "Force CELT only",
    "Music signal",
    "Fullband 20 kHz",
    "Disable DTX",
    "Max precision",
];

const COL_BG: COLORREF = rgb(0x1F, 0x20, 0x23);
const COL_LINE: COLORREF = rgb(0x2C, 0x2D, 0x30);
const COL_TITLE: COLORREF = rgb(0xF7, 0xF8, 0xF8);
const COL_TEXT: COLORREF = rgb(0xC2, 0xC3, 0xC4);
const COL_VALUE: COLORREF = rgb(0x94, 0x95, 0x96);
const COL_DIM: COLORREF = rgb(0x6F, 0x70, 0x72);
const COL_LABEL: COLORREF = rgb(0x5E, 0x5F, 0x61);
const COL_ACCENT: COLORREF = rgb(0x5E, 0x6A, 0xD2);
const COL_ACCENT_HOVER: COLORREF = rgb(0x6E, 0x7A, 0xE0);
const COL_RED: COLORREF = rgb(0xE5, 0x48, 0x4D);
const COL_AMBER: COLORREF = rgb(0xD9, 0x9A, 0x3D);
const COL_FILL_IDLE: COLORREF = rgb(0x56, 0x57, 0x59);
const COL_METER_IDLE: COLORREF = rgb(0x6C, 0x6C, 0x6F);
const COL_SWITCH_OFF: COLORREF = rgb(0x36, 0x37, 0x39);
const COL_KNOB_OFF: COLORREF = rgb(0x73, 0x73, 0x75);
const COL_WHITE: COLORREF = rgb(0xFF, 0xFF, 0xFF);

fn gain_color(db: i16) -> COLORREF {
    if db <= 0 {
        COL_FILL_IDLE
    } else {
        mix(COL_ACCENT, COL_RED, (db as f32 - 10.0) / 20.0)
    }
}

fn meter_color(level: f32) -> COLORREF {
    if level < 0.6 {
        mix(COL_METER_IDLE, COL_ACCENT, (level - 0.2) / 0.25)
    } else {
        mix(COL_ACCENT, COL_RED, (level - 0.6) / 0.32)
    }
}

fn mix(a: COLORREF, b: COLORREF, t: f32) -> COLORREF {
    let t = t.clamp(0.0, 1.0);
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 0xFF) as f32, ((b >> s) & 0xFF) as f32);
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(0) | ch(8) | ch(16)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Slider {
    Bitrate,
    SampleRate,
    Complexity,
    Gain,
    Width,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Audio,
    Voice,
}

const SLIDERS: [Slider; 5] = [
    Slider::Bitrate,
    Slider::SampleRate,
    Slider::Complexity,
    Slider::Gain,
    Slider::Width,
];

impl Slider {
    fn label(self) -> &'static str {
        match self {
            Slider::Bitrate => "Bitrate",
            Slider::SampleRate => "Sample rate",
            Slider::Complexity => "Complexity",
            Slider::Gain => "Volume boost",
            Slider::Width => "Width",
        }
    }

    fn value_text(self, cfg: &StereoConfig) -> String {
        match self {
            Slider::Bitrate => format!("{} kbps", cfg.bitrate_kbps),
            Slider::SampleRate => format!("{} kHz", cfg.sample_rate_khz),
            Slider::Complexity => cfg.complexity.to_string(),
            Slider::Gain if cfg.gain_db > 0 => format!("+{} dB", cfg.gain_db),
            Slider::Gain => format!("{} dB", cfg.gain_db),
            Slider::Width => format!("{}%", cfg.voice_width),
        }
    }

    fn position(self, cfg: &StereoConfig) -> f32 {
        let p = match self {
            Slider::Bitrate => {
                (cfg.bitrate_kbps as f32 - MIN_BITRATE_KBPS as f32)
                    / (MAX_BITRATE_KBPS - MIN_BITRATE_KBPS) as f32
            }
            Slider::SampleRate => {
                rate_index(cfg.sample_rate_khz) as f32 / (SAMPLE_RATES_KHZ.len() - 1) as f32
            }
            Slider::Complexity => cfg.complexity as f32 / 10.0,
            Slider::Gain if cfg.gain_db >= 0 => 0.5 + 0.5 * cfg.gain_db as f32 / MAX_GAIN_DB as f32,
            Slider::Gain => 0.5 - 0.5 * cfg.gain_db as f32 / MIN_GAIN_DB as f32,
            Slider::Width => cfg.voice_width as f32 / 100.0,
        };
        p.clamp(0.0, 1.0)
    }

    fn set_position(self, cfg: &mut StereoConfig, p: f32) {
        let p = p.clamp(0.0, 1.0);
        match self {
            Slider::Bitrate => {
                let span = (MAX_BITRATE_KBPS - MIN_BITRATE_KBPS) as f32;
                cfg.bitrate_kbps = MIN_BITRATE_KBPS + (p * span).round() as u16;
            }
            Slider::SampleRate => {
                set_rate_index(cfg, (p * (SAMPLE_RATES_KHZ.len() - 1) as f32).round() as usize);
            }
            Slider::Complexity => cfg.complexity = (p * 10.0).round() as u8,
            Slider::Width => cfg.voice_width = (p * 100.0).round() as u8,
            Slider::Gain => {
                let t = (p - 0.5) * 2.0;
                let limit = if t >= 0.0 { MAX_GAIN_DB } else { -MIN_GAIN_DB };
                cfg.gain_db = (t * limit as f32).round() as i16;
            }
        }
    }

    fn step(self, cfg: &mut StereoConfig, up: bool, coarse: bool) {
        let dir: i32 = if up { 1 } else { -1 };
        match self {
            Slider::Bitrate => {
                let next = cfg.bitrate_kbps as i32 + dir * if coarse { 32 } else { 8 };
                cfg.bitrate_kbps =
                    next.clamp(MIN_BITRATE_KBPS as i32, MAX_BITRATE_KBPS as i32) as u16;
            }
            Slider::SampleRate => {
                let next = rate_index(cfg.sample_rate_khz) as i32 + dir;
                set_rate_index(cfg, next.clamp(0, SAMPLE_RATES_KHZ.len() as i32 - 1) as usize);
            }
            Slider::Complexity => {
                cfg.complexity = (cfg.complexity as i32 + dir).clamp(0, 10) as u8;
            }
            Slider::Width => {
                let next = cfg.voice_width as i32 + dir * if coarse { 10 } else { 5 };
                cfg.voice_width = next.clamp(0, 100) as u8;
            }
            Slider::Gain => {
                let next = cfg.gain_db + (dir * if coarse { 3 } else { 1 }) as i16;
                cfg.gain_db = next.clamp(MIN_GAIN_DB, MAX_GAIN_DB);
            }
        }
    }

    fn reset(self, cfg: &mut StereoConfig) {
        match self {
            Slider::Bitrate => cfg.bitrate_kbps = MAX_BITRATE_KBPS,
            Slider::SampleRate => set_rate_index(cfg, SAMPLE_RATES_KHZ.len() - 1),
            Slider::Complexity => cfg.complexity = 10,
            Slider::Gain => cfg.gain_db = 0,
            Slider::Width => cfg.voice_width = DEFAULT_VOICE_WIDTH,
        }
    }

    fn fill_color(self, cfg: &StereoConfig) -> COLORREF {
        match self {
            Slider::Gain => gain_color(cfg.gain_db),
            _ if !self.usable(cfg) => COL_SWITCH_OFF,
            _ => COL_ACCENT,
        }
    }

    fn usable(self, cfg: &StereoConfig) -> bool {
        match self {
            Slider::Width => cfg.stereo_voice,
            _ => true,
        }
    }

    fn tab(self) -> Tab {
        match self {
            Slider::Width => Tab::Voice,
            _ => Tab::Audio,
        }
    }
}

fn slider_top(index: usize) -> i32 {
    match SLIDERS[index] {
        Slider::Width => DIV_BODY + ROW_H,
        _ => DIV_SLIDERS + index as i32 * SLIDER_H,
    }
}

fn rate_index(khz: u16) -> usize {
    SAMPLE_RATES_KHZ
        .iter()
        .position(|&r| r == khz)
        .unwrap_or(SAMPLE_RATES_KHZ.len() - 1)
}

fn set_rate_index(cfg: &mut StereoConfig, idx: usize) {
    let khz = SAMPLE_RATES_KHZ[idx];
    if cfg.sample_rate_khz != khz {
        cfg.sample_rate_khz = khz;
        cfg.fullband = khz == 48;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HitZone {
    None,
    PillBody,
    HeaderDrag,
    ChannelsCell,
    Tab(Tab),
    Slider(Slider),
    Toggle(usize),
    UpdateOpenBtn,
    UpdateDismissBtn,
    UpdateHeaderLink,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Font {
    Title,
    Body,
    Small,
    Tiny,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Align {
    Left,
    Center,
    Right,
}

const TEXT_SS: i32 = 8;
const TEXT_GAMMA: f32 = 0.72;

struct TextMask {
    w: i32,
    h: i32,
    baseline: i32,
    cov: Vec<u8>,
}

struct Fonts {
    title: HFONT,
    body: HFONT,
    small: HFONT,
    tiny: HFONT,
}

impl Fonts {
    unsafe fn create(dpi: i32) -> Self {
        let wface = wide_z("Segoe UI");
        let mk = |px: i32, weight: i32| -> HFONT {
            unsafe {
                CreateFontW(
                    -(px * dpi * TEXT_SS / 96),
                    0,
                    0,
                    0,
                    weight,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    DEFAULT_PITCH,
                    wface.as_ptr(),
                )
            }
        };
        Self {
            title: mk(13, FW_SEMIBOLD),
            body: mk(12, FW_NORMAL),
            small: mk(11, FW_NORMAL),
            tiny: mk(10, FW_NORMAL),
        }
    }

    fn get(&self, font: Font) -> HFONT {
        match font {
            Font::Title => self.title,
            Font::Body => self.body,
            Font::Small => self.small,
            Font::Tiny => self.tiny,
        }
    }

    fn rasterize(&self, text: &str, font: Font) -> TextMask {
        let empty = TextMask { w: 0, h: 0, baseline: 0, cov: Vec::new() };
        let wtext: Vec<u16> = text.encode_utf16().collect();
        let len = wtext.len() as i32;
        let mut big = Canvas::empty();
        unsafe {
            if len == 0 || !big.ensure(1, 1) {
                return empty;
            }
            let old = SelectObject(big.dc, self.get(font));
            let mut size = SIZE::default();
            GetTextExtentPoint32W(big.dc, wtext.as_ptr(), len, &mut size);
            let mut tm: TEXTMETRICW = core::mem::zeroed();
            GetTextMetricsW(big.dc, &mut tm);
            SelectObject(big.dc, old);

            let baseline = (tm.tmAscent + TEXT_SS - 1) / TEXT_SS;
            let w = (size.cx + TEXT_SS - 1) / TEXT_SS + 2;
            let h = baseline + (tm.tmDescent + TEXT_SS - 1) / TEXT_SS;
            if !big.ensure(w * TEXT_SS, h * TEXT_SS) {
                big.destroy();
                return empty;
            }
            let old = SelectObject(big.dc, self.get(font));
            SetTextColor(big.dc, COL_WHITE);
            TextOutW(
                big.dc,
                TEXT_SS,
                baseline * TEXT_SS - tm.tmAscent,
                wtext.as_ptr(),
                len,
            );
            SelectObject(big.dc, old);

            let mut sums = vec![0u32; (w * h) as usize];
            let stride = w * TEXT_SS;
            for (i, p) in big.pixels().iter().enumerate() {
                let (x, y) = (i as i32 % stride, i as i32 / stride);
                sums[(y / TEXT_SS * w + x / TEXT_SS) as usize] += (p >> 8) & 0xFF;
            }
            big.destroy();
            let n = (TEXT_SS * TEXT_SS) as u32;
            TextMask { w, h, baseline, cov: sums.iter().map(|s| (s / n) as u8).collect() }
        }
    }

    unsafe fn destroy(&mut self) {
        for f in [self.title, self.body, self.small, self.tiny] {
            if !f.is_null() {
                unsafe { DeleteObject(f) };
            }
        }
    }
}

struct Canvas {
    dc: HDC,
    bmp: HBITMAP,
    old_bmp: HGDIOBJ,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Canvas {
    const fn empty() -> Self {
        Self {
            dc: core::ptr::null_mut(),
            bmp: core::ptr::null_mut(),
            old_bmp: core::ptr::null_mut(),
            bits: core::ptr::null_mut(),
            w: 0,
            h: 0,
        }
    }

    unsafe fn ensure(&mut self, w: i32, h: i32) -> bool {
        if !self.bits.is_null() && self.w == w && self.h == h {
            return true;
        }
        unsafe { self.destroy() };
        let bmi = BITMAPINFOHEADER {
            biSize: core::mem::size_of::<BITMAPINFOHEADER>() as DWORD,
            biWidth: w,
            biHeight: -h,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: 0,
            biSizeImage: 0,
            biXPelsPerMeter: 0,
            biYPelsPerMeter: 0,
            biClrUsed: 0,
            biClrImportant: 0,
        };
        let mut bits: *mut c_void = core::ptr::null_mut();
        unsafe {
            let dc = CreateCompatibleDC(core::ptr::null_mut());
            if dc.is_null() {
                return false;
            }
            let bmp = CreateDIBSection(dc, &bmi, 0, &mut bits, core::ptr::null_mut(), 0);
            if bmp.is_null() || bits.is_null() {
                DeleteDC(dc);
                return false;
            }
            self.old_bmp = SelectObject(dc, bmp);
            SetBkMode(dc, TRANSPARENT);
            self.dc = dc;
            self.bmp = bmp;
        }
        self.bits = bits as *mut u32;
        self.w = w;
        self.h = h;
        true
    }

    unsafe fn destroy(&mut self) {
        if !self.dc.is_null() {
            unsafe {
                SelectObject(self.dc, self.old_bmp);
                DeleteObject(self.bmp);
                DeleteDC(self.dc);
            }
        }
        *self = Self::empty();
    }

    fn pixels(&mut self) -> &mut [u32] {
        if self.bits.is_null() {
            return &mut [];
        }
        unsafe {
            GdiFlush();
            core::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize)
        }
    }

    fn clear(&mut self, color: COLORREF) {
        self.pixels().fill(dib_color(color));
    }

    fn round_rect(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: COLORREF) {
        let (cw, ch) = (self.w, self.h);
        let src = dib_color(color);
        let px = self.pixels();
        if px.is_empty() || w <= 0.0 || h <= 0.0 {
            return;
        }
        let (x0, x1) = ((x.floor() as i32).max(0), ((x + w).ceil() as i32).min(cw));
        let (y0, y1) = ((y.floor() as i32).max(0), ((y + h).ceil() as i32).min(ch));
        for py in y0..y1 {
            for pxl in x0..x1 {
                let cov = coverage(pxl, py, x, y, w, h, radius);
                if cov > 0.0 {
                    let p = &mut px[(py * cw + pxl) as usize];
                    *p = if cov >= 1.0 { src } else { blend(*p, src, cov) };
                }
            }
        }
    }

    fn icon(&mut self, x: f32, y: f32, f: f32, color: COLORREF, inside: fn(f32, f32) -> bool) {
        const SS: i32 = 6;
        let (cw, ch) = (self.w, self.h);
        let src = dib_color(color);
        let px = self.pixels();
        for py in (y.floor() as i32).max(0)..((y + 18.0 * f).ceil() as i32).min(ch) {
            for pxl in (x.floor() as i32).max(0)..((x + 18.0 * f).ceil() as i32).min(cw) {
                let hits = (0..SS * SS)
                    .filter(|i| {
                        let sx = pxl as f32 + ((i % SS) as f32 + 0.5) / SS as f32;
                        let sy = py as f32 + ((i / SS) as f32 + 0.5) / SS as f32;
                        inside((sx - x) / f, (sy - y) / f)
                    })
                    .count();
                if hits > 0 {
                    let p = &mut px[(py * cw + pxl) as usize];
                    *p = blend(*p, src, hits as f32 / (SS * SS) as f32);
                }
            }
        }
    }

    fn draw_mask(&mut self, mask: &TextMask, x: i32, y: i32, color: COLORREF) {
        let (cw, ch) = (self.w, self.h);
        let src = dib_color(color);
        let px = self.pixels();
        for my in 0..mask.h {
            for mx in 0..mask.w {
                let cov = mask.cov[(my * mask.w + mx) as usize];
                let (tx, ty) = (x + mx, y + my);
                if cov > 0 && (0..cw).contains(&tx) && (0..ch).contains(&ty) {
                    let a = (cov as f32 / 255.0).powf(TEXT_GAMMA);
                    let p = &mut px[(ty * cw + tx) as usize];
                    *p = blend(*p, src, a);
                }
            }
        }
    }

    fn mask_corners(&mut self, radius: f32) {
        let (w, h) = (self.w, self.h);
        let r = radius.ceil() as i32;
        let px = self.pixels();
        for p in px.iter_mut() {
            *p |= 0xFF00_0000;
        }
        for y in (0..r.min(h)).chain((h - r).max(0)..h) {
            for x in (0..r.min(w)).chain((w - r).max(0)..w) {
                let cov = coverage(x, y, 0.0, 0.0, w as f32, h as f32, radius);
                if cov < 1.0 {
                    let p = &mut px[(y * w + x) as usize];
                    let rgb = blend(0, *p & 0x00FF_FFFF, cov);
                    *p = (((cov * 255.0).round() as u32) << 24) | rgb;
                }
            }
        }
    }
}

fn in_speaker(x: f32, y: f32) -> bool {
    const HALF_STROKE: f32 = 0.9;
    let dy = (y - 9.0).abs();
    let near = |px: f32, py: f32| (x - px).hypot(dy - py) <= HALF_STROKE;

    let seg = |ax: f32, ay: f32, bx: f32, by: f32| {
        let (vx, vy) = (bx - ax, by - ay);
        let t = (((x - ax) * vx + (dy - ay) * vy) / (vx * vx + vy * vy)).clamp(0.0, 1.0);
        near(ax + vx * t, ay + vy * t)
    };
    let half_h = 2.0 + ((x - 4.5) * 3.5 / 4.0).max(0.0);
    if ((2.0..=8.5).contains(&x) && dy <= half_h)
        || seg(2.0, 0.0, 2.0, 2.0)
        || seg(2.0, 2.0, 4.5, 2.0)
        || seg(4.5, 2.0, 8.5, 5.5)
        || seg(8.5, 5.5, 8.5, 0.0)
    {
        return true;
    }

    [(9.05, 3.5, 11.5, 2.5), (8.9, 7.0, 13.8, 5.0)]
        .into_iter()
        .any(|(cx, r, ex, ey): (f32, f32, f32, f32)| {
            let on_arc = dy * (ex - cx) <= ey * (x - cx)
                && ((x - cx).hypot(dy) - r).abs() <= HALF_STROKE;
            on_arc || near(ex, ey)
        })
}

#[inline]
fn dib_color(c: COLORREF) -> u32 {
    ((c & 0xFF) << 16) | (c & 0xFF00) | ((c >> 16) & 0xFF)
}

#[inline]
fn blend(dst: u32, src: u32, a: f32) -> u32 {
    let ch = |s: u32| {
        let (d, v) = (((dst >> s) & 0xFF) as f32, ((src >> s) & 0xFF) as f32);
        ((d + (v - d) * a).round() as u32) << s
    };
    ch(0) | ch(8) | ch(16)
}

#[inline]
fn coverage(px: i32, py: i32, x: f32, y: f32, w: f32, h: f32, radius: f32) -> f32 {
    let r = radius.min(w / 2.0).min(h / 2.0);
    let qx = (px as f32 + 0.5 - (x + w / 2.0)).abs() - (w / 2.0 - r);
    let qy = (py as f32 + 0.5 - (y + h / 2.0)).abs() - (h / 2.0 - r);
    let dist = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt() + qx.max(qy).min(0.0) - r;
    (0.5 - dist).clamp(0.0, 1.0)
}

struct UiState {
    hwnd: HWND,
    owner: HWND,
    dpi: i32,
    cfg: StereoConfig,
    telemetry: TelemetrySnapshot,
    meter_l: f32,
    meter_r: f32,
    user_hidden: bool,
    shown: bool,
    master_dirty: bool,
    slider_dirty: bool,
    telemetry_fast: bool,
    hover: HitZone,
    tracking_mouse: bool,
    dragging_window: bool,
    dragging_slider: Option<Slider>,
    tab: Tab,
    drag_moved: bool,
    drag_start_cursor: POINT,
    drag_start_offset_x: i32,
    drag_start_offset_y: i32,
    last_rect: RECT,
    last_active: bool,
    last_clipping: bool,
    last_true_stereo: bool,
    last_frame_bytes: u32,
    last_hooks_active: u32,
    last_waiting_media: bool,
    last_encoder_epoch: u64,
    update_seq: u32,
    update_info: Option<UpdateInfo>,
    update_screen: bool,
    update_dismissed: bool,
    update_auto_expanded: bool,
    fonts: Fonts,
    canvas: Canvas,
    text_cache: HashMap<(Font, String), TextMask>,
}

impl UiState {
    unsafe fn new(hwnd: HWND) -> Self {
        let dpi = unsafe { get_system_dpi() };
        let cfg = crate::get_config();
        let fonts = unsafe { Fonts::create(dpi) };
        let update_seq = crate::update_seq();
        let update_info = crate::available_update();
        let update_screen = update_info.is_some();
        let update_auto_expanded = update_screen && cfg.ui_minimized;
        let snap = crate::read_telemetry();
        Self {
            hwnd,
            owner: core::ptr::null_mut(),
            dpi,
            cfg,
            telemetry: snap,
            meter_l: 0.0,
            meter_r: 0.0,
            user_hidden: false,
            shown: false,
            master_dirty: false,
            slider_dirty: false,
            telemetry_fast: false,
            hover: HitZone::None,
            tracking_mouse: false,
            dragging_window: false,
            dragging_slider: None,
            tab: Tab::Audio,
            drag_moved: false,
            drag_start_cursor: POINT::default(),
            drag_start_offset_x: 0,
            drag_start_offset_y: 0,
            last_rect: RECT::default(),
            last_active: false,
            last_clipping: false,
            last_true_stereo: false,
            last_frame_bytes: 0,
            last_hooks_active: snap.hooks_active,
            last_waiting_media: snap.waiting_media,
            last_encoder_epoch: snap.encoder_epoch,
            update_seq,
            update_info,
            update_screen,
            update_dismissed: false,
            update_auto_expanded,
            fonts,
            canvas: Canvas::empty(),
            text_cache: HashMap::new(),
        }
    }

    #[inline]
    fn is_critical_update(&self) -> bool {
        self.update_info
            .as_ref()
            .map(|u| u.importance == UpdateImportance::Critical)
            .unwrap_or(false)
    }

    #[inline]
    fn is_minimized(&self) -> bool {
        if self.is_critical_update() {
            return false;
        }
        self.cfg.ui_minimized && !self.update_auto_expanded
    }

    #[inline]
    fn s(&self, logical_px: i32) -> i32 {
        (logical_px * self.dpi + 48) / 96
    }

    #[inline]
    fn to_logical(&self, phys_px: i32) -> i32 {
        (phys_px * 96 + self.dpi / 2) / self.dpi
    }

    #[inline]
    fn on_update_screen(&self) -> bool {
        self.update_info.is_some() && (self.update_screen || self.is_critical_update())
    }

    #[inline]
    fn desired_size(&self) -> (i32, i32) {
        let h = if self.is_minimized() {
            HEADER_H
        } else if self.on_update_screen() {
            UPDATE_H
        } else {
            PANEL_H
        };
        (self.s(PANEL_W), self.s(h))
    }

    fn commit_config(&mut self) {
        self.slider_dirty = false;
        crate::update_config(self.cfg.clone());
    }

    fn hit_test(&self, lx: i32, ly: i32) -> HitZone {
        if !(0..PANEL_W).contains(&lx) || ly < 0 {
            return HitZone::None;
        }
        if self.is_minimized() {
            return if ly < HEADER_H { HitZone::PillBody } else { HitZone::None };
        }
        if ly < HEADER_H {
            return if self.update_info.is_some() && !self.on_update_screen() && lx >= 200 {
                HitZone::UpdateHeaderLink
            } else {
                HitZone::HeaderDrag
            };
        }

        if self.on_update_screen() {
            let installed = self.update_info.as_ref().is_some_and(|i| i.installed);
            if in_rect(lx, ly, PAD_L, 166, PAD_R, 195) {
                return match (installed, self.is_critical_update()) {
                    (true, true) => HitZone::None,
                    (true, false) => HitZone::UpdateDismissBtn,
                    (false, _) => HitZone::UpdateOpenBtn,
                };
            }
            if installed {
                return HitZone::None;
            }
            if !self.is_critical_update() && in_rect(lx, ly, PAD_L, 204, PAD_R, 233) {
                return HitZone::UpdateDismissBtn;
            }
            return HitZone::None;
        }

        if in_rect(lx, ly, 175, HEADER_H, PANEL_W, DIV_METERS - 1) {
            return HitZone::ChannelsCell;
        }
        if (DIV_TABS + 1..DIV_BODY).contains(&ly) {
            return HitZone::Tab(if lx < PANEL_W / 2 { Tab::Audio } else { Tab::Voice });
        }
        if let Some((s, top)) = self.slider_row(ly) {
            return if ly - top >= 22 { HitZone::Slider(s) } else { HitZone::None };
        }
        if self.tab == Tab::Voice {
            return self.hit_voice_tab(ly);
        }
        if (TOGGLE_Y0..TOGGLE_Y0 + ROW_H * TOGGLE_LABELS.len() as i32).contains(&ly) {
            return HitZone::Toggle(((ly - TOGGLE_Y0) / ROW_H) as usize);
        }
        if (DIV_APM + 1..DIV_FOOTER).contains(&ly) {
            return HitZone::Toggle(APM_TOGGLE);
        }
        HitZone::None
    }

    fn hit_voice_tab(&self, ly: i32) -> HitZone {
        if (DIV_BODY + 1..DIV_BODY + ROW_H).contains(&ly) {
            return HitZone::Toggle(VOICE_TOGGLE);
        }
        HitZone::None
    }

    fn slider_row(&self, ly: i32) -> Option<(Slider, i32)> {
        SLIDERS
            .into_iter()
            .enumerate()
            .filter(|(_, s)| s.tab() == self.tab)
            .map(|(i, s)| (s, slider_top(i)))
            .find(|&(_, top)| (top..top + SLIDER_H).contains(&ly))
            .filter(|&(s, _)| s.usable(&self.cfg))
    }

    fn drag_slider(&mut self, slider: Slider, lx: i32) {
        let before = self.cfg.clone();
        slider.set_position(&mut self.cfg, (lx as f32 - 18.0) / 224.0);
        if self.cfg != before {
            self.slider_dirty = true;
            if slider == Slider::Gain {
                crate::apply_gain_live(self.cfg.gain_db);
            }
            if slider.tab() == Tab::Voice {
                crate::apply_voice_live(&self.cfg);
            }
            unsafe { self.redraw() };
        }
    }

    unsafe fn set_telemetry_rate(&mut self, fast: bool) {
        if self.telemetry_fast != fast {
            self.telemetry_fast = fast;
            unsafe {
                SetTimer(
                    self.hwnd,
                    TIMER_TELEMETRY,
                    if fast { 50 } else { 500 },
                    core::ptr::null(),
                );
            }
        }
    }

    unsafe fn sync_with_owner(&mut self, force_reposition: bool) {
        if self.owner.is_null() || unsafe { IsWindow(self.owner) } == FALSE {
            self.owner = unsafe { find_main_phoenix_window(self.hwnd) };
            if !self.owner.is_null() {
                unsafe {
                    SetWindowLongPtrW(self.hwnd, GWLP_HWNDPARENT, self.owner as isize);
                }
            }
        }

        let owner_ok = !self.owner.is_null()
            && unsafe { IsWindowVisible(self.owner) } != FALSE
            && unsafe { IsIconic(self.owner) } == FALSE;

        if !owner_ok || self.user_hidden {
            if self.shown {
                unsafe { ShowWindow(self.hwnd, SW_HIDE) };
                self.shown = false;
                unsafe { self.set_telemetry_rate(false) };
            }
            return;
        }

        let owner_dpi = unsafe { get_window_dpi(self.owner) };
        let mut dpi_changed = false;
        if owner_dpi != self.dpi {
            self.dpi = owner_dpi;
            unsafe {
                self.fonts.destroy();
                self.fonts = Fonts::create(owner_dpi);
            }
            self.text_cache.clear();
            dpi_changed = true;
        }

        if self.dragging_window && !force_reposition && !dpi_changed {
            return;
        }

        let mut cr = RECT::default();
        if unsafe { GetClientRect(self.owner, &mut cr) } == FALSE {
            return;
        }
        let client_w = cr.right - cr.left;
        let client_h = cr.bottom - cr.top;
        if client_w < 200 || client_h < 120 {
            if self.shown {
                unsafe { ShowWindow(self.hwnd, SW_HIDE) };
                self.shown = false;
            }
            return;
        }

        let mut tl = POINT { x: 0, y: 0 };
        let mut bl = POINT { x: 0, y: client_h };
        unsafe {
            ClientToScreen(self.owner, &mut tl);
            ClientToScreen(self.owner, &mut bl);
        }

        let (win_w, win_h) = self.desired_size();
        let margin = self.s(6);

        let raw_x = bl.x + self.s(self.cfg.ui_offset_x);
        let raw_y = bl.y - win_h - self.s(self.cfg.ui_offset_y);

        let min_x = tl.x + margin;
        let max_x = (tl.x + client_w - win_w - margin).max(min_x);
        let min_y = tl.y + margin;
        let max_y = (tl.y + client_h - win_h - margin).max(min_y);

        let x = raw_x.clamp(min_x, max_x);
        let y = raw_y.clamp(min_y, max_y);

        let target = RECT {
            left: x,
            top: y,
            right: x + win_w,
            bottom: y + win_h,
        };

        let rect_changed = target.left != self.last_rect.left
            || target.top != self.last_rect.top
            || target.right != self.last_rect.right
            || target.bottom != self.last_rect.bottom;

        if rect_changed || force_reposition || dpi_changed || !self.shown {
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    core::ptr::null_mut(),
                    x,
                    y,
                    win_w,
                    win_h,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
                self.redraw();
                if !self.shown {
                    ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                    self.shown = true;
                }
            }
            self.last_rect = target;
        }
    }

    unsafe fn update_telemetry(&mut self) {
        let seq = crate::update_seq();
        if self.update_seq != seq {
            self.update_seq = seq;
            if let Some(info) = crate::available_update() {
                let is_crit = info.importance == UpdateImportance::Critical;
                self.update_dismissed &= !info.installed;
                self.update_info = Some(info);
                if is_crit || !self.update_dismissed {
                    self.update_screen = true;
                    if is_crit {
                        self.user_hidden = false;
                        self.update_dismissed = false;
                    }
                    if self.cfg.ui_minimized && !self.user_hidden {
                        self.update_auto_expanded = true;
                        unsafe { self.sync_with_owner(true) };
                    } else if is_crit {
                        unsafe { self.sync_with_owner(true) };
                    } else if self.shown {
                        unsafe { self.redraw() };
                    }
                }
            }
        }

        if !self.shown {
            unsafe { self.set_telemetry_rate(false) };
            return;
        }
        let snap = crate::read_telemetry();
        self.telemetry = snap;

        if snap.encoder_epoch != self.last_encoder_epoch {
            self.last_encoder_epoch = snap.encoder_epoch;
            if self.master_dirty {
                self.master_dirty = false;
                unsafe { self.redraw() };
            }
        }

        let target_l = if snap.active {
            snap.peak_l.clamp(0.0, 1.0).sqrt()
        } else {
            0.0
        };
        let target_r = if snap.active {
            snap.peak_r.clamp(0.0, 1.0).sqrt()
        } else {
            0.0
        };

        let next_l = if target_l > self.meter_l {
            target_l
        } else {
            self.meter_l * 0.78
        };
        let next_r = if target_r > self.meter_r {
            target_r
        } else {
            self.meter_r * 0.78
        };
        let meter_changed = (next_l - self.meter_l).abs() > 0.008
            || (next_r - self.meter_r).abs() > 0.008;
        let state_changed = snap.active != self.last_active
            || snap.clipping != self.last_clipping
            || snap.true_stereo != self.last_true_stereo
            || snap.frame_bytes != self.last_frame_bytes
            || snap.hooks_active != self.last_hooks_active
            || snap.waiting_media != self.last_waiting_media;

        self.meter_l = if next_l < 0.004 { 0.0 } else { next_l };
        self.meter_r = if next_r < 0.004 { 0.0 } else { next_r };
        self.last_active = snap.active;
        self.last_clipping = snap.clipping;
        self.last_true_stereo = snap.true_stereo;
        self.last_frame_bytes = snap.frame_bytes;
        self.last_hooks_active = snap.hooks_active;
        self.last_waiting_media = snap.waiting_media;

        let need_fast = snap.active
            || self.meter_l > 0.0
            || self.meter_r > 0.0;
        unsafe { self.set_telemetry_rate(need_fast) };

        if meter_changed || state_changed {
            unsafe { self.redraw() };
        }
    }

    unsafe fn handle_click(&mut self, zone: HitZone) {
        match zone {
            HitZone::PillBody => {
                self.cfg.ui_minimized = false;
                self.update_auto_expanded = false;
                self.commit_config();
                unsafe { self.sync_with_owner(true) };
            }
            HitZone::HeaderDrag => {
                if self.is_critical_update() {
                    return;
                }
                self.cfg.ui_minimized = true;
                self.update_auto_expanded = false;
                self.hover = HitZone::None;
                self.commit_config();
                unsafe { self.sync_with_owner(true) };
            }
            HitZone::ChannelsCell => {
                self.cfg.enabled = !self.cfg.enabled;
                self.master_dirty = true;
                self.commit_config();
                unsafe { self.redraw() };
            }
            HitZone::Toggle(idx) => {
                match idx {
                    0 => self.cfg.cbr = !self.cfg.cbr,
                    1 => self.cfg.force_celt = !self.cfg.force_celt,
                    2 => self.cfg.music_signal = !self.cfg.music_signal,
                    3 => {
                        self.cfg.fullband = !self.cfg.fullband;
                        if self.cfg.fullband {
                            self.cfg.sample_rate_khz = 48;
                        }
                    }
                    4 => self.cfg.disable_dtx = !self.cfg.disable_dtx,
                    5 => self.cfg.lsb_depth = if self.cfg.lsb_depth == 24 { 16 } else { 24 },
                    VOICE_TOGGLE => self.cfg.stereo_voice = !self.cfg.stereo_voice,
                    APM_TOGGLE => self.cfg.apm_stereo_guard = !self.cfg.apm_stereo_guard,
                    _ => return,
                }
                self.commit_config();
                unsafe { self.redraw() };
            }
            HitZone::Tab(tab) => {
                self.tab = tab;
                unsafe { self.redraw() };
            }
            HitZone::UpdateOpenBtn => {
                if let Some(ref info) = self.update_info {
                    open_url_in_browser(&info.release_url);
                }
            }
            HitZone::UpdateDismissBtn => {
                if self.is_critical_update() {
                    return;
                }
                self.update_screen = false;
                self.update_dismissed = true;
                self.update_auto_expanded = false;
                self.hover = HitZone::None;
                unsafe { self.sync_with_owner(true) };
            }
            HitZone::UpdateHeaderLink => {
                if self.update_info.is_some() {
                    self.update_screen = true;
                    self.hover = HitZone::None;
                    unsafe { self.sync_with_owner(true) };
                }
            }
            _ => {}
        }
    }

    unsafe fn redraw(&mut self) {
        let (w, h) = self.desired_size();
        if !unsafe { self.render(w, h) } {
            return;
        }
        let size = SIZE { cx: w, cy: h };
        let origin = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: 0,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA,
        };
        unsafe {
            UpdateLayeredWindow(
                self.hwnd,
                core::ptr::null_mut(),
                core::ptr::null(),
                &size,
                self.canvas.dc,
                &origin,
                0,
                &blend,
                ULW_ALPHA,
            );
        }
    }

    unsafe fn render(&mut self, w: i32, h: i32) -> bool {
        if !unsafe { self.canvas.ensure(w, h) } {
            return false;
        }
        let f = self.dpi as f32 / 96.0;
        let line = f.round().max(1.0);
        self.canvas.clear(COL_LINE);
        self.canvas.round_rect(
            line,
            line,
            w as f32 - 2.0 * line,
            h as f32 - 2.0 * line,
            8.0 * f - line,
            COL_BG,
        );
        self.paint_header();
        if !self.is_minimized() {
            if self.on_update_screen() {
                self.paint_update();
            } else {
                self.paint_panel();
            }
        }
        self.canvas.mask_corners(8.0 * f);
        true
    }

    fn rr(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: COLORREF) {
        let f = self.dpi as f32 / 96.0;
        self.canvas
            .round_rect(x * f, y * f, w * f, h * f, radius * f, color);
    }

    fn divider(&mut self, y: i32) {
        let line = (self.dpi as f32 / 96.0).round().max(1.0);
        let (w, y) = (self.canvas.w as f32, self.s(y) as f32);
        self.canvas.round_rect(0.0, y, w, line, 0.0, COL_LINE);
    }

    fn text(&mut self, text: &str, l: i32, r: i32, cy: i32, font: Font, color: COLORREF, align: Align) {
        let (left, right, mid) = (self.s(l), self.s(r), self.s(cy));
        if self.text_cache.len() > 256 {
            self.text_cache.clear();
        }
        let fonts = &self.fonts;
        let mask = self
            .text_cache
            .entry((font, text.to_string()))
            .or_insert_with(|| fonts.rasterize(text, font));
        let x = match align {
            Align::Left => left - 1,
            Align::Right => right - mask.w + 1,
            Align::Center => (left + right - mask.w) / 2,
        };
        let px = match font {
            Font::Title => 13,
            Font::Body => 12,
            Font::Small => 11,
            Font::Tiny => 10,
        };
        let cap_half = (px as f32 * self.dpi as f32 / 96.0 * 0.35).round() as i32;
        self.canvas.draw_mask(mask, x, mid + cap_half - mask.baseline, color);
    }

    fn paragraph(&mut self, text: &str, mut cy: i32, max_lines: usize, color: COLORREF) {
        let max_w = self.s(PAD_R - PAD_L);
        let mut line = String::new();
        let mut lines = Vec::new();
        for word in text.split_whitespace() {
            let next = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if !line.is_empty() && self.fonts.rasterize(&next, Font::Small).w - 2 > max_w {
                lines.push(core::mem::replace(&mut line, word.to_string()));
            } else {
                line = next;
            }
        }
        lines.push(line);
        if lines.len() > max_lines {
            lines.truncate(max_lines);
            if let Some(last) = lines.last_mut() {
                last.push('…');
            }
        }
        for l in lines {
            self.text(&l, PAD_L, PAD_R, cy, Font::Small, color, Align::Left);
            cy += 15;
        }
    }

    fn paint_header(&mut self) {
        let status = if self.telemetry.hook_conflict || self.is_critical_update() {
            COL_RED
        } else if !self.cfg.enabled {
            COL_KNOB_OFF
        } else if self.telemetry.hooks_active > 0
            && self.telemetry.hooks_active < self.telemetry.hooks_total
        {
            COL_AMBER
        } else {
            COL_ACCENT
        };
        let f = self.dpi as f32 / 96.0;
        self.canvas.icon(14.0 * f, 12.0 * f, f, status, in_speaker);
        self.text(&title(), TITLE_X, 180, 22, Font::Title, COL_TITLE, Align::Left);

        if !self.is_minimized() && self.update_info.is_some() && !self.on_update_screen() {
            let col = if self.hover == HitZone::UpdateHeaderLink {
                COL_ACCENT_HOVER
            } else {
                COL_ACCENT
            };
            self.text("Update", 180, PAD_R, 22, Font::Small, col, Align::Right);
        }
    }

    fn paint_panel(&mut self) {
        let (body, small) = (Font::Body, Font::Tiny);
        for y in [HEADER_H - 1, DIV_METERS, DIV_TABS, DIV_BODY, DIV_FOOTER] {
            self.divider(y);
        }

        let (bitrate, rate) = if self.cfg.enabled {
            (
                Slider::Bitrate.value_text(&self.cfg),
                Slider::SampleRate.value_text(&self.cfg),
            )
        } else {
            ("64 kbps".to_string(), "48 kHz".to_string())
        };
        let (channels, ch_col) = if self.master_dirty {
            ("Rejoin", COL_AMBER)
        } else if !self.cfg.enabled {
            ("Off", COL_VALUE)
        } else if self.telemetry.active && !self.telemetry.true_stereo {
            ("Dual mono", COL_AMBER)
        } else {
            ("Stereo", COL_TEXT)
        };
        for (x, label, value, col) in [
            (PAD_L, "Bitrate", bitrate.as_str(), COL_TEXT),
            (97, "Sample rate", rate.as_str(), COL_TEXT),
            (179, "Channels", channels, ch_col),
        ] {
            let hot = x == 179 && self.hover == HitZone::ChannelsCell;
            self.text(label, x, x + 80, 56, small, if hot { COL_VALUE } else { COL_LABEL }, Align::Left);
            self.text(value, x, x + 80, 73, body, col, Align::Left);
        }

        for (label, y, level) in [("L", 106, self.meter_l), ("R", 126, self.meter_r)] {
            self.text(label, PAD_L, 30, y + 1, small, COL_LABEL, Align::Left);
            self.rr(31.0, y as f32, 214.0, 3.0, 1.5, COL_LINE);
            let w = 214.0 * level.clamp(0.0, 1.0);
            if w >= 1.0 {
                self.rr(31.0, y as f32, w.max(3.0), 3.0, 1.5, meter_color(level));
            }
        }

        for (tab, label, x) in [(Tab::Audio, "Audio", 0), (Tab::Voice, "Voice", PANEL_W / 2)] {
            let on = self.tab == tab;
            let col = if on {
                COL_TITLE
            } else if self.hover == HitZone::Tab(tab) {
                COL_TEXT
            } else {
                COL_VALUE
            };
            self.text(label, x, x + PANEL_W / 2, DIV_TABS + 15, body, col, Align::Center);
            if on {
                self.rr(x as f32 + 15.0, DIV_BODY as f32 - 1.0, 100.0, 2.0, 1.0, COL_ACCENT);
            }
        }

        self.paint_sliders();
        match self.tab {
            Tab::Audio => self.paint_audio_tab(),
            Tab::Voice => self.paint_voice_tab(),
        }
        self.text(BRAND, 180, PAD_R, DIV_FOOTER + 16, small, COL_LABEL, Align::Right);
    }

    fn paint_audio_tab(&mut self) {
        let (body, small) = (Font::Body, Font::Tiny);
        self.divider(DIV_APM);
        let values = [
            self.cfg.cbr,
            self.cfg.force_celt,
            self.cfg.music_signal,
            self.cfg.fullband,
            self.cfg.disable_dtx,
            self.cfg.lsb_depth == 24,
        ];
        for (i, (label, on)) in TOGGLE_LABELS.iter().zip(values).enumerate() {
            let cy = TOGGLE_Y0 + i as i32 * ROW_H + ROW_H / 2;
            self.text(label, PAD_L, 210, cy, body, COL_TEXT, Align::Left);
            self.switch(cy, on, self.hover == HitZone::Toggle(i));
        }

        self.text("APM stereo guard", PAD_L, 210, DIV_APM + 20, body, COL_TEXT, Align::Left);
        self.text("Auto-recover if mono collapse", PAD_L, 210, DIV_APM + 37, small, COL_LABEL, Align::Left);
        self.switch(
            DIV_APM + 26,
            self.cfg.apm_stereo_guard,
            self.hover == HitZone::Toggle(APM_TOGGLE),
        );
    }

    fn paint_sliders(&mut self) {
        let body = Font::Body;
        for (i, s) in SLIDERS.into_iter().enumerate() {
            if s.tab() != self.tab {
                continue;
            }
            let top = slider_top(i);
            let dimmed = !s.usable(&self.cfg);
            if s.tab() == Tab::Audio {
                self.divider(top);
            }
            let boosted = s == Slider::Gain && self.cfg.gain_db > 0;
            let fill = s.fill_color(&self.cfg);
            let value = s.value_text(&self.cfg);
            let label_col = if dimmed { COL_LABEL } else { COL_TEXT };
            self.text(s.label(), PAD_L, 170, top + 17, body, label_col, Align::Left);
            let value_col = if boosted {
                mix(fill, COL_WHITE, 0.15)
            } else if dimmed {
                COL_LABEL
            } else {
                COL_VALUE
            };
            self.text(&value, 160, PAD_R, top + 17, body, value_col, Align::Right);

            let cx = 18.0 + 224.0 * s.position(&self.cfg);
            let track_y = top as f32 + 30.0;
            self.rr(15.0, track_y, 230.0, 3.0, 1.5, COL_LINE);
            self.rr(15.0, track_y, cx - 15.0, 3.0, 1.5, fill);
            self.rr(cx - 5.0, top as f32 + 27.0, 10.0, 10.0, 5.0, if dimmed { COL_KNOB_OFF } else { COL_WHITE });
        }
    }

    fn paint_voice_tab(&mut self) {
        let body = Font::Body;
        let voice_cy = DIV_BODY + 17;
        self.text("Stereo voice", PAD_L, 210, voice_cy, body, COL_TEXT, Align::Left);
        self.switch(
            voice_cy,
            self.cfg.stereo_voice,
            self.hover == HitZone::Toggle(VOICE_TOGGLE),
        );
        let note = "Spreads a mono microphone across both sides. Real stereo is left as it is.";
        self.paragraph(note, DIV_BODY + ROW_H + SLIDER_H + 18, 4, COL_DIM);

    }

    fn switch(&mut self, cy: i32, on: bool, hovered: bool) {
        let y = cy as f32 - 8.0;
        let (track, knob, knob_x) = if on {
            (if hovered { COL_ACCENT_HOVER } else { COL_ACCENT }, COL_WHITE, 231.0)
        } else {
            (
                if hovered { mix(COL_SWITCH_OFF, COL_WHITE, 0.06) } else { COL_SWITCH_OFF },
                COL_KNOB_OFF,
                219.0,
            )
        };
        self.rr(217.0, y, 28.0, 16.0, 8.0, track);
        self.rr(knob_x, y + 2.0, 12.0, 12.0, 6.0, knob);
    }

    fn paint_update(&mut self) {
        let Some(info) = self.update_info.clone() else {
            return;
        };
        let critical = self.is_critical_update();
        let (body, small) = (Font::Body, Font::Small);
        self.divider(HEADER_H - 1);

        let heading = if info.installed {
            "Update installed"
        } else if critical {
            "Update required"
        } else {
            "Update available"
        };
        self.text(heading, PAD_L, PAD_R, 60, body, COL_TEXT, Align::Left);
        let versions = format!("{} to {}", info.current_version, info.latest_version);
        self.text(&versions, PAD_L, PAD_R, 78, small, COL_DIM, Align::Left);

        if info.installed {
            self.paragraph("Restart Discord to finish the update.", 100, 4, COL_VALUE);
            if !critical {
                let col = if self.hover == HitZone::UpdateDismissBtn { COL_ACCENT_HOVER } else { COL_ACCENT };
                self.rr(15.0, 166.0, 230.0, 30.0, 6.0, col);
                self.text("OK", PAD_L, PAD_R, 181, body, COL_WHITE, Align::Center);
            }
            return;
        }

        let note = info.message.as_deref().unwrap_or(if critical {
            "Stereo stays off until this version is updated."
        } else {
            "A newer release is on GitHub."
        });
        self.paragraph(note, 100, 4, COL_VALUE);

        let open = if self.hover == HitZone::UpdateOpenBtn { COL_ACCENT_HOVER } else { COL_ACCENT };
        self.rr(15.0, 166.0, 230.0, 30.0, 6.0, open);
        self.text("Open on GitHub", PAD_L, PAD_R, 181, body, COL_WHITE, Align::Center);
        if !critical {
            let skip = if self.hover == HitZone::UpdateDismissBtn { COL_SWITCH_OFF } else { COL_LINE };
            self.rr(15.0, 204.0, 230.0, 30.0, 6.0, skip);
            self.text("Not now", PAD_L, PAD_R, 219, body, COL_TEXT, Align::Center);
        }
    }
}

unsafe extern "system" fn ui_thread_proc(_param: *mut c_void) -> DWORD {
    let hinst = UI_HMODULE.load(Ordering::Acquire) as HINSTANCE;
    let class_w = wide_z(CLASS_NAME);
    let title_w = wide_z(&title());

    let wc = WNDCLASSEXW {
        cbSize: core::mem::size_of::<WNDCLASSEXW>() as UINT,
        style: CS_HREDRAW | CS_VREDRAW | CS_DBLCLKS,
        lpfnWndProc: wnd_proc,
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinst,
        hIcon: core::ptr::null_mut(),
        hCursor: unsafe { LoadCursorW(core::ptr::null_mut(), IDC_ARROW) },
        hbrBackground: core::ptr::null_mut(),
        lpszMenuName: core::ptr::null(),
        lpszClassName: class_w.as_ptr(),
        hIconSm: core::ptr::null_mut(),
    };
    unsafe { RegisterClassExW(&wc) };

    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_LAYERED,
            class_w.as_ptr(),
            title_w.as_ptr(),
            WS_POPUP | WS_CLIPSIBLINGS | WS_CLIPCHILDREN,
            -2000,
            -2000,
            PANEL_W,
            HEADER_H,
            core::ptr::null_mut(),
            core::ptr::null_mut(),
            hinst,
            core::ptr::null_mut(),
        )
    };
    if hwnd.is_null() {
        UI_RUNNING.store(false, Ordering::Release);
        return 1;
    }

    UI_HWND.store(hwnd as usize, Ordering::Release);

    let state = Box::new(unsafe { UiState::new(hwnd) });
    let state_ptr = Box::into_raw(state);
    unsafe {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        let _ = RegisterHotKey(
            hwnd,
            HOTKEY_TOGGLE_ID,
            MOD_ALT | MOD_SHIFT | MOD_NOREPEAT,
            b'S' as UINT,
        );
        SetTimer(hwnd, TIMER_SYNC, 150, core::ptr::null());
        SetTimer(hwnd, TIMER_TELEMETRY, 500, core::ptr::null());
        (*state_ptr).sync_with_owner(true);
    }

    let mut msg: MSG = unsafe { core::mem::zeroed() };
    while unsafe { GetMessageW(&mut msg, core::ptr::null_mut(), 0, 0) } > 0 {
        unsafe {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    unsafe {
        UnregisterClassW(class_w.as_ptr(), hinst);
    }
    UI_HWND.store(0, Ordering::Release);
    UI_RUNNING.store(false, Ordering::Release);
    0
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: UINT,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut UiState;
    if ptr.is_null() {
        return unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) };
    }
    let state = unsafe { &mut *ptr };

    match msg {
        WM_MOUSEACTIVATE => MA_NOACTIVATE,
        WM_ERASEBKGND => 1,
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = unsafe { core::mem::zeroed() };
            unsafe { BeginPaint(hwnd, &mut ps) };
            unsafe { EndPaint(hwnd, &ps) };
            if state.shown {
                unsafe { state.redraw() };
            }
            0
        }
        WM_TIMER => {
            if wparam == TIMER_SYNC {
                unsafe { state.sync_with_owner(false) };
            } else if wparam == TIMER_TELEMETRY {
                unsafe { state.update_telemetry() };
            }
            0
        }
        WM_HOTKEY => {
            if wparam as i32 == HOTKEY_TOGGLE_ID {
                state.user_hidden = !state.user_hidden;
                unsafe { state.sync_with_owner(true) };
            }
            0
        }
        WM_SETCURSOR => {
            let cursor = match state.hover {
                HitZone::HeaderDrag => IDC_SIZEALL,
                HitZone::None => IDC_ARROW,
                _ => IDC_HAND,
            };
            unsafe { SetCursor(LoadCursorW(core::ptr::null_mut(), cursor)) };
            1
        }
        WM_MOUSEMOVE => {
            if !state.tracking_mouse {
                let mut tme = TRACKMOUSEEVENT {
                    cbSize: core::mem::size_of::<TRACKMOUSEEVENT>() as DWORD,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                unsafe { TrackMouseEvent(&mut tme) };
                state.tracking_mouse = true;
            }

            let px = (lparam & 0xFFFF) as i16 as i32;
            let py = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let lx = state.to_logical(px);
            let ly = state.to_logical(py);

            if let Some(slider) = state.dragging_slider {
                state.drag_slider(slider, lx);
                return 0;
            }

            if state.dragging_window {
                let mut pt = POINT::default();
                unsafe { GetCursorPos(&mut pt) };
                let dx = pt.x - state.drag_start_cursor.x;
                let dy = pt.y - state.drag_start_cursor.y;
                if dx.abs() > 4 || dy.abs() > 4 {
                    state.drag_moved = true;
                }
                if state.drag_moved {
                    state.cfg.ui_offset_x = state.drag_start_offset_x + state.to_logical(dx);
                    state.cfg.ui_offset_y = state.drag_start_offset_y - state.to_logical(dy);
                    unsafe { state.sync_with_owner(true) };
                }
                return 0;
            }

            let next_hover = state.hit_test(lx, ly);
            if next_hover != state.hover {
                state.hover = next_hover;
                unsafe { state.redraw() };
            }
            0
        }
        WM_MOUSELEAVE => {
            state.tracking_mouse = false;
            if state.hover != HitZone::None {
                state.hover = HitZone::None;
                unsafe { state.redraw() };
            }
            0
        }
        WM_LBUTTONDOWN | WM_LBUTTONDBLCLK => {
            let px = (lparam & 0xFFFF) as i16 as i32;
            let py = ((lparam >> 16) & 0xFFFF) as i16 as i32;
            let lx = state.to_logical(px);
            let ly = state.to_logical(py);
            let zone = state.hit_test(lx, ly);
            state.hover = zone;

            match zone {
                HitZone::Slider(slider) => {
                    if msg == WM_LBUTTONDBLCLK {
                        slider.reset(&mut state.cfg);
                        state.commit_config();
                        unsafe { state.redraw() };
                    } else {
                        state.dragging_slider = Some(slider);
                        unsafe { SetCapture(hwnd) };
                        state.drag_slider(slider, lx);
                    }
                }
                HitZone::HeaderDrag | HitZone::PillBody => {
                    state.dragging_window = true;
                    state.drag_moved = false;
                    unsafe { GetCursorPos(&mut state.drag_start_cursor) };
                    state.drag_start_offset_x = state.cfg.ui_offset_x;
                    state.drag_start_offset_y = state.cfg.ui_offset_y;
                    unsafe { SetCapture(hwnd) };
                }
                _ => {
                    unsafe { state.handle_click(zone) };
                }
            }
            0
        }
        WM_LBUTTONUP => {
            if state.dragging_slider.is_some() {
                state.dragging_slider = None;
                unsafe { ReleaseCapture() };
                if state.slider_dirty {
                    state.commit_config();
                }
                return 0;
            }
            if state.dragging_window {
                let was_pill = state.is_minimized();
                let moved = state.drag_moved;
                state.dragging_window = false;
                state.drag_moved = false;
                unsafe { ReleaseCapture() };
                if moved {
                    if !state.owner.is_null() {
                        let mut cr = RECT::default();
                        if unsafe { GetClientRect(state.owner, &mut cr) } != FALSE {
                            let mut bl = POINT {
                                x: 0,
                                y: cr.bottom - cr.top,
                            };
                            unsafe { ClientToScreen(state.owner, &mut bl) };
                            let mut wr = RECT::default();
                            if unsafe { GetWindowRect(hwnd, &mut wr) } != FALSE {
                                state.cfg.ui_offset_x = state.to_logical(wr.left - bl.x);
                                state.cfg.ui_offset_y = state.to_logical(bl.y - wr.bottom);
                            }
                        }
                    }
                    state.commit_config();
                } else {
                    let zone = if was_pill { HitZone::PillBody } else { HitZone::HeaderDrag };
                    unsafe { state.handle_click(zone) };
                }
            }
            0
        }
        WM_MOUSEWHEEL => {
            if !state.is_minimized() && !state.on_update_screen() && state.dragging_slider.is_none() {
                let mut pt = POINT {
                    x: (lparam & 0xFFFF) as i16 as i32,
                    y: ((lparam >> 16) & 0xFFFF) as i16 as i32,
                };
                unsafe { ScreenToClient(hwnd, &mut pt) };
                if let Some((slider, _)) = state.slider_row(state.to_logical(pt.y)) {
                    let up = ((wparam >> 16) & 0xFFFF) as i16 > 0;
                    let before = state.cfg.clone();
                    slider.step(&mut state.cfg, up, (wparam & MK_SHIFT) != 0);
                    if state.cfg != before {
                        state.commit_config();
                        unsafe { state.redraw() };
                    }
                }
            }
            0
        }
        WM_RBUTTONUP => {
            if state.is_minimized() {
                state.user_hidden = true;
                state.hover = HitZone::None;
                unsafe { state.sync_with_owner(true) };
            }
            0
        }
        WM_CLOSE => {
            unsafe { DestroyWindow(hwnd) };
            0
        }
        WM_DESTROY => {
            unsafe {
                KillTimer(hwnd, TIMER_SYNC);
                KillTimer(hwnd, TIMER_TELEMETRY);
                UnregisterHotKey(hwnd, HOTKEY_TOGGLE_ID);
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let mut boxed = Box::from_raw(ptr);
                boxed.canvas.destroy();
                boxed.fonts.destroy();
                PostQuitMessage(0);
            }
            0
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

struct EnumCtx {
    pid: DWORD,
    self_hwnd: HWND,
    best_hwnd: HWND,
    best_area: i64,
}

unsafe extern "system" fn enum_phoenix_wnd_proc(hwnd: HWND, lparam: LPARAM) -> BOOL {
    let ctx = unsafe { &mut *(lparam as *mut EnumCtx) };
    if hwnd == ctx.self_hwnd {
        return TRUE;
    }
    let mut pid: DWORD = 0;
    unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
    if pid != ctx.pid {
        return TRUE;
    }
    if unsafe { IsWindowVisible(hwnd) } == FALSE {
        return TRUE;
    }
    let ex = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as DWORD;
    if (ex & WS_EX_TOOLWINDOW) != 0 {
        return TRUE;
    }
    let mut r = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut r) } == FALSE {
        return TRUE;
    }
    let w = (r.right - r.left) as i64;
    let h = (r.bottom - r.top) as i64;
    if w >= 360 && h >= 240 {
        let area = w * h;
        if area > ctx.best_area {
            ctx.best_area = area;
            ctx.best_hwnd = hwnd;
        }
    }
    TRUE
}

unsafe fn find_main_phoenix_window(self_hwnd: HWND) -> HWND {
    let mut ctx = EnumCtx {
        pid: unsafe { GetCurrentProcessId() },
        self_hwnd,
        best_hwnd: core::ptr::null_mut(),
        best_area: 0,
    };
    unsafe {
        EnumWindows(
            enum_phoenix_wnd_proc,
            (&mut ctx as *mut EnumCtx) as LPARAM,
        );
    }
    ctx.best_hwnd
}

unsafe fn get_window_dpi(hwnd: HWND) -> i32 {
    type FnGetDpiForWindow = unsafe extern "system" fn(HWND) -> UINT;
    if !hwnd.is_null() {
        let user32_w = wide_z("user32.dll");
        let h = unsafe { GetModuleHandleW(user32_w.as_ptr()) };
        if !h.is_null() {
            let p = unsafe { GetProcAddress(h, b"GetDpiForWindow\0".as_ptr()) };
            if !p.is_null() {
                let f: FnGetDpiForWindow = unsafe { core::mem::transmute(p) };
                let dpi = unsafe { f(hwnd) } as i32;
                if (72..=384).contains(&dpi) {
                    return dpi;
                }
            }
        }
    }
    unsafe { get_system_dpi() }
}

unsafe fn get_system_dpi() -> i32 {
    let dc = unsafe { GetDC(core::ptr::null_mut()) };
    if dc.is_null() {
        return 96;
    }
    let dpi = unsafe { GetDeviceCaps(dc, LOGPIXELSX) };
    unsafe { ReleaseDC(core::ptr::null_mut(), dc) };
    if (72..=384).contains(&dpi) {
        dpi
    } else {
        96
    }
}

#[inline]
fn in_rect(x: i32, y: i32, l: i32, t: i32, r: i32, b: i32) -> bool {
    x >= l && x <= r && y >= t && y <= b
}

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

fn open_url_in_browser(url: &str) {
    let verb = wide_z("open");
    let target = wide_z(url);
    unsafe {
        ShellExecuteW(
            core::ptr::null_mut(),
            verb.as_ptr(),
            target.as_ptr(),
            core::ptr::null(),
            core::ptr::null(),
            SW_SHOWNORMAL,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slider_positions_round_trip() {
        for s in SLIDERS {
            let mut cfg = StereoConfig::default();
            for i in 0..=100 {
                s.set_position(&mut cfg, i as f32 / 100.0);
                let before = cfg.clone();
                let p = s.position(&cfg);
                s.set_position(&mut cfg, p);
                assert_eq!(cfg, before, "{}", s.label());
            }
            s.reset(&mut cfg);
            assert_eq!(cfg, StereoConfig::default());
        }
    }

    #[test]
    fn sample_rate_and_fullband_stay_linked() {
        let mut cfg = StereoConfig::default();
        Slider::SampleRate.set_position(&mut cfg, 0.0);
        assert_eq!((cfg.sample_rate_khz, cfg.fullband), (8, false));
        Slider::SampleRate.set_position(&mut cfg, 1.0);
        assert_eq!((cfg.sample_rate_khz, cfg.fullband), (48, true));
    }

    #[test]
    fn colors_run_gray_accent_red() {
        assert_eq!(gain_color(-12), COL_FILL_IDLE);
        assert_eq!(gain_color(0), COL_FILL_IDLE);
        assert_eq!(gain_color(6), COL_ACCENT);
        assert_eq!(gain_color(MAX_GAIN_DB), COL_RED);
        assert_eq!(meter_color(0.1), COL_METER_IDLE);
        assert_eq!(meter_color(0.55), COL_ACCENT);
        assert_eq!(meter_color(1.0), COL_RED);
    }

    #[test]
    fn render_previews() {
        let dir = std::env::var("UI_PREVIEW_DIR").ok();
        let dpi = std::env::var("UI_PREVIEW_DPI")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(96);
        let mut st = unsafe { UiState::new(core::ptr::null_mut()) };
        st.dpi = dpi;
        st.fonts = unsafe { Fonts::create(dpi) };
        st.telemetry = TelemetrySnapshot {
            active: true,
            true_stereo: true,
            hooks_active: 9,
            hooks_total: 9,
            ..Default::default()
        };
        let shot = |st: &mut UiState, name: &str| {
            let (w, h) = st.desired_size();
            assert!(unsafe { st.render(w, h) });
            let px = st.canvas.pixels();
            assert_eq!(px[0] >> 24, 0, "corner must be transparent");
            assert_eq!(px[(h / 2 * w + w / 2) as usize] >> 24, 0xFF);
            if let Some(d) = &dir {
                let bytes: Vec<u8> = px.iter().flat_map(|p| p.to_le_bytes()).collect();
                std::fs::write(format!("{d}/{name}_{w}x{h}.bgra"), bytes).unwrap();
            }
        };
        st.cfg = StereoConfig { ui_minimized: true, ..Default::default() };
        shot(&mut st, "1_compact");
        st.cfg.ui_minimized = false;
        st.cfg.force_celt = false;
        (st.meter_l, st.meter_r) = (0.18, 0.14);
        shot(&mut st, "2_quiet");
        (st.meter_l, st.meter_r) = (0.62, 0.5);
        st.cfg.gain_db = 8;
        st.cfg.stereo_voice = true;
        assert!(st.hit_test(230, DIV_BODY + 17) == HitZone::Toggle(0));
        assert!(st.hit_test(100, DIV_APM - 10) == HitZone::Slider(Slider::Gain));
        assert!(st.hit_test(200, DIV_TABS + 15) == HitZone::Tab(Tab::Voice));
        assert!(st.hit_test(230, DIV_APM + 26) == HitZone::Toggle(APM_TOGGLE));
        st.cfg.bitrate_kbps = 256;
        Slider::SampleRate.set_position(&mut st.cfg, 0.67);
        shot(&mut st, "3_normal");
        (st.meter_l, st.meter_r) = (1.0, 0.94);
        st.cfg = StereoConfig { gain_db: 30, ui_minimized: false, ..Default::default() };
        shot(&mut st, "4_max");
        st.tab = Tab::Voice;
        (st.meter_l, st.meter_r) = (0.4, 0.55);
        st.cfg = StereoConfig { ui_minimized: false, ..Default::default() };
        shot(&mut st, "5_voice_default");
        st.cfg.stereo_voice = true;
        assert!(st.hit_test(230, DIV_BODY + 17) == HitZone::Toggle(VOICE_TOGGLE));
        assert!(st.hit_test(100, DIV_BODY + ROW_H + 30) == HitZone::Slider(Slider::Width));
        shot(&mut st, "6_voice_on");
        st.cfg = StereoConfig { ui_minimized: false, ..Default::default() };
        st.update_screen = true;
        st.update_info = Some(UpdateInfo {
            current_version: "v1.5.0".into(),
            latest_version: "v1.6.0".into(),
            release_url: String::new(),
            message: None,
            importance: UpdateImportance::Recommended,
            installed: true,
        });
        assert!(st.hit_test(130, 180) == HitZone::UpdateDismissBtn);
        assert!(st.hit_test(130, 220) == HitZone::None);
        shot(&mut st, "7_update_installed");
    }
}
