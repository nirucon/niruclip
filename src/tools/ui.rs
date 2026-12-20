//! The NIRUCLIP Video Tools window: drop or open a file, pick a tool, mark a
//! part on the preview and go. Each job runs as its own `niruclip tool`
//! process, so closing the window never stops one; the window shows the
//! jobs' progress from their progress files.
use super::ops::{self, Flip, Quality, Request, Tool, Turn};
use super::probe::{self, Info};
use crate::edit::browser::{Browser, Purpose};
use crate::edit::gfx::{self, Canvas, Text};
use crate::edit::media::Cache;
use crate::edit::mpv::{Event as MpvEvent, Mpv};
use crate::edit::Theme;
use nirufont_icons as nf;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::*;
use x11rb::protocol::Event as XEvent;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

const K_RETURN: u32 = 0xff0d;
const K_KP_ENTER: u32 = 0xff8d;
const K_ESCAPE: u32 = 0xff1b;
const K_BACKSPACE: u32 = 0xff08;
const K_TAB: u32 = 0xff09;
const K_ISO_LEFT_TAB: u32 = 0xfe20;
const K_DELETE: u32 = 0xffff;
const K_HOME: u32 = 0xff50;
const K_LEFT: u32 = 0xff51;
const K_UP: u32 = 0xff52;
const K_RIGHT: u32 = 0xff53;
const K_DOWN: u32 = 0xff54;
const K_PAGE_UP: u32 = 0xff55;
const K_PAGE_DOWN: u32 = 0xff56;
const K_END: u32 = 0xff57;
const K_F1: u32 = 0xffbe;
const SHIFT: u16 = 1;
const CTRL: u16 = 4;
const ALT: u16 = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Rect {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

impl Rect {
    fn new(x: i32, y: i32, w: i32, h: i32) -> Self {
        Self { x, y, w, h }
    }
    fn contains(&self, x: i32, y: i32) -> bool {
        x >= self.x && y >= self.y && x < self.x + self.w && y < self.y + self.h
    }
    fn bottom(&self) -> i32 {
        self.y + self.h
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum JobAct {
    Cancel,
    Play,
    Folder,
    Use,
    Dismiss,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Hit {
    Tool(usize),
    Choice(usize, usize),
    Row(usize),
    Go,
    Open,
    Help,
    Range,
    Play,
    Job(usize, JobAct),
    Entry(usize),
    BrowseOk,
    BrowseCancel,
    BrowseUp,
    Block,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Drag {
    In,
    Out,
    Scrub,
}

/// A job as its progress file tells it.
#[derive(Clone, Debug, Default)]
struct Job {
    file: PathBuf,
    title: String,
    output: PathBuf,
    fraction: f64,
    stage: String,
    state: String,
    message: String,
    pid: u32,
    started: f64,
}

const TARGETS: [&str; 8] = [
    "8 MB", "10 MB", "25 MB", "50 MB", "100 MB", "High", "Medium", "Small",
];
const TARGET_MB: [f64; 5] = [8.0, 10.0, 25.0, 50.0, 100.0];
const HEIGHTS: [(&str, Option<u32>); 4] = [
    ("Keep", None),
    ("1080p", Some(1080)),
    ("720p", Some(720)),
    ("480p", Some(480)),
];
const CONVERT: [&str; 10] = [
    "MP4", "MKV", "WebM", "MOV", "GIF", "MP3", "M4A", "WAV", "FLAC", "Opus",
];
const AUDIO: [&str; 6] = ["Copy as it is", "M4A", "MP3", "WAV", "FLAC", "Opus"];
const TURNS: [&str; 5] = ["None", "90° right", "180°", "90° left", "Fix phone turn"];
const FLIPS: [&str; 3] = ["None", "Mirror", "Upside down"];
const HOW: [&str; 2] = ["Lossless", "Re-encode"];
const GIF_WIDTH: [u32; 4] = [320, 480, 640, 800];
const GIF_FPS: [f64; 4] = [10.0, 15.0, 20.0, 25.0];
const SPEEDS: [f64; 8] = [0.25, 0.5, 0.75, 1.25, 1.5, 2.0, 3.0, 4.0];

#[derive(Clone, Debug)]
struct Choices {
    exact: usize,
    target: usize,
    height: usize,
    convert: usize,
    audio: usize,
    turn: usize,
    flip: usize,
    how: usize,
    gif_width: usize,
    gif_fps: usize,
    speed: usize,
    sound: usize,
}

impl Default for Choices {
    fn default() -> Self {
        Self {
            exact: 0,
            target: 2,
            height: 0,
            convert: 0,
            audio: 0,
            turn: 1,
            flip: 0,
            how: 0,
            gif_width: 1,
            gif_fps: 1,
            speed: 5,
            sound: 0,
        }
    }
}

struct State {
    theme: Theme,
    tool: usize,
    row: usize,
    ch: Choices,
    file: Option<Info>,
    merge: Vec<Info>,
    playhead: f64,
    playing: bool,
    mark_in: Option<f64>,
    mark_out: Option<f64>,
    mpv: Option<Mpv>,
    load_pending: bool,
    cache: Cache,
    jobs: Vec<Job>,
    children: Vec<Child>,
    jobs_dir: PathBuf,
    last_scan: Instant,
    browser: Option<Browser>,
    adding: bool,
    help: bool,
    status: Option<(String, Instant, bool)>,
    drag: Option<Drag>,
    hover_drop: bool,
    target: Option<Result<PathBuf, String>>,
}

struct Painter {
    cv: Canvas,
    tx: Text,
    hits: Vec<(Rect, Hit)>,
}

struct Layout {
    top: Rect,
    left: Rect,
    center: Rect,
    right: Rect,
    jobs: Rect,
    video: Rect,
    range: Rect,
    times: Rect,
}

fn layout(w: i32, h: i32, s: i32) -> Layout {
    let top_h = s * 3;
    let left_w = (s * 13).min(w / 5).max(s * 9);
    let right_w = (s * 24).min(w * 2 / 5).max(s * 16);
    let jobs_h = s * 8;
    let top = Rect::new(0, 0, w, top_h);
    let left = Rect::new(0, top_h, left_w, h - top_h);
    let right = Rect::new(w - right_w, top_h, right_w, h - top_h - jobs_h);
    let center = Rect::new(left_w, top_h, w - left_w - right_w, h - top_h - jobs_h);
    let jobs = Rect::new(left_w, h - jobs_h, w - left_w, jobs_h);
    let bar_h = s * 5 / 2;
    let times_h = s * 2;
    let video = Rect::new(
        center.x + s / 2,
        center.y + s / 2,
        (center.w - s).max(1),
        (center.h - s - bar_h - times_h - s / 2).max(1),
    );
    let range = Rect::new(
        center.x + s,
        video.bottom() + s / 2,
        center.w - 2 * s,
        bar_h,
    );
    let times = Rect::new(center.x + s, range.bottom(), center.w - 2 * s, times_h);
    Layout {
        top,
        left,
        center,
        right,
        jobs,
        video,
        range,
        times,
    }
}

fn icon(tool: Tool) -> (char, &'static str) {
    match tool {
        Tool::Trim => (nf::SCISSORS, "✂"),
        Tool::Compress => (nf::ARCHIVE, "▤"),
        Tool::Convert => (nf::ARROW_SWAP, "⇄"),
        Tool::Audio => (nf::WAVEFORM, "♪"),
        Tool::Rotate => (nf::ROTATE_RIGHT, "↻"),
        Tool::Gif => (nf::FILE_IMAGE, "▣"),
        Tool::Merge => (nf::GIT_MERGE, "⊕"),
        Tool::Speed => (nf::SPEED, "»"),
    }
}

fn runtime_dir() -> PathBuf {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .unwrap_or_else(std::env::temp_dir)
}

fn pid_alive(pid: u32) -> bool {
    pid > 0 && Path::new(&format!("/proc/{pid}")).exists()
}

fn is_tool_process(pid: u32) -> bool {
    std::fs::read(format!("/proc/{pid}/cmdline"))
        .map(|c| {
            let c = String::from_utf8_lossy(&c);
            c.contains("niruclip") && c.contains("--progress-file")
        })
        .unwrap_or(false)
}

fn wrap(tx: &mut Text, text: &str, size: u32, max: i32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let candidate = if line.is_empty() {
            word.to_string()
        } else {
            format!("{line} {word}")
        };
        if tx.width(&candidate, size) > max && !line.is_empty() {
            lines.push(std::mem::take(&mut line));
            line = word.to_string();
        } else {
            line = candidate;
        }
    }
    if !line.is_empty() {
        lines.push(line);
    }
    lines
}

impl State {
    fn say(&mut self, text: impl Into<String>) {
        self.status = Some((text.into(), Instant::now(), false));
    }

    fn warn(&mut self, text: impl Into<String>) {
        self.status = Some((text.into(), Instant::now(), true));
    }

    fn tool(&self) -> Tool {
        Tool::ALL[self.tool]
    }

    fn duration(&self) -> f64 {
        self.file.as_ref().map(|f| f.duration).unwrap_or(0.0)
    }

    fn load(&mut self, path: &Path) {
        match probe::probe(path) {
            Ok(info) => {
                if let Ok(m) = crate::edit::probe::probe(path) {
                    self.cache.want(&m);
                }
                self.say(format!(
                    "{} · {}",
                    path.file_name().unwrap_or_default().to_string_lossy(),
                    info.summary()
                ));
                if self.merge.is_empty() || self.tool() != Tool::Merge {
                    self.merge = vec![info.clone()];
                }
                self.file = Some(info);
                self.playhead = 0.0;
                self.playing = false;
                self.mark_in = None;
                self.mark_out = None;
                self.load_pending = true;
                self.target = None;
            }
            Err(e) => self.warn(e),
        }
    }

    fn add_files(&mut self, files: &[PathBuf]) {
        let files: Vec<PathBuf> = files
            .iter()
            .filter(|f| f.is_file())
            .map(|f| std::fs::canonicalize(f).unwrap_or_else(|_| f.clone()))
            .collect();
        if files.is_empty() {
            return;
        }
        if self.tool() == Tool::Merge || files.len() > 1 {
            // Several files: a merge.
            if self.tool() != Tool::Merge && files.len() > 1 {
                self.tool = Tool::ALL
                    .iter()
                    .position(|t| *t == Tool::Merge)
                    .unwrap_or(0);
                self.row = 0;
            }
            let fresh = self.file.is_none();
            for f in &files {
                match probe::probe(f) {
                    Ok(i) => {
                        if !self.merge.iter().any(|m| m.path == i.path) {
                            self.merge.push(i);
                        }
                    }
                    Err(e) => self.warn(e),
                }
            }
            if fresh {
                let first = files[0].clone();
                let merge = std::mem::take(&mut self.merge);
                self.load(&first);
                self.merge = merge;
            }
            self.target = None;
            let n = self.merge.len();
            self.say(format!("{n} files to merge, in this order"));
        } else {
            self.load(&files[0]);
        }
    }

    fn seek(&mut self, t: f64) {
        let t = t.clamp(0.0, self.duration());
        self.playhead = t;
        if let Some(m) = self.mpv.as_mut() {
            m.seek(t);
        }
    }

    fn play(&mut self, on: bool) {
        if self.file.is_none() {
            return;
        }
        if on && self.playhead >= self.duration() - 0.05 {
            self.seek(0.0);
        }
        self.playing = on;
        if let Some(m) = self.mpv.as_mut() {
            m.pause(!on);
        }
    }

    fn rows(&self) -> Vec<(&'static str, Vec<String>, usize)> {
        let c = &self.ch;
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        match self.tool() {
            Tool::Trim => vec![("Cut", list(&["Fast, lossless", "Exact frame"]), c.exact)],
            Tool::Compress => vec![
                ("Target", list(&TARGETS), c.target),
                (
                    "Height",
                    HEIGHTS.iter().map(|h| h.0.to_string()).collect(),
                    c.height,
                ),
            ],
            Tool::Convert => vec![("To", list(&CONVERT), c.convert)],
            Tool::Audio => vec![("As", list(&AUDIO), c.audio)],
            Tool::Rotate => vec![
                ("Turn", list(&TURNS), c.turn),
                ("Flip", list(&FLIPS), c.flip),
                ("How", list(&HOW), c.how),
            ],
            Tool::Gif => vec![
                (
                    "Width",
                    GIF_WIDTH.iter().map(|w| format!("{w} px")).collect(),
                    c.gif_width,
                ),
                (
                    "Frames",
                    GIF_FPS.iter().map(|f| format!("{f} fps")).collect(),
                    c.gif_fps,
                ),
            ],
            Tool::Merge => Vec::new(),
            Tool::Speed => vec![
                (
                    "Speed",
                    SPEEDS.iter().map(|f| format!("{f}×")).collect(),
                    c.speed,
                ),
                ("Sound", list(&["Keep (same pitch)", "Mute"]), c.sound),
            ],
        }
    }

    fn row_count(&self) -> usize {
        if self.tool() == Tool::Merge {
            self.merge.len()
        } else {
            self.rows().len()
        }
    }

    fn choose(&mut self, row: usize, value: usize) {
        let tool = self.tool();
        let c = &mut self.ch;
        let slot = match (tool, row) {
            (Tool::Trim, 0) => &mut c.exact,
            (Tool::Compress, 0) => &mut c.target,
            (Tool::Compress, 1) => &mut c.height,
            (Tool::Convert, 0) => &mut c.convert,
            (Tool::Audio, 0) => &mut c.audio,
            (Tool::Rotate, 0) => &mut c.turn,
            (Tool::Rotate, 1) => &mut c.flip,
            (Tool::Rotate, 2) => &mut c.how,
            (Tool::Gif, 0) => &mut c.gif_width,
            (Tool::Gif, 1) => &mut c.gif_fps,
            (Tool::Speed, 0) => &mut c.speed,
            (Tool::Speed, 1) => &mut c.sound,
            _ => return,
        };
        *slot = value;
        self.row = row;
        self.target = None;
    }

    fn step_choice(&mut self, delta: i32) {
        let rows = self.rows();
        let Some((_, opts, chosen)) = rows.get(self.row) else {
            return;
        };
        let n = opts.len() as i32;
        let v = (*chosen as i32 + delta).rem_euclid(n) as usize;
        self.choose(self.row, v);
    }

    fn set_tool(&mut self, i: usize) {
        if i == self.tool {
            return;
        }
        self.tool = i % Tool::ALL.len();
        self.row = 0;
        self.target = None;
        if self.tool() == Tool::Merge && self.merge.is_empty() {
            if let Some(f) = &self.file {
                self.merge = vec![f.clone()];
            }
        }
    }

    fn range(&self) -> Option<(f64, f64)> {
        if self.mark_in.is_none() && self.mark_out.is_none() {
            return None;
        }
        let a = self.mark_in.unwrap_or(0.0);
        let b = self.mark_out.unwrap_or(self.duration());
        (b > a).then_some((a, b))
    }

    fn request(&self) -> Result<Request, String> {
        let tool = self.tool();
        let mut r = Request::new(tool);
        let file = self
            .file
            .as_ref()
            .ok_or("Open a file first (Ctrl+O), or drop one on the window")?;
        if tool == Tool::Merge {
            if self.merge.len() < 2 {
                return Err("Add a second file to merge (Ctrl+O or drop it here)".into());
            }
            r.inputs = self.merge.iter().map(|i| i.path.clone()).collect();
            return Ok(r);
        }
        r.inputs = vec![file.path.clone()];
        if tool.ranged() {
            if let Some((a, b)) = self.range() {
                r.from = (a > 0.0005).then_some(a);
                r.to = (b < self.duration() - 0.0005).then_some(b);
            }
        }
        let c = &self.ch;
        match tool {
            Tool::Trim => {
                if r.from.is_none() && r.to.is_none() {
                    return Err("Mark the part to keep: I at its start, O at its end".into());
                }
                r.exact = c.exact == 1;
            }
            Tool::Compress => {
                match c.target {
                    t if t < TARGET_MB.len() => r.size_mb = Some(TARGET_MB[t]),
                    5 => r.quality = Some(Quality::High),
                    6 => r.quality = Some(Quality::Medium),
                    _ => r.quality = Some(Quality::Low),
                }
                r.height = HEIGHTS[c.height].1;
            }
            Tool::Convert => r.format = Some(CONVERT[c.convert].to_ascii_lowercase()),
            Tool::Audio => {
                r.format = Some(if c.audio == 0 {
                    "copy".into()
                } else {
                    AUDIO[c.audio].to_ascii_lowercase()
                })
            }
            Tool::Rotate => {
                r.turn = match c.turn {
                    1 => Some(Turn::Cw(90)),
                    2 => Some(Turn::Cw(180)),
                    3 => Some(Turn::Cw(270)),
                    4 => Some(Turn::Auto),
                    _ => None,
                };
                r.flip = match c.flip {
                    1 => Some(Flip::H),
                    2 => Some(Flip::V),
                    _ => None,
                };
                r.bake = c.how == 1;
                if r.turn.is_none() && r.flip.is_none() {
                    return Err("Choose a turn or a flip".into());
                }
            }
            Tool::Gif => {
                r.width = Some(GIF_WIDTH[c.gif_width]);
                r.fps = Some(GIF_FPS[c.gif_fps]);
            }
            Tool::Speed => {
                r.factor = Some(SPEEDS[c.speed]);
                r.mute = c.sound == 1;
            }
            Tool::Merge => {}
        }
        ops::check(&r)?;
        Ok(r)
    }

    /// The result's name, worked out again only when something changed.
    fn target(&mut self) -> Option<Result<PathBuf, String>> {
        if self.target.is_none() {
            let t = match (self.request(), self.file.as_ref()) {
                (Ok(r), Some(info)) => ops::planned_target(&r, info),
                (Err(e), _) => Err(e),
                (_, None) => return None,
            };
            self.target = Some(t);
        }
        self.target.clone()
    }

    fn go(&mut self) {
        let r = match self.request() {
            Ok(r) => r,
            Err(e) => return self.warn(e),
        };
        let _ = std::fs::create_dir_all(&self.jobs_dir);
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0);
        let file = self.jobs_dir.join(format!("job-{stamp}.json"));
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("niruclip"));
        let mut cmd = Command::new(exe);
        cmd.args(r.args())
            .arg("--notify")
            .arg("--progress-file")
            .arg(&file)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        {
            use std::os::unix::process::CommandExt;
            // SAFETY: setsid is async-signal-safe. The job is a session of
            // its own: closing the window does not stop it.
            unsafe {
                cmd.pre_exec(|| {
                    libc::setsid();
                    Ok(())
                });
            }
        }
        match cmd.spawn() {
            Ok(child) => {
                self.jobs.insert(
                    0,
                    Job {
                        file,
                        title: r.tool.title().into(),
                        state: "running".into(),
                        stage: "Starting".into(),
                        pid: child.id(),
                        started: super::run::now(),
                        output: self.target.clone().and_then(|t| t.ok()).unwrap_or_default(),
                        ..Job::default()
                    },
                );
                self.children.push(child);
                self.target = None;
                self.say(format!(
                    "{} started: it goes on in the background, also when this window closes",
                    r.tool.title()
                ));
            }
            Err(e) => self.warn(format!("could not start the job: {e}")),
        }
    }

    /// Read the jobs' progress files (ours and those of earlier windows).
    fn scan_jobs(&mut self) -> bool {
        if self.last_scan.elapsed() < Duration::from_millis(300) {
            return false;
        }
        self.last_scan = Instant::now();
        self.children
            .retain_mut(|c| !matches!(c.try_wait(), Ok(Some(_))));
        let mut jobs = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&self.jobs_dir) {
            let now = super::run::now();
            for e in rd.flatten() {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) != Some("json") {
                    continue;
                }
                let Ok(text) = std::fs::read_to_string(&p) else {
                    continue;
                };
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else {
                    continue;
                };
                let mut j = Job {
                    file: p.clone(),
                    title: v["title"].as_str().unwrap_or("").into(),
                    output: PathBuf::from(v["output"].as_str().unwrap_or("")),
                    fraction: v["fraction"].as_f64().unwrap_or(0.0),
                    stage: v["stage"].as_str().unwrap_or("").into(),
                    state: v["state"].as_str().unwrap_or("").into(),
                    message: v["message"].as_str().unwrap_or("").into(),
                    pid: v["pid"].as_u64().unwrap_or(0) as u32,
                    started: v["started"].as_f64().unwrap_or(0.0),
                };
                if j.state == "running" && !pid_alive(j.pid) {
                    j.state = "failed".into();
                    j.message = "stopped".into();
                }
                // Finished jobs of earlier days are forgotten.
                if j.state != "running" && now - v["updated"].as_f64().unwrap_or(now) > 86400.0 {
                    let _ = std::fs::remove_file(&p);
                    continue;
                }
                jobs.push(j);
            }
        }
        // A job just started may not have written its file yet.
        for old in &self.jobs {
            if !jobs.iter().any(|j| j.file == old.file) && old.file.exists() {
                continue;
            }
            if !jobs.iter().any(|j| j.file == old.file)
                && old.state == "running"
                && pid_alive(old.pid)
            {
                jobs.push(old.clone());
            }
        }
        jobs.sort_by(|a, b| b.started.total_cmp(&a.started));
        let changed = jobs.len() != self.jobs.len()
            || jobs
                .iter()
                .zip(&self.jobs)
                .any(|(a, b)| a.fraction != b.fraction || a.state != b.state || a.stage != b.stage);
        // A job that finished makes the next result name another one.
        if jobs.iter().zip(&self.jobs).any(|(a, b)| a.state != b.state) {
            self.target = None;
        }
        self.jobs = jobs;
        changed
    }

    fn job_act(&mut self, i: usize, act: JobAct) {
        let Some(j) = self.jobs.get(i).cloned() else {
            return;
        };
        match act {
            JobAct::Cancel => {
                if pid_alive(j.pid) && is_tool_process(j.pid) {
                    // SAFETY: a plain signal to our own job.
                    unsafe {
                        libc::kill(j.pid as i32, libc::SIGTERM);
                    }
                    self.say("Cancelling: the part file is removed");
                }
            }
            JobAct::Play => open(&j.output),
            JobAct::Folder => {
                if let Some(d) = j.output.parent() {
                    open(d);
                }
            }
            JobAct::Use => {
                let p = j.output.clone();
                if p.is_file() {
                    self.load(&p);
                }
            }
            JobAct::Dismiss => {
                let _ = std::fs::remove_file(&j.file);
                self.jobs.remove(i);
            }
        }
    }

    fn key(&mut self, sym: u32, mods: u16) -> bool {
        let ctrl = mods & CTRL != 0;
        let shift = mods & SHIFT != 0;
        let alt = mods & ALT != 0;
        if self.browser.is_some() {
            self.browser_key(sym, ctrl);
            return false;
        }
        if self.help {
            if matches!(sym, K_ESCAPE | K_F1 | K_RETURN) || sym == u32::from(b'q') {
                self.help = false;
            }
            return false;
        }
        let ch = char::from_u32(sym)
            .filter(|_| sym < 0x100)
            .map(|c| c.to_ascii_lowercase());
        match sym {
            K_ESCAPE => return true,
            K_F1 => self.help = true,
            K_RETURN | K_KP_ENTER if ctrl => {
                if let Some(j) = self.jobs.iter().find(|j| j.state == "done") {
                    let p = j.output.clone();
                    open(&p);
                } else {
                    self.warn("No finished result yet");
                }
            }
            K_RETURN | K_KP_ENTER => self.go(),
            K_TAB | K_PAGE_DOWN => self.set_tool((self.tool + 1) % Tool::ALL.len()),
            K_ISO_LEFT_TAB | K_PAGE_UP => {
                self.set_tool((self.tool + Tool::ALL.len() - 1) % Tool::ALL.len())
            }
            K_UP | K_DOWN if alt && self.tool() == Tool::Merge => {
                let i = self.row;
                let j = if sym == K_UP {
                    i.wrapping_sub(1)
                } else {
                    i + 1
                };
                if j < self.merge.len() && i < self.merge.len() {
                    self.merge.swap(i, j);
                    self.row = j;
                    self.target = None;
                }
            }
            K_UP => self.row = self.row.saturating_sub(1),
            K_DOWN => {
                let n = self.row_count();
                if n > 0 {
                    self.row = (self.row + 1).min(n - 1);
                }
            }
            K_LEFT => self.step_choice(-1),
            K_RIGHT => self.step_choice(1),
            K_DELETE if self.tool() == Tool::Merge => {
                if self.row < self.merge.len() {
                    self.merge.remove(self.row);
                    self.row = self.row.min(self.merge.len().saturating_sub(1));
                    self.target = None;
                }
            }
            K_HOME => self.seek(0.0),
            K_END => {
                let d = self.duration();
                self.seek(d);
            }
            K_BACKSPACE => {
                self.mark_in = None;
                self.mark_out = None;
                self.target = None;
                self.say("The whole file");
            }
            _ => match ch {
                Some('o') if ctrl => self.open_browser(self.tool() == Tool::Merge),
                Some('q') | Some('w') if ctrl => return true,
                Some(d @ '1'..='8') if !ctrl => self.set_tool(d as usize - '1' as usize),
                Some(' ') | Some('k') => {
                    let p = !self.playing;
                    self.play(p && ch == Some(' '));
                }
                Some('l') => self.play(true),
                Some('j') => {
                    let t = self.playhead - 2.0;
                    self.seek(t);
                }
                Some(',') | Some('.') => {
                    if let Some(m) = self.mpv.as_mut() {
                        m.command(&[if ch == Some(',') {
                            "frame-back-step"
                        } else {
                            "frame-step"
                        }]);
                        self.playing = false;
                    }
                }
                Some('<') | Some('>') => {
                    let d = if ch == Some('<') { -1.0 } else { 1.0 };
                    let t = self.playhead + d;
                    self.seek(t);
                }
                Some('i') if !ctrl => self.mark(true),
                Some('o') => self.mark(false),
                Some('[') => {
                    if let Some(t) = self.mark_in {
                        self.seek(t);
                    }
                }
                Some(']') => {
                    if let Some(t) = self.mark_out {
                        self.seek(t);
                    }
                }
                _ => {
                    let _ = shift;
                }
            },
        }
        false
    }

    fn mark(&mut self, start: bool) {
        if self.file.is_none() {
            return;
        }
        let t = self.playhead;
        if start {
            self.mark_in = Some(t);
            if self.mark_out.is_some_and(|o| o <= t) {
                self.mark_out = None;
            }
        } else {
            self.mark_out = Some(t);
            if self.mark_in.is_some_and(|i| i >= t) {
                self.mark_in = None;
            }
        }
        self.target = None;
        if let Some((a, b)) = self.range() {
            self.say(format!(
                "Part: {} to {} ({})",
                super::clock(a),
                super::clock(b),
                super::clock(b - a)
            ));
        }
    }

    fn open_browser(&mut self, adding: bool) {
        let dir = self
            .file
            .as_ref()
            .and_then(|f| f.path.parent().map(Path::to_path_buf))
            .filter(|d| d.is_dir())
            .unwrap_or_else(crate::edit::videos_dir);
        self.browser = Some(Browser::new(Purpose::Import, &dir, ""));
        self.adding = adding;
    }

    fn browser_key(&mut self, sym: u32, ctrl: bool) {
        let Some(b) = self.browser.as_mut() else {
            return;
        };
        let n = b.visible().len();
        match sym {
            K_ESCAPE => self.browser = None,
            K_UP => b.selected = b.selected.saturating_sub(1),
            K_DOWN => b.selected = (b.selected + 1).min(n.saturating_sub(1)),
            K_PAGE_UP => b.selected = b.selected.saturating_sub(10),
            K_PAGE_DOWN => b.selected = (b.selected + 10).min(n.saturating_sub(1)),
            K_BACKSPACE => {
                if b.filter.pop().is_none() {
                    b.up();
                } else {
                    b.selected = 0;
                }
            }
            K_LEFT => b.up(),
            K_RETURN | K_KP_ENTER | K_RIGHT => self.browser_accept(sym == K_RIGHT),
            _ => {
                if ctrl && sym == u32::from(b'h') {
                    b.hidden = !b.hidden;
                    b.read();
                } else if sym == 0x20 {
                    b.toggle_mark();
                } else if let Some(c) =
                    char::from_u32(sym).filter(|c| !c.is_control() && sym < 0x100)
                {
                    b.filter.push(c);
                    b.selected = 0;
                }
            }
        }
    }

    fn browser_accept(&mut self, only_dirs: bool) {
        let Some(b) = self.browser.as_mut() else {
            return;
        };
        let Some(e) = b.current() else {
            return;
        };
        if e.dir {
            b.enter(e.path);
            return;
        }
        if only_dirs {
            return;
        }
        let mut files = b.marked.clone();
        if files.is_empty() {
            files.push(e.path);
        }
        self.browser = None;
        if self.adding {
            self.add_files(&files);
        } else if files.len() > 1 {
            self.merge.clear();
            self.add_files(&files);
        } else {
            self.load(&files[0]);
        }
    }

    fn time_at(&self, l: &Layout, x: i32) -> f64 {
        let r = l.range;
        ((x - r.x) as f64 / r.w.max(1) as f64).clamp(0.0, 1.0) * self.duration()
    }

    fn x_at(&self, l: &Layout, t: f64) -> i32 {
        let d = self.duration().max(0.001);
        l.range.x + ((t / d) * l.range.w as f64).round() as i32
    }

    fn press(&mut self, hits: &[(Rect, Hit)], l: &Layout, button: u8, x: i32, y: i32) {
        let hit = hits
            .iter()
            .rev()
            .find(|(r, _)| r.contains(x, y))
            .map(|(_, h)| *h);
        if button == 4 || button == 5 {
            if self.browser.is_some() {
                let sym = if button == 4 { K_UP } else { K_DOWN };
                for _ in 0..3 {
                    self.browser_key(sym, false);
                }
            } else if l.range.contains(x, y) || l.video.contains(x, y) {
                let d = if button == 4 { -1.0 } else { 1.0 };
                let t = self.playhead + d;
                self.seek(t);
            }
            return;
        }
        if button != 1 {
            return;
        }
        let Some(hit) = hit else {
            return;
        };
        match hit {
            Hit::Tool(i) => self.set_tool(i),
            Hit::Choice(r, v) => self.choose(r, v),
            Hit::Row(r) => self.row = r,
            Hit::Go => self.go(),
            Hit::Open => self.open_browser(self.tool() == Tool::Merge),
            Hit::Help => self.help = !self.help,
            Hit::Play => {
                let p = !self.playing;
                self.play(p);
            }
            Hit::Range => {
                if self.file.is_none() {
                    return;
                }
                let grab = |t: Option<f64>| t.is_some_and(|t| (self.x_at(l, t) - x).abs() <= 8);
                self.drag = Some(if grab(self.mark_in) {
                    Drag::In
                } else if grab(self.mark_out) {
                    Drag::Out
                } else {
                    Drag::Scrub
                });
                self.motion(l, x);
            }
            Hit::Job(i, a) => self.job_act(i, a),
            Hit::Entry(k) => {
                if let Some(b) = self.browser.as_mut() {
                    if b.selected == k {
                        self.browser_accept(false);
                    } else {
                        b.selected = k;
                    }
                }
            }
            Hit::BrowseOk => self.browser_accept(false),
            Hit::BrowseCancel => self.browser = None,
            Hit::BrowseUp => {
                if let Some(b) = self.browser.as_mut() {
                    b.up();
                }
            }
            Hit::Block => {}
        }
    }

    fn motion(&mut self, l: &Layout, x: i32) {
        let Some(d) = self.drag else {
            return;
        };
        let t = self.time_at(l, x);
        match d {
            Drag::Scrub => self.seek(t),
            Drag::In => {
                let max = self.mark_out.unwrap_or(self.duration()) - 0.1;
                self.mark_in = Some(t.min(max).max(0.0));
                self.seek(self.mark_in.unwrap_or(0.0));
                self.target = None;
            }
            Drag::Out => {
                let min = self.mark_in.unwrap_or(0.0) + 0.1;
                self.mark_out = Some(t.max(min).min(self.duration()));
                self.seek(self.mark_out.unwrap_or(0.0));
                self.target = None;
            }
        }
    }

    fn pump(&mut self) -> bool {
        let mut any = false;
        if let Some(m) = self.mpv.as_mut() {
            while let Ok(e) = m.events.try_recv() {
                any = true;
                match e {
                    MpvEvent::Time(t) => {
                        if self.drag.is_none() {
                            self.playhead = t;
                        }
                    }
                    MpvEvent::Pause(p) => self.playing = !p,
                    MpvEvent::Ended => self.playing = false,
                    MpvEvent::Loaded => {}
                }
            }
        }
        any |= self.cache.collect();
        any |= self.scan_jobs();
        any
    }
}

