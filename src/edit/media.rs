//! Thumbnails and sound waves for the timeline, made once and cached.
//!
//! Each is one ffmpeg run in a background thread. The result is kept in
//! `~/.cache/niruclip/` under a key of path, size and modification time, so
//! opening a project again is instant.
use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{channel, Receiver, Sender};

/// Thumbnails per media: one every `THUMB_STEP` seconds, `THUMB_H` high.
pub const THUMB_H: u32 = 54;
/// Peaks per second of sound.
pub const PEAKS_PER_SECOND: usize = 50;

pub struct Thumbs {
    pub width: u32,
    pub step: f64,
    /// 0x00RRGGBB, `width * THUMB_H` per picture.
    pub frames: Vec<Vec<u32>>,
}

pub enum Ready {
    Thumbs(PathBuf, Thumbs),
    Peaks(PathBuf, Vec<u8>),
    /// A side file for the live preview is made (or could not be).
    Proxy(bool),
    /// How far an editing copy has come, 0..1.
    Progress(PathBuf, f32),
}

/// Side files the live preview plays from, made once by ffmpeg.
#[derive(Clone, Debug, PartialEq)]
pub enum ProxyKind {
    /// Video stream `stream` alone, cut to the camera inside the track
    /// (`content` of the 1280x720 letterbox).
    Video { stream: usize, content: (u32, u32) },
    /// The picture with silence under it (`still`: a picture shown for
    /// `length` seconds), so the preview has sound from the start.
    Silent { still: bool, length: f64 },
    /// A title card's colour with silence, `length` seconds.
    Card {
        colour: u32,
        w: u32,
        h: u32,
        length: f64,
    },
    /// The frame at `at` held `length` seconds, with silence.
    Freeze { at: f64, length: f64 },
    /// `start..end` backwards, small, with its sound backwards.
    Reverse { start: f64, end: f64, audio: bool },
    /// A 720p copy of a large film for smooth editing (`duration` for the
    /// progress).
    Small { duration: f64 },
}

/// Whether a media file gets a small editing copy: larger than 2560x1440.
pub fn wants_small(m: &super::project::Media) -> bool {
    m.has_video
        && !m.still
        && !m.is_card()
        && u64::from(m.width) * u64::from(m.height) > 2560 * 1440
}

pub struct Cache {
    dir: PathBuf,
    pub thumbs: HashMap<PathBuf, Thumbs>,
    pub peaks: HashMap<PathBuf, Vec<u8>>,
    asked: HashMap<PathBuf, ()>,
    /// Proxies being made or failed, so each is tried once.
    proxies: HashMap<PathBuf, bool>,
    /// A proxy arrived since the last `take_proxy_ready`.
    proxy_ready: bool,
    tx: Sender<Ready>,
    pub rx: Receiver<Ready>,
    /// Editing copies being made: how far, 0..1.
    pub progress: HashMap<PathBuf, f32>,
}

pub(crate) fn key(path: &Path) -> String {
    let meta = std::fs::metadata(path).ok();
    let size = meta.as_ref().map(|m| m.len()).unwrap_or(0);
    let mtime = meta
        .and_then(|m| m.modified().ok())
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    // FNV-1a over the path: short, stable, no extra crate.
    let mut h: u64 = 0xcbf29ce484222325;
    for b in path.as_os_str().as_encoded_bytes() {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}-{size}-{mtime}")
}

