//! Input while recording the screen.
//!
//! One thread with its own X connection follows the pointer and the clicks
//! (XInput 2 raw events, which reach a client however other programs grab
//! the pointer) and, when asked, the keys. It is used for three things:
//!
//! - a sidecar beside the recording (`NAME.input.json`) with the cursor and
//!   the clicks on the recording's own timeline, so the editor can zoom in
//!   where things happen ("auto zoom");
//! - keys and clicks shown on the screen while recording (`--show-keys`,
//!   `--show-clicks`), drawn in small override-redirect windows that the
//!   pointer passes through, so they are in the recording;
//! - the annotate key (Super+Alt+A by default), grabbed only while recording.
//!
//! Typed text is never written to the sidecar, and on screen it is shown
//! only with `--show-keys all`; the default shows shortcuts (a key with
//! Ctrl, Alt or Super) and keys such as Enter, Esc, Tab and the arrows.
use crate::edit::gfx::{Canvas, Text};
use serde::Serialize;
use std::collections::{HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xinput::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    self, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, ModMask, Rectangle,
    WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

/// Which keys are shown on screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KeysShown {
    Off,
    /// Keys with Ctrl, Alt or Super, and special keys (Enter, Esc, arrows).
    Shortcuts,
    /// Everything, typed text too.
    All,
}