fn open(p: &Path) {
    let _ = Command::new("xdg-open")
        .arg(p)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

struct Keymap {
    min: u8,
    per: usize,
    syms: Vec<u32>,
}

impl Keymap {
    fn load(c: &RustConnection) -> Result<Self, String> {
        let setup = c.setup();
        let (min, max) = (setup.min_keycode, setup.max_keycode);
        let r = c
            .get_keyboard_mapping(min, max - min + 1)
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?;
        Ok(Self {
            min,
            per: usize::from(r.keysyms_per_keycode),
            syms: r.keysyms,
        })
    }

    fn sym(&self, code: u8, shift: bool) -> u32 {
        let i = usize::from(code.saturating_sub(self.min)) * self.per;
        let base = self.syms.get(i).copied().unwrap_or(0);
        let shifted = self.syms.get(i + 1).copied().unwrap_or(0);
        if shift && shifted != 0 {
            shifted
        } else {
            base
        }
    }
}

pub fn run(files: Vec<PathBuf>) -> Result<(), String> {
    let (c, screen_num) = x11rb::connect(None).map_err(|e| format!("no X display: {e}"))?;
    let screen = c.setup().roots[screen_num].clone();
    let theme = Theme::load();
    let s = theme.size as i32;
    let sw = i32::from(screen.width_in_pixels);
    let sh = i32::from(screen.height_in_pixels);
    let mut w = (s * 66).min(sw * 9 / 10).max(s * 46);
    let mut h = (s * 42).min(sh * 9 / 10).max(s * 32);
    let win = c.generate_id().map_err(|e| e.to_string())?;
    c.create_window(
        screen.root_depth,
        win,
        screen.root,
        0,
        0,
        w as u16,
        h as u16,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &CreateWindowAux::new()
            .background_pixel(theme.background)
            .event_mask(
                EventMask::EXPOSURE
                    | EventMask::KEY_PRESS
                    | EventMask::BUTTON_PRESS
                    | EventMask::BUTTON_RELEASE
                    | EventMask::POINTER_MOTION
                    | EventMask::STRUCTURE_NOTIFY,
            ),
    )
    .map_err(|e| e.to_string())?;
    let atom = |name: &str| -> Result<u32, String> {
        Ok(c.intern_atom(false, name.as_bytes())
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?
            .atom)
    };
    let wm_protocols = atom("WM_PROTOCOLS")?;
    let wm_delete = atom("WM_DELETE_WINDOW")?;
    let net_wm_name = atom("_NET_WM_NAME")?;
    let utf8 = atom("UTF8_STRING")?;
    let net_wm_pid = atom("_NET_WM_PID")?;
    let _ = c.change_property32(
        PropMode::REPLACE,
        win,
        wm_protocols,
        AtomEnum::ATOM,
        &[wm_delete],
    );
    let _ = c.change_property8(
        PropMode::REPLACE,
        win,
        AtomEnum::WM_CLASS,
        AtomEnum::STRING,
        b"niruclip-tools\0NIRUCLIP\0",
    );
    let _ = c.change_property32(
        PropMode::REPLACE,
        win,
        net_wm_pid,
        AtomEnum::CARDINAL,
        &[std::process::id()],
    );
    let mut xdnd = super::xdnd::Xdnd::new(&c, win)?;
    let video = c.generate_id().map_err(|e| e.to_string())?;
    let l = layout(w, h, s);
    c.create_window(
        screen.root_depth,
        video,
        win,
        l.video.x as i16,
        l.video.y as i16,
        l.video.w.max(1) as u16,
        l.video.h.max(1) as u16,
        0,
        WindowClass::INPUT_OUTPUT,
        screen.root_visual,
        &CreateWindowAux::new()
            .background_pixel(0)
            .event_mask(EventMask::BUTTON_PRESS),
    )
    .map_err(|e| e.to_string())?;
    let gc = c.generate_id().map_err(|e| e.to_string())?;
    c.create_gc(gc, win, &CreateGCAux::new())
        .map_err(|e| e.to_string())?;
    c.map_window(win).map_err(|e| e.to_string())?;
    c.flush().map_err(|e| e.to_string())?;
    let runtime = runtime_dir();
    let mut p = Painter {
        cv: Canvas::new(&c, w, h),
        tx: Text::new(theme.font.as_deref())?,
        hits: Vec::new(),
    };
    let mut st = State {
        theme,
        tool: 0,
        row: 0,
        ch: Choices::default(),
        file: None,
        merge: Vec::new(),
        playhead: 0.0,
        playing: false,
        mark_in: None,
        mark_out: None,
        mpv: None,
        load_pending: false,
        cache: Cache::new(),
        jobs: Vec::new(),
        children: Vec::new(),
        jobs_dir: runtime.join("niruclip-tools"),
        last_scan: Instant::now() - Duration::from_secs(1),
        browser: None,
        adding: false,
        help: false,
        status: None,
        drag: None,
        hover_drop: false,
        target: None,
    };
    st.add_files(&files);
    if files.is_empty() {
        st.say("Drop a video on the window or press Ctrl+O · F1 shows every key");
    }
    let have_mpv = Mpv::available();
    let keymap = Keymap::load(&c)?;
    let fd = {
        use std::os::fd::AsRawFd;
        c.stream().as_raw_fd()
    };
    let mut video_mapped = false;
    let mut reseek: Option<Instant> = None;
    let mut video_geometry = Rect::default();
    let mut title = String::new();
    let mut dirty = true;
    let mut last_draw = Instant::now();
    let result = 'main: loop {
        let want = match &st.file {
            Some(f) => format!(
                "{} · NIRUCLIP Video Tools",
                f.path.file_name().unwrap_or_default().to_string_lossy()
            ),
            None => "NIRUCLIP Video Tools".into(),
        };
        if want != title {
            title = want;
            let _ = c.change_property8(PropMode::REPLACE, win, net_wm_name, utf8, title.as_bytes());
            let _ = c.change_property8(
                PropMode::REPLACE,
                win,
                AtomEnum::WM_NAME,
                AtomEnum::STRING,
                title.as_bytes(),
            );
        }
        while let Some(ev) = c.poll_for_event().map_err(|e| e.to_string())? {
            dirty = true;
            match ev {
                XEvent::ConfigureNotify(e) if e.window == win => {
                    let (nw, nh) = (i32::from(e.width), i32::from(e.height));
                    if nw != w || nh != h {
                        w = nw;
                        h = nh;
                        p.cv.resize(&c, w, h);
                    }
                }
                XEvent::ClientMessage(e) => {
                    if e.format == 32 && e.data.as_data32()[0] == wm_delete {
                        break 'main Ok(());
                    }
                    xdnd.client_message(&c, win, &e);
                    st.hover_drop = xdnd.hovering;
                }
                XEvent::SelectionNotify(e) => {
                    if let Some(files) = xdnd.selection_notify(&c, win, &e) {
                        st.hover_drop = false;
                        st.browser = None;
                        if files.is_empty() {
                            st.warn("Only files can be dropped here");
                        } else {
                            st.add_files(&files);
                        }
                    }
                }
                XEvent::KeyPress(e) => {
                    let state = u16::from(e.state);
                    let sym = keymap.sym(e.detail, state & SHIFT != 0);
                    if st.key(sym, state) {
                        break 'main Ok(());
                    }
                }
                XEvent::ButtonPress(e) => {
                    if e.event == video {
                        if e.detail == 1 {
                            let p = !st.playing;
                            st.play(p);
                        }
                    } else {
                        st.press(
                            &p.hits,
                            &layout(w, h, s),
                            e.detail,
                            i32::from(e.event_x),
                            i32::from(e.event_y),
                        );
                    }
                }
                XEvent::ButtonRelease(_) => st.drag = None,
                XEvent::MotionNotify(e) => {
                    st.motion(&layout(w, h, s), i32::from(e.event_x));
                }
                _ => {}
            }
        }
        if st.pump() {
            dirty = true;
        }
        let l = layout(w, h, s);
        let has_video = st
            .file
            .as_ref()
            .is_some_and(|f| f.video.is_some() || f.audio.is_some());
        let show_video = has_video && st.browser.is_none() && !st.help && have_mpv;
        let mut refresh = false;
        if show_video != video_mapped {
            if show_video {
                let _ = c.map_window(video);
                refresh = true;
                if st.mpv.is_none() {
                    let _ = c.sync();
                    match Mpv::start(video, &runtime) {
                        Ok(m) => st.mpv = Some(m),
                        Err(e) => st.warn(e),
                    }
                }
            } else {
                let _ = c.unmap_window(video);
            }
            video_mapped = show_video;
        }
        if st.load_pending && st.mpv.is_some() {
            st.load_pending = false;
            if let (Some(m), Some(f)) = (st.mpv.as_mut(), st.file.as_ref()) {
                m.load(&f.path.display().to_string(), 0.0, true, "");
            }
        }
        if l.video != video_geometry {
            video_geometry = l.video;
            refresh = true;
            let _ = c.configure_window(
                video,
                &ConfigureWindowAux::new()
                    .x(l.video.x)
                    .y(l.video.y)
                    .width(l.video.w.max(1) as u32)
                    .height(l.video.h.max(1) as u32),
            );
        }
        if refresh && st.file.is_some() {
            // A paused mpv does not draw again when its window is shown:
            // show the frame now and once more when the window is up.
            let _ = c.flush();
            if !st.playing {
                let t = st.playhead;
                st.seek(t);
            }
            reseek = Some(Instant::now() + Duration::from_millis(250));
        }
        if reseek.is_some_and(|at| Instant::now() >= at) {
            reseek = None;
            if !st.playing && video_mapped {
                let t = st.playhead;
                st.seek(t);
            }
        }
        if st
            .status
            .as_ref()
            .is_some_and(|(_, t, _)| t.elapsed() > Duration::from_secs(7))
        {
            st.status = None;
            dirty = true;
        }
        let gap = if st.playing { 33 } else { 15 };
        if dirty && last_draw.elapsed() >= Duration::from_millis(gap) {
            p.hits.clear();
            draw(&mut p, &mut st, &l, w, h, s, show_video);
            p.cv.present(&c, win, gc, screen.root_depth, 0, 0, w, h);
            let _ = c.flush();
            dirty = false;
            last_draw = Instant::now();
        }
        let running = st.jobs.iter().any(|j| j.state == "running");
        let timeout = if dirty {
            16
        } else if st.playing || st.drag.is_some() {
            33
        } else if reseek.is_some() {
            50
        } else if running || st.status.is_some() {
            150
        } else {
            500
        };
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // SAFETY: one valid pollfd.
        unsafe {
            libc::poll(&mut pfd, 1, timeout);
        }
        if st.playing || running {
            dirty = true;
        }
    };
    st.mpv = None;
    result
}

