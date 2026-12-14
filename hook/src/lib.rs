mod trampoline;
mod ui;
mod voice;
mod win32;

use core::ffi::c_void;
use core::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use purify_shared::{
    calc_stolen_len, forced_bandwidth, opus, parse_pe64_text, resolve_stereo_hooks,
    updater::{self, UpdateCheckResult, UpdateImportance, UpdateInfo},
    ResolvedStereo, StereoConfig,
};
use trampoline::InlineHook;
use win32::*;

#[derive(Clone, Copy)]
struct HotConfig {
    enabled: bool,
    cbr: bool,
    force_celt: bool,
    music_signal: bool,
    fullband: bool,
    disable_dtx: bool,
    apm_stereo_guard: bool,
    verbose_stats: bool,
    complexity: u8,
    lsb_depth: u8,
    bitrate_kbps: u16,
    sample_rate_khz: u16,
}

impl HotConfig {
    #[inline]
    fn bitrate_bps(&self) -> usize {
        self.bitrate_kbps as usize * 1000
    }

    #[inline]
    fn bandwidth(&self) -> Option<usize> {
        forced_bandwidth(self.sample_rate_khz, self.fullband)
    }

    fn pack(cfg: &StereoConfig) -> u64 {
        let mut bits = 0u64;
        if cfg.enabled { bits |= 1 << 0; }
        if cfg.cbr { bits |= 1 << 1; }
        if cfg.force_celt { bits |= 1 << 2; }
        if cfg.music_signal { bits |= 1 << 3; }
        if cfg.fullband { bits |= 1 << 4; }
        if cfg.disable_dtx { bits |= 1 << 5; }
        if cfg.apm_stereo_guard { bits |= 1 << 6; }
        if cfg.verbose_stats { bits |= 1 << 7; }
        bits |= ((cfg.complexity.min(10) as u64) & 0xFF) << 8;
        bits |= ((cfg.lsb_depth.clamp(8, 24) as u64) & 0xFF) << 16;
        bits |= (cfg.bitrate_kbps.clamp(opus::MIN_BITRATE_KBPS, opus::MAX_BITRATE_KBPS) as u64) << 24;
        bits |= ((cfg.sample_rate_khz as u64) & 0xFF) << 40;
        bits
    }

    #[inline]
    fn load() -> Self {
        let bits = HOT_CFG.load(Ordering::Relaxed);
        let locked = CRITICAL_UPDATE_LOCK.load(Ordering::Relaxed);
        Self {
            enabled: ((bits & (1 << 0)) != 0) && !locked,
            cbr: (bits & (1 << 1)) != 0,
            force_celt: (bits & (1 << 2)) != 0,
            music_signal: (bits & (1 << 3)) != 0,
            fullband: (bits & (1 << 4)) != 0,
            disable_dtx: (bits & (1 << 5)) != 0,
            apm_stereo_guard: (bits & (1 << 6)) != 0,
            verbose_stats: (bits & (1 << 7)) != 0,
            complexity: ((bits >> 8) & 0xFF) as u8,
            lsb_depth: ((bits >> 16) & 0xFF) as u8,
            bitrate_kbps: ((bits >> 24) & 0xFFFF) as u16,
            sample_rate_khz: ((bits >> 40) & 0xFF) as u16,
        }
    }
}

static DLL_HANDLE: AtomicUsize = AtomicUsize::new(0);
static HOOKS_INSTALLED: AtomicBool = AtomicBool::new(false);
static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
static WAITING_FOR_MEDIA: AtomicBool = AtomicBool::new(false);
static HOOK_CONFLICT: AtomicBool = AtomicBool::new(false);
static CRITICAL_UPDATE_LOCK: AtomicBool = AtomicBool::new(false);
static HOOKS_ACTIVE_COUNT: AtomicU32 = AtomicU32::new(0);
static ENCODER_EPOCH: AtomicU64 = AtomicU64::new(0);

static ORIG_CONN_SET_CODECS: AtomicUsize = AtomicUsize::new(0);
static ORIG_OPUS_ENCODER_NEW: AtomicUsize = AtomicUsize::new(0);
static ORIG_OPUS_ENCODER_CREATE: AtomicUsize = AtomicUsize::new(0);
static ORIG_OPUS_ENCODER_CTL: AtomicUsize = AtomicUsize::new(0);
static ORIG_OPUS_ENCODE_FLOAT: AtomicUsize = AtomicUsize::new(0);
static ORIG_VOICE_PROC_CONFIGURE: AtomicUsize = AtomicUsize::new(0);
static ORIG_APM_PROCESS_CAPTURE: AtomicUsize = AtomicUsize::new(0);
static ORIG_AUDIO_DEV_OPEN: AtomicUsize = AtomicUsize::new(0);
static ORIG_AUDIO_DEV_REOPEN: AtomicUsize = AtomicUsize::new(0);

static CAPTURE_SR_OFF: AtomicUsize = AtomicUsize::new(0x748);
static CAPTURE_CH_OFF: AtomicUsize = AtomicUsize::new(0x74c);

static APM_FRAME_COUNTER: AtomicU64 = AtomicU64::new(0);
static APM_RESTORED_COUNT: AtomicU64 = AtomicU64::new(0);
static OPUS_FRAME_COUNTER: AtomicU64 = AtomicU64::new(0);

static CONFIG_GEN: AtomicU64 = AtomicU64::new(1);
static LAST_APPLIED_GEN: AtomicU64 = AtomicU64::new(0);
static HOT_CFG: AtomicU64 = AtomicU64::new((48 << 40) | (510 << 24) | 0x0018_0A7F);
static GAIN_MULT_BITS: AtomicU32 = AtomicU32::new(0x3F80_0000);
static VOICE_AMOUNT_BITS: AtomicU32 = AtomicU32::new(0);
static LAST_APPLIED_GAIN_BITS: AtomicU32 = AtomicU32::new(0x3F80_0000);

#[inline]
fn db_to_linear(db: i16) -> f32 {
    if db == 0 {
        1.0
    } else {
        10.0f32.powf((db as f32) / 20.0)
    }
}

fn voice_amount(cfg: &StereoConfig) -> f32 {
    if cfg.stereo_voice {
        voice::MAX_AMOUNT * cfg.voice_width.min(100) as f32 / 100.0
    } else {
        0.0
    }
}

fn publish_voice(cfg: &StereoConfig) {
    VOICE_AMOUNT_BITS.store(voice_amount(cfg).to_bits(), Ordering::Release);
}

fn apply_voice(st: usize, buf: &mut [f32], enabled: bool) -> bool {
    let tick = unsafe { GetTickCount64() };
    let width = if enabled {
        f32::from_bits(VOICE_AMOUNT_BITS.load(Ordering::Relaxed))
    } else {
        0.0
    };
    voice::widen(st, tick, buf, width)
}

#[inline]
fn soft_limit(v: f32) -> (f32, bool) {
    let a = v.abs();
    if a <= 0.985 {
        (v, false)
    } else {
        (
            v.signum() * (0.985 + 0.015 * ((a - 0.985) / 0.015).tanh()),
            true,
        )
    }
}