impl Cache {
    pub fn new() -> Self {
        let dir = std::env::var_os("XDG_CACHE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| super::home().join(".cache"))
            .join("niruclip");
        let _ = std::fs::create_dir_all(&dir);
        let (tx, rx) = channel();
        Self {
            dir,
            thumbs: HashMap::new(),
            peaks: HashMap::new(),
            asked: HashMap::new(),
            proxies: HashMap::new(),
            proxy_ready: false,
            tx,
            rx,
            progress: HashMap::new(),
        }
    }

    /// Ask for a media file's thumbnails and peaks; they arrive on `rx`.
    pub fn want(&mut self, media: &super::project::Media) {
        if media.is_card() || self.asked.contains_key(&media.path) {
            return;
        }
        self.asked.insert(media.path.clone(), ());
        if wants_small(media) {
            let _ = self.proxy(
                &media.path,
                &ProxyKind::Small {
                    duration: media.duration,
                },
            );
        }
        let base = self.dir.join(key(&media.path));
        let (path, duration, w, h) = (
            media.path.clone(),
            media.duration,
            media.width.max(1),
            media.height.max(1),
        );
        if media.has_video {
            let tx = self.tx.clone();
            let file = base.with_extension("thumbs");
            let path = path.clone();
            let still = media.still;
            std::thread::spawn(move || {
                if let Some(t) = load_thumbs(&file).or_else(|| {
                    let t = make_thumbs(&path, duration, w, h, still)?;
                    save_thumbs(&file, &t);
                    Some(t)
                }) {
                    let _ = tx.send(Ready::Thumbs(path, t));
                }
            });
        }
        if media.has_audio {
            let tx = self.tx.clone();
            let file = base.with_extension("peaks");
            std::thread::spawn(move || {
                let peaks = std::fs::read(&file).ok().or_else(|| {
                    let p = make_peaks(&path)?;
                    let _ = std::fs::write(&file, &p);
                    Some(p)
                });
                if let Some(p) = peaks {
                    let _ = tx.send(Ready::Peaks(path, p));
                }
            });
        }
    }

    /// A proxy of `path` when it is made; else start making it (once) and
    /// answer None. Its arrival on `rx` makes `collect` return true.
    pub fn proxy(&mut self, path: &Path, kind: &ProxyKind) -> Option<PathBuf> {
        let name = match kind {
            ProxyKind::Video { stream, content } => {
                format!("{}-v{stream}-{}x{}.mkv", key(path), content.0, content.1)
            }
            ProxyKind::Silent { still, length } => {
                format!(
                    "{}-s{}-{:.0}.mkv",
                    key(path),
                    u8::from(*still),
                    length * 1000.0
                )
            }
            ProxyKind::Card {
                colour,
                w,
                h,
                length,
            } => format!(
                "card-{:06x}-{w}x{h}-{:.0}.mkv",
                colour & 0xffffff,
                length * 1000.0
            ),
            ProxyKind::Freeze { at, length } => {
                format!(
                    "{}-f{:.0}-{:.0}.mkv",
                    key(path),
                    at * 1000.0,
                    length * 1000.0
                )
            }
            ProxyKind::Reverse { start, end, audio } => format!(
                "{}-r{:.0}-{:.0}-{}.mkv",
                key(path),
                start * 1000.0,
                end * 1000.0,
                u8::from(*audio)
            ),
            ProxyKind::Small { .. } => {
                return self.small(path, kind);
            }
        };
        let file = self.dir.join("live").join(name);
        if file.is_file() {
            return Some(file);
        }
        if self.proxies.contains_key(&file) {
            return None;
        }
        self.proxies.insert(file.clone(), true);
        let tx = self.tx.clone();
        let (path, kind) = (path.to_path_buf(), kind.clone());
        std::thread::spawn(move || {
            let ok = make_proxy(&path, &kind, &file);
            let _ = tx.send(Ready::Proxy(ok));
        });
        None
    }

    /// The 720p editing copy of a large film, in `proxy/`; made once with
    /// its progress on `rx`.
    fn small(&mut self, path: &Path, kind: &ProxyKind) -> Option<PathBuf> {
        let file = self
            .dir
            .join("proxy")
            .join(format!("{}-720.mkv", key(path)));
        if file.is_file() {
            return Some(file);
        }
        if self.proxies.contains_key(&file) {
            return None;
        }
        self.proxies.insert(file.clone(), true);
        self.progress.insert(path.to_path_buf(), 0.0);
        let tx = self.tx.clone();
        let (path, kind) = (path.to_path_buf(), kind.clone());
        std::thread::spawn(move || {
            let ok = make_proxy_tracked(&path, &kind, &file, &tx);
            let _ = tx.send(Ready::Progress(path, if ok { 1.0 } else { -1.0 }));
            let _ = tx.send(Ready::Proxy(ok));
        });
        None
    }

    /// A long, tiny black picture for the stretches without a camera.
    pub fn filler(&mut self) -> Option<PathBuf> {
        let file = self.dir.join("live").join("filler-16x16-6h.mkv");
        if file.is_file() {
            return Some(file);
        }
        if self.proxies.contains_key(&file) {
            return None;
        }
        self.proxies.insert(file.clone(), true);
        let tx = self.tx.clone();
        std::thread::spawn(move || {
            let tmp = file.with_extension("part.mkv");
            let ok = file
                .parent()
                .is_some_and(|d| std::fs::create_dir_all(d).is_ok())
                && ffmpeg(&[
                    "-f",
                    "lavfi",
                    "-i",
                    &format!("color=c=black:s=16x16:r=1:d={FILLER_SECONDS}"),
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-tune",
                    "stillimage",
                    "-pix_fmt",
                    "yuv420p",
                    &tmp.display().to_string(),
                ])
                && std::fs::rename(&tmp, &file).is_ok();
            let _ = std::fs::remove_file(&tmp);
            let _ = tx.send(Ready::Proxy(ok));
        });
        None
    }

    pub fn take_proxy_ready(&mut self) -> bool {
        std::mem::take(&mut self.proxy_ready)
    }

    /// Take what the workers finished. True when something arrived.
    pub fn collect(&mut self) -> bool {
        let mut any = false;
        while let Ok(ready) = self.rx.try_recv() {
            any = true;
            match ready {
                Ready::Thumbs(p, t) => {
                    self.thumbs.insert(p, t);
                }
                Ready::Peaks(p, v) => {
                    self.peaks.insert(p, v);
                }
                Ready::Proxy(ok) => self.proxy_ready |= ok,
                Ready::Progress(p, f) => {
                    if f >= 1.0 {
                        self.progress.remove(&p);
                    } else {
                        self.progress.insert(p, f);
                    }
                }
            }
        }
        any
    }
}

/// Seconds of the filler picture; longer stretches use it more than once.
pub const FILLER_SECONDS: f64 = 21600.0;

fn ffmpeg(args: &[&str]) -> bool {
    Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
        .args(["-threads", "2"])
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn make_proxy(path: &Path, kind: &ProxyKind, file: &Path) -> bool {
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = file.with_extension("part.mkv");
    let (input, output) = (path.display().to_string(), tmp.display().to_string());
    let ok = match kind {
        ProxyKind::Video { stream, content } => {
            let map = format!("0:v:{stream}");
            let (tw, th) = crate::CAMERA_TRACK_SIZE;
            let (cw, ch) = *content;
            if (cw, ch) == (tw, th) || cw == 0 || ch == 0 {
                // The camera fills its track: copy it, no new encoding.
                ffmpeg(&["-i", &input, "-map", &map, "-c", "copy", &output])
            } else {
                let crop = format!("crop={cw}:{ch}:(iw-{cw})/2:(ih-{ch})/2");
                ffmpeg(&[
                    "-i",
                    &input,
                    "-map",
                    &map,
                    "-vf",
                    &crop,
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-crf",
                    "30",
                    "-g",
                    "30",
                    &output,
                ])
            }
        }
        ProxyKind::Silent { still, length } => {
            let t = format!("{length:.3}");
            if *still {
                ffmpeg(&[
                    "-loop",
                    "1",
                    "-framerate",
                    "2",
                    "-t",
                    &t,
                    "-i",
                    &input,
                    "-f",
                    "lavfi",
                    "-t",
                    &t,
                    "-i",
                    "anullsrc=r=48000:cl=stereo",
                    "-vf",
                    "scale='min(1280,iw)':-2,format=yuv420p",
                    "-c:v",
                    "libx264",
                    "-preset",
                    "ultrafast",
                    "-tune",
                    "stillimage",
                    "-c:a",
                    "aac",
                    "-shortest",
                    &output,
                ])
            } else {
                ffmpeg(&[
                    "-i",
                    &input,
                    "-f",
                    "lavfi",
                    "-i",
                    "anullsrc=r=48000:cl=stereo",
                    "-map",
                    "0:v:0",
                    "-map",
                    "1:a",
                    "-c:v",
                    "copy",
                    "-c:a",
                    "aac",
                    "-shortest",
                    &output,
                ])
            }
        }
        ProxyKind::Card {
            colour,
            w,
            h,
            length,
        } => {
            let t = format!("{length:.3}");
            ffmpeg(&[
                "-f",
                "lavfi",
                "-i",
                &format!("color=c=0x{:06x}:s={w}x{h}:r=2:d={t}", colour & 0xffffff),
                "-f",
                "lavfi",
                "-t",
                &t,
                "-i",
                "anullsrc=r=48000:cl=stereo",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-tune",
                "stillimage",
                "-c:a",
                "aac",
                "-shortest",
                &output,
            ])
        }
        ProxyKind::Freeze { at, length } => {
            let (at, t) = (format!("{at:.3}"), format!("{length:.3}"));
            let pad = format!(
                "trim=end_frame=1,setpts=PTS-STARTPTS,tpad=stop_mode=clone:stop_duration={t},\
                 scale='min(1280,iw)':-2,format=yuv420p"
            );
            ffmpeg(&[
                "-ss",
                &at,
                "-i",
                &input,
                "-f",
                "lavfi",
                "-t",
                &t,
                "-i",
                "anullsrc=r=48000:cl=stereo",
                "-map",
                "0:v:0",
                "-map",
                "1:a",
                "-vf",
                &pad,
                "-t",
                &t,
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-tune",
                "stillimage",
                "-c:a",
                "aac",
                &output,
            ])
        }
        ProxyKind::Reverse { start, end, audio } => {
            // In chunks, as the export does: a whole clip turned round at
            // once would sit in memory.
            let mut args: Vec<String> = Vec::new();
            let mut chunks = Vec::new();
            let mut a = *start;
            while a < end - 1e-3 {
                let b = (a + 2.0).min(*end);
                chunks.push((a, b));
                a = b;
            }
            chunks.reverse();
            let mut graph = String::new();
            let mut join = String::new();
            for (k, (a, b)) in chunks.iter().enumerate() {
                args.extend([
                    "-ss".into(),
                    format!("{a:.3}"),
                    "-t".into(),
                    format!("{:.3}", b - a),
                    "-i".into(),
                    input.clone(),
                ]);
                graph.push_str(&format!(
                    "[{k}:v]scale='min(960,iw)':-2,format=yuv420p,reverse,setpts=PTS-STARTPTS[v{k}];"
                ));
                join.push_str(&format!("[v{k}]"));
                if *audio {
                    graph.push_str(&format!(
                        "[{k}:a:0]areverse,asetpts=PTS-STARTPTS,aformat=sample_rates=48000:channel_layouts=stereo[a{k}];"
                    ));
                    join.push_str(&format!("[a{k}]"));
                }
            }
            graph.push_str(&format!(
                "{join}concat=n={}:v=1:a={}[v]{}",
                chunks.len(),
                u8::from(*audio),
                if *audio { "[a]" } else { "" }
            ));
            args.extend(["-filter_complex".into(), graph, "-map".into(), "[v]".into()]);
            if *audio {
                args.extend(["-map".into(), "[a]".into(), "-c:a".into(), "aac".into()]);
            }
            args.extend([
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "ultrafast".into(),
                "-crf".into(),
                "28".into(),
                "-g".into(),
                "15".into(),
                output.clone(),
            ]);
            let refs: Vec<&str> = args.iter().map(String::as_str).collect();
            ffmpeg(&refs)
        }
        ProxyKind::Small { .. } => false,
    };
    let ok = ok && std::fs::rename(&tmp, file).is_ok();
    let _ = std::fs::remove_file(&tmp);
    ok
}

/// A proxy made with its progress sent on `tx` (the editing copy).
fn make_proxy_tracked(path: &Path, kind: &ProxyKind, file: &Path, tx: &Sender<Ready>) -> bool {
    let ProxyKind::Small { duration } = kind else {
        return make_proxy(path, kind, file);
    };
    if let Some(d) = file.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let tmp = file.with_extension("part.mkv");
    let child = Command::new("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-loglevel", "error", "-y"])
        .args(["-progress", "pipe:1", "-nostats", "-threads", "3", "-i"])
        .arg(path)
        .args([
            "-map",
            "0:v:0",
            "-map",
            "0:a?",
            "-vf",
            "scale=-2:'min(720,ih)',format=yuv420p",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-crf",
            "26",
            "-g",
            "15",
            "-c:a",
            "aac",
            "-b:a",
            "128k",
        ])
        .arg(&tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut child) = child else {
        return false;
    };
    if let Some(out) = child.stdout.take() {
        use std::io::BufRead;
        for line in std::io::BufReader::new(out).lines() {
            let Ok(line) = line else { break };
            if let Some(us) = line.strip_prefix("out_time_us=") {
                if let Ok(us) = us.trim().parse::<f64>() {
                    let f = (us / 1e6 / duration.max(0.1)).clamp(0.0, 0.99) as f32;
                    let _ = tx.send(Ready::Progress(path.to_path_buf(), f));
                }
            }
        }
    }
    let ok =
        child.wait().map(|s| s.success()).unwrap_or(false) && std::fs::rename(&tmp, file).is_ok();
    let _ = std::fs::remove_file(&tmp);
    ok
}

fn thumb_step(duration: f64) -> f64 {
    // About 120 pictures for any length, never closer than a second.
    (duration / 120.0).max(1.0)
}

fn make_thumbs(path: &Path, duration: f64, w: u32, h: u32, still: bool) -> Option<Thumbs> {
    let expected = if still {
        1
    } else {
        (duration / thumb_step(duration)) as usize
    };
    if duration > 60.0 && !still {
        if let Some(t) = scan_thumbs(path, duration, w, h, still, true) {
            if t.frames.len() * 2 >= expected {
                return Some(t);
            }
        }
    }
    scan_thumbs(path, duration, w, h, still, false)
}

fn scan_thumbs(
    path: &Path,
    duration: f64,
    w: u32,
    h: u32,
    still: bool,
    keyframes_only: bool,
) -> Option<Thumbs> {
    let tw = ((w as f64 * THUMB_H as f64 / h as f64).round() as u32).clamp(16, 200) & !1;
    let step = if still {
        duration
    } else {
        thumb_step(duration)
    };
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin"]);
    // Skip non-key frames on long files: thumbnails need no exact frame and
    // this makes the scan many times faster. A file with few key frames
    // (a short screen recording) is scanned whole.
    if !still && keyframes_only {
        cmd.args(["-skip_frame", "nokey"]);
    }
    cmd.arg("-i").arg(path).args([
        "-an",
        "-vf",
        &format!("fps=1/{step:.3},scale={tw}:{}:flags=fast_bilinear", THUMB_H),
        "-frames:v",
        "400",
        "-pix_fmt",
        "bgra",
        "-f",
        "rawvideo",
        "-",
    ]);
    let mut child = cmd
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut raw = Vec::new();
    child.stdout.take()?.read_to_end(&mut raw).ok()?;
    let _ = child.wait();
    let size = (tw * THUMB_H * 4) as usize;
    let frames: Vec<Vec<u32>> = raw
        .chunks_exact(size)
        .map(|f| {
            f.chunks_exact(4)
                .map(|p| u32::from(p[2]) << 16 | u32::from(p[1]) << 8 | u32::from(p[0]))
                .collect()
        })
        .collect();
    if frames.is_empty() {
        return None;
    }
    Some(Thumbs {
        width: tw,
        step,
        frames,
    })
}

fn save_thumbs(file: &Path, t: &Thumbs) {
    let mut out = Vec::with_capacity(16 + t.frames.len() * t.frames[0].len() * 4);
    out.extend_from_slice(&t.width.to_le_bytes());
    out.extend_from_slice(&t.step.to_le_bytes());
    out.extend_from_slice(&(t.frames.len() as u32).to_le_bytes());
    for f in &t.frames {
        for p in f {
            out.extend_from_slice(&p.to_le_bytes());
        }
    }
    let _ = std::fs::write(file, out);
}

fn load_thumbs(file: &Path) -> Option<Thumbs> {
    let b = std::fs::read(file).ok()?;
    if b.len() < 16 {
        return None;
    }
    let width = u32::from_le_bytes(b[0..4].try_into().ok()?);
    let step = f64::from_le_bytes(b[4..12].try_into().ok()?);
    let n = u32::from_le_bytes(b[12..16].try_into().ok()?) as usize;
    let per = (width * THUMB_H) as usize;
    if b.len() != 16 + n * per * 4 {
        return None;
    }
    let frames = b[16..]
        .chunks_exact(per * 4)
        .map(|f| {
            f.chunks_exact(4)
                .map(|p| u32::from_le_bytes([p[0], p[1], p[2], p[3]]))
                .collect()
        })
        .collect();
    Some(Thumbs {
        width,
        step,
        frames,
    })
}

fn make_peaks(path: &Path) -> Option<Vec<u8>> {
    let rate = 8000;
    let mut child = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-i"])
        .arg(path)
        .args([
            "-vn",
            "-ac",
            "1",
            "-ar",
            &rate.to_string(),
            "-f",
            "s16le",
            "-",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut out = child.stdout.take()?;
    let per = rate / PEAKS_PER_SECOND;
    let mut peaks = Vec::new();
    let mut buf = vec![0u8; per * 2];
    loop {
        let mut filled = 0;
        while filled < buf.len() {
            match out.read(&mut buf[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(_) => break,
            }
        }
        if filled < 2 {
            break;
        }
        let peak = buf[..filled]
            .chunks_exact(2)
            .map(|s| i16::from_le_bytes([s[0], s[1]]).unsigned_abs())
            .max()
            .unwrap_or(0);
        // A square root scale shows speech clearly next to loud parts.
        let level = ((f64::from(peak) / 32768.0).sqrt() * 255.0).round() as u8;
        peaks.push(level);
        if filled < buf.len() {
            break;
        }
    }
    let _ = child.wait();
    Some(peaks)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_survive_the_cache_file() {
        let t = Thumbs {
            width: 4,
            step: 2.5,
            frames: vec![vec![0x112233; (4 * THUMB_H) as usize]; 3],
        };
        let file = std::env::temp_dir().join(format!("niruclip-thumbs-{}", std::process::id()));
        save_thumbs(&file, &t);
        let back = load_thumbs(&file).unwrap();
        let _ = std::fs::remove_file(&file);
        assert_eq!(back.width, 4);
        assert_eq!(back.frames.len(), 3);
        assert_eq!(back.frames[2][7], 0x112233);
        assert!((back.step - 2.5).abs() < 1e-12);
    }

    #[test]
    fn the_thumbnail_step_keeps_the_count_small() {
        assert!((thumb_step(30.0) - 1.0).abs() < 1e-9);
        assert!((thumb_step(3600.0) - 30.0).abs() < 1e-9);
    }

    /// The live preview's side files with the real ffmpeg.
    #[test]
    #[ignore = "needs ffmpeg and ffprobe"]
    fn real_ffmpeg_makes_the_live_side_files() {
        let dir = std::env::temp_dir().join(format!("niruclip-live-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let rec = dir.join("rec.mkv");
        assert!(Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=s=640x360:r=30:d=3",
                "-f",
                "lavfi",
                "-i",
                "smptebars=s=960x720:r=30:d=3,pad=1280:720:160:0",
                "-map",
                "0:v",
                "-map",
                "1:v",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast"
            ])
            .arg(&rec)
            .status()
            .unwrap()
            .success());
        let info = |f: &Path, what: &str| {
            String::from_utf8(
                Command::new("ffprobe")
                    .args(["-v", "error", "-show_entries", what, "-of", "csv=p=0"])
                    .arg(f)
                    .output()
                    .unwrap()
                    .stdout,
            )
            .unwrap()
        };
        let cam = dir.join("cam.mkv");
        assert!(make_proxy(
            &rec,
            &ProxyKind::Video {
                stream: 1,
                content: (960, 720)
            },
            &cam
        ));
        assert_eq!(
            info(&cam, "stream=codec_type,width,height").trim(),
            "video,960,720"
        );
        let full = dir.join("full.mkv");
        assert!(make_proxy(
            &rec,
            &ProxyKind::Video {
                stream: 1,
                content: (1280, 720)
            },
            &full
        ));
        assert_eq!(info(&full, "stream=width,height").trim(), "1280,720");
        let silent = dir.join("silent.mkv");
        assert!(make_proxy(
            &rec,
            &ProxyKind::Silent {
                still: false,
                length: 3.0
            },
            &silent
        ));
        assert!(info(&silent, "stream=codec_type").contains("audio"));
        let card = dir.join("card.mkv");
        assert!(make_proxy(
            Path::new("card"),
            &ProxyKind::Card {
                colour: 0x203040,
                w: 320,
                h: 180,
                length: 2.5
            },
            &card
        ));
        let d: f64 = info(&card, "format=duration").trim().parse().unwrap();
        assert!((d - 2.5).abs() < 0.3, "{d}");
        assert!(!dir.join("cam.part.mkv").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