// ── Drawing ─────────────────────────────────────────────────────────────────

#[allow(clippy::too_many_arguments)]
fn button(
    p: &mut Painter,
    t: &Theme,
    x: i32,
    y: i32,
    label: &str,
    hit: Hit,
    s: i32,
    primary: bool,
) -> i32 {
    let size = (s as u32 * 9 / 10).max(10);
    let w = p.tx.width(label, size) + s;
    let h = s * 17 / 10;
    let (bg, fg) = if primary {
        (t.accent, t.background)
    } else {
        (t.raised, t.foreground)
    };
    p.cv.round(x, y, w, h, s / 3, bg);
    let ty = y + (h - (size as i32 * 5 / 4)) / 2;
    p.tx.draw(&mut p.cv, x + s / 2, ty, label, size, fg);
    p.hits.push((Rect::new(x, y, w, h), hit));
    w
}

fn button_width(p: &mut Painter, label: &str, s: i32) -> i32 {
    p.tx.width(label, (s as u32 * 9 / 10).max(10)) + s
}

fn draw(p: &mut Painter, st: &mut State, l: &Layout, w: i32, h: i32, s: i32, video: bool) {
    let t = st.theme.clone();
    p.cv.fill(0, 0, w, h, t.background);
    draw_top(p, st, l, &t, s);
    draw_tools(p, st, l, &t, s);
    draw_center(p, st, l, &t, s, video);
    draw_panel(p, st, l, &t, s);
    draw_jobs(p, st, l, &t, s);
    if st.browser.is_some() {
        draw_browser(p, st, w, h, &t, s);
    }
    if st.help {
        draw_help(p, w, h, &t, s);
    }
}