impl KeysShown {
    pub fn parse(value: &str) -> Result<Self, String> {
        match value {
            "off" | "none" | "false" => Ok(Self::Off),
            "shortcuts" | "on" | "true" => Ok(Self::Shortcuts),
            "all" => Ok(Self::All),
            _ => Err(format!("--show-keys takes off, shortcuts or all: {value}")),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Shortcuts => "shortcuts",
            Self::All => "all",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Settings {
    /// The captured part of the root window: x, y, width, height.
    pub area: (i32, i32, u32, u32),
    /// The recorded picture's size.
    pub out: (u32, u32),
    pub keys: KeysShown,
    pub clicks: bool,
    /// Keep the cursor and clicks for the sidecar.
    pub track: bool,
    /// The annotate key, e.g. `super+alt+a`; None grabs nothing.
    pub annotate_key: Option<String>,
}

/// What happened, in wall-clock seconds (UNIX time).
#[derive(Clone, Debug, Default)]
pub struct Log {
    pub cursor: Vec<(f64, i32, i32)>,
    pub clicks: Vec<(f64, i32, i32, u8)>,
    pub keys: Vec<(f64, String)>,
}

pub struct Tracker {
    stop: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<Log>>,
}

impl Tracker {
    /// Start following the input; None when there is nothing to do.
    pub fn start(settings: Settings) -> Option<Tracker> {
        if !settings.track
            && !settings.clicks
            && settings.keys == KeysShown::Off
            && settings.annotate_key.is_none()
        {
            return None;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::Builder::new()
            .name("niruclip-input".into())
            .spawn(move || match run(&settings, &flag) {
                Ok(log) => log,
                Err(error) => {
                    eprintln!("niruclip: input tracking off: {error}");
                    Log::default()
                }
            })
            .ok()?;
        Some(Tracker {
            stop,
            handle: Some(handle),
        })
    }

    /// Stop and hand back what was seen.
    pub fn finish(mut self) -> Log {
        self.stop.store(true, Ordering::SeqCst);
        self.handle
            .take()
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default()
    }
}

impl Drop for Tracker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
    }
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

// ---------------------------------------------------------------------------
// The sidecar
// ---------------------------------------------------------------------------

#[derive(Serialize)]
struct Sidecar {
    schema: u32,
    video: [u32; 2],
    fps: u32,
    cursor: Vec<(f64, i32, i32)>,
    clicks: Vec<(f64, i32, i32, u8)>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    keys: Vec<(f64, String)>,
}

/// A wall-clock time on the recording's own timeline: `spans` are the
/// recorded stretches (start, end) in wall-clock seconds, pauses between
/// them. None for a time outside every stretch.
pub fn timeline(spans: &[(f64, f64)], at: f64) -> Option<f64> {
    let mut before = 0.0;
    for &(a, b) in spans {
        if at >= a && at <= b {
            return Some(before + (at - a));
        }
        before += (b - a).max(0.0);
    }
    None
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// The sidecar's JSON for a log, mapped to the recording's timeline and
/// picture.
pub fn sidecar_json(log: &Log, spans: &[(f64, f64)], settings: &Settings) -> String {
    let (ax, ay, aw, ah) = settings.area;
    let (ow, oh) = settings.out;
    let sx = f64::from(ow) / f64::from(aw.max(1));
    let sy = f64::from(oh) / f64::from(ah.max(1));
    let map = |x: i32, y: i32| {
        (
            (f64::from(x - ax) * sx).round() as i32,
            (f64::from(y - ay) * sy).round() as i32,
        )
    };
    let sidecar = Sidecar {
        schema: 1,
        video: [ow, oh],
        fps: 30,
        cursor: log
            .cursor
            .iter()
            .filter_map(|&(t, x, y)| {
                let (x, y) = map(x, y);
                timeline(spans, t).map(|t| (round3(t), x, y))
            })
            .collect(),
        clicks: log
            .clicks
            .iter()
            .filter_map(|&(t, x, y, b)| {
                let (x, y) = map(x, y);
                timeline(spans, t).map(|t| (round3(t), x, y, b))
            })
            .collect(),
        keys: log
            .keys
            .iter()
            .filter_map(|(t, k)| timeline(spans, *t).map(|t| (round3(t), k.clone())))
            .collect(),
    };
    serde_json::to_string(&sidecar).unwrap_or_default()
}

/// Write the sidecar beside a saved recording (`NAME.input.json`).
pub fn write_sidecar(recording: &Path, log: &Log, spans: &[(f64, f64)], settings: &Settings) {
    if log.cursor.is_empty() && log.clicks.is_empty() {
        return;
    }
    let path = sidecar_path(recording);
    if path.exists() {
        return;
    }
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, sidecar_json(log, spans, settings)).is_ok()
        && std::fs::rename(&tmp, &path).is_err()
    {
        let _ = std::fs::remove_file(&tmp);
    }
}

pub fn sidecar_path(recording: &Path) -> std::path::PathBuf {
    let stem = recording
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "NIRUCLIP".into());
    recording.with_file_name(format!("{stem}.input.json"))
}

// ---------------------------------------------------------------------------
// Keys: keysyms to labels
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Modifier {
    Shift,
    Ctrl,
    Alt,
    Super,
    AltGr,
}

fn modifier(sym: u32) -> Option<Modifier> {
    match sym {
        0xffe1 | 0xffe2 => Some(Modifier::Shift),
        0xffe3 | 0xffe4 => Some(Modifier::Ctrl),
        0xffe7..=0xffea => Some(Modifier::Alt),
        0xffeb..=0xffee => Some(Modifier::Super),
        0xfe03 => Some(Modifier::AltGr),
        _ => None,
    }
}

/// A key's label and whether it is a "special" key (shown even without a
/// modifier in the shortcuts mode). None for keys that are never shown.
pub fn key_label(sym: u32) -> Option<(String, bool)> {
    let special = |s: &str| Some((s.to_string(), true));
    match sym {
        0x20 => special("Space"),
        0x21..=0x7e | 0xa1..=0xff => {
            let ch = char::from_u32(sym)?;
            Some((ch.to_uppercase().collect(), false))
        }
        0xff08 => special("Backspace"),
        0xff09 | 0xfe20 => special("Tab"),
        0xff0d | 0xff8d => special("Enter"),
        0xff1b => special("Esc"),
        0xffff | 0xff9f => special("Del"),
        0xff50 | 0xff95 => special("Home"),
        0xff51 | 0xff96 => special("←"),
        0xff52 | 0xff97 => special("↑"),
        0xff53 | 0xff98 => special("→"),
        0xff54 | 0xff99 => special("↓"),
        0xff55 | 0xff9a => special("PgUp"),
        0xff56 | 0xff9b => special("PgDn"),
        0xff57 | 0xff9c => special("End"),
        0xff63 | 0xff9e => special("Ins"),
        0xff61 => special("Print"),
        0xffbe..=0xffd5 => Some((format!("F{}", sym - 0xffbe + 1), true)),
        _ => None,
    }
}

/// The text of a combination: modifiers in a fixed order, then the key.
fn combo(mods: &[Modifier], key: &str) -> String {
    let mut parts = Vec::new();
    for (m, name) in [
        (Modifier::Ctrl, "Ctrl"),
        (Modifier::Alt, "Alt"),
        (Modifier::AltGr, "AltGr"),
        (Modifier::Super, "Super"),
        (Modifier::Shift, "Shift"),
    ] {
        if mods.contains(&m) {
            parts.push(name);
        }
    }
    parts.push(key);
    parts.join("+")
}

/// What a key press shows, if anything: a combination, or typed text.
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    Combo(String),
    Typed(String),
}

pub fn shown(mods: &[Modifier], sym: u32, typed: Option<char>, mode: KeysShown) -> Option<Shown> {
    if mode == KeysShown::Off || modifier(sym).is_some() {
        return None;
    }
    let (label, special) = key_label(sym)?;
    let command = mods
        .iter()
        .any(|m| matches!(m, Modifier::Ctrl | Modifier::Alt | Modifier::Super));
    if command || special {
        // Shift alone with a special key is a combination (Shift+Tab).
        return Some(Shown::Combo(combo(mods, &label)));
    }
    if mode == KeysShown::All {
        return typed.map(|c| Shown::Typed(c.to_string()));
    }
    None
}

// ---------------------------------------------------------------------------
// The hotkey
// ---------------------------------------------------------------------------

/// `super+alt+a` as an X modifier mask and a keysym.
pub fn parse_hotkey(text: &str) -> Option<(u16, u32)> {
    let mut mask = 0u16;
    let mut sym = None;
    for part in text.split('+').map(str::trim).filter(|p| !p.is_empty()) {
        match part.to_ascii_lowercase().as_str() {
            "super" | "mod4" | "win" => mask |= u16::from(ModMask::M4),
            "alt" | "mod1" => mask |= u16::from(ModMask::M1),
            "ctrl" | "control" => mask |= u16::from(ModMask::CONTROL),
            "shift" => mask |= u16::from(ModMask::SHIFT),
            other => {
                sym = Some(match other {
                    "print" => 0xff61,
                    "space" => 0x20,
                    "return" | "enter" => 0xff0d,
                    "escape" | "esc" => 0xff1b,
                    f if f.starts_with('f') && f.len() > 1 => {
                        let n: u32 = f[1..].parse().ok()?;
                        if !(1..=24).contains(&n) {
                            return None;
                        }
                        0xffbe + n - 1
                    }
                    c if c.chars().count() == 1 => {
                        let ch = c.chars().next()?;
                        if !ch.is_ascii_graphic() {
                            return None;
                        }
                        ch.to_ascii_lowercase() as u32
                    }
                    _ => return None,
                });
            }
        }
    }
    sym.map(|s| (mask, s))
}

/// Keyboard mapping: keycode to keysyms (group 1, levels 1 and 2).
pub(crate) struct Keymap {
    min: u8,
    per: usize,
    syms: Vec<u32>,
}

impl Keymap {
    pub(crate) fn load(c: &RustConnection) -> Option<Self> {
        let setup = c.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let reply = c
            .get_keyboard_mapping(min, max - min + 1)
            .ok()?
            .reply()
            .ok()?;
        Some(Self {
            min,
            per: usize::from(reply.keysyms_per_keycode).max(1),
            syms: reply.keysyms,
        })
    }

