//! The tools: each turns a request into one or more ffmpeg runs, writes a
//! hidden `.part` file next to the result and gives it its name only when
//! it is complete. Sources are only read; nothing is ever overwritten.
use super::probe::{self, Info};
use super::run::Reporter;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Trim,
    Compress,
    Convert,
    Audio,
    Rotate,
    Gif,
    Merge,
    Speed,
}

impl Tool {
    pub const ALL: [Tool; 8] = [
        Tool::Trim,
        Tool::Compress,
        Tool::Convert,
        Tool::Audio,
        Tool::Rotate,
        Tool::Gif,
        Tool::Merge,
        Tool::Speed,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Tool::Trim => "trim",
            Tool::Compress => "compress",
            Tool::Convert => "convert",
            Tool::Audio => "audio",
            Tool::Rotate => "rotate",
            Tool::Gif => "gif",
            Tool::Merge => "merge",
            Tool::Speed => "speed",
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Tool::Trim => "Trim",
            Tool::Compress => "Compress",
            Tool::Convert => "Convert",
            Tool::Audio => "Extract sound",
            Tool::Rotate => "Rotate",
            Tool::Gif => "Make a GIF",
            Tool::Merge => "Merge files",
            Tool::Speed => "Change speed",
        }
    }

    pub fn about(self) -> &'static str {
        match self {
            Tool::Trim => "Keep a part. Fast is lossless and starts at a keyframe; exact re-encodes only the edges.",
            Tool::Compress => "Fit a size for mail or chat, or pick a quality.",
            Tool::Convert => "Another format. Copies the streams when they fit, else encodes.",
            Tool::Audio => "The sound alone, copied as it is or encoded.",
            Tool::Rotate => "Turn or flip. Lossless sets the turn; re-encode fixes phone videos everywhere.",
            Tool::Gif => "A looping GIF of the part, with a palette made for it.",
            Tool::Merge => "Join files end to end. Lossless when they match, else matched to the first.",
            Tool::Speed => "Faster or slower; the sound keeps its pitch.",
        }
    }

    pub fn parse(name: &str) -> Option<Tool> {
        Tool::ALL.into_iter().find(|t| t.name() == name)
    }

    /// Whether the tool works on a part (from, to).
    pub fn ranged(self) -> bool {
        !matches!(self, Tool::Merge | Tool::Rotate)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Quality {
    High,
    Medium,
    Low,
}

impl Quality {
    pub fn name(self) -> &'static str {
        match self {
            Quality::High => "high",
            Quality::Medium => "medium",
            Quality::Low => "low",
        }
    }
    fn parse(s: &str) -> Option<Self> {
        match s {
            "high" => Some(Quality::High),
            "medium" => Some(Quality::Medium),
            "low" | "small" => Some(Quality::Low),
            _ => None,
        }
    }
}

/// A turn: clockwise quarter turns, or the file's own turn made real.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Turn {
    Cw(u32),
    Auto,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flip {
    H,
    V,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub tool: Tool,
    pub inputs: Vec<PathBuf>,
    pub output: Option<PathBuf>,
    pub from: Option<f64>,
    pub to: Option<f64>,
    pub exact: bool,
    pub size_mb: Option<f64>,
    pub quality: Option<Quality>,
    pub height: Option<u32>,
    pub format: Option<String>,
    pub turn: Option<Turn>,
    pub flip: Option<Flip>,
    pub bake: bool,
    pub width: Option<u32>,
    pub fps: Option<f64>,
    pub factor: Option<f64>,
    pub mute: bool,
}

impl Request {
    pub fn new(tool: Tool) -> Self {
        Self {
            tool,
            inputs: Vec::new(),
            output: None,
            from: None,
            to: None,
            exact: false,
            size_mb: None,
            quality: None,
            height: None,
            format: None,
            turn: None,
            flip: None,
            bake: false,
            width: None,
            fps: None,
            factor: None,
            mute: false,
        }
    }

    /// The command line that does this request (`niruclip tool ...`
    /// without the program name).
    pub fn args(&self) -> Vec<String> {
        let mut a = vec!["tool".to_string(), self.tool.name().to_string()];
        a.extend(self.inputs.iter().map(|p| p.display().to_string()));
        let mut opt = |k: &str, v: String| {
            a.push(k.to_string());
            a.push(v);
        };
        if let Some(o) = &self.output {
            opt("--output", o.display().to_string());
        }
        if let Some(t) = self.from {
            opt("--from", format!("{t:.3}"));
        }
        if let Some(t) = self.to {
            opt("--to", format!("{t:.3}"));
        }
        if let Some(mb) = self.size_mb {
            opt("--size", format!("{mb}M"));
        }
        if let Some(q) = self.quality {
            opt("--quality", q.name().into());
        }
        if let Some(h) = self.height {
            opt("--height", h.to_string());
        }
        if let Some(f) = &self.format {
            let key = if self.tool == Tool::Convert {
                "--to-format"
            } else {
                "--format"
            };
            opt(key, f.clone());
        }
        if let Some(t) = self.turn {
            opt(
                "--by",
                match t {
                    Turn::Cw(d) => d.to_string(),
                    Turn::Auto => "auto".into(),
                },
            );
        }
        if let Some(f) = self.flip {
            opt("--flip", if f == Flip::H { "h" } else { "v" }.into());
        }
        if let Some(w) = self.width {
            opt("--width", w.to_string());
        }
        if let Some(f) = self.fps {
            opt("--fps", format!("{f}"));
        }
        if let Some(f) = self.factor {
            opt("--factor", format!("{f}"));
        }
        if self.exact {
            a.push("--exact".into());
        }
        if self.bake {
            a.push("--bake".into());
        }
        if self.mute {
            a.push("--mute".into());
        }
        a
    }
}

/// Seconds from "90", "1:30", "01:02:03.5" or "1:30.25".
pub fn parse_time(s: &str) -> Option<f64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    let mut total = 0.0;
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() > 3 {
        return None;
    }
    for (i, p) in parts.iter().enumerate() {
        let v: f64 = p.parse().ok()?;
        if !v.is_finite() || v < 0.0 || (i > 0 && v >= 60.0) {
            return None;
        }
        total = total * 60.0 + v;
    }
    Some(total)
}

/// Megabytes from "25", "25M", "25MB", "1.5G" or "1.5GB".
pub fn parse_size(s: &str) -> Option<f64> {
    let t = s.trim().to_ascii_uppercase();
    let t = t.strip_suffix('B').unwrap_or(&t);
    let (num, mul) = if let Some(n) = t.strip_suffix('G') {
        (n, 1000.0)
    } else if let Some(n) = t.strip_suffix('M') {
        (n, 1.0)
    } else if let Some(n) = t.strip_suffix('K') {
        (n, 0.001)
    } else {
        (t, 1.0)
    };
    let v: f64 = num.trim().parse().ok()?;
    (v.is_finite() && v > 0.0).then_some(v * mul)
}

pub const USAGE: &str = "\
niruclip tool trim FILE --from T --to T [--exact]
niruclip tool compress FILE (--size 25M | --quality high|medium|low) [--height H]
niruclip tool convert FILE --to-format mp4|mkv|webm|mov|gif|mp3|m4a|wav|flac|opus
niruclip tool audio FILE [--format copy|m4a|mp3|wav|flac|opus]
niruclip tool rotate FILE --by 90|180|270|auto [--flip h|v] [--bake]
niruclip tool gif FILE [--from T] [--to T] [--width 480] [--fps 15]
niruclip tool merge FILE FILE [FILE...]
niruclip tool speed FILE --factor 0.25..4 [--mute]
niruclip tools [FILE...]               the window: drop a file, pick a tool, go

Common options:
  --output PATH, -o PATH   the result (a folder or a new file name); the default
                           is next to the source with a describing name
  --from T, --to T         a part of the file (seconds or [hh:]mm:ss[.ms]);
                           trim, compress, convert, audio, gif and speed
  --json                   progress and the result as JSON lines
  --notify                 a desktop notification when done
  --progress-file FILE     keep the job's progress in FILE (for the window)

Nothing is ever overwritten and the sources are only read: the result is
written as a hidden .part file and named when it is complete.
convert also takes --to with a format name (mp4, gif, ...) when --to is not a time.
Exit codes: 0 done, 1 failed or cancelled, 2 wrong usage.";