fn draw_top(p: &mut Painter, st: &State, l: &Layout, t: &Theme, s: i32) {
    let r = l.top;
    p.cv.fill(r.x, r.y, r.w, r.h, t.surface);
    p.cv.fill(r.x, r.bottom() - 1, r.w, 1, t.border);
    let size = t.size;
    let small = t.size * 85 / 100;
    let ty = r.y + (r.h - size as i32 * 5 / 4) / 2;
    let x = r.x + s;
    let x = x + p.tx.draw(&mut p.cv, x, ty, "NIRUCLIP", size, t.accent);
    let x = x + p
        .tx
        .draw(&mut p.cv, x, ty, " Video Tools", size, t.foreground);
    // Buttons on the right.
    let by = r.y + (r.h - s * 17 / 10) / 2;
    let open_label = format!("{} Open", p.tx.icon_or(nf::FOLDER_OPEN, ""));
    let open_label = open_label.trim().to_string();
    let help_w = button_width(p, "F1 Keys", s);
    let open_w = button_width(p, &open_label, s);
    let mut bx = r.x + r.w - s - help_w;
    button(p, t, bx, by, "F1 Keys", Hit::Help, s, false);
    bx -= open_w + s / 2;
    let open_hit = Hit::Open;
    button(p, t, bx, by, &open_label, open_hit, s, st.file.is_none());
    // The status (or the file) in the middle.
    let mid_x = x + s * 2;
    let max = bx - mid_x - s;
    if let Some((text, _, warn)) = &st.status {
        let c = if *warn { t.warning } else { t.muted };
        p.tx.fit(
            &mut p.cv,
            mid_x,
            r.y + (r.h - small as i32 * 5 / 4) / 2,
            text,
            small,
            c,
            max,
        );
    } else if let Some(f) = &st.file {
        let name = f
            .path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let nx = mid_x
            + p.tx
                .fit(&mut p.cv, mid_x, ty, &name, size, t.foreground, max / 2);
        p.tx.fit(
            &mut p.cv,
            nx + s,
            r.y + (r.h - small as i32 * 5 / 4) / 2,
            &f.summary(),
            small,
            t.muted,
            bx - nx - 2 * s,
        );
    }
}