    pub(crate) fn sym(&self, code: u32, level: usize) -> u32 {
        let Some(index) = (code as usize).checked_sub(usize::from(self.min)) else {
            return 0;
        };
        let base = index * self.per;
        let level = level.min(self.per - 1);
        let s = self.syms.get(base + level).copied().unwrap_or(0);
        if s == 0 && level > 0 {
            self.syms.get(base).copied().unwrap_or(0)
        } else {
            s
        }
    }

    fn codes(&self, sym: u32) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, chunk) in self.syms.chunks(self.per).enumerate() {
            if chunk.first() == Some(&sym) || (sym < 0x80 && chunk.first() == Some(&(sym ^ 0x20))) {
                out.push(self.min + i as u8);
            }
        }
        out
    }
}

// ---------------------------------------------------------------------------
// The overlay windows
// ---------------------------------------------------------------------------

struct Overlay {
    win: u32,
    gc: u32,
    depth: u8,
    w: i32,
    h: i32,
    mapped: bool,
}

#[allow(clippy::too_many_arguments)]
fn overlay_window(
    c: &RustConnection,
    root: u32,
    depth: u8,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    colour: u32,
) -> Option<Overlay> {
    let win = c.generate_id().ok()?;
    c.create_window(
        depth,
        win,
        root,
        x as i16,
        y as i16,
        w.max(1) as u16,
        h.max(1) as u16,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(colour)
            .event_mask(EventMask::EXPOSURE),
    )
    .ok()?;
    let _ = c.change_property8(
        xproto::PropMode::REPLACE,
        win,
        xproto::AtomEnum::WM_CLASS,
        xproto::AtomEnum::STRING,
        b"niruclip-input\0niruclip-input\0",
    );
    // The pointer passes through: an empty input shape.
    let _ = c.shape_rectangles(
        shape::SO::SET,
        shape::SK::INPUT,
        xproto::ClipOrdering::UNSORTED,
        win,
        0,
        0,
        &[],
    );
    let gc = c.generate_id().ok()?;
    c.create_gc(gc, win, &CreateGCAux::new()).ok()?;
    Some(Overlay {
        win,
        gc,
        depth,
        w,
        h,
        mapped: false,
    })
}