pub struct Flags {
    pub json: bool,
    pub notify: bool,
    pub progress_file: Option<PathBuf>,
}

/// Parse `niruclip tool NAME ...` (args start after "tool").
pub fn parse_args(args: &[String]) -> Result<(Request, Flags), String> {
    let name = args.first().ok_or("which tool?")?;
    let tool = Tool::parse(name).ok_or_else(|| format!("unknown tool {name}"))?;
    let mut r = Request::new(tool);
    let mut flags = Flags {
        json: false,
        notify: false,
        progress_file: None,
    };
    let mut i = 1;
    while i < args.len() {
        let a = args[i].as_str();
        let mut value = || -> Result<String, String> {
            i += 1;
            args.get(i)
                .cloned()
                .ok_or_else(|| format!("{a} needs a value"))
        };
        match a {
            "-o" | "--output" => r.output = Some(PathBuf::from(value()?)),
            "--from" => {
                let v = value()?;
                r.from = Some(parse_time(&v).ok_or_else(|| format!("bad time {v}"))?);
            }
            "--to" => {
                let v = value()?;
                match parse_time(&v) {
                    Some(t) => r.to = Some(t),
                    None if tool == Tool::Convert => r.format = Some(v.to_ascii_lowercase()),
                    None => return Err(format!("bad time {v}")),
                }
            }
            "--to-format" => r.format = Some(value()?.to_ascii_lowercase()),
            "--exact" => r.exact = true,
            "--size" | "--limit" => {
                let v = value()?;
                r.size_mb = Some(parse_size(&v).ok_or_else(|| format!("bad size {v}"))?);
            }
            "--quality" => {
                let v = value()?;
                r.quality = Some(
                    Quality::parse(&v)
                        .ok_or_else(|| format!("--quality takes high, medium or low, not {v}"))?,
                );
            }
            "--height" => {
                let v = value()?;
                r.height = Some(
                    v.parse()
                        .ok()
                        .filter(|h| *h >= 64)
                        .ok_or_else(|| format!("bad height {v}"))?,
                );
            }
            "--format" => r.format = Some(value()?.to_ascii_lowercase()),
            "--by" => {
                let v = value()?;
                r.turn = Some(match v.as_str() {
                    "90" | "cw" | "right" => Turn::Cw(90),
                    "180" => Turn::Cw(180),
                    "270" | "-90" | "ccw" | "left" => Turn::Cw(270),
                    "0" => Turn::Cw(0),
                    "auto" | "fix" => Turn::Auto,
                    _ => return Err(format!("--by takes 90, 180, 270 or auto, not {v}")),
                });
            }
            "--flip" => {
                let v = value()?;
                r.flip = Some(match v.as_str() {
                    "h" | "horizontal" => Flip::H,
                    "v" | "vertical" => Flip::V,
                    _ => return Err(format!("--flip takes h or v, not {v}")),
                });
            }
            "--bake" => r.bake = true,
            "--width" => {
                let v = value()?;
                r.width = Some(
                    v.parse()
                        .ok()
                        .filter(|w| (16..=4096).contains(w))
                        .ok_or_else(|| format!("bad width {v}"))?,
                );
            }
            "--fps" => {
                let v = value()?;
                r.fps = Some(
                    v.parse()
                        .ok()
                        .filter(|f: &f64| (1.0..=60.0).contains(f))
                        .ok_or_else(|| format!("bad frame rate {v}"))?,
                );
            }
            "--factor" => {
                let v = value()?;
                let v = v.trim_end_matches(['x', 'X']).to_string();
                r.factor = Some(
                    v.parse()
                        .ok()
                        .filter(|f: &f64| (0.25..=4.0).contains(f))
                        .ok_or_else(|| format!("--factor takes 0.25 to 4, not {v}"))?,
                );
            }
            "--mute" => r.mute = true,
            "--json" => flags.json = true,
            "--notify" => flags.notify = true,
            "--progress-file" => flags.progress_file = Some(PathBuf::from(value()?)),
            s if s.starts_with('-') && s.len() > 1 => return Err(format!("unknown option {s}")),
            s => r.inputs.push(PathBuf::from(s)),
        }
        i += 1;
    }
    check(&r)?;
    Ok((r, flags))
}

/// Usage errors that need no file to be read.
pub fn check(r: &Request) -> Result<(), String> {
    match (r.tool, r.inputs.len()) {
        (_, 0) => return Err("which file?".into()),
        (Tool::Merge, 1) => return Err("merge needs two files or more".into()),
        (Tool::Merge, _) => {}
        (_, 1) => {}
        _ => return Err(format!("{} takes one file", r.tool.name())),
    }
    if let (Some(a), Some(b)) = (r.from, r.to) {
        if b <= a {
            return Err("--to must be after --from".into());
        }
    }
    match r.tool {
        Tool::Trim if r.from.is_none() && r.to.is_none() => {
            Err("trim needs --from and/or --to".into())
        }
        Tool::Compress if r.size_mb.is_none() && r.quality.is_none() => {
            Err("compress needs --size or --quality".into())
        }
        Tool::Convert => match r.format.as_deref() {
            None => Err(
                "convert needs --to-format (mp4, mkv, webm, mov, gif, mp3, m4a, wav, flac, opus)"
                    .into(),
            ),
            Some(f) if !CONVERT_FORMATS.contains(&f) => Err(format!("cannot convert to {f}")),
            _ => Ok(()),
        },
        Tool::Audio => match r.format.as_deref() {
            Some(f) if !AUDIO_FORMATS.contains(&f) => Err(format!(
                "--format takes {}, not {f}",
                AUDIO_FORMATS.join(", ")
            )),
            _ => Ok(()),
        },
        Tool::Rotate if r.turn.is_none() && r.flip.is_none() => {
            Err("rotate needs --by and/or --flip".into())
        }
        Tool::Speed if r.factor.is_none() => Err("speed needs --factor".into()),
        _ => Ok(()),
    }
}

pub const CONVERT_FORMATS: [&str; 10] = [
    "mp4", "mkv", "webm", "mov", "gif", "mp3", "m4a", "wav", "flac", "opus",
];
pub const AUDIO_FORMATS: [&str; 6] = ["copy", "m4a", "mp3", "wav", "flac", "opus"];

/// The ffmpeg muxer for a file extension.
pub fn muxer(ext: &str) -> Option<&'static str> {
    Some(match ext {
        "mp4" | "m4v" | "m4a" => "mp4",
        "mov" => "mov",
        "mkv" | "mka" => "matroska",
        "webm" => "webm",
        "gif" => "gif",
        "mp3" => "mp3",
        "wav" => "wav",
        "flac" => "flac",
        "opus" => "opus",
        "ogg" | "oga" => "ogg",
        "ts" | "mts" | "m2ts" => "mpegts",
        "avi" => "avi",
        "aac" => "adts",
        "ac3" => "ac3",
        _ => return None,
    })
}

pub fn is_audio_ext(ext: &str) -> bool {
    matches!(
        ext,
        "m4a" | "mka" | "mp3" | "wav" | "flac" | "opus" | "ogg" | "oga" | "aac" | "ac3"
    )
}

/// The video codec can be copied into this container.
pub fn video_fits(ext: &str, codec: &str) -> bool {
    match ext {
        "mkv" => true,
        "mp4" | "m4v" => matches!(codec, "h264" | "hevc" | "av1" | "mpeg4" | "vp9"),
        "mov" => matches!(
            codec,
            "h264" | "hevc" | "mpeg4" | "prores" | "mjpeg" | "av1"
        ),
        "webm" => matches!(codec, "vp8" | "vp9" | "av1"),
        "avi" => matches!(codec, "mpeg4" | "h264" | "mjpeg"),
        "ts" | "mts" | "m2ts" => matches!(codec, "h264" | "hevc" | "mpeg2video"),
        _ => false,
    }
}

/// The sound codec can be copied into this container.
pub fn audio_fits(ext: &str, codec: &str) -> bool {
    match ext {
        "mkv" | "mka" => true,
        "mp4" | "m4v" | "m4a" | "mov" => {
            matches!(codec, "aac" | "mp3" | "alac" | "ac3" | "eac3")
                || (codec == "opus" && ext != "mov")
        }
        "webm" => matches!(codec, "opus" | "vorbis"),
        "mp3" => codec == "mp3",
        "wav" => codec.starts_with("pcm_"),
        "flac" => codec == "flac",
        "opus" => codec == "opus",
        "ogg" | "oga" => matches!(codec, "vorbis" | "opus" | "flac"),
        "avi" => matches!(codec, "mp3" | "ac3") || codec.starts_with("pcm_"),
        "ts" | "mts" | "m2ts" => matches!(codec, "aac" | "mp3" | "ac3"),
        "aac" => codec == "aac",
        "ac3" => codec == "ac3",
        _ => false,
    }
}