fn draw_tools(p: &mut Painter, st: &State, l: &Layout, t: &Theme, s: i32) {
    let r = l.left;
    p.cv.fill(r.x, r.y, r.w, r.h, t.surface);
    p.cv.fill(r.x + r.w - 1, r.y, 1, r.h, t.border);
    let small = t.size * 8 / 10;
    p.tx.draw(&mut p.cv, r.x + s, r.y + s * 2 / 3, "TOOLS", small, t.muted);
    let row_h = s * 5 / 2;
    let mut y = r.y + s * 2;
    for (i, tool) in Tool::ALL.iter().enumerate() {
        let row = Rect::new(r.x + s / 3, y, r.w - s * 2 / 3, row_h - s / 5);
        let on = i == st.tool;
        if on {
            p.cv.round(row.x, row.y, row.w, row.h, s / 3, t.selected);
            p.cv.round(
                row.x,
                row.y + s / 3,
                s / 5,
                row.h - s * 2 / 3,
                s / 10,
                t.accent,
            );
        }
        let ty = row.y + (row.h - t.size as i32 * 5 / 4) / 2;
        let (ic, old) = icon(*tool);
        let ic = p.tx.icon_or(ic, old);
        p.tx.draw(
            &mut p.cv,
            row.x + s * 2 / 3,
            ty,
            &ic,
            t.size,
            if on { t.accent } else { t.muted },
        );
        p.tx.fit(
            &mut p.cv,
            row.x + s * 2,
            ty,
            tool.title(),
            t.size,
            t.foreground,
            row.w - s * 4,
        );
        let n = format!("{}", i + 1);
        let nw = p.tx.width(&n, small);
        p.tx.draw(
            &mut p.cv,
            row.x + row.w - nw - s / 2,
            ty + s / 8,
            &n,
            small,
            t.muted,
        );
        p.hits.push((row, Hit::Tool(i)));
        y += row_h;
    }
}