/// Rows of a rounded rectangle as rectangles, for a window shape.
pub fn rounded_rects(w: i32, h: i32, r: i32) -> Vec<Rectangle> {
    let r = r.clamp(0, w.min(h) / 2);
    let mut rects = Vec::new();
    for y in 0..r {
        let dy = f64::from(r) - f64::from(y) - 0.5;
        let inset = (f64::from(r) - (f64::from(r * r) - dy * dy).max(0.0).sqrt()).round() as i32;
        let width = (w - 2 * inset).max(0) as u16;
        rects.push(Rectangle {
            x: inset as i16,
            y: y as i16,
            width,
            height: 1,
        });
        rects.push(Rectangle {
            x: inset as i16,
            y: (h - 1 - y) as i16,
            width,
            height: 1,
        });
    }
    rects.push(Rectangle {
        x: 0,
        y: r as i16,
        width: w as u16,
        height: (h - 2 * r).max(0) as u16,
    });
    rects
}

/// Rows of a ring (outer radius `r`, thickness `t`) in a 2r square.
pub fn ring_rects(r: i32, t: i32) -> Vec<Rectangle> {
    let mut rects = Vec::new();
    let inner = (r - t).max(0);
    for y in 0..2 * r {
        let dy = f64::from(y) + 0.5 - f64::from(r);
        let outer = (f64::from(r * r) - dy * dy).max(0.0).sqrt();
        if outer <= 0.0 {
            continue;
        }
        let ox = (f64::from(r) - outer).round() as i32;
        let ow = 2 * (r - ox);
        let inside = f64::from(inner * inner) - dy * dy;
        if inside <= 0.0 {
            rects.push(Rectangle {
                x: ox as i16,
                y: y as i16,
                width: ow.max(0) as u16,
                height: 1,
            });
        } else {
            let ix = (f64::from(r) - inside.sqrt()).round() as i32;
            let left = (ix - ox).max(1);
            rects.push(Rectangle {
                x: ox as i16,
                y: y as i16,
                width: left as u16,
                height: 1,
            });
            rects.push(Rectangle {
                x: (2 * r - ix) as i16,
                y: y as i16,
                width: left as u16,
                height: 1,
            });
        }
    }
    rects
}

struct Keys {
    overlay: Option<Overlay>,
    text: Option<Text>,
    entries: VecDeque<(String, u32)>,
    last: Instant,
    size: u32,
}

const KEYS_KEPT: usize = 4;
const KEYS_SHOWN_FOR: Duration = Duration::from_millis(1800);

impl Keys {
    fn push(&mut self, shown: Shown) {
        match shown {
            Shown::Combo(text) => match self.entries.back_mut() {
                Some((last, n)) if *last == text => *n += 1,
                _ => self.entries.push_back((text, 1)),
            },
            Shown::Typed(ch) => {
                let fresh = self.last.elapsed() > KEYS_SHOWN_FOR;
                match self.entries.back_mut() {
                    Some((last, 0)) if !fresh && last.chars().count() < 24 => last.push_str(&ch),
                    _ => self.entries.push_back((ch, 0)),
                }
            }
        }
        while self.entries.len() > KEYS_KEPT {
            self.entries.pop_front();
        }
        self.last = Instant::now();
    }

    fn line(&self) -> String {
        self.entries
            .iter()
            .map(|(t, n)| {
                if *n > 1 {
                    format!("{t} ×{n}")
                } else {
                    t.clone()
                }
            })
            .collect::<Vec<_>>()
            .join("   ")
    }
}