static LAST_ENCODE_TICK: AtomicU64 = AtomicU64::new(0);
static LAST_CLIP_TICK: AtomicU64 = AtomicU64::new(0);
static LAST_PEAK_L: AtomicU32 = AtomicU32::new(0);
static LAST_PEAK_R: AtomicU32 = AtomicU32::new(0);
static LAST_CAPTURE_CH: AtomicU32 = AtomicU32::new(0);
static LAST_FRAME_BYTES: AtomicU32 = AtomicU32::new(0);
static LAST_TOC: AtomicU32 = AtomicU32::new(0);
static LAST_TRUE_STEREO: AtomicBool = AtomicBool::new(true);

static INSTALLED_HOOKS: OnceLock<Mutex<Vec<InlineHook>>> = OnceLock::new();
static DLL_DIR: OnceLock<PathBuf> = OnceLock::new();
static LOG_LOCK: Mutex<()> = Mutex::new(());
static CONFIG_CACHE: OnceLock<Mutex<StereoConfig>> = OnceLock::new();
static LAST_INI_MTIME: Mutex<Option<SystemTime>> = Mutex::new(None);
static UPDATE_INFO: Mutex<Option<UpdateInfo>> = Mutex::new(None);
static UPDATE_SEQ: AtomicU32 = AtomicU32::new(0);
const AUTO_UPDATE_WAIT_MS: u64 = 180_000;

const MAX_TRACKED_ENCODERS: usize = 64;
static STEREO_ENCODERS: [AtomicUsize; MAX_TRACKED_ENCODERS] =
    [const { AtomicUsize::new(0) }; MAX_TRACKED_ENCODERS];
static STEREO_ENCODER_NEXT: AtomicUsize = AtomicUsize::new(0);

fn track_stereo_encoder(st: *mut c_void) {
    let addr = st as usize;
    if addr == 0 {
        return;
    }
    for slot in &STEREO_ENCODERS {
        if slot.load(Ordering::Relaxed) == addr {
            return;
        }
    }
    let idx = STEREO_ENCODER_NEXT.fetch_add(1, Ordering::Relaxed) % MAX_TRACKED_ENCODERS;
    STEREO_ENCODERS[idx].store(addr, Ordering::Release);
}

fn is_tracked_stereo_encoder(st: *mut c_void) -> bool {
    let addr = st as usize;
    if addr == 0 {
        return false;
    }
    STEREO_ENCODERS
        .iter()
        .any(|slot| slot.load(Ordering::Acquire) == addr)
}

fn init_dll_dir(hmodule: HMODULE) -> PathBuf {
    let mut buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(hmodule, buf.as_mut_ptr(), buf.len() as DWORD) } as usize;
    if len > 0 && len < buf.len() {
        let s = String::from_utf16_lossy(&buf[..len]);
        let mut p = PathBuf::from(s);
        p.pop();
        return p;
    }
    std::env::temp_dir()
}

const MAX_LOG_BYTES: u64 = 512 * 1024;

fn rotate_log_if_large() {
    let _guard = LOG_LOCK.lock();
    let Some(dir) = DLL_DIR.get() else { return };
    let path = dir.join("purify.log");
    if let Ok(meta) = std::fs::metadata(&path) {
        if meta.len() > MAX_LOG_BYTES {
            let _ = std::fs::write(&path, b"");
        }
    }
}

fn log_line(msg: &str) {
    let _guard = LOG_LOCK.lock();
    let dir = match DLL_DIR.get() {
        Some(d) => d,
        None => return,
    };
    let path = dir.join("purify.log");
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let pid = unsafe { GetCurrentProcessId() };
        let _ = writeln!(f, "[{secs}][pid={pid}] {msg}");
    }
}

fn publish_hot_config(cfg: &StereoConfig) {
    HOT_CFG.store(HotConfig::pack(cfg), Ordering::Release);
    GAIN_MULT_BITS.store(db_to_linear(cfg.gain_db).to_bits(), Ordering::Release);
    publish_voice(cfg);
}

fn reload_config(force: bool) -> StereoConfig {
    if let Some(dir) = DLL_DIR.get() {
        let path = dir.join("purify.ini");
        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();
        let should_read = force || {
            let guard = LAST_INI_MTIME.lock().ok();
            match guard {
                Some(g) => *g != mtime,
                None => true,
            }
        };

        if !should_read {
            return get_config();
        }

        let cfg = std::fs::read_to_string(&path)
            .map(|t| StereoConfig::from_ini(&t))
            .unwrap_or_default();
        if let Ok(mut g) = LAST_INI_MTIME.lock() {
            *g = mtime;
        }
        publish_hot_config(&cfg);
        let lock = CONFIG_CACHE.get_or_init(|| Mutex::new(cfg.clone()));
        if let Ok(mut guard) = lock.lock() {
            if *guard != cfg {
                *guard = cfg.clone();
                CONFIG_GEN.fetch_add(1, Ordering::Release);
            }
        }
        return cfg;
    }

    let cfg = StereoConfig::default();
    publish_hot_config(&cfg);
    cfg
}

pub(crate) fn get_config() -> StereoConfig {
    if let Some(lock) = CONFIG_CACHE.get() {
        if let Ok(guard) = lock.lock() {
            return guard.clone();
        }
    }
    StereoConfig::default()
}

pub(crate) fn apply_gain_live(gain_db: i16) {
    GAIN_MULT_BITS.store(db_to_linear(gain_db).to_bits(), Ordering::Release);
    if let Some(lock) = CONFIG_CACHE.get() {
        if let Ok(mut guard) = lock.lock() {
            guard.gain_db = gain_db;
        }
    }
}

pub(crate) fn apply_voice_live(cfg: &StereoConfig) {
    publish_voice(cfg);
}

fn voice_text(cfg: &StereoConfig) -> String {
    format!(
        "stereo_voice={} width={}%",
        cfg.stereo_voice,
        cfg.voice_width
    )
}