fn draw_center(p: &mut Painter, st: &mut State, l: &Layout, t: &Theme, s: i32, video: bool) {
    let r = l.center;
    let small = t.size * 85 / 100;
    if st.file.is_none() || !video {
        // The drop zone.
        let z = l.video;
        let colour = if st.hover_drop { t.accent } else { t.border };
        p.cv.round(z.x, z.y, z.w, z.h, s / 2, colour);
        p.cv.round(z.x + 2, z.y + 2, z.w - 4, z.h - 4, s / 2, t.background);
        if st.hover_drop {
            p.cv.blend(z.x + 2, z.y + 2, z.w - 4, z.h - 4, t.accent, 24);
        }
        let big = t.size * 2;
        let ic = p.tx.icon_or(nf::FILE_VIDEO, "▶");
        let iw = p.tx.width(&ic, big);
        let cy = z.y + z.h / 2 - s * 3;
        p.tx.draw(
            &mut p.cv,
            z.x + (z.w - iw) / 2,
            cy,
            &ic,
            big,
            if st.hover_drop { t.accent } else { t.muted },
        );
        let line1 = if st.hover_drop {
            "Drop it"
        } else if st.file.is_some() {
            "No preview (mpv is missing)"
        } else {
            "Drop a video here"
        };
        let w1 = p.tx.width(line1, t.size * 12 / 10);
        p.tx.draw(
            &mut p.cv,
            z.x + (z.w - w1) / 2,
            cy + big as i32 + s / 2,
            line1,
            t.size * 12 / 10,
            t.foreground,
        );
        if st.file.is_none() {
            let line2 = "or press Ctrl+O to open one · several files make a merge";
            let w2 = p.tx.width(line2, small);
            p.tx.draw(
                &mut p.cv,
                z.x + (z.w - w2) / 2,
                cy + big as i32 + s * 2,
                line2,
                small,
                t.muted,
            );
            p.hits.push((z, Hit::Open));
        }
    } else if st.hover_drop {
        // The preview is a window of its own: show the drop on the frame.
        let z = l.video;
        p.cv.fill(z.x - 3, z.y - 3, z.w + 6, 3, t.accent);
        p.cv.fill(z.x - 3, z.bottom(), z.w + 6, 3, t.accent);
    }
    // The range bar.
    let b = l.range;
    let d = st.duration();
    p.cv.round(b.x, b.y, b.w, b.h, s / 4, t.surface);
    if let Some(f) = st.file.clone() {
        if let Some(th) = st.cache.thumbs.get(&f.path) {
            if !th.frames.is_empty() && th.width > 0 {
                let th_h = crate::edit::media::THUMB_H as i32;
                let tile_w = (th.width as i32 * b.h / th_h).max(8);
                let mut x = b.x;
                p.cv.set_clip(b.x, b.y, b.w, b.h);
                while x < b.x + b.w {
                    let tt = ((x + tile_w / 2 - b.x) as f64 / b.w as f64) * d;
                    let k = ((tt / th.step.max(0.01)) as usize).min(th.frames.len() - 1);
                    p.cv.image(x, b.y, tile_w, b.h, &th.frames[k], th.width as i32, th_h);
                    x += tile_w;
                }
                p.cv.no_clip();
            }
        } else if let Some(peaks) = st.cache.peaks.get(&f.path) {
            let n = peaks.len().max(1);
            let mid = b.y + b.h / 2;
            for x in 0..b.w {
                let i = (x as usize * n / b.w.max(1) as usize).min(n - 1);
                let a = i32::from(peaks[i]) * (b.h / 2 - 2) / 255;
                p.cv.fill(
                    b.x + x,
                    mid - a,
                    1,
                    a * 2 + 1,
                    gfx::mix(t.surface, t.accent, 120),
                );
            }
        }
        let (a, z) = st.range().unwrap_or((0.0, d));
        let xa = st.x_at(l, a);
        let xz = st.x_at(l, z);
        // Outside the part is dimmed; the part is framed.
        p.cv.blend(b.x, b.y, xa - b.x, b.h, 0x000000, 150);
        p.cv.blend(xz, b.y, b.x + b.w - xz, b.h, 0x000000, 150);
        if st.range().is_some() {
            p.cv.fill(xa, b.y, xz - xa, 2, t.accent);
            p.cv.fill(xa, b.bottom() - 2, xz - xa, 2, t.accent);
            for (x, mark) in [(xa, st.mark_in), (xz, st.mark_out)] {
                if mark.is_some() {
                    p.cv.round(x - 3, b.y - s / 4, 6, b.h + s / 2, 3, t.accent);
                }
            }
        }
        let xp = st.x_at(l, st.playhead);
        p.cv.fill(xp - 1, b.y - s / 3, 2, b.h + s * 2 / 3, t.foreground);
        p.hits.push((
            Rect::new(b.x - 6, b.y - s / 3, b.w + 12, b.h + s * 2 / 3),
            Hit::Range,
        ));
        // Times under the bar.
        let tr = l.times;
        let ty = tr.y + s / 3;
        let play = if st.playing {
            p.tx.icon_or(nf::solid(nf::PAUSE), "❚❚")
        } else {
            p.tx.icon_or(nf::solid(nf::PLAY), "▶")
        };
        let pw = button(p, t, tr.x, tr.y + s / 6, &play, Hit::Play, s, false);
        let now = format!("{} / {}", super::clock(st.playhead), super::clock(d));
        let nx = tr.x + pw + s / 2;
        let nw = p.tx.draw(&mut p.cv, nx, ty, &now, t.size, t.foreground);
        let part = match st.range() {
            Some((a, z)) => format!(
                "Part {} to {} · {}",
                super::clock(a),
                super::clock(z),
                super::clock(z - a)
            ),
            None => "I and O mark a part · Backspace: the whole file".into(),
        };
        let pw2 = p.tx.width(&part, small);
        p.tx.fit(
            &mut p.cv,
            (tr.x + tr.w - pw2).max(nx + nw + s),
            ty + s / 10,
            &part,
            small,
            if st.range().is_some() {
                t.accent
            } else {
                t.muted
            },
            tr.x + tr.w - (nx + nw + s),
        );
    }
    let _ = r;
}