// ---------------------------------------------------------------------------
// The thread
// ---------------------------------------------------------------------------

fn run(settings: &Settings, stop: &AtomicBool) -> Result<Log, String> {
    let (c, screen) = x11rb::connect(None).map_err(|e| format!("no X display: {e}"))?;
    let root = c.setup().roots[screen].root;
    let depth = c.setup().roots[screen].root_depth;
    let theme = crate::edit::Theme::load();
    let xi = c
        .xinput_xi_query_version(2, 0)
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|e| format!("XInput 2 is missing: {e}"))?;
    if xi.major_version < 2 {
        return Err("XInput 2 is missing".into());
    }
    let mut mask = xinput::XIEventMask::RAW_BUTTON_PRESS;
    if settings.keys != KeysShown::Off {
        mask = mask | xinput::XIEventMask::RAW_KEY_PRESS | xinput::XIEventMask::RAW_KEY_RELEASE;
    }
    c.xinput_xi_select_events(
        root,
        &[xinput::EventMask {
            deviceid: 1, // every master device
            mask: vec![mask],
        }],
    )
    .map_err(|e| e.to_string())?;
    let keymap = Keymap::load(&c);
    // The annotate key, grabbed only while recording.
    let mut hotkey: Option<(u16, Vec<u8>)> = None;
    if let (Some(text), Some(map)) = (&settings.annotate_key, &keymap) {
        if let Some((mods, sym)) = parse_hotkey(text) {
            let codes = map.codes(sym);
            let lock = u16::from(ModMask::LOCK);
            let num = u16::from(ModMask::M2);
            for code in &codes {
                for extra in [0, lock, num, lock | num] {
                    let _ = c.grab_key(
                        false,
                        root,
                        (mods | extra).into(),
                        *code,
                        xproto::GrabMode::ASYNC,
                        xproto::GrabMode::ASYNC,
                    );
                }
            }
            hotkey = Some((mods, codes));
        }
    }
    let _ = c.flush();

    let (ax, ay, aw, ah) = settings.area;
    let mut log = Log::default();
    let mut held: HashMap<u32, Modifier> = HashMap::new();
    let scale = (f64::from(ah) / 1080.0).clamp(0.6, 3.0);
    let mut keys = Keys {
        overlay: None,
        text: None,
        entries: VecDeque::new(),
        last: Instant::now(),
        size: ((30.0 * scale).round() as u32).max(14),
    };
    let ring_r = (30.0 * scale).round() as i32;
    let mut ring: Option<(Overlay, Instant)> = None;
    let mut last_pointer: Option<(i32, i32)> = None;
    let mut next_sample = Instant::now();
    let mut keys_dirty = false;
    while !stop.load(Ordering::SeqCst) {
        while let Ok(Some(event)) = c.poll_for_event() {
            match event {
                Event::XinputRawButtonPress(e) => {
                    let button = e.detail;
                    if !(1..=3).contains(&button) {
                        continue;
                    }
                    let Some((x, y)) = pointer(&c, root) else {
                        continue;
                    };
                    let t = now();
                    if settings.track {
                        log.clicks.push((t, x, y, button as u8));
                    }
                    if settings.clicks {
                        let colour = if button == 3 {
                            theme.warning
                        } else {
                            theme.accent
                        };
                        if let Some((old, _)) = ring.take() {
                            let _ = c.destroy_window(old.win);
                        }
                        if let Some(mut o) = overlay_window(
                            &c,
                            root,
                            depth,
                            x - ring_r,
                            y - ring_r,
                            2 * ring_r,
                            2 * ring_r,
                            colour,
                        ) {
                            let _ = c.shape_rectangles(
                                shape::SO::SET,
                                shape::SK::BOUNDING,
                                xproto::ClipOrdering::UNSORTED,
                                o.win,
                                0,
                                0,
                                &ring_rects(ring_r, (ring_r / 4).max(4)),
                            );
                            let _ = c.map_window(o.win);
                            o.mapped = true;
                            ring = Some((o, Instant::now()));
                        }
                        let _ = c.flush();
                    }
                }
                Event::XinputRawKeyPress(e) => {
                    let Some(map) = &keymap else { continue };
                    let sym = map.sym(e.detail, 0);
                    if let Some(m) = modifier(sym) {
                        held.insert(e.detail, m);
                        continue;
                    }
                    let mods: Vec<Modifier> = held.values().copied().collect();
                    if let Some((hmods, codes)) = &hotkey {
                        let hm = modifiers_mask(&mods);
                        if codes.contains(&(e.detail as u8)) && hm == *hmods {
                            continue;
                        }
                    }
                    let shifted = mods.contains(&Modifier::Shift);
                    let typed = char::from_u32(map.sym(e.detail, usize::from(shifted)))
                        .filter(|c| !c.is_control());
                    if let Some(s) = shown(&mods, sym, typed, settings.keys) {
                        if let Shown::Combo(text) = &s {
                            log.keys.push((now(), text.clone()));
                        }
                        keys.push(s);
                        keys_dirty = true;
                    }
                }
                Event::XinputRawKeyRelease(e) => {
                    held.remove(&e.detail);
                }
                Event::KeyPress(e) => {
                    if let Some((_, codes)) = &hotkey {
                        if codes.contains(&e.detail) {
                            spawn_annotate();
                        }
                    }
                }
                Event::Expose(e) if keys.overlay.as_ref().map(|o| o.win) == Some(e.window) => {
                    keys_dirty = true;
                }
                _ => {}
            }
        }
        let now_i = Instant::now();
        if now_i >= next_sample {
            next_sample = now_i + Duration::from_millis(50);
            if settings.track {
                if let Some(p) = pointer(&c, root) {
                    if last_pointer != Some(p) {
                        last_pointer = Some(p);
                        log.cursor.push((now(), p.0, p.1));
                    }
                }
            }
        }
        if let Some((o, since)) = &ring {
            if since.elapsed() > Duration::from_millis(380) {
                let _ = c.destroy_window(o.win);
                ring = None;
                let _ = c.flush();
            }
        }
        if keys_dirty {
            keys_dirty = false;
            draw_keys(&c, root, depth, &theme, &mut keys, (ax, ay, aw, ah));
        } else if keys.overlay.as_ref().is_some_and(|o| o.mapped)
            && keys.last.elapsed() > KEYS_SHOWN_FOR
        {
            if let Some(o) = keys.overlay.as_mut() {
                let _ = c.unmap_window(o.win);
                o.mapped = false;
            }
            keys.entries.clear();
            let _ = c.flush();
        }
        std::thread::sleep(Duration::from_millis(12));
    }
    if let Some((o, _)) = ring.take() {
        let _ = c.destroy_window(o.win);
    }
    if let Some(o) = keys.overlay.take() {
        let _ = c.destroy_window(o.win);
    }
    if let Some((mods, codes)) = &hotkey {
        let lock = u16::from(ModMask::LOCK);
        let num = u16::from(ModMask::M2);
        for code in codes {
            for extra in [0, lock, num, lock | num] {
                let _ = c.ungrab_key(*code, root, (mods | extra).into());
            }
        }
    }
    let _ = c.flush();
    Ok(log)
}