/// The file type a copied sound codec goes into.
pub fn audio_copy_ext(codec: &str) -> &'static str {
    match codec {
        "aac" | "alac" => "m4a",
        "mp3" => "mp3",
        "opus" => "opus",
        "vorbis" => "ogg",
        "flac" => "flac",
        "ac3" => "ac3",
        c if c.starts_with("pcm_") => "wav",
        _ => "mka",
    }
}

/// Encoder arguments for the picture in a container.
pub fn video_encoder(ext: &str, crf: u32) -> Vec<String> {
    let v: Vec<&str> = if ext == "webm" {
        vec![
            "-c:v",
            "libvpx-vp9",
            "-b:v",
            "0",
            "-row-mt",
            "1",
            "-deadline",
            "good",
            "-cpu-used",
            "4",
        ]
    } else {
        vec![
            "-c:v", "libx264", "-preset", "medium", "-pix_fmt", "yuv420p",
        ]
    };
    let mut v: Vec<String> = v.into_iter().map(String::from).collect();
    let crf = if ext == "webm" { crf + 12 } else { crf };
    v.extend(["-crf".into(), crf.to_string()]);
    v
}

/// Encoder arguments for the sound in a container.
pub fn audio_encoder(ext: &str) -> Vec<String> {
    let v: &[&str] = match ext {
        "webm" | "opus" | "ogg" | "oga" => &["-c:a", "libopus", "-b:a", "128k"],
        "mp3" | "avi" => &["-c:a", "libmp3lame", "-q:a", "2"],
        "flac" => &["-c:a", "flac"],
        "wav" => &["-c:a", "pcm_s16le"],
        _ => &["-c:a", "aac", "-b:a", "192k"],
    };
    v.iter().map(|s| s.to_string()).collect()
}

fn mp4ish(ext: &str) -> bool {
    matches!(ext, "mp4" | "m4v" | "m4a" | "mov")
}

pub fn ext_of(p: &Path) -> String {
    p.extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default()
}

fn stem(p: &Path) -> String {
    p.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "video".into())
}

/// A free name in `folder`: `base.ext`, then `base-2.ext` and so on.
pub fn free_name(folder: &Path, base: &str, ext: &str) -> PathBuf {
    crate::edit::export::free_name(folder, base, ext)
}

fn writable(dir: &Path) -> bool {
    use std::os::unix::ffi::OsStrExt;
    let Ok(c) = std::ffi::CString::new(dir.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: a valid C string; access only reads it.
    dir.is_dir() && unsafe { libc::access(c.as_ptr(), libc::W_OK) } == 0
}

/// The suffix and extension of the default result name, from what is
/// known before reading the file (the extension may change after).
pub fn suffix(r: &Request, ext: &str) -> (String, String) {
    let speed = |f: f64| {
        let s = format!("{f}");
        format!("-{s}x")
    };
    match r.tool {
        Tool::Trim => ("-trim".into(), ext.into()),
        Tool::Compress => match (r.size_mb, r.quality) {
            (Some(mb), _) => {
                let mb = if mb.fract().abs() < 1e-9 {
                    format!("{}", mb as u64)
                } else {
                    format!("{mb}")
                };
                (format!("-{mb}MB"), "mp4".into())
            }
            (None, Some(q)) => (format!("-{}", q.name()), "mp4".into()),
            _ => ("-compressed".into(), "mp4".into()),
        },
        Tool::Convert => {
            let to = r.format.clone().unwrap_or_else(|| "mp4".into());
            let s = if to == ext || (r.from.is_some() || r.to.is_some()) {
                "-converted"
            } else {
                ""
            };
            (s.into(), to)
        }
        Tool::Audio => (
            String::new(),
            match r.format.as_deref() {
                None | Some("copy") => "m4a".into(),
                Some(f) => f.into(),
            },
        ),
        Tool::Rotate => ("-rotated".into(), ext.into()),
        Tool::Gif => (String::new(), "gif".into()),
        Tool::Merge => ("-merged".into(), ext.into()),
        Tool::Speed => (speed(r.factor.unwrap_or(1.0)), ext.into()),
    }
}

/// Where the result goes: `--output` (a folder or a new file), else next to
/// the (first) source, or the Videos folder when that is not writable.
pub fn target(r: &Request, suffix: &str, ext: &str) -> Result<PathBuf, String> {
    let first = &r.inputs[0];
    let base = format!("{}{suffix}", stem(first));
    let out = match &r.output {
        Some(o) if o.is_dir() => free_name(o, &base, ext),
        Some(o) => {
            if o.exists() {
                return Err(format!(
                    "{} exists: NIRUCLIP never overwrites a file",
                    o.display()
                ));
            }
            o.clone()
        }
        None => {
            let dir = first
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .map(Path::to_path_buf)
                .unwrap_or_else(|| PathBuf::from("."));
            let dir = if writable(&dir) {
                dir
            } else {
                crate::edit::videos_dir()
            };
            free_name(&dir, &base, ext)
        }
    };
    let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let co = out
        .parent()
        .map(|d| canon(d).join(out.file_name().unwrap_or_default()))
        .unwrap_or_else(|| out.clone());
    if r.inputs.iter().any(|i| canon(i) == co) {
        return Err("the result cannot be written over a source".into());
    }
    if muxer(&ext_of(&out)).is_none() {
        return Err(format!(
            "{} has a file type NIRUCLIP cannot write",
            out.display()
        ));
    }
    Ok(out)
}

/// The hidden file the result is written to until it is complete.
pub fn part_path(target: &Path) -> PathBuf {
    let name = target
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    target.with_file_name(format!(".{name}.{}.part", std::process::id()))
}

/// Give the finished part its name without ever replacing a file: a link
/// fails when the name is taken, then the next free name is used.
pub fn place(part: &Path, target: &Path) -> Result<PathBuf, String> {
    let ext = ext_of(target);
    let dir = target.parent().unwrap_or(Path::new("."));
    let base = stem(target);
    let mut candidate = target.to_path_buf();
    for n in 2..1000 {
        match std::fs::hard_link(part, &candidate) {
            Ok(()) => {
                let _ = std::fs::remove_file(part);
                return Ok(candidate);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                candidate = dir.join(format!("{base}-{n}.{ext}"));
            }
            Err(_) => {
                // A file system without links: check, then rename.
                if candidate.exists() {
                    candidate = dir.join(format!("{base}-{n}.{ext}"));
                    continue;
                }
                std::fs::rename(part, &candidate)
                    .map_err(|e| format!("could not name the result: {e}"))?;
                return Ok(candidate);
            }
        }
    }
    Err("no free name for the result".into())
}

/// The part of the file a request covers, in file seconds.
pub fn span(r: &Request, info: &Info) -> Result<(f64, f64), String> {
    let d = info.duration.max(0.0);
    let a = r.from.unwrap_or(0.0).clamp(0.0, d);
    let b = r.to.unwrap_or(d).clamp(0.0, d);
    if b - a < 0.05 {
        return Err(format!(
            "nothing to keep: {} to {} of a {} file",
            super::clock(a),
            super::clock(b),
            super::clock(d)
        ));
    }
    Ok((a, b))
}

fn s(v: &[&str]) -> Vec<String> {
    v.iter().map(|x| x.to_string()).collect()
}

/// `-ss A -t D -i FILE`, leaving out what is not needed.
pub fn input(path: &Path, from: f64, length: Option<f64>) -> Vec<String> {
    let mut a = Vec::new();
    if from > 0.0005 {
        a.extend(["-ss".into(), format!("{from:.3}")]);
    }
    if let Some(l) = length {
        a.extend(["-t".into(), format!("{l:.3}")]);
    }
    a.extend(["-i".into(), path.display().to_string()]);
    a
}

/// The keyframe at or before `t` (0 when there is none).
pub fn key_before(keys: &[f64], t: f64) -> f64 {
    keys.iter()
        .copied()
        .filter(|k| *k <= t + 0.0005)
        .fold(0.0, f64::max)
}

/// The first keyframe at or after `t`.
pub fn key_after(keys: &[f64], t: f64) -> Option<f64> {
    keys.iter().copied().find(|k| *k >= t - 0.0005)
}

/// Turn filters: `turn` clockwise degrees, then a flip.
pub fn turn_filters(turn: u32, flip: Option<Flip>) -> Vec<&'static str> {
    let mut f = match turn % 360 {
        90 => vec!["transpose=1"],
        180 => vec!["hflip", "vflip"],
        270 => vec!["transpose=2"],
        _ => vec![],
    };
    match flip {
        Some(Flip::H) => f.push("hflip"),
        Some(Flip::V) => f.push("vflip"),
        None => {}
    }
    f
}