#[allow(clippy::too_many_arguments)]
fn chips(
    p: &mut Painter,
    t: &Theme,
    s: i32,
    x0: i32,
    y: i32,
    max_x: i32,
    opts: &[String],
    chosen: usize,
    row: usize,
) -> i32 {
    let size = t.size * 9 / 10;
    let mut x = x0;
    let mut y = y;
    let h = s * 17 / 10;
    for (i, label) in opts.iter().enumerate() {
        let w = p.tx.width(label, size) + s;
        if x + w > max_x && x > x0 {
            x = x0;
            y += h + s / 3;
        }
        let on = i == chosen;
        p.cv.round(x, y, w, h, s / 3, if on { t.accent } else { t.raised });
        p.tx.draw(
            &mut p.cv,
            x + s / 2,
            y + (h - size as i32 * 5 / 4) / 2,
            label,
            size,
            if on { t.background } else { t.foreground },
        );
        p.hits.push((Rect::new(x, y, w, h), Hit::Choice(row, i)));
        x += w + s / 3;
    }
    y + h
}

fn draw_panel(p: &mut Painter, st: &mut State, l: &Layout, t: &Theme, s: i32) {
    let r = l.right;
    p.cv.fill(r.x, r.y, r.w, r.h, t.surface);
    p.cv.fill(r.x, r.y, 1, r.h, t.border);
    let tool = st.tool();
    let small = t.size * 85 / 100;
    let x0 = r.x + s;
    let max_x = r.x + r.w - s;
    let mut y = r.y + s * 2 / 3;
    let (ic, old) = icon(tool);
    let ic = p.tx.icon_or(ic, old);
    let big = t.size * 13 / 10;
    let iw = p.tx.draw(&mut p.cv, x0, y, &ic, big, t.accent);
    p.tx.draw(
        &mut p.cv,
        x0 + iw + s / 2,
        y,
        tool.title(),
        big,
        t.foreground,
    );
    y += big as i32 * 3 / 2;
    for line in wrap(&mut p.tx, tool.about(), small, max_x - x0) {
        p.tx.draw(&mut p.cv, x0, y, &line, small, t.muted);
        y += small as i32 * 13 / 10;
    }
    y += s * 2 / 3;
    if tool == Tool::Merge {
        p.tx.draw(&mut p.cv, x0, y, "Files, in this order", small, t.muted);
        y += s * 3 / 2;
        let n = st.merge.len();
        for k in 0..n {
            let info = st.merge[k].clone();
            let row = Rect::new(r.x + s / 3, y, r.w - s * 2 / 3, s * 3);
            let on = k == st.row;
            if on {
                p.cv.round(row.x, row.y, row.w, row.h, s / 3, t.selected);
            }
            let name = info
                .path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            p.tx.fit(
                &mut p.cv,
                x0,
                y + s / 6,
                &format!("{}. {name}", k + 1),
                t.size * 9 / 10,
                if on { t.accent } else { t.foreground },
                max_x - x0,
            );
            p.tx.fit(
                &mut p.cv,
                x0 + s,
                y + s * 3 / 2,
                &info.summary(),
                small * 9 / 10,
                t.muted,
                max_x - x0 - s,
            );
            p.hits.push((row, Hit::Row(k)));
            y += s * 3 + s / 4;
        }
        if n < 2 {
            p.tx.draw(
                &mut p.cv,
                x0,
                y,
                "Add files with Ctrl+O or drop them",
                small,
                t.muted,
            );
            y += s * 3 / 2;
        } else {
            let (text, c) = match ops::joinable(&st.merge) {
                Ok(()) => (
                    "Same format: joined without re-encoding".to_string(),
                    t.success,
                ),
                Err(why) => (format!("Re-encoded to match the first: {why}"), t.warning),
            };
            for line in wrap(&mut p.tx, &text, small, max_x - x0) {
                p.tx.draw(&mut p.cv, x0, y, &line, small, c);
                y += small as i32 * 13 / 10;
            }
            p.tx.draw(
                &mut p.cv,
                x0,
                y + s / 3,
                "Alt+↑↓ moves · Delete removes",
                small,
                t.muted,
            );
            y += s * 2;
        }
        let add = format!("{} Add files", p.tx.icon_or(nf::ADD, "+"));
        button(p, t, x0, y, &add, Hit::Open, s, false);
    } else {
        let rows = st.rows();
        for (k, (label, opts, chosen)) in rows.iter().enumerate() {
            let on = k == st.row;
            if on {
                p.cv.round(r.x + s / 3, y - s / 5, s / 5, s * 5 / 4, s / 10, t.accent);
            }
            p.tx.draw(
                &mut p.cv,
                x0,
                y,
                label,
                small,
                if on { t.accent } else { t.muted },
            );
            p.hits
                .push((Rect::new(r.x, y - s / 5, r.w, s * 3 / 2), Hit::Row(k)));
            y += small as i32 * 3 / 2;
            y = chips(p, t, s, x0, y, max_x, opts, *chosen, k) + s * 2 / 3;
        }
        if tool.ranged() {
            let part = match st.range() {
                Some((a, b)) => format!("Part: {} to {}", super::clock(a), super::clock(b)),
                None => "Part: the whole file".into(),
            };
            p.tx.draw(
                &mut p.cv,
                x0,
                y,
                &part,
                small,
                if st.range().is_some() {
                    t.foreground
                } else {
                    t.muted
                },
            );
            y += small as i32 * 3 / 2;
        }
    }
    // The result and the start button at the bottom.
    let go_h = s * 5 / 2;
    let go = Rect::new(x0, r.bottom() - s - go_h, max_x - x0, go_h);
    let target = st.target();
    let ty = go.y - s * 3;
    match &target {
        Some(Ok(path)) => {
            p.tx.draw(&mut p.cv, x0, ty, "Result", small, t.muted);
            let name = path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            p.tx.fit(
                &mut p.cv,
                x0,
                ty + small as i32 * 13 / 10,
                &name,
                t.size,
                t.foreground,
                max_x - x0,
            );
        }
        Some(Err(e)) => {
            let lines = wrap(&mut p.tx, e, small, max_x - x0);
            let mut yy = go.y - s / 2 - lines.len() as i32 * small as i32 * 13 / 10;
            for line in lines {
                p.tx.draw(&mut p.cv, x0, yy, &line, small, t.muted);
                yy += small as i32 * 13 / 10;
            }
        }
        None => {}
    }
    let _ = y;
    let ready = matches!(target, Some(Ok(_)));
    let bg = if ready { t.accent } else { t.raised };
    let fg = if ready { t.background } else { t.muted };
    p.cv.round(go.x, go.y, go.w, go.h, s / 2, bg);
    let label = format!("{}   Enter", tool.title());
    let lw = p.tx.width(&label, t.size);
    p.tx.draw(
        &mut p.cv,
        go.x + (go.w - lw) / 2,
        go.y + (go.h - t.size as i32 * 5 / 4) / 2,
        &label,
        t.size,
        fg,
    );
    p.hits.push((go, Hit::Go));
}