pub(crate) fn update_config(cfg: StereoConfig) {
    let mut changed_ctl = false;
    let mut changed_gain = false;
    let mut changed_voice = false;
    let lock = CONFIG_CACHE.get_or_init(|| Mutex::new(cfg.clone()));
    if let Ok(mut guard) = lock.lock() {
        changed_ctl = guard.enabled != cfg.enabled
            || guard.cbr != cfg.cbr
            || guard.force_celt != cfg.force_celt
            || guard.music_signal != cfg.music_signal
            || guard.fullband != cfg.fullband
            || guard.disable_dtx != cfg.disable_dtx
            || guard.complexity != cfg.complexity
            || guard.lsb_depth != cfg.lsb_depth
            || guard.bitrate_kbps != cfg.bitrate_kbps
            || guard.sample_rate_khz != cfg.sample_rate_khz
            || guard.apm_stereo_guard != cfg.apm_stereo_guard;
        changed_gain = guard.gain_db != cfg.gain_db;
        changed_voice = voice_text(&guard) != voice_text(&cfg);
        *guard = cfg.clone();
    }

    publish_hot_config(&cfg);

    if let Some(dir) = DLL_DIR.get() {
        let path = dir.join("purify.ini");
        if std::fs::write(&path, cfg.to_ini()).is_ok() {
            if let Ok(meta) = std::fs::metadata(&path) {
                if let Ok(mut g) = LAST_INI_MTIME.lock() {
                    *g = meta.modified().ok();
                }
            }
        }
    }

    if changed_ctl {
        CONFIG_GEN.fetch_add(1, Ordering::Release);
    }
    if changed_ctl || changed_gain || changed_voice {
        log_line(&format!(
            "UI config updated: enabled={} bitrate={}k rate={}kHz gain={:+}dB cbr={} celt={} music={} fullband={} dtx_off={} c={} lsb={} apm_guard={} {}",
            cfg.enabled,
            cfg.bitrate_kbps,
            cfg.sample_rate_khz,
            cfg.gain_db,
            cfg.cbr,
            cfg.force_celt,
            cfg.music_signal,
            cfg.fullband,
            cfg.disable_dtx,
            cfg.complexity,
            cfg.lsb_depth,
            cfg.apm_stereo_guard,
            voice_text(&cfg)
        ));
    }
}

pub(crate) fn update_seq() -> u32 {
    UPDATE_SEQ.load(Ordering::Acquire)
}