/// A key grabbed for as long as a process wants it (the replay buffer's
/// save key); `pressed` turns true at each press.
pub struct Hotkey {
    pub pressed: Arc<AtomicBool>,
}

pub fn hotkey_thread(key: &str, stop: Arc<AtomicBool>) -> Option<Hotkey> {
    let (mods, sym) = parse_hotkey(key)?;
    let pressed = Arc::new(AtomicBool::new(false));
    let flag = pressed.clone();
    std::thread::Builder::new()
        .name("niruclip-hotkey".into())
        .spawn(move || {
            let Ok((c, screen)) = x11rb::connect(None) else {
                return;
            };
            let root = c.setup().roots[screen].root;
            let Some(map) = Keymap::load(&c) else {
                return;
            };
            let codes = map.codes(sym);
            let lock = u16::from(ModMask::LOCK);
            let num = u16::from(ModMask::M2);
            for code in &codes {
                for extra in [0, lock, num, lock | num] {
                    let _ = c.grab_key(
                        false,
                        root,
                        (mods | extra).into(),
                        *code,
                        xproto::GrabMode::ASYNC,
                        xproto::GrabMode::ASYNC,
                    );
                }
            }
            let _ = c.flush();
            while !stop.load(Ordering::SeqCst) {
                while let Ok(Some(event)) = c.poll_for_event() {
                    if let Event::KeyPress(e) = event {
                        if codes.contains(&e.detail) {
                            flag.store(true, Ordering::SeqCst);
                        }
                    }
                }
                std::thread::sleep(Duration::from_millis(30));
            }
            for code in &codes {
                for extra in [0, lock, num, lock | num] {
                    let _ = c.ungrab_key(*code, root, (mods | extra).into());
                }
            }
            let _ = c.flush();
        })
        .ok()?;
    Some(Hotkey { pressed })
}