/// atempo filters for a speed (each step within 0.5..2).
pub fn atempo(speed: f64) -> Vec<String> {
    let mut left = speed.clamp(0.25, 4.0);
    let mut out = Vec::new();
    while left >= 2.0 - 1e-9 {
        out.push("atempo=2.0".to_string());
        left /= 2.0;
    }
    while left <= 0.5 + 1e-9 {
        out.push("atempo=0.5".to_string());
        left /= 0.5;
    }
    if (left - 1.0).abs() > 1e-6 {
        out.push(format!("atempo={left:.6}"));
    }
    out
}

/// Whether merge can join the files without encoding.
pub fn joinable(infos: &[Info]) -> Result<(), String> {
    let first = &infos[0];
    for i in &infos[1..] {
        let name = i.path.file_name().unwrap_or_default().to_string_lossy();
        match (&first.video, &i.video) {
            (Some(a), Some(b)) => {
                if a.codec != b.codec {
                    return Err(format!("{name} has {} pictures", b.codec));
                }
                if (a.width, a.height) != (b.width, b.height) {
                    return Err(format!("{name} is {}×{}", b.width, b.height));
                }
                if a.pix_fmt != b.pix_fmt || a.rate != b.rate || a.rotation != b.rotation {
                    return Err(format!("{name} has another frame format or rate"));
                }
            }
            (None, None) => {}
            _ => return Err(format!("{name} differs in having a picture")),
        }
        match (&first.audio, &i.audio) {
            (Some(a), Some(b)) => {
                if a != b {
                    return Err(format!("{name} has other sound"));
                }
            }
            (None, None) => {}
            _ => return Err(format!("{name} differs in having sound")),
        }
    }
    Ok(())
}

/// The concat demuxer's list.
pub fn concat_list(files: &[(PathBuf, Option<f64>)]) -> String {
    let mut s = String::from("ffconcat version 1.0\n");
    for (f, d) in files {
        let p = f.display().to_string().replace('\'', "'\\''");
        s.push_str(&format!("file '{p}'\n"));
        if let Some(d) = d {
            s.push_str(&format!("duration {d:.6}\n"));
        }
    }
    s
}

// ── Running ────────────────────────────────────────────────────────────────

pub struct Outcome {
    pub output: PathBuf,
    pub note: String,
}

struct Work {
    dir: PathBuf,
}