fn draw_jobs(p: &mut Painter, st: &State, l: &Layout, t: &Theme, s: i32) {
    let r = l.jobs;
    p.cv.fill(r.x, r.y, r.w, r.h, t.surface);
    p.cv.fill(r.x, r.y, r.w, 1, t.border);
    let small = t.size * 8 / 10;
    let x0 = r.x + s;
    p.tx.draw(&mut p.cv, x0, r.y + s / 2, "JOBS", small, t.muted);
    let hint = "They go on when the window closes · Ctrl+Enter plays the newest result";
    let hw = p.tx.width(hint, small);
    p.tx.draw(
        &mut p.cv,
        r.x + r.w - s - hw,
        r.y + s / 2,
        hint,
        small,
        t.muted,
    );
    let row_h = s * 2;
    let mut y = r.y + s * 2;
    if st.jobs.is_empty() {
        p.tx.draw(
            &mut p.cv,
            x0,
            y + s / 4,
            "Nothing running. Choose a tool and press Enter.",
            t.size * 9 / 10,
            t.muted,
        );
        return;
    }
    let max_rows = ((r.bottom() - y - s / 3) / row_h).max(1) as usize;
    for (i, j) in st.jobs.iter().enumerate().take(max_rows) {
        let size = t.size * 9 / 10;
        let ty = y + (row_h - size as i32 * 5 / 4) / 2;
        let (mark, c) = match j.state.as_str() {
            "done" => (p.tx.icon_or(nf::CHECK, "✓"), t.success),
            "failed" => (p.tx.icon_or(nf::STATUS_ERROR, "!"), t.error),
            "cancelled" => (p.tx.icon_or(nf::CROSS, "×"), t.muted),
            _ => (p.tx.icon_or(nf::TASK_RUNNING, "…"), t.accent),
        };
        p.tx.draw(&mut p.cv, x0, ty, &mark, size, c);
        let name = j
            .output
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let label = format!("{} · {name}", j.title);
        let name_w = (r.w * 2 / 5).max(s * 10);
        p.tx.fit(
            &mut p.cv,
            x0 + s * 3 / 2,
            ty,
            &label,
            size,
            t.foreground,
            name_w,
        );
        let bx = x0 + s * 2 + name_w;
        // Buttons first (right), then the bar or the message between.
        let mut right = r.x + r.w - s;
        let acts: Vec<(&str, JobAct)> = match j.state.as_str() {
            "running" => vec![("Cancel", JobAct::Cancel)],
            "done" => vec![
                ("Clear", JobAct::Dismiss),
                ("Use", JobAct::Use),
                ("Folder", JobAct::Folder),
                ("Play", JobAct::Play),
            ],
            _ => vec![("Clear", JobAct::Dismiss)],
        };
        for (label, act) in acts {
            let bw = button_width(p, label, s);
            right -= bw;
            button(
                p,
                t,
                right,
                y + (row_h - s * 17 / 10) / 2,
                label,
                Hit::Job(i, act),
                s,
                act == JobAct::Play,
            );
            right -= s / 3;
        }
        let span = right - bx - s;
        if j.state == "running" {
            let bar_h = s / 2;
            let by = y + (row_h - bar_h) / 2;
            let bw = (span - s * 9).max(s * 4);
            p.cv.round(bx, by, bw, bar_h, bar_h / 2, t.raised);
            let fw = ((bw as f64) * j.fraction.clamp(0.0, 1.0)).round() as i32;
            if fw > 0 {
                p.cv.round(bx, by, fw.max(bar_h), bar_h, bar_h / 2, t.accent);
            }
            let txt = format!("{:.0} % {}", j.fraction * 100.0, j.stage);
            p.tx.fit(
                &mut p.cv,
                bx + bw + s / 2,
                ty,
                &txt,
                small,
                t.muted,
                span - bw - s / 2,
            );
        } else {
            let (txt, c) = match j.state.as_str() {
                "done" => (j.message.clone(), t.muted),
                "cancelled" => ("Cancelled".to_string(), t.muted),
                _ => (j.message.clone(), t.error),
            };
            p.tx.fit(&mut p.cv, bx, ty, &txt, small, c, span);
        }
        y += row_h;
    }
}

#[allow(clippy::too_many_arguments)]
fn dialog(
    p: &mut Painter,
    w: i32,
    h: i32,
    t: &Theme,
    s: i32,
    dw: i32,
    dh: i32,
    title: &str,
) -> Rect {
    p.cv.blend(0, 0, w, h, 0x000000, 140);
    let dw = dw.min(w - 2 * s);
    let dh = dh.min(h - 2 * s);
    let r = Rect::new((w - dw) / 2, (h - dh) / 2, dw, dh);
    p.cv.round(r.x - 1, r.y - 1, r.w + 2, r.h + 2, s / 2, t.border);
    p.cv.round(r.x, r.y, r.w, r.h, s / 2, t.surface);
    p.tx.draw(
        &mut p.cv,
        r.x + s,
        r.y + s * 2 / 3,
        title,
        t.size * 11 / 10,
        t.foreground,
    );
    p.hits.push((Rect::new(0, 0, w, h), Hit::Block));
    r
}

fn draw_browser(p: &mut Painter, st: &State, w: i32, h: i32, t: &Theme, s: i32) {
    let Some(b) = &st.browser else { return };
    let title = if st.adding {
        "Add files to merge"
    } else {
        "Open a video"
    };
    let r = dialog(p, w, h, t, s, s * 46, s * 34, title);
    let small = t.size * 85 / 100;
    let mut y = r.y + s * 5 / 2;
    p.tx.fit(
        &mut p.cv,
        r.x + s,
        y,
        &b.dir.display().to_string(),
        small,
        t.muted,
        r.w - 2 * s,
    );
    y += s * 3 / 2;
    let field = Rect::new(r.x + s, y, r.w - 2 * s, s * 2);
    p.cv.round(field.x, field.y, field.w, field.h, s / 3, t.background);
    let (shown, c) = if b.filter.is_empty() {
        ("Type to filter".to_string(), t.muted)
    } else {
        (format!("{}▏", b.filter), t.foreground)
    };
    p.tx.fit(
        &mut p.cv,
        field.x + s / 2,
        field.y + s / 4,
        &shown,
        t.size,
        c,
        field.w - s,
    );
    y += s * 5 / 2;
    let row_h = s * 9 / 5;
    let bottom = r.y + r.h - s * 4;
    let rows = ((bottom - y) / row_h).max(1) as usize;
    let visible = b.visible();
    let first = (b.selected + 1).saturating_sub(rows);
    p.cv.set_clip(r.x, y, r.w, bottom - y);
    for (k, e) in visible.iter().enumerate().skip(first).take(rows) {
        let ry = y + (k - first) as i32 * row_h;
        let row = Rect::new(r.x + s / 2, ry, r.w - s, row_h - 2);
        if k == b.selected {
            p.cv.round(row.x, row.y, row.w, row.h, s / 3, t.selected);
        }
        let marked = b.marked.contains(&e.path);
        let ic = if e.dir {
            p.tx.icon_or(nf::FOLDER, "▸")
        } else if marked {
            p.tx.icon_or(nf::CHECK, "✓")
        } else {
            p.tx.icon_or(nf::FILE_VIDEO, " ")
        };
        p.tx.draw(
            &mut p.cv,
            row.x + s / 2,
            ry + s / 5,
            &ic,
            t.size,
            if marked { t.success } else { t.muted },
        );
        let name = if e.dir {
            format!("{}/", e.name)
        } else {
            e.name.clone()
        };
        p.tx.fit(
            &mut p.cv,
            row.x + s * 2,
            ry + s / 5,
            &name,
            t.size,
            t.foreground,
            row.w - s * 8,
        );
        if !e.dir {
            let size = probe::human_size(e.size);
            let sw = p.tx.width(&size, small);
            p.tx.draw(
                &mut p.cv,
                row.x + row.w - sw - s / 2,
                ry + s / 4,
                &size,
                small,
                t.muted,
            );
        }
        p.hits.push((row, Hit::Entry(k)));
    }
    if visible.is_empty() {
        p.tx.draw(
            &mut p.cv,
            r.x + s,
            y + s / 2,
            "No videos here.",
            t.size,
            t.muted,
        );
    }
    p.cv.no_clip();
    let by = r.y + r.h - s * 5 / 2;
    let up = format!("{} Up", p.tx.icon_or(nf::ARROW_UP, "↑"));
    let uw = button(p, t, r.x + s, by, &up, Hit::BrowseUp, s, false);
    p.tx.draw(
        &mut p.cv,
        r.x + s + uw + s,
        by + s / 4,
        "Space marks several · Enter opens",
        small,
        t.muted,
    );
    let label = if st.adding { "Add" } else { "Open" };
    let aw = button_width(p, label, s);
    let cw = button_width(p, "Cancel", s);
    let ax = r.x + r.w - s - aw;
    button(p, t, ax, by, label, Hit::BrowseOk, s, true);
    button(
        p,
        t,
        ax - s / 2 - cw,
        by,
        "Cancel",
        Hit::BrowseCancel,
        s,
        false,
    );
}

const KEYS: &[(&str, &str)] = &[
    ("Ctrl+O", "Open a file (with Merge: add files)"),
    (
        "Drop",
        "Files dropped on the window open; several make a merge",
    ),
    ("1 … 8, Tab", "Choose a tool (Shift+Tab, Page Up/Down too)"),
    ("↑ ↓", "Choose a setting (with Merge: a file)"),
    ("← →", "Change the setting"),
    ("Enter", "Start: the job runs in the background"),
    ("Space, J K L", "Play or pause; back 2 s, pause, play"),
    (", .", "One frame back or forward"),
    ("< >", "One second back or forward"),
    ("Home, End", "Start or end of the file"),
    ("I, O", "Mark the start and the end of the part"),
    ("[ ]", "Go to the start or the end of the part"),
    ("Backspace", "Clear the part: the whole file"),
    ("Alt+↑ ↓, Delete", "Merge: move a file, remove it"),
    ("Ctrl+Enter", "Play the newest result"),
    ("F1", "These keys"),
    ("Esc", "Close (running jobs go on)"),
];

fn draw_help(p: &mut Painter, w: i32, h: i32, t: &Theme, s: i32) {
    let rows = KEYS.len() as i32;
    let r = dialog(p, w, h, t, s, s * 40, s * 4 + rows * s * 3 / 2 + s, "Keys");
    let size = t.size * 9 / 10;
    let mut y = r.y + s * 3;
    for (k, what) in KEYS {
        p.tx.draw(&mut p.cv, r.x + s, y, k, size, t.accent);
        p.tx.fit(
            &mut p.cv,
            r.x + s * 11,
            y,
            what,
            size,
            t.foreground,
            r.w - s * 12,
        );
        y += s * 3 / 2;
    }
}