fn modifiers_mask(mods: &[Modifier]) -> u16 {
    let mut m = 0u16;
    for x in mods {
        m |= match x {
            Modifier::Shift => u16::from(ModMask::SHIFT),
            Modifier::Ctrl => u16::from(ModMask::CONTROL),
            Modifier::Alt => u16::from(ModMask::M1),
            Modifier::Super => u16::from(ModMask::M4),
            Modifier::AltGr => 0,
        };
    }
    m
}

fn pointer(c: &RustConnection, root: u32) -> Option<(i32, i32)> {
    let r = c.query_pointer(root).ok()?.reply().ok()?;
    Some((i32::from(r.root_x), i32::from(r.root_y)))
}

fn spawn_annotate() {
    let exe = std::env::current_exe().unwrap_or_else(|_| "niruclip".into());
    let mut cmd = std::process::Command::new(exe);
    cmd.arg("--annotate")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    {
        use std::os::unix::process::CommandExt;
        // Its own session: it outlives nothing it should not, and a stop of
        // the recording does not take the drawing away mid-stroke.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    if let Ok(mut child) = cmd.spawn() {
        std::thread::spawn(move || {
            let _ = child.wait();
        });
    }
}

fn draw_keys(
    c: &RustConnection,
    root: u32,
    depth: u8,
    theme: &crate::edit::Theme,
    keys: &mut Keys,
    area: (i32, i32, u32, u32),
) {
    let line = keys.line();
    if line.is_empty() {
        return;
    }
    if keys.text.is_none() {
        let path = crate::edit::gfx::font_path(None);
        keys.text = Text::new(path.as_deref()).ok();
    }
    let Some(text) = keys.text.as_mut() else {
        return;
    };
    let size = keys.size;
    let pad_x = (size as i32 * 7) / 10;
    let pad_y = (size as i32 * 4) / 10;
    let tw = text.width(&line, size);
    let w = (tw + 2 * pad_x).min(area.2 as i32 - 20);
    let h = size as i32 + 2 * pad_y + size as i32 / 4;
    let x = area.0 + (area.2 as i32 - w) / 2;
    let y = area.1 + area.3 as i32 - h - (area.3 as i32 / 12);
    let bg = theme.background;
    if let Some(o) = keys.overlay.as_ref() {
        if o.w != w || o.h != h {
            let _ = c.configure_window(
                o.win,
                &xproto::ConfigureWindowAux::new()
                    .x(x)
                    .y(y)
                    .width(w as u32)
                    .height(h as u32)
                    .stack_mode(xproto::StackMode::ABOVE),
            );
        }
    } else {
        keys.overlay = overlay_window(c, root, depth, x, y, w, h, bg);
    }
    let Some(o) = keys.overlay.as_mut() else {
        return;
    };
    o.w = w;
    o.h = h;
    let _ = c.shape_rectangles(
        shape::SO::SET,
        shape::SK::BOUNDING,
        xproto::ClipOrdering::UNSORTED,
        o.win,
        0,
        0,
        &rounded_rects(w, h, h / 3),
    );
    let mut cv = Canvas::new(c, w, h);
    cv.fill(0, 0, w, h, bg);
    // A thin accent line under the keys, as the bar's active marks.
    cv.fill(h / 3, h - 3, w - 2 * (h / 3), 2, theme.accent);
    let tx = (w - tw).max(0) / 2;
    text.fit(
        &mut cv,
        tx,
        pad_y,
        &line,
        size,
        theme.foreground,
        w - 2 * pad_x,
    );
    if !o.mapped {
        let _ = c.map_window(o.win);
        o.mapped = true;
    }
    let _ = c.configure_window(
        o.win,
        &xproto::ConfigureWindowAux::new().stack_mode(xproto::StackMode::ABOVE),
    );
    cv.present(c, o.win, o.gc, o.depth, 0, 0, w, h);
    let _ = c.flush();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_follow_the_recorded_stretches() {
        let spans = [(100.0, 110.0), (200.0, 205.0)];
        assert_eq!(timeline(&spans, 100.0), Some(0.0));
        assert_eq!(timeline(&spans, 105.5), Some(5.5));
        assert_eq!(timeline(&spans, 150.0), None);
        assert_eq!(timeline(&spans, 202.0), Some(12.0));
        assert_eq!(timeline(&spans, 206.0), None);
    }

    #[test]
    fn the_sidecar_is_in_picture_pixels() {
        let log = Log {
            cursor: vec![(100.5, 1920 + 960, 540), (99.0, 0, 0)],
            clicks: vec![(101.0, 1920 + 1920, 1080, 1)],
            keys: vec![],
        };
        let settings = Settings {
            area: (1920, 0, 1920, 1080),
            out: (1280, 720),
            keys: KeysShown::Off,
            clicks: false,
            track: true,
            annotate_key: None,
        };
        let json = sidecar_json(&log, &[(100.0, 120.0)], &settings);
        let v: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(v["schema"], 1);
        assert_eq!(v["video"], serde_json::json!([1280, 720]));
        assert_eq!(v["cursor"], serde_json::json!([[0.5, 640, 360]]));
        assert_eq!(v["clicks"], serde_json::json!([[1.0, 1280, 720, 1]]));
        assert!(v.get("keys").is_none());
    }

    #[test]
    fn shortcuts_are_shown_and_typing_is_not() {
        let ctrl = [Modifier::Ctrl];
        assert_eq!(
            shown(&ctrl, 's' as u32, Some('s'), KeysShown::Shortcuts),
            Some(Shown::Combo("Ctrl+S".into()))
        );
        assert_eq!(
            shown(&[], 's' as u32, Some('s'), KeysShown::Shortcuts),
            None
        );
        assert_eq!(
            shown(
                &[Modifier::Shift],
                's' as u32,
                Some('S'),
                KeysShown::Shortcuts
            ),
            None
        );
        assert_eq!(
            shown(&[], 0xff0d, None, KeysShown::Shortcuts),
            Some(Shown::Combo("Enter".into()))
        );
        assert_eq!(
            shown(
                &[Modifier::Shift, Modifier::Super],
                0xff0d,
                None,
                KeysShown::Shortcuts
            ),
            Some(Shown::Combo("Super+Shift+Enter".into()))
        );
        assert_eq!(
            shown(&[], 's' as u32, Some('s'), KeysShown::All),
            Some(Shown::Typed("s".into()))
        );
        assert_eq!(shown(&ctrl, 0xffe1, None, KeysShown::All), None);
        assert_eq!(shown(&ctrl, 's' as u32, None, KeysShown::Off), None);
        assert_eq!(key_label(0xffc1).unwrap().0, "F4");
        assert_eq!(key_label(0xe5).unwrap().0, "Å");
    }

    #[test]
    fn hotkeys_parse() {
        let (mods, sym) = parse_hotkey("super+alt+a").unwrap();
        assert_eq!(mods, u16::from(ModMask::M4) | u16::from(ModMask::M1));
        assert_eq!(sym, 'a' as u32);
        assert_eq!(parse_hotkey("super+alt+Print").unwrap().1, 0xff61);
        assert_eq!(parse_hotkey("ctrl+F5").unwrap().1, 0xffc2);
        assert!(parse_hotkey("super+alt").is_none());
        assert!(parse_hotkey("super+nonsense").is_none());
    }

    #[test]
    fn shapes_cover_their_size() {
        let rects = rounded_rects(100, 40, 12);
        assert!(rects
            .iter()
            .all(|r| i32::from(r.x) + i32::from(r.width) <= 100));
        let ring = ring_rects(20, 4);
        assert!(!ring.is_empty());
        assert!(ring
            .iter()
            .all(|r| i32::from(r.x) + i32::from(r.width) <= 40));
        // The middle row has a hole.
        assert_eq!(ring.iter().filter(|r| r.y == 20).count(), 2);
    }

    #[test]
    fn repeated_keys_count_and_typing_joins() {
        let mut keys = Keys {
            overlay: None,
            text: None,
            entries: VecDeque::new(),
            last: Instant::now(),
            size: 20,
        };
        keys.push(Shown::Combo("Ctrl+Z".into()));
        keys.push(Shown::Combo("Ctrl+Z".into()));
        keys.push(Shown::Typed("h".into()));
        keys.push(Shown::Typed("i".into()));
        assert_eq!(keys.line(), "Ctrl+Z ×2   hi");
    }
}