impl Work {
    fn new() -> Result<Self, String> {
        let base = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
            .unwrap_or_else(std::env::temp_dir);
        let dir = base.join(format!("niruclip-tool-{}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(Self { dir })
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Removes the part file unless the result was placed.
struct Part(PathBuf);

impl Drop for Part {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The result's name for a request on files already read: next to the
/// source with a describing name, never a file that exists.
pub fn planned_target(r: &Request, info: &Info) -> Result<PathBuf, String> {
    let ext = ext_of(&r.inputs[0]);
    let ext = if muxer(&ext).is_some() {
        ext
    } else if info.video.is_some() {
        "mkv".into()
    } else {
        "mka".into()
    };
    let (sfx, mut out_ext) = suffix(r, &ext);
    // Choices that depend on the file.
    match r.tool {
        Tool::Audio => {
            let a = info.audio.as_ref().ok_or("the file has no sound")?;
            if matches!(r.format.as_deref(), None | Some("copy")) {
                out_ext = audio_copy_ext(&a.codec).into();
            }
        }
        Tool::Rotate if !r.bake && r.turn != Some(Turn::Auto) => {
            // A turn is stored in MP4 and MOV; Matroska may not keep it.
            if !mp4ish(&ext) {
                let v = info.video.as_ref().ok_or("the file has no picture")?;
                let a_ok = info
                    .audio
                    .as_ref()
                    .map_or(true, |a| audio_fits("mp4", &a.codec));
                if video_fits("mp4", &v.codec) && a_ok {
                    out_ext = "mp4".into();
                } else {
                    return Err(
                        "this file's codecs cannot carry a lossless turn: use re-encode (--bake)"
                            .into(),
                    );
                }
            }
        }
        _ => {}
    }
    target(r, &sfx, &out_ext)
}

pub fn execute(r: &Request, rep: &mut Reporter) -> Result<Outcome, String> {
    let infos: Vec<Info> = r
        .inputs
        .iter()
        .map(|p| probe::probe(p))
        .collect::<Result<_, _>>()?;
    let info = &infos[0];
    let target = planned_target(r, info)?;
    let part = part_path(&target);
    let _guard = Part(part.clone());
    let work = Work::new()?;
    rep.begin(r, &target);
    let note = match r.tool {
        Tool::Trim => trim(r, info, &part, &work, rep)?,
        Tool::Compress => compress(r, info, &part, &work, rep)?,
        Tool::Convert => convert(r, info, &part, rep)?,
        Tool::Audio => audio(r, info, &part, rep)?,
        Tool::Rotate => rotate(r, info, &part, rep)?,
        Tool::Gif => gif(r, info, &part, rep)?,
        Tool::Merge => merge(&infos, &part, &work, rep)?,
        Tool::Speed => speed(r, info, &part, rep)?,
    };
    let output = place(&part, &target)?;
    Ok(Outcome { output, note })
}

fn out_args(part: &Path) -> Vec<String> {
    let ext = part_ext(part);
    let mut a = Vec::new();
    if mp4ish(&ext) {
        a.extend(s(&["-movflags", "+faststart"]));
    }
    a.extend([
        "-f".into(),
        muxer(&ext).unwrap_or("matroska").into(),
        part.display().to_string(),
    ]);
    a
}

/// The extension of the result a part file stands for.
fn part_ext(part: &Path) -> String {
    let name = part
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = name.trim_start_matches('.').trim_end_matches(".part");
    let name = match name.rsplit_once('.') {
        Some((n, pid)) if pid.chars().all(|c| c.is_ascii_digit()) => n,
        _ => name,
    };
    ext_of(Path::new(name))
}

fn trim(
    r: &Request,
    info: &Info,
    part: &Path,
    work: &Work,
    rep: &mut Reporter,
) -> Result<String, String> {
    let (a, b) = span(r, info)?;
    let ext = part_ext(part);
    let Some(v) = info.video.as_ref() else {
        // Sound alone: every packet is a cut point.
        let mut args = input(&info.path, a, Some(b - a));
        args.extend(s(&["-map", "0:a", "-c", "copy"]));
        args.extend(out_args(part));
        rep.run(&args, b - a, 0.0, 1.0)?;
        return Ok(format!("Kept {} to {}.", super::clock(a), super::clock(b)));
    };
    if r.exact {
        return trim_exact(info, v, part, work, rep, a, b);
    }
    let keys = probe::keyframes(info, &[a]);
    let k = if a < 0.0005 {
        0.0
    } else {
        key_before(&keys, a)
    };
    let mut args = input(
        &info.path,
        if k > 0.0 { k + 0.001 } else { 0.0 },
        Some(b - k),
    );
    args.extend(s(&["-map", "0:v:0", "-map", "0:a?", "-c", "copy"]));
    if ext == "mkv" {
        args.extend(s(&["-map", "0:s?"]));
    }
    args.extend(s(&["-avoid_negative_ts", "make_zero"]));
    args.extend(out_args(part));
    rep.run(&args, b - k, 0.0, 1.0)?;
    // Some indexes (Matroska with few cue points) seek to an earlier
    // keyframe than the one asked for: say where it really starts.
    let fps = if v.fps > 0.0 { v.fps } else { 30.0 };
    let real = count_frames(part)
        .map(|n| (b - n / fps).max(0.0))
        .filter(|r| *r < k - 0.05)
        .unwrap_or(k);
    Ok(if a - real > 0.02 {
        format!(
            "Kept {} to {}: lossless, so it starts at a keyframe {:.2} s earlier (exact cuts on the frame).",
            super::clock(real),
            super::clock(b),
            a - real
        )
    } else {
        format!(
            "Kept {} to {}, lossless.",
            super::clock(real),
            super::clock(b)
        )
    })
}

/// Video packets in a file (no decoding).
fn count_frames(file: &Path) -> Option<f64> {
    let out = std::process::Command::new(super::ffprobe())
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-count_packets",
            "-show_entries",
            "stream=nb_read_packets",
            "-of",
            "csv=p=0",
        ])
        .arg(file)
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .next()?
        .trim()
        .trim_end_matches(',')
        .parse()
        .ok()
}

fn has_encoder(name: &str) -> bool {
    std::process::Command::new(super::ffmpeg())
        .args(["-hide_banner", "-encoders"])
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .any(|l| l.split_whitespace().nth(1) == Some(name))
        })
        .unwrap_or(false)
}

#[allow(clippy::too_many_arguments)]
fn trim_exact(
    info: &Info,
    v: &probe::Video,
    part: &Path,
    work: &Work,
    rep: &mut Reporter,
    a: f64,
    b: f64,
) -> Result<String, String> {
    let fps = if v.fps > 0.0 { v.fps } else { 30.0 };
    let half = 0.5 / fps;
    let total = b - a;
    let keys = probe::keyframes(info, &[a, b]);
    let k1 = key_after(&keys, a - half + 0.0005);
    let k2 = keys
        .iter()
        .copied()
        .filter(|k| *k <= b + half)
        .fold(-1.0, f64::max);
    let (encoder, bsf) = match v.codec.as_str() {
        "h264" => ("libx264", "h264_mp4toannexb"),
        "hevc" if has_encoder("libx265") => ("libx265", "hevc_mp4toannexb"),
        _ => ("", ""),
    };
    let smart = match k1 {
        Some(k1) => !encoder.is_empty() && k2 > k1 + half && v.fps > 0.0,
        None => false,
    };
    if smart {
        let k1 = k1.unwrap_or(a);
        let enc = |from: f64, n: u64, file: &Path| -> Vec<String> {
            let mut x = input(&info.path, from, None);
            x.extend(["-frames:v".into(), n.to_string()]);
            x.extend(s(&["-map", "0:v:0", "-an", "-sn", "-c:v", encoder]));
            x.extend(s(&["-preset", "medium", "-crf", "16"]));
            if !v.pix_fmt.is_empty() {
                x.extend(["-pix_fmt".into(), v.pix_fmt.clone()]);
            }
            if encoder == "libx264" {
                let p = v.profile.to_ascii_lowercase();
                if ["baseline", "main", "high"]
                    .iter()
                    .any(|q| p.starts_with(q))
                    && v.pix_fmt == "yuv420p"
                {
                    x.extend([
                        "-profile:v".into(),
                        p.split_whitespace().next().unwrap_or("high").into(),
                    ]);
                }
            }
            x.extend(s(&["-vsync", "passthrough"]));
            x.extend(s(&["-f", "mpegts"]));
            x.push(file.display().to_string());
            x
        };
        let mut pieces = Vec::new();
        // Frames lie on the keyframes' grid: those from `a` up to the
        // first keyframe, the copied groups, and those from the last
        // keyframe up to `b`.
        let nh = ((k1 - a) * fps + 1e-3).floor().max(0.0) as u64;
        let nm = ((k2 - k1) * fps).round().max(0.0) as u64;
        let nt = ((b - k2) * fps - 1e-3).ceil().max(0.0) as u64;
        let head = work.dir.join("head.ts");
        let mid = work.dir.join("mid.ts");
        let tail = work.dir.join("tail.ts");
        let mut done = 0.0;
        if nh > 0 {
            rep.run(&enc(a, nh, &head), k1 - a, 0.0, 0.15)?;
            pieces.push((head.clone(), Some(nh as f64 / fps)));
        }
        done += 0.15;
        // Copied by count: a closed group of pictures ends exactly before
        // the next keyframe in decoding order.
        let mut m = input(&info.path, k1 + 0.001, None);
        m.extend(["-frames:v".into(), nm.to_string()]);
        m.extend(s(&[
            "-map", "0:v:0", "-c", "copy", "-bsf:v", bsf, "-f", "mpegts",
        ]));
        m.push(mid.display().to_string());
        rep.run(&m, k2 - k1, done, 0.15)?;
        pieces.push((mid.clone(), Some(nm as f64 / fps)));
        done += 0.15;
        if nt > 0 {
            rep.run(&enc(k2, nt, &tail), b - k2, done, 0.15)?;
            pieces.push((tail.clone(), Some(nt as f64 / fps)));
        }
        done += 0.15;
        let list = work.dir.join("list.ffconcat");
        std::fs::write(&list, concat_list(&pieces)).map_err(|e| e.to_string())?;
        let ext = part_ext(part);
        let mut j = s(&["-f", "concat", "-safe", "0", "-i"]);
        j.push(list.display().to_string());
        j.extend(input(&info.path, a, Some(total)));
        j.extend(s(&["-map", "0:v:0", "-map", "1:a?", "-c:v", "copy"]));
        j.extend(audio_encoder(&ext));
        j.extend(out_args(part));
        rep.run(&j, total, done, 0.15)?;
        done += 0.15;
        rep.stage("Checking the cut");
        if valid(part, total, fps, (nh + nm + nt) as f64) {
            rep.progress(1.0);
            return Ok(format!(
                "Kept {} to {} to the frame: {:.2} s re-encoded at the edges, {:.2} s copied.",
                super::clock(a),
                super::clock(b),
                (k1 - a) + (b - k2),
                k2 - k1
            ));
        }
        let _ = std::fs::remove_file(part);
        rep.stage("The joined cut did not check out: encoding the whole part");
        full_reencode(info, part, rep, a, b, done)?;
        return Ok(format!(
            "Kept {} to {} to the frame (the whole part was re-encoded: the quick join did not check out).",
            super::clock(a),
            super::clock(b)
        ));
    }
    full_reencode(info, part, rep, a, b, 0.0)?;
    let why = if encoder.is_empty() {
        format!("{} cannot be re-encoded at the edges only", v.codec)
    } else {
        "no keyframe inside the part".into()
    };
    Ok(format!(
        "Kept {} to {} to the frame, re-encoded ({why}).",
        super::clock(a),
        super::clock(b)
    ))
}

fn full_reencode(
    info: &Info,
    part: &Path,
    rep: &mut Reporter,
    a: f64,
    b: f64,
    done: f64,
) -> Result<(), String> {
    let ext = part_ext(part);
    let mut x = input(&info.path, a, Some(b - a));
    x.extend(s(&["-map", "0:v:0", "-map", "0:a?"]));
    x.extend(video_encoder(&ext, 18));
    x.extend(audio_encoder(&ext));
    x.extend(out_args(part));
    rep.run(&x, b - a, done, 1.0 - done)
}

/// A cut checks out when it has the frames asked for (two either way) and
/// decodes without an error.
fn valid(file: &Path, length: f64, fps: f64, frames: f64) -> bool {
    let n = count_frames(file).unwrap_or(-100.0);
    let want = if frames > 0.0 { frames } else { length * fps };
    if (n - want).abs() > 2.5 {
        return false;
    }
    std::process::Command::new(super::ffmpeg())
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(file)
        .args(["-map", "0:v:0", "-f", "null", "-"])
        .output()
        .map(|o| o.status.success() && String::from_utf8_lossy(&o.stderr).trim().is_empty())
        .unwrap_or(false)
}

/// The largest of the usual heights that keeps enough bits a pixel for
/// screen text to stay readable (as the editor's size fit).
pub fn height_for(bits: f64, w: u32, h: u32, fps: f64) -> u32 {
    let mut height = h;
    for candidate in [h, 1080, 720, 540, 480, 360] {
        if candidate > h {
            continue;
        }
        height = candidate;
        let cw = f64::from(w) * f64::from(candidate) / f64::from(h.max(1));
        if bits / (cw * f64::from(candidate) * fps.max(1.0)) >= 0.035 {
            break;
        }
    }
    height
}

/// Compress: settings from a size or a quality.
/// Video bits/s for two passes (or None for a quality), crf, audio kbit/s,
/// preset and the height to scale to.
pub type Plan = (Option<f64>, u32, u32, &'static str, Option<u32>);

pub fn compress_plan(r: &Request, info: &Info, seconds: f64) -> Result<Plan, String> {
    // (video bits/s for two passes, crf, audio kbit/s, preset, height)
    let v = info
        .video
        .as_ref()
        .ok_or("the file has no picture: use the audio tool")?;
    let (w, h) = v.shown();
    let fps = if v.fps > 0.0 { v.fps } else { 30.0 };
    let cap = |height: u32| -> Option<u32> {
        let height = r.height.map_or(height, |c| c.min(height));
        (height < h).then_some(height & !1)
    };
    if let Some(mb) = r.size_mb {
        let audio_k = if info.audio.is_none() {
            0
        } else if mb * 8.0e3 / seconds.max(0.1) < 600.0 {
            64
        } else if mb * 8.0e3 / seconds.max(0.1) < 1500.0 {
            96
        } else {
            128
        };
        // The editor's size fit: 6 % kept for the container, and a smaller
        // picture when the bits per pixel get too few for screen text.
        let audio = f64::from(audio_k) * 1000.0;
        let mut bits = (mb * 8.0e6 * 0.94 / seconds.max(0.1) - audio).max(30_000.0);
        // A part that already fits is not blown up to the size: it gets a
        // little less than the source's own rate, so the result is smaller.
        if info.bitrate > 0 {
            let source = info.bitrate as f64 - audio;
            if source > 30_000.0 {
                bits = bits.min(source * 0.8);
            }
        }
        let height = height_for(bits, w, h, fps);
        return Ok((Some(bits), 0, audio_k, "medium", cap(height)));
    }
    Ok(match r.quality.unwrap_or(Quality::Medium) {
        Quality::High => (None, 20, 160, "slow", cap(h)),
        Quality::Medium => (None, 23, 128, "medium", cap(h)),
        Quality::Low => (None, 28, 96, "medium", cap(h.min(720))),
    })
}

fn compress(
    r: &Request,
    info: &Info,
    part: &Path,
    work: &Work,
    rep: &mut Reporter,
) -> Result<String, String> {
    let (a, b) = span(r, info)?;
    let seconds = b - a;
    let (bits, crf, audio_k, preset, height) = compress_plan(r, info, seconds)?;
    let vf = height.map(|h| format!("scale=-2:{h}:flags=lanczos"));
    let common = |pass: Option<u32>, rate: f64| -> Vec<String> {
        let mut x = input(&info.path, a, Some(seconds));
        x.extend(s(&["-map", "0:v:0"]));
        if pass != Some(1) && audio_k > 0 {
            x.extend(s(&["-map", "0:a:0?", "-c:a", "aac"]));
            x.extend(["-b:a".into(), format!("{audio_k}k")]);
        } else {
            x.push("-an".into());
        }
        if let Some(f) = &vf {
            x.extend(["-vf".into(), f.clone()]);
        }
        x.extend(s(&[
            "-c:v", "libx264", "-pix_fmt", "yuv420p", "-preset", preset,
        ]));
        match pass {
            Some(p) => {
                x.extend(["-b:v".into(), format!("{}", rate.round() as u64)]);
                x.extend(["-pass".into(), p.to_string(), "-passlogfile".into()]);
                x.push(work.dir.join("pass").display().to_string());
            }
            None => x.extend(["-crf".into(), crf.to_string()]),
        }
        x
    };
    match bits {
        Some(rate) => {
            let mb = r.size_mb.unwrap_or(1.0);
            let limit = (mb * 1e6) as u64;
            let mut p1 = common(Some(1), rate);
            p1.extend(s(&["-f", "null", "-"]));
            rep.stage("Pass 1 of 2");
            rep.run(&p1, seconds, 0.0, 0.4)?;
            let mut rate = rate;
            for attempt in 0..3 {
                rep.stage(if attempt == 0 {
                    "Pass 2 of 2"
                } else {
                    "A little over the size: once more, a little smaller"
                });
                let _ = std::fs::remove_file(part);
                let mut p2 = common(Some(2), rate);
                p2.extend(out_args(part));
                rep.run(&p2, seconds, 0.4, 0.6)?;
                let size = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
                if size <= limit {
                    let h = height.map(|h| format!(", {h}p")).unwrap_or_default();
                    return Ok(format!(
                        "{} (limit {}){h}.",
                        probe::human_size(size),
                        probe::human_size(limit)
                    ));
                }
                rate *= 0.9 * limit as f64 / size as f64;
            }
            Err("could not get under the size: try a larger size or a shorter part".into())
        }
        None => {
            let mut x = common(None, 0.0);
            x.extend(out_args(part));
            rep.run(&x, seconds, 0.0, 1.0)?;
            let size = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
            Ok(format!(
                "{} (was {}).",
                probe::human_size(size),
                probe::human_size(info.size)
            ))
        }
    }
}

fn convert(r: &Request, info: &Info, part: &Path, rep: &mut Reporter) -> Result<String, String> {
    let to = part_ext(part);
    if to == "gif" {
        return gif(r, info, part, rep);
    }
    let (a, b) = span(r, info)?;
    let ranged = r.from.is_some() || r.to.is_some();
    let mut x = input(&info.path, a, ranged.then_some(b - a));
    let mut said = Vec::new();
    if is_audio_ext(&to) {
        let au = info.audio.as_ref().ok_or("the file has no sound")?;
        x.extend(s(&["-map", "0:a:0", "-vn"]));
        if audio_fits(&to, &au.codec) {
            x.extend(s(&["-c:a", "copy"]));
            said.push("sound copied");
        } else {
            x.extend(audio_encoder(&to));
            said.push("sound encoded");
        }
    } else {
        let v = info.video.as_ref().ok_or("the file has no picture")?;
        x.extend(s(&["-map", "0:v:0"]));
        if video_fits(&to, &v.codec) {
            x.extend(s(&["-c:v", "copy"]));
            said.push("picture copied");
        } else {
            x.extend(video_encoder(&to, 20));
            said.push("picture encoded");
        }
        if let Some(au) = &info.audio {
            x.extend(s(&["-map", "0:a:0"]));
            if audio_fits(&to, &au.codec) {
                x.extend(s(&["-c:a", "copy"]));
                said.push("sound copied");
            } else {
                x.extend(audio_encoder(&to));
                said.push("sound encoded");
            }
        }
    }
    x.extend(out_args(part));
    rep.run(&x, b - a, 0.0, 1.0)?;
    let mut note = said.join(", ");
    if let Some(c) = note.get(..1) {
        note = c.to_uppercase() + &note[1..];
    }
    Ok(format!("{note}."))
}

fn audio(r: &Request, info: &Info, part: &Path, rep: &mut Reporter) -> Result<String, String> {
    let (a, b) = span(r, info)?;
    let ranged = r.from.is_some() || r.to.is_some();
    let au = info.audio.as_ref().ok_or("the file has no sound")?;
    let to = part_ext(part);
    let mut x = input(&info.path, a, ranged.then_some(b - a));
    x.extend(s(&["-map", "0:a:0", "-vn", "-sn"]));
    let copy = matches!(r.format.as_deref(), None | Some("copy"));
    if copy {
        x.extend(s(&["-c:a", "copy"]));
    } else {
        x.extend(audio_encoder(&to));
    }
    x.extend(out_args(part));
    rep.run(&x, b - a, 0.0, 1.0)?;
    Ok(if copy {
        format!("{} sound copied as it is.", au.codec.to_uppercase())
    } else {
        format!("Sound encoded to {}.", to.to_uppercase())
    })
}

fn rotate(r: &Request, info: &Info, part: &Path, rep: &mut Reporter) -> Result<String, String> {
    let v = info.video.as_ref().ok_or("the file has no picture")?;
    let d = info.duration;
    let ext = part_ext(part);
    let bake = r.bake || r.turn == Some(Turn::Auto);
    let extra = match r.turn {
        Some(Turn::Cw(t)) => t,
        _ => 0,
    };
    if r.turn == Some(Turn::Auto) && v.rotation == 0 && r.flip.is_none() {
        return Err("the picture has no turn to fix: it is upright already".into());
    }
    if bake {
        // ffmpeg applies the file's own turn while decoding; the extra turn
        // and the flip are filters, and the result carries no turn.
        let mut x = input(&info.path, 0.0, None);
        let f = turn_filters(extra, r.flip);
        if !f.is_empty() {
            x.extend(["-vf".into(), f.join(",")]);
        }
        x.extend(s(&["-map", "0:v:0", "-map", "0:a?"]));
        x.extend(video_encoder(&ext, 18));
        match &info.audio {
            Some(au) if audio_fits(&ext, &au.codec) => x.extend(s(&["-c:a", "copy"])),
            Some(_) => x.extend(audio_encoder(&ext)),
            None => {}
        }
        x.extend(s(&["-metadata:s:v:0", "rotate=0"]));
        x.extend(out_args(part));
        rep.run(&x, d, 0.0, 1.0)?;
        let total = (v.rotation + extra) % 360;
        return Ok(format!(
            "Re-encoded upright{}: plays the same in every player.",
            if total != 0 {
                format!(" (turned {total}°)")
            } else {
                String::new()
            }
        ));
    }
    let new = (v.rotation + extra) % 360;
    // ffmpeg 6 and later: the display matrix, counter-clockwise.
    let mut x: Vec<String> = Vec::new();
    x.extend(["-display_rotation:v:0".into(), format!("{}", -(new as i64))]);
    match r.flip {
        Some(Flip::H) => x.extend(s(&["-display_hflip:v:0"])),
        Some(Flip::V) => x.extend(s(&["-display_vflip:v:0"])),
        None => {}
    }
    x.extend(input(&info.path, 0.0, None));
    x.extend(s(&["-map", "0:v:0", "-map", "0:a?", "-c", "copy"]));
    x.extend(out_args(part));
    let first = rep.run(&x, d, 0.0, 1.0);
    if let Err(e) = first {
        let old_ffmpeg = e.contains("display_rotation") || e.contains("Unrecognized option");
        if !old_ffmpeg {
            return Err(e);
        }
        if r.flip.is_some() {
            return Err("this ffmpeg cannot flip without re-encoding: use --bake".into());
        }
        // ffmpeg 4 and 5: the rotate tag, clockwise.
        let _ = std::fs::remove_file(part);
        let mut x = input(&info.path, 0.0, None);
        x.extend(s(&["-map", "0:v:0", "-map", "0:a?", "-c", "copy"]));
        x.extend(["-metadata:s:v:0".into(), format!("rotate={new}")]);
        x.extend(out_args(part));
        rep.run(&x, d, 0.0, 1.0)?;
    }
    let got = probe::probe(part)
        .ok()
        .and_then(|i| i.video)
        .map(|v| v.rotation);
    if got != Some(new) {
        return Err("the turn did not stick in this file type: use --bake".into());
    }
    Ok(format!(
        "Turned to {new}° without re-encoding (players that ignore the turn: use re-encode)."
    ))
}

fn gif(r: &Request, info: &Info, part: &Path, rep: &mut Reporter) -> Result<String, String> {
    let v = info.video.as_ref().ok_or("the file has no picture")?;
    let (a, b) = span(r, info)?;
    let width = r.width.unwrap_or(480).min(v.shown().0.max(16));
    let fps = r.fps.unwrap_or(15.0);
    let mut x = input(&info.path, a, Some(b - a));
    x.extend([
        "-filter_complex".into(),
        format!(
            "[0:v]fps={fps},scale={width}:-2:flags=lanczos,split[g1][g2];[g1]palettegen=stats_mode=diff[p];[g2][p]paletteuse=dither=bayer:bayer_scale=4[o]"
        ),
        "-map".into(),
        "[o]".into(),
        "-loop".into(),
        "0".into(),
    ]);
    x.extend(out_args(part));
    rep.run(&x, b - a, 0.0, 1.0)?;
    let size = std::fs::metadata(part).map(|m| m.len()).unwrap_or(0);
    Ok(format!(
        "{} s at {width} px and {fps} fps, {}.",
        (b - a).round(),
        probe::human_size(size)
    ))
}

fn merge(infos: &[Info], part: &Path, work: &Work, rep: &mut Reporter) -> Result<String, String> {
    let total: f64 = infos.iter().map(|i| i.duration).sum();
    let ext = part_ext(part);
    let first = &infos[0];
    match joinable(infos) {
        Ok(()) => {
            let list = work.dir.join("merge.ffconcat");
            let files: Vec<(PathBuf, Option<f64>)> = infos
                .iter()
                .map(|i| {
                    (
                        std::fs::canonicalize(&i.path).unwrap_or_else(|_| i.path.clone()),
                        None,
                    )
                })
                .collect();
            std::fs::write(&list, concat_list(&files)).map_err(|e| e.to_string())?;
            let mut x = s(&["-f", "concat", "-safe", "0", "-i"]);
            x.push(list.display().to_string());
            x.extend(s(&["-map", "0:v?", "-map", "0:a?", "-c", "copy"]));
            x.extend(out_args(part));
            rep.run(&x, total, 0.0, 1.0)?;
            Ok(format!("{} files joined without re-encoding.", infos.len()))
        }
        Err(why) => {
            let mut x = Vec::new();
            for i in infos {
                x.extend(input(&i.path, 0.0, None));
            }
            let mut graph = String::new();
            let mut labels = String::new();
            let video = first.video.as_ref();
            if video.is_none() && infos.iter().any(|i| i.video.is_some()) {
                return Err("the first file has no picture: put a video first".into());
            }
            let sound = infos.iter().any(|i| i.audio.is_some());
            let (w, h) = video.map(|v| v.shown()).unwrap_or((0, 0));
            let fps = video
                .map(|v| if v.fps > 0.0 { v.fps } else { 30.0 })
                .unwrap_or(30.0);
            let fps = format!("{:.3}", fps.min(60.0));
            for (k, i) in infos.iter().enumerate() {
                if video.is_some() {
                    if i.video.is_some() {
                        graph.push_str(&format!(
                            "[{k}:v:0]scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1,fps={fps},format=yuv420p[v{k}];"
                        ));
                    } else {
                        graph.push_str(&format!(
                            "color=c=black:s={w}x{h}:r={fps}:d={:.3},format=yuv420p[v{k}];",
                            i.duration
                        ));
                    }
                    labels.push_str(&format!("[v{k}]"));
                }
                if sound {
                    if i.audio.is_some() {
                        graph.push_str(&format!(
                            "[{k}:a:0]aresample=48000,aformat=sample_rates=48000:channel_layouts=stereo[a{k}];"
                        ));
                    } else {
                        graph.push_str(&format!(
                            "anullsrc=r=48000:cl=stereo,atrim=duration={:.3}[a{k}];",
                            i.duration
                        ));
                    }
                    labels.push_str(&format!("[a{k}]"));
                }
            }
            let (nv, na) = (u8::from(video.is_some()), u8::from(sound));
            graph.push_str(&format!(
                "{labels}concat=n={}:v={nv}:a={na}{}{}",
                infos.len(),
                if nv == 1 { "[v]" } else { "" },
                if na == 1 { "[a]" } else { "" }
            ));
            x.extend(["-filter_complex".into(), graph]);
            if nv == 1 {
                x.extend(s(&["-map", "[v]"]));
                x.extend(video_encoder(&ext, 20));
            }
            if na == 1 {
                x.extend(s(&["-map", "[a]"]));
                x.extend(audio_encoder(&ext));
            }
            x.extend(out_args(part));
            rep.run(&x, total, 0.0, 1.0)?;
            Ok(format!(
                "{} files joined, re-encoded to match the first ({why}).",
                infos.len()
            ))
        }
    }
}

fn speed(r: &Request, info: &Info, part: &Path, rep: &mut Reporter) -> Result<String, String> {
    let (a, b) = span(r, info)?;
    let f = r.factor.unwrap_or(1.0);
    let ext = part_ext(part);
    let ranged = r.from.is_some() || r.to.is_some();
    let mut x = input(&info.path, a, ranged.then_some(b - a));
    let mut graph = Vec::new();
    if let Some(v) = &info.video {
        let fps = if v.fps > 0.0 { v.fps.min(60.0) } else { 30.0 };
        graph.push(format!("[0:v:0]setpts=PTS/{f:.6},fps={fps:.3}[v]"));
    }
    let sound = info.audio.is_some() && !r.mute;
    if sound {
        let t = atempo(f);
        let chain = if t.is_empty() {
            "anull".to_string()
        } else {
            t.join(",")
        };
        graph.push(format!("[0:a:0]{chain}[a]"));
    }
    x.extend(["-filter_complex".into(), graph.join(";")]);
    if info.video.is_some() {
        x.extend(s(&["-map", "[v]"]));
        x.extend(video_encoder(&ext, 20));
    }
    if sound {
        x.extend(s(&["-map", "[a]"]));
        x.extend(audio_encoder(&ext));
    }
    x.extend(out_args(part));
    rep.run(&x, (b - a) / f, 0.0, 1.0)?;
    Ok(format!(
        "{f}× speed: {} long{}.",
        super::clock((b - a) / f),
        if r.mute && info.audio.is_some() {
            ", without sound"
        } else {
            ""
        }
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn times_and_sizes_parse() {
        assert_eq!(parse_time("90"), Some(90.0));
        assert_eq!(parse_time("1:30"), Some(90.0));
        assert_eq!(parse_time("01:02:03.5"), Some(3723.5));
        assert_eq!(parse_time("1:30.25"), Some(90.25));
        assert_eq!(parse_time("1:75"), None);
        assert_eq!(parse_time("x"), None);
        assert_eq!(parse_time("1:2:3:4"), None);
        assert_eq!(parse_size("25M"), Some(25.0));
        assert_eq!(parse_size("25mb"), Some(25.0));
        assert_eq!(parse_size("8"), Some(8.0));
        assert_eq!(parse_size("1.5G"), Some(1500.0));
        assert_eq!(parse_size("0"), None);
    }

    #[test]
    fn the_command_line_round_trips() {
        let (r, f) = parse_args(&args(&[
            "trim", "a.mkv", "--from", "1:00", "--to", "75.5", "--exact", "--notify",
        ]))
        .unwrap();
        assert!(f.notify);
        assert_eq!((r.from, r.to, r.exact), (Some(60.0), Some(75.5), true));
        let again = parse_args(&r.args()[1..]).unwrap().0;
        assert_eq!(again, r);
        let (r, _) = parse_args(&args(&["convert", "a.mkv", "--to", "webm"])).unwrap();
        assert_eq!(r.format.as_deref(), Some("webm"));
        assert_eq!(parse_args(&r.args()[1..]).unwrap().0, r);
        let (r, _) =
            parse_args(&args(&["rotate", "a.mp4", "--by", "auto", "--flip", "h"])).unwrap();
        assert_eq!((r.turn, r.flip), (Some(Turn::Auto), Some(Flip::H)));
        assert_eq!(parse_args(&r.args()[1..]).unwrap().0, r);
        let (r, _) = parse_args(&args(&[
            "compress", "a.mp4", "--size", "25MB", "--height", "720",
        ]))
        .unwrap();
        assert_eq!(parse_args(&r.args()[1..]).unwrap().0, r);
    }

    #[test]
    fn usage_errors_are_caught_early() {
        for bad in [
            vec!["trim", "a.mkv"],
            vec!["trim", "a.mkv", "--from", "5", "--to", "2"],
            vec!["merge", "a.mkv"],
            vec!["compress", "a.mkv"],
            vec!["convert", "a.mkv", "--to-format", "xyz"],
            vec!["speed", "a.mkv", "--factor", "9"],
            vec!["rotate", "a.mkv"],
            vec!["nope", "a.mkv"],
            vec!["gif", "a.mkv", "b.mkv"],
            vec!["audio", "a.mkv", "--bogus"],
        ] {
            assert!(parse_args(&args(&bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn keyframes_snap() {
        let k = [0.0, 2.0, 4.0, 6.0];
        assert_eq!(key_before(&k, 3.9), 2.0);
        assert_eq!(key_before(&k, 4.0), 4.0);
        assert_eq!(key_before(&k, 0.3), 0.0);
        assert_eq!(key_after(&k, 2.1), Some(4.0));
        assert_eq!(key_after(&k, 2.0), Some(2.0));
        assert_eq!(key_after(&k, 6.5), None);
    }

    #[test]
    fn names_describe_the_result() {
        let mut r = Request::new(Tool::Compress);
        r.size_mb = Some(25.0);
        assert_eq!(suffix(&r, "mkv"), ("-25MB".into(), "mp4".into()));
        r.size_mb = Some(1.5);
        assert_eq!(suffix(&r, "mkv").0, "-1.5MB");
        let mut r = Request::new(Tool::Speed);
        r.factor = Some(2.0);
        assert_eq!(suffix(&r, "mp4"), ("-2x".into(), "mp4".into()));
        let mut r = Request::new(Tool::Convert);
        r.format = Some("mkv".into());
        assert_eq!(suffix(&r, "mkv").0, "-converted");
        assert_eq!(suffix(&r, "mp4").0, "");
        let part = part_path(Path::new("/v/film-trim.mp4"));
        assert_eq!(
            part,
            PathBuf::from(format!("/v/.film-trim.mp4.{}.part", std::process::id()))
        );
        assert_eq!(part_ext(&part), "mp4");
    }

    #[test]
    fn results_never_replace_files() {
        let dir = std::env::temp_dir().join(format!("niruclip-tools-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let src = dir.join("film.mkv");
        std::fs::write(&src, b"x").unwrap();
        std::fs::write(dir.join("film-trim.mkv"), b"old").unwrap();
        let mut r = Request::new(Tool::Trim);
        r.inputs = vec![src.clone()];
        let t = target(&r, "-trim", "mkv").unwrap();
        assert_eq!(t, dir.join("film-trim-2.mkv"));
        r.output = Some(src.clone());
        assert!(target(&r, "", "mkv").is_err());
        r.output = Some(dir.join("film-trim.mkv"));
        assert!(target(&r, "", "mkv").is_err());
        // Placing over a name taken meanwhile picks the next one.
        let part = dir.join(".x.part");
        std::fs::write(&part, b"new").unwrap();
        let placed = place(&part, &dir.join("film-trim.mkv")).unwrap();
        assert_eq!(placed, dir.join("film-trim-2.mkv"));
        assert_eq!(std::fs::read(dir.join("film-trim.mkv")).unwrap(), b"old");
        assert!(!part.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn copies_only_what_fits() {
        assert!(video_fits("mp4", "h264"));
        assert!(!video_fits("webm", "h264"));
        assert!(video_fits("mkv", "anything"));
        assert!(audio_fits("mp4", "aac"));
        assert!(!audio_fits("mov", "opus"));
        assert!(audio_fits("wav", "pcm_s16le"));
        assert_eq!(audio_copy_ext("aac"), "m4a");
        assert_eq!(audio_copy_ext("vorbis"), "ogg");
        assert_eq!(audio_copy_ext("dts"), "mka");
    }

    #[test]
    fn speed_and_turns() {
        assert_eq!(atempo(4.0), vec!["atempo=2.0", "atempo=2.0"]);
        assert_eq!(atempo(0.25), vec!["atempo=0.5", "atempo=0.5"]);
        assert!(atempo(1.0).is_empty());
        assert_eq!(atempo(1.5), vec!["atempo=1.500000"]);
        assert_eq!(turn_filters(90, None), vec!["transpose=1"]);
        assert_eq!(
            turn_filters(270, Some(Flip::H)),
            vec!["transpose=2", "hflip"]
        );
    }

    #[test]
    fn concat_lists_quote_names() {
        let l = concat_list(&[(PathBuf::from("/a/it's.ts"), Some(1.5))]);
        assert!(l.contains("file '/a/it'\\''s.ts'\nduration 1.500000"));
    }

    #[test]
    fn mismatched_files_are_re_encoded() {
        let v = |w| probe::Video {
            codec: "h264".into(),
            width: w,
            height: 720,
            pix_fmt: "yuv420p".into(),
            rate: "30/1".into(),
            fps: 30.0,
            ..probe::Video::default()
        };
        let info = |w| Info {
            path: PathBuf::from("x.mp4"),
            video: Some(v(w)),
            ..Info::default()
        };
        assert!(joinable(&[info(1280), info(1280)]).is_ok());
        assert!(joinable(&[info(1280), info(960)]).is_err());
    }
}