pub(crate) fn available_update() -> Option<UpdateInfo> {
    UPDATE_INFO.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn publish_update(info: UpdateInfo) {
    *UPDATE_INFO.lock().unwrap_or_else(|e| e.into_inner()) = Some(info);
    UPDATE_SEQ.fetch_add(1, Ordering::Release);
}

unsafe extern "system" fn update_check_thread(_param: *mut c_void) -> DWORD {
    let mut waiting = None;
    match updater::check_for_update() {
        UpdateCheckResult::UpdateAvailable(info) => {
            let note = info
                .message
                .as_deref()
                .map(|m| format!(" | note: {m}"))
                .unwrap_or_default();
            log_line(&format!(
                "Update available [{}]: {} -> {} ({}){note}",
                info.importance.label(),
                info.current_version,
                info.latest_version,
                info.release_url
            ));
            match info.importance {
                UpdateImportance::Hotfix => {}
                UpdateImportance::Critical => {
                    CRITICAL_UPDATE_LOCK.store(true, Ordering::Release);
                    CONFIG_GEN.fetch_add(1, Ordering::Release);
                    log_line("Stereo is off until the update is installed.");
                    publish_update(info);
                }
                UpdateImportance::Recommended if get_config().auto_update => waiting = Some(info),
                UpdateImportance::Recommended => publish_update(info),
            }
        }
        UpdateCheckResult::UpToDate => {
            log_line(&format!(
                "Update check: up to date (v{})",
                updater::APP_VERSION
            ));
        }
        UpdateCheckResult::NoReleaseYet => {
            log_line("Update check: no published GitHub release found yet.");
        }
        UpdateCheckResult::Error(e) => {
            log_line(&format!("Update check skipped: {e}"));
        }
    }

    let Some(dir) = DLL_DIR.get() else { return 0 };
    let started = unsafe { GetTickCount64() };
    while !SHUTDOWN_REQUESTED.load(Ordering::Acquire) {
        if let Some(version) = updater::installed_newer(dir, updater::APP_VERSION) {
            log_line(&format!("Update installed: {version}. Restart Discord to finish."));
            let critical = CRITICAL_UPDATE_LOCK.load(Ordering::Relaxed);
            publish_update(UpdateInfo {
                current_version: updater::format_tag(updater::APP_VERSION),
                latest_version: version,
                release_url: updater::GITHUB_RELEASES_URL.to_string(),
                message: None,
                importance: if critical {
                    UpdateImportance::Critical
                } else {
                    UpdateImportance::Recommended
                },
                installed: true,
            });
            break;
        }
        if unsafe { GetTickCount64() }.saturating_sub(started) > AUTO_UPDATE_WAIT_MS {
            if let Some(info) = waiting.take() {
                publish_update(info);
            }
        }
        unsafe { Sleep(5000) };
    }
    0
}

pub(crate) fn read_telemetry() -> ui::TelemetrySnapshot {
    let now = unsafe { GetTickCount64() };
    let last_tick = LAST_ENCODE_TICK.load(Ordering::Acquire);
    let last_clip = LAST_CLIP_TICK.load(Ordering::Acquire);
    let active = last_tick != 0 && now.saturating_sub(last_tick) < 1200;
    let clipping = active && last_clip != 0 && now.saturating_sub(last_clip) < 400;
    ui::TelemetrySnapshot {
        active,
        clipping,
        true_stereo: LAST_TRUE_STEREO.load(Ordering::Relaxed),
        capture_ch: LAST_CAPTURE_CH.load(Ordering::Relaxed),
        frame_bytes: LAST_FRAME_BYTES.load(Ordering::Relaxed),
        toc: LAST_TOC.load(Ordering::Relaxed) as u8,
        peak_l: f32::from_bits(LAST_PEAK_L.load(Ordering::Relaxed)),
        peak_r: f32::from_bits(LAST_PEAK_R.load(Ordering::Relaxed)),
        apm_restored: APM_RESTORED_COUNT.load(Ordering::Relaxed),
        hooks_active: HOOKS_ACTIVE_COUNT.load(Ordering::Relaxed),
        hooks_total: ResolvedStereo::TOTAL_HOOKS as u32,
        waiting_media: WAITING_FOR_MEDIA.load(Ordering::Relaxed),
        hook_conflict: HOOK_CONFLICT.load(Ordering::Relaxed),
        encoder_epoch: ENCODER_EPOCH.load(Ordering::Acquire),
    }
}

type FnConnSetCodecs =
    unsafe extern "C" fn(conn: *mut u8, selection: *mut u8, a3: usize, a4: usize, a5: u32);
type FnOpusEncoderNew =
    unsafe extern "C" fn(out: *mut u8, pt: u8, stereo_enum: u8, cfg: *const u8) -> *mut u8;
type FnOpusEncoderCreate =
    unsafe extern "C" fn(fs: i32, channels: i32, application: i32, error: *mut i32) -> *mut c_void;
type FnOpusEncoderCtl =
    unsafe extern "C" fn(st: *mut c_void, request: i32, arg1: usize, arg2: usize) -> i32;
type FnOpusEncodeFloat = unsafe extern "C" fn(
    st: *mut c_void,
    pcm: *const f32,
    frame_size: i32,
    data: *mut u8,
    max_data_bytes: i32,
) -> i32;
type FnVoiceProcConfigure = unsafe extern "C" fn(
    out: *mut u8,
    stage: *mut u8,
    capture_channels: usize,
    sample_rate_enum: u8,
) -> *mut u8;
type FnApmProcessCapture = unsafe extern "C" fn(
    out: *mut u8,
    apm: *mut u8,
    samples_ptr: *mut f32,
    samples_len: usize,
    meta: *const u8,
) -> *mut u8;
type FnAudioDevOpen = unsafe extern "C" fn(this: *mut u8, dir: u8);
type FnAudioDevReopen =
    unsafe extern "C" fn(this: *mut u8, dir: u8, a3: usize, a4: usize);

unsafe fn apply_opus_ctls(ctl: FnOpusEncoderCtl, st: *mut c_void, cfg: &HotConfig) -> String {
    let force_ch = if cfg.enabled { 2 } else { opus::OPUS_AUTO };
    let r_ch = unsafe { ctl(st, opus::OPUS_SET_FORCE_CHANNELS, force_ch, 0) };

    let br = if cfg.enabled {
        cfg.bitrate_bps()
    } else {
        64_000
    };
    let r_br = unsafe { ctl(st, opus::OPUS_SET_BITRATE, br, 0) };

    let vbr = if cfg.enabled && cfg.cbr { 0 } else { 1 };
    let r_vbr = unsafe { ctl(st, opus::OPUS_SET_VBR, vbr, 0) };

    let mode = if cfg.enabled && cfg.force_celt {
        opus::MODE_CELT_ONLY
    } else {
        opus::OPUS_AUTO
    };
    let r_mode = unsafe { ctl(st, opus::OPUS_SET_FORCE_MODE, mode, 0) };

    let sig = if cfg.enabled && cfg.music_signal {
        opus::OPUS_SIGNAL_MUSIC
    } else {
        opus::OPUS_AUTO
    };
    let r_sig = unsafe { ctl(st, opus::OPUS_SET_SIGNAL, sig, 0) };

    let forced_bw = if cfg.enabled { cfg.bandwidth() } else { None };
    let bw = forced_bw.unwrap_or(opus::OPUS_AUTO);
    let max_bw = forced_bw.unwrap_or(opus::OPUS_BANDWIDTH_FULLBAND);
    let r_bw1 = unsafe { ctl(st, opus::OPUS_SET_MAX_BANDWIDTH, max_bw, 0) };
    let r_bw2 = unsafe { ctl(st, opus::OPUS_SET_BANDWIDTH, bw, 0) };

    let dtx = if cfg.enabled && cfg.disable_dtx { 0 } else { 1 };
    let r_dtx = unsafe { ctl(st, opus::OPUS_SET_DTX, dtx, 0) };

    let comp = cfg.complexity.min(10) as usize;
    let r_comp = unsafe { ctl(st, opus::OPUS_SET_COMPLEXITY, comp, 0) };
    let lsb = cfg.lsb_depth.clamp(8, 24) as usize;
    let r_lsb = unsafe { ctl(st, opus::OPUS_SET_LSB_DEPTH, lsb, 0) };

    let fec = if cfg.enabled && cfg.force_celt { 0 } else { 1 };
    let _ = unsafe { ctl(st, opus::OPUS_SET_INBAND_FEC, fec, 0) };

    format!(
        "force_ch={}({r_ch}) bitrate={br}({r_br}) cbr={}({r_vbr}) celt={}({r_mode}) music={}({r_sig}) bandwidth={}({r_bw1},{r_bw2}) dtx={dtx}({r_dtx}) comp={comp}({r_comp}) lsb={lsb}({r_lsb})",
        if cfg.enabled { "2" } else { "auto" },
        if vbr == 0 { 1 } else { 0 },
        if mode == opus::MODE_CELT_ONLY { 1 } else { 0 },
        if sig == opus::OPUS_SIGNAL_MUSIC { 1 } else { 0 },
        forced_bw.map_or("auto".to_string(), |b| b.to_string()),
    )
}

unsafe extern "C" fn detour_conn_set_codecs(
    conn: *mut u8,
    selection: *mut u8,
    a3: usize,
    a4: usize,
    a5: u32,
) {
    let cfg = reload_config(false);
    ENCODER_EPOCH.fetch_add(1, Ordering::Release);
    if cfg.enabled && !CRITICAL_UPDATE_LOCK.load(Ordering::Relaxed) && !selection.is_null() {
        let stereo_ptr = unsafe { selection.add(0x58) };
        let prev = unsafe { *stereo_ptr };
        if prev != 1 {
            unsafe { *stereo_ptr = 1 };
            log_line(&format!(
                "Conn::set_codecs: forced stereo_send {prev} -> 1 (bitrate={} cbr={} celt={})",
                cfg.bitrate_kbps as u32 * 1000, cfg.cbr, cfg.force_celt
            ));
        } else {
            log_line("Conn::set_codecs: stereo_send already 1");
        }
    }
    let orig: FnConnSetCodecs =
        unsafe { core::mem::transmute(ORIG_CONN_SET_CODECS.load(Ordering::Acquire)) };
    unsafe { orig(conn, selection, a3, a4, a5) };
}

unsafe extern "C" fn detour_opus_encoder_new(
    out: *mut u8,
    pt: u8,
    stereo_enum: u8,
    cfg_ptr: *const u8,
) -> *mut u8 {
    let cfg = reload_config(false);
    let effective = if cfg.enabled && !CRITICAL_UPDATE_LOCK.load(Ordering::Relaxed) {
        1
    } else {
        stereo_enum
    };
    log_line(&format!(
        "OpusEncoder::new: pt={pt} stereo_enum={stereo_enum} -> {effective} ({})",
        if effective == 1 { "2ch AUDIO" } else { "1ch VOIP" }
    ));
    let orig: FnOpusEncoderNew =
        unsafe { core::mem::transmute(ORIG_OPUS_ENCODER_NEW.load(Ordering::Acquire)) };
    unsafe { orig(out, pt, effective, cfg_ptr) }
}

unsafe extern "C" fn detour_opus_encoder_create(
    fs: i32,
    channels: i32,
    application: i32,
    error: *mut i32,
) -> *mut c_void {
    let _ = reload_config(false);
    let hot = HotConfig::load();
    let orig_create: FnOpusEncoderCreate =
        unsafe { core::mem::transmute(ORIG_OPUS_ENCODER_CREATE.load(Ordering::Acquire)) };
    let st = unsafe { orig_create(fs, channels, application, error) };

    if !st.is_null() {
        ENCODER_EPOCH.fetch_add(1, Ordering::Release);
    }

    if !st.is_null() && hot.enabled && channels == 2 && fs == 48_000 {
        track_stereo_encoder(st);
        LAST_APPLIED_GEN.store(CONFIG_GEN.load(Ordering::Acquire), Ordering::Release);
        let orig_ctl_addr = ORIG_OPUS_ENCODER_CTL.load(Ordering::Acquire);
        if orig_ctl_addr != 0 {
            let ctl: FnOpusEncoderCtl = unsafe { core::mem::transmute(orig_ctl_addr) };
            let applied = unsafe { apply_opus_ctls(ctl, st, &hot) };
            log_line(&format!(
                "opus_encoder_create: st={st:?} fs={fs} ch={channels} app={application} -> {applied}"
            ));
        }
    } else if !st.is_null() {
        log_line(&format!(
            "opus_encoder_create (passthrough): st={st:?} fs={fs} ch={channels} app={application}"
        ));
    }

    st
}

unsafe extern "C" fn detour_opus_encoder_ctl(
    st: *mut c_void,
    request: i32,
    mut arg1: usize,
    arg2: usize,
) -> i32 {
    let orig_ctl: FnOpusEncoderCtl =
        unsafe { core::mem::transmute(ORIG_OPUS_ENCODER_CTL.load(Ordering::Acquire)) };

    let hot = HotConfig::load();
    if hot.enabled && is_tracked_stereo_encoder(st) {
        match request {
            opus::OPUS_SET_BITRATE => {
                let target = hot.bitrate_bps();
                if arg1 != target {
                    log_line(&format!(
                        "opus_encoder_ctl: override OPUS_SET_BITRATE {arg1} -> {target}"
                    ));
                    arg1 = target;
                }
            }
            opus::OPUS_SET_VBR if hot.cbr => {
                arg1 = 0;
            }
            opus::OPUS_SET_DTX if hot.disable_dtx => {
                arg1 = 0;
            }
            opus::OPUS_SET_FORCE_CHANNELS => {
                arg1 = 2;
            }
            opus::OPUS_SET_FORCE_MODE if hot.force_celt => {
                arg1 = opus::MODE_CELT_ONLY;
            }
            opus::OPUS_SET_SIGNAL if hot.music_signal => {
                arg1 = opus::OPUS_SIGNAL_MUSIC;
            }
            opus::OPUS_SET_MAX_BANDWIDTH | opus::OPUS_SET_BANDWIDTH => {
                if let Some(bw) = hot.bandwidth() {
                    arg1 = bw;
                }
            }
            opus::OPUS_SET_COMPLEXITY => {
                arg1 = hot.complexity.min(10) as usize;
            }
            opus::OPUS_SET_LSB_DEPTH => {
                arg1 = hot.lsb_depth.clamp(8, 24) as usize;
            }
            _ => {}
        }
    }

    unsafe { orig_ctl(st, request, arg1, arg2) }
}

unsafe extern "C" fn detour_voice_processing_configure(
    out: *mut u8,
    stage: *mut u8,
    capture_channels: usize,
    sample_rate_enum: u8,
) -> *mut u8 {
    let cfg = reload_config(false);
    if cfg.enabled && !CRITICAL_UPDATE_LOCK.load(Ordering::Relaxed) && !stage.is_null() {
        let prev_67b = unsafe { *stage.add(0x67b) };
        let prev_67e = unsafe { *stage.add(0x67e) };
        if capture_channels >= 2 {
            let mut changed = false;
            if prev_67b == 0 {
                unsafe { *stage.add(0x67b) = 1 };
                changed = true;
            }
            if prev_67e != 0 {
                unsafe { *stage.add(0x67e) = 0 };
                changed = true;
            }
            if changed {
                log_line(&format!(
                    "VoiceProcessingStage::configure: ch={capture_channels} sr_enum={sample_rate_enum} | forced multi_channel_capture=1 collapse_mono=0 (was {prev_67b}/{prev_67e})"
                ));
            }
        } else if prev_67b == 0 {
            log_line(&format!(
                "VoiceProcessingStage::configure: ch={capture_channels} sr_enum={sample_rate_enum} collapse_mono={prev_67e} multi_ch={prev_67b}"
            ));
        }
    }
    let orig: FnVoiceProcConfigure =
        unsafe { core::mem::transmute(ORIG_VOICE_PROC_CONFIGURE.load(Ordering::Acquire)) };
    unsafe { orig(out, stage, capture_channels, sample_rate_enum) }
}

unsafe fn force_capture_stereo_format(this: *mut u8, dir: u8, site: &str) {
    if dir != 0 || this.is_null() {
        return;
    }
    let cfg = reload_config(false);
    if !cfg.enabled || CRITICAL_UPDATE_LOCK.load(Ordering::Relaxed) {
        return;
    }
    let sr_off = CAPTURE_SR_OFF.load(Ordering::Relaxed);
    let ch_off = CAPTURE_CH_OFF.load(Ordering::Relaxed);
    let sr = unsafe { *(this.add(sr_off) as *const u32) };
    let ch_ptr = unsafe { this.add(ch_off) as *mut u16 };
    let prev_ch = unsafe { *ch_ptr };
    if (8_000..=192_000).contains(&sr) && prev_ch == 1 {
        unsafe { *ch_ptr = 2 };
        LAST_CAPTURE_CH.store(2, Ordering::Relaxed);
        log_line(&format!(
            "{site}(capture): forced capture_format channels 1 -> 2 (sr={sr} Hz, off=+{ch_off:#x})"
        ));
    } else {
        LAST_CAPTURE_CH.store(prev_ch as u32, Ordering::Relaxed);
        log_line(&format!(
            "{site}(capture): capture_format sr={sr} Hz ch={prev_ch} (off=+{ch_off:#x})"
        ));
    }
}

unsafe extern "C" fn detour_audio_dev_open(this: *mut u8, dir: u8) {
    unsafe { force_capture_stereo_format(this, dir, "AudioDeviceManager::open_device") };
    let orig: FnAudioDevOpen =
        unsafe { core::mem::transmute(ORIG_AUDIO_DEV_OPEN.load(Ordering::Acquire)) };
    unsafe { orig(this, dir) };
}

unsafe extern "C" fn detour_audio_dev_reopen(
    this: *mut u8,
    dir: u8,
    a3: usize,
    a4: usize,
) {
    unsafe { force_capture_stereo_format(this, dir, "AudioDeviceManager::reopen_device") };
    let orig: FnAudioDevReopen =
        unsafe { core::mem::transmute(ORIG_AUDIO_DEV_REOPEN.load(Ordering::Acquire)) };
    unsafe { orig(this, dir, a3, a4) };
}

#[inline]
fn stereo_metrics(interleaved: &[f32]) -> (f32, f32, f32) {
    let mut peak_l = 0.0f32;
    let mut peak_r = 0.0f32;
    let mut peak_diff = 0.0f32;
    for chunk in interleaved.chunks_exact(2) {
        let l = chunk[0];
        let r = chunk[1];
        let al = l.abs();
        let ar = r.abs();
        let d = (l - r).abs();
        if al > peak_l {
            peak_l = al;
        }
        if ar > peak_r {
            peak_r = ar;
        }
        if d > peak_diff {
            peak_diff = d;
        }
    }
    (peak_l, peak_r, peak_diff)
}

unsafe extern "C" fn detour_apm_process_capture(
    out: *mut u8,
    apm: *mut u8,
    samples_ptr: *mut f32,
    samples_len: usize,
    meta: *const u8,
) -> *mut u8 {
    let orig: FnApmProcessCapture =
        unsafe { core::mem::transmute(ORIG_APM_PROCESS_CAPTURE.load(Ordering::Acquire)) };

    let hot = HotConfig::load();
    if !hot.enabled || apm.is_null() || samples_ptr.is_null() {
        return unsafe { orig(out, apm, samples_ptr, samples_len, meta) };
    }

    let capture_ch = unsafe { *(apm.add(0x488) as *const usize) };
    let is_stereo_buf = samples_len == 960 || samples_len == 1920;
    let effective_ch = if is_stereo_buf { 2 } else { capture_ch as u32 };
    LAST_CAPTURE_CH.store(effective_ch, Ordering::Relaxed);

    let frame_idx = APM_FRAME_COUNTER.fetch_add(1, Ordering::Relaxed);
    let mut raw_stereo = [0.0f32; 1920];
    let guard_stereo = hot.apm_stereo_guard && is_stereo_buf;
    let mut in_metrics = (0.0f32, 0.0f32, 0.0f32);

    if guard_stereo {
        let slice = unsafe { core::slice::from_raw_parts(samples_ptr, samples_len) };
        raw_stereo[..samples_len].copy_from_slice(slice);
        in_metrics = stereo_metrics(&raw_stereo[..samples_len]);
    }

    let ret = unsafe { orig(out, apm, samples_ptr, samples_len, meta) };

    let mut out_metrics = (0.0f32, 0.0f32, 0.0f32);
    let mut restored = false;

    if guard_stereo {
        let out_slice = unsafe { core::slice::from_raw_parts_mut(samples_ptr, samples_len) };
        out_metrics = stereo_metrics(out_slice);
        if in_metrics.2 > 1e-5
            && out_metrics.2 < in_metrics.2 * 0.05
            && (out_metrics.0 > 1e-5 || out_metrics.1 > 1e-5)
        {
            out_slice.copy_from_slice(&raw_stereo[..samples_len]);
            restored = true;
            APM_RESTORED_COUNT.fetch_add(1, Ordering::Relaxed);
        }
    }

    if (frame_idx == 0 && effective_ch != 2) || (hot.verbose_stats && frame_idx % 300 == 0) {
        let restored_total = APM_RESTORED_COUNT.load(Ordering::Relaxed);
        if effective_ch != 2 {
            log_line(&format!(
                "APM [frame={frame_idx}]: WARNING capture_ch={capture_ch} len={samples_len} (Windows capture device is MONO; set to 2-channel 48000 Hz in Windows Sound Settings)"
            ));
        } else {
            log_line(&format!(
                "APM [frame={frame_idx}]: ch=2 (apm_ch={capture_ch}) len={samples_len} | in(L={:.4} R={:.4} diff={:.4}) out(L={:.4} R={:.4} diff={:.4}) restored_now={restored} total_restored={restored_total}",
                in_metrics.0, in_metrics.1, in_metrics.2,
                out_metrics.0, out_metrics.1, out_metrics.2
            ));
        }
    }

    ret
}

unsafe extern "C" fn detour_opus_encode_float(
    st: *mut c_void,
    pcm: *const f32,
    frame_size: i32,
    data: *mut u8,
    max_data_bytes: i32,
) -> i32 {
    let orig: FnOpusEncodeFloat =
        unsafe { core::mem::transmute(ORIG_OPUS_ENCODE_FLOAT.load(Ordering::Acquire)) };

    let tracked = is_tracked_stereo_encoder(st);
    let hot = HotConfig::load();

    if tracked {
        let cfg_gen = CONFIG_GEN.load(Ordering::Acquire);
        if cfg_gen != LAST_APPLIED_GEN.load(Ordering::Relaxed) {
            LAST_APPLIED_GEN.store(cfg_gen, Ordering::Release);
            let orig_ctl_addr = ORIG_OPUS_ENCODER_CTL.load(Ordering::Acquire);
            if orig_ctl_addr != 0 {
                let ctl: FnOpusEncoderCtl = unsafe { core::mem::transmute(orig_ctl_addr) };
                let applied = unsafe { apply_opus_ctls(ctl, st, &hot) };
                log_line(&format!("Live Opus update (mid-call): {applied}"));
            }
        }
    }

    let mut metrics = (0.0f32, 0.0f32, 0.0f32);
    let mut frame_idx = 0u64;
    let mut boosted_buf = [0.0f32; 5760];
    let mut effective_pcm = pcm;
    let mut clipped_any = false;

    if tracked && !pcm.is_null() && frame_size > 0 && frame_size <= 2880 {
        frame_idx = OPUS_FRAME_COUNTER.fetch_add(1, Ordering::Relaxed);
        let frames = frame_size as usize;
        let sample_count = frames * 2;
        let src = unsafe { core::slice::from_raw_parts(pcm, sample_count) };
        let target_gain = f32::from_bits(GAIN_MULT_BITS.load(Ordering::Relaxed));
        let prev_gain = f32::from_bits(LAST_APPLIED_GAIN_BITS.load(Ordering::Relaxed));
        let ramping = (target_gain - prev_gain).abs() > 1e-4;

        boosted_buf[..sample_count].copy_from_slice(src);
        let voiced = apply_voice(st as usize, &mut boosted_buf[..sample_count], hot.enabled);

        let active_samples: &[f32] = if voiced || ramping || (target_gain - 1.0).abs() > 1e-4 {
            let step = if ramping {
                (target_gain - prev_gain) / (frames as f32)
            } else {
                0.0
            };
            let mut g = if ramping { prev_gain } else { target_gain };
            for i in 0..frames {
                g += step;
                let (l, cl) = soft_limit(boosted_buf[i * 2] * g);
                let (r, cr) = soft_limit(boosted_buf[i * 2 + 1] * g);
                boosted_buf[i * 2] = l;
                boosted_buf[i * 2 + 1] = r;
                if cl || cr {
                    clipped_any = true;
                }
            }
            if ramping {
                LAST_APPLIED_GAIN_BITS.store(target_gain.to_bits(), Ordering::Relaxed);
            }
            effective_pcm = boosted_buf.as_ptr();
            &boosted_buf[..sample_count]
        } else {
            src
        };

        metrics = stereo_metrics(active_samples);
        LAST_PEAK_L.store(metrics.0.to_bits(), Ordering::Relaxed);
        LAST_PEAK_R.store(metrics.1.to_bits(), Ordering::Relaxed);
        let peak_max = metrics.0.max(metrics.1);
        if peak_max > 2e-4 {
            let is_stereo = metrics.2 > 1e-4 || metrics.2 > peak_max * 0.02;
            LAST_TRUE_STEREO.store(is_stereo, Ordering::Relaxed);
        }
    }

    let nbytes = unsafe { orig(st, effective_pcm, frame_size, data, max_data_bytes) };

    if tracked && nbytes > 0 && !data.is_null() {
        let now = unsafe { GetTickCount64() };
        let toc = unsafe { *data };
        LAST_FRAME_BYTES.store(nbytes as u32, Ordering::Relaxed);
        LAST_TOC.store(toc as u32, Ordering::Relaxed);
        LAST_ENCODE_TICK.store(now, Ordering::Release);
        if clipped_any {
            LAST_CLIP_TICK.store(now, Ordering::Release);
        }

        if frame_idx == 0 || (frame_idx % 150 == 0 && hot.verbose_stats) {
            let toc_stereo = (toc & 0x04) != 0;
            let toc_cfg = toc >> 3;
            let peak_max = metrics.0.max(metrics.1);
            let verdict = if peak_max <= 2e-4 {
                "SILENCE"
            } else if metrics.2 > 1e-4 || metrics.2 > peak_max * 0.02 {
                "TRUE STEREO (L!=R)"
            } else {
                "DUAL-MONO (L==R)"
            };
            log_line(&format!(
                "opus_encode_float [stats]: frame={frame_size} bytes={nbytes} toc={toc:#04x} (stereo={toc_stereo} cfg={toc_cfg}) | peakL={:.4} peakR={:.4} diffLR={:.4} -> {verdict}",
                metrics.0, metrics.1, metrics.2
            ));
        }
    }

    nbytes
}

fn wide_z(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(core::iter::once(0)).collect()
}

unsafe fn is_leetcord_loaded() -> bool {
    let w1 = wide_z("leetcord_hook.dll");
    let w2 = wide_z("leetcord_hook_v2.dll");
    unsafe { !GetModuleHandleW(w1.as_ptr()).is_null() || !GetModuleHandleW(w2.as_ptr()).is_null() }
}

unsafe fn scan_module_stereo(base: *const u8) -> Option<(usize, usize, ResolvedStereo)> {
    if base.is_null() {
        return None;
    }
    let header = unsafe { core::slice::from_raw_parts(base, 4096) };
    let text = parse_pe64_text(header)?;
    let text_len = text.virtual_size.min(text.raw_size);
    if text_len < 0x1000 {
        return None;
    }
    let text_slice = unsafe { core::slice::from_raw_parts(base.add(text.rva), text_len) };
    let resolved = resolve_stereo_hooks(text_slice, text.rva);
    Some((text.rva, text_len, resolved))
}

unsafe fn locate_audio_module() -> Option<(&'static str, *const u8, usize, usize, ResolvedStereo)> {
    let media_core_w = wide_z("discord_media_core.dll");

    let mc = unsafe { GetModuleHandleW(media_core_w.as_ptr()) } as *const u8;
    if !mc.is_null() {
        if let Some((rva, len, res)) = unsafe { scan_module_stereo(mc) } {
            if res.resolved_count() > 0 {
                return Some(("discord_media_core.dll", mc, rva, len, res));
            }
            if unsafe { is_leetcord_loaded() } {
                HOOK_CONFLICT.store(true, Ordering::Release);
                log_line("WARNING: leetcord_hook.dll is already loaded and hooked discord_media_core.dll - skipping duplicate stereo hooks.");
                return None;
            }
        }
    }

    let host = unsafe { GetModuleHandleW(core::ptr::null()) } as *const u8;
    if !host.is_null() {
        if let Some((rva, len, res)) = unsafe { scan_module_stereo(host) } {
            if res.opus_encoder_new.is_some() || res.conn_set_codecs.is_some() {
                return Some(("host module", host, rva, len, res));
            }
        }
    }

    WAITING_FOR_MEDIA.store(true, Ordering::Release);
    log_line("Waiting for discord_media_core.dll to load (loads on first voice join / settings open)...");
    let mut ticks: u32 = 0;
    while !SHUTDOWN_REQUESTED.load(Ordering::Acquire) {
        let sleep_ms = if ticks < 40 { 250 } else { 500 };
        unsafe { Sleep(sleep_ms) };
        ticks = ticks.saturating_add(1);
        let mc = unsafe { GetModuleHandleW(media_core_w.as_ptr()) } as *const u8;
        if !mc.is_null() {
            unsafe { Sleep(100) };
            WAITING_FOR_MEDIA.store(false, Ordering::Release);
            if let Some((rva, len, res)) = unsafe { scan_module_stereo(mc) } {
                if res.resolved_count() > 0 {
                    return Some(("discord_media_core.dll", mc, rva, len, res));
                }
                if unsafe { is_leetcord_loaded() } {
                    HOOK_CONFLICT.store(true, Ordering::Release);
                    log_line("WARNING: leetcord_hook.dll already hooked discord_media_core.dll - skipping duplicate hooks.");
                    return None;
                }
            }
            return None;
        }
    }
    WAITING_FOR_MEDIA.store(false, Ordering::Release);
    None
}

unsafe extern "system" fn init_thread(_param: *mut c_void) -> DWORD {
    if HOOKS_INSTALLED.swap(true, Ordering::AcqRel) {
        return 0;
    }

    let hmod = DLL_HANDLE.load(Ordering::Acquire) as HMODULE;
    let dir = init_dll_dir(hmod);
    let _ = DLL_DIR.set(dir);
    rotate_log_if_large();

    let cfg = reload_config(true);
    log_line(&format!(
        "=== purify_hook v{} initialized | enabled={} bitrate={} gain={:+}dB cbr={} celt={} music={} fullband={} disable_dtx={} comp={} lsb={} {} ui={} ===",
        updater::APP_VERSION,
        cfg.enabled,
        cfg.bitrate_kbps as u32 * 1000,
        cfg.gain_db,
        cfg.cbr,
        cfg.force_celt,
        cfg.music_signal,
        cfg.fullband,
        cfg.disable_dtx,
        cfg.complexity,
        cfg.lsb_depth,
        voice_text(&cfg),
        cfg.ui_enabled
    ));

    if cfg.ui_enabled {
        ui::start_ui_thread(hmod);
        log_line("Overlay UI active (click pill to expand, Alt+Shift+S to hide/show).");
    }

    unsafe {
        let h_upd = CreateThread(
            core::ptr::null_mut(),
            0,
            update_check_thread,
            core::ptr::null_mut(),
            0,
            core::ptr::null_mut(),
        );
        if !h_upd.is_null() {
            CloseHandle(h_upd);
        }
    }

    let Some((mod_label, base, text_rva, text_len, resolved)) = (unsafe { locate_audio_module() }) else {
        if !SHUTDOWN_REQUESTED.load(Ordering::Acquire) && !HOOK_CONFLICT.load(Ordering::Acquire) {
            log_line("ERROR: audio hooks could not be resolved in discord_media_core.dll or host module");
        }
        return 1;
    };

    CAPTURE_SR_OFF.store(resolved.capture_sr_off, Ordering::Release);
    CAPTURE_CH_OFF.store(resolved.capture_ch_off, Ordering::Release);
    log_line(&format!(
        "Audio engine in {mod_label} base={base:?} .text rva={text_rva:#x} len={text_len:#x} | capture_fmt=+{:#x}/+{:#x}",
        resolved.capture_sr_off, resolved.capture_ch_off
    ));

    let mut installed = Vec::new();
    let specs: &[(&str, Option<usize>, usize, &AtomicUsize)] = &[
        (
            "opus_encoder_ctl",
            resolved.opus_encoder_ctl,
            detour_opus_encoder_ctl as *const () as usize,
            &ORIG_OPUS_ENCODER_CTL,
        ),
        (
            "opus_encode_float",
            resolved.opus_encode_float,
            detour_opus_encode_float as *const () as usize,
            &ORIG_OPUS_ENCODE_FLOAT,
        ),
        (
            "opus_encoder_create",
            resolved.opus_encoder_create,
            detour_opus_encoder_create as *const () as usize,
            &ORIG_OPUS_ENCODER_CREATE,
        ),
        (
            "OpusEncoder::new",
            resolved.opus_encoder_new,
            detour_opus_encoder_new as *const () as usize,
            &ORIG_OPUS_ENCODER_NEW,
        ),
        (
            "Conn::set_codecs",
            resolved.conn_set_codecs,
            detour_conn_set_codecs as *const () as usize,
            &ORIG_CONN_SET_CODECS,
        ),
        (
            "VoiceProcessingStage::configure",
            resolved.voice_proc_configure,
            detour_voice_processing_configure as *const () as usize,
            &ORIG_VOICE_PROC_CONFIGURE,
        ),
        (
            "AudioProcessing::process_capture",
            resolved.apm_process_capture,
            detour_apm_process_capture as *const () as usize,
            &ORIG_APM_PROCESS_CAPTURE,
        ),
        (
            "AudioDeviceManager::open_device",
            resolved.audio_dev_open,
            detour_audio_dev_open as *const () as usize,
            &ORIG_AUDIO_DEV_OPEN,
        ),
        (
            "AudioDeviceManager::reopen_device",
            resolved.audio_dev_reopen,
            detour_audio_dev_reopen as *const () as usize,
            &ORIG_AUDIO_DEV_REOPEN,
        ),
    ];

    for (name, rva_opt, detour_addr, orig_slot) in specs {
        let Some(rva) = *rva_opt else {
            log_line(&format!("ERROR: failed to resolve {name} in {mod_label}"));
            continue;
        };
        let target = unsafe { base.add(rva) as *mut u8 };
        let prologue = unsafe { core::slice::from_raw_parts(target, 32) };
        let Some(stolen_len) = calc_stolen_len(prologue) else {
            log_line(&format!(
                "ERROR: unsupported prologue for {name} @ rva={rva:#x}"
            ));
            continue;
        };
        match unsafe { InlineHook::install(target, *detour_addr, stolen_len, orig_slot) } {
            Ok(hook) => {
                log_line(&format!(
                    "Hooked {name:32} @ {target:?} (rva={rva:#x}, stolen={stolen_len}B)"
                ));
                installed.push(hook);
            }
            Err(e) => {
                log_line(&format!("ERROR: failed to hook {name}: {e}"));
            }
        }
    }

    let count = installed.len();
    HOOKS_ACTIVE_COUNT.store(count as u32, Ordering::Release);
    let _ = INSTALLED_HOOKS.set(Mutex::new(installed));

    log_line(&format!(
        "Ready: {count}/{} hooks active in {mod_label}. Join or rejoin a voice channel to activate stereo.",
        specs.len()
    ));
    0
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllMain(
    hinst_dll: HMODULE,
    fdw_reason: DWORD,
    _lpv_reserved: *mut c_void,
) -> BOOL {
    match fdw_reason {
        DLL_PROCESS_ATTACH => {
            DLL_HANDLE.store(hinst_dll as usize, Ordering::Release);
            unsafe {
                DisableThreadLibraryCalls(hinst_dll);
                let h = CreateThread(
                    core::ptr::null_mut(),
                    0,
                    init_thread,
                    core::ptr::null_mut(),
                    0,
                    core::ptr::null_mut(),
                );
                if !h.is_null() {
                    CloseHandle(h);
                }
            }
        }
        DLL_PROCESS_DETACH => {
            SHUTDOWN_REQUESTED.store(true, Ordering::Release);
            ui::stop_ui_thread();
            if let Some(lock) = INSTALLED_HOOKS.get() {
                if let Ok(hooks) = lock.lock() {
                    for h in hooks.iter().rev() {
                        unsafe { h.restore() };
                    }
                }
            }
        }
        _ => {}
    }
    TRUE
}

#[cfg(test)]
mod tests {
    use super::*;

    static SENT: Mutex<Vec<f32>> = Mutex::new(Vec::new());

    unsafe extern "C" fn capture_encode(
        _st: *mut c_void,
        pcm: *const f32,
        frame_size: i32,
        data: *mut u8,
        _max: i32,
    ) -> i32 {
        let pcm = unsafe { core::slice::from_raw_parts(pcm, frame_size as usize * 2) };
        SENT.lock().unwrap().extend_from_slice(pcm);
        unsafe { *data = 0xFC };
        1
    }

    fn send_mono_call(frames: usize) -> (Vec<f32>, Vec<f32>) {
        let st = 0x1234_5678usize as *mut c_void;
        track_stereo_encoder(st);
        let src: Vec<f32> = (0..frames * 960)
            .flat_map(|i| [((i as f32) * 0.11).sin() * 0.3 + ((i as f32) * 0.27).sin() * 0.2; 2])
            .collect();
        let mut packet = [0u8; 1500];
        SENT.lock().unwrap().clear();
        for frame in src.chunks(1920) {
            let n = unsafe {
                detour_opus_encode_float(st, frame.as_ptr(), 960, packet.as_mut_ptr(), 1500)
            };
            assert_eq!(n, 1);
        }
        (src, SENT.lock().unwrap().clone())
    }

    #[test]
    fn stereo_voice_reaches_the_encoder() {
        ORIG_OPUS_ENCODE_FLOAT.store(
            capture_encode as FnOpusEncodeFloat as usize,
            Ordering::Release,
        );
        let mut cfg = StereoConfig::default();
        publish_hot_config(&cfg);
        let (src, sent) = send_mono_call(10);
        assert_eq!(src, sent);
        assert!(!LAST_TRUE_STEREO.load(Ordering::Relaxed));

        cfg.stereo_voice = true;
        publish_hot_config(&cfg);
        let (src, sent) = send_mono_call(10);
        assert!(stereo_metrics(&sent).2 > 0.05);
        assert!(LAST_TRUE_STEREO.load(Ordering::Relaxed));
        for (a, b) in src.chunks_exact(2).zip(sent.chunks_exact(2)) {
            assert!((a[0] - (b[0] + b[1]) * 0.5).abs() < 1e-5);
        }

        cfg.gain_db = -6;
        publish_hot_config(&cfg);
        let (src, sent) = send_mono_call(10);
        let (a, b) = (src[9_600], (sent[9_600] + sent[9_601]) * 0.5);
        assert!((b - a * db_to_linear(-6)).abs() < 1e-4);
    }
}
