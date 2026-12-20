//! The replay buffer: the screen is always being recorded into a short ring
//! of files on disk, and "save" keeps the last N seconds (30 by default) as
//! a recording. Off until started (`niruclip --replay start`).
//!
//! ffmpeg writes two-second MPEG-TS pieces with a key frame at each start
//! and overwrites the oldest (`-segment_wrap`), so the disk use is bounded
//! (about N + 4 seconds of video) and nothing grows while it runs. Saving
//! joins the newest pieces with a stream copy: no new encoding, no pause.
//! The encoding is the cheapest that still looks right (VAAPI when it
//! works, else x264 ultrafast).
//!
//! While it runs, the save key (Super+Alt+Print by default, `replay_key`)
//! is grabbed; `niruclip --replay save` does the same from anywhere.
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

static SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_signal(signal: libc::c_int) {
    SIGNAL.store(signal, Ordering::SeqCst);
}

/// Seconds of one piece.
const PIECE: u32 = 2;

#[derive(Clone, Debug)]
pub struct Settings {
    pub seconds: u32,
    /// none, mic, desktop or both.
    pub audio: String,
    pub mic_source: Option<String>,
    pub key: Option<String>,
    pub screen: Option<String>,
    pub encoder: crate::EncoderChoice,
    pub notify: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct State {
    pub pid: u32,
    pub pid_start: u64,
    pub seconds: u32,
    pub started: f64,
    pub dir: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_saved: Option<String>,
}

fn state_path() -> PathBuf {
    crate::state_dir().join("replay.json")
}

pub fn read_state() -> Option<State> {
    let state: State = serde_json::from_slice(&std::fs::read(state_path()).ok()?).ok()?;
    crate::pid_alive(state.pid, state.pid_start).then_some(state)
}

fn cache_dir() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| crate::home().join(".cache"))
        .join("niruclip")
}

/// How many pieces the ring keeps for `seconds`.
pub fn ring_size(seconds: u32) -> u32 {
    seconds.div_ceil(PIECE) + 3
}

/// The ffmpeg arguments of the ring.
pub fn ring_args(
    display: &str,
    geometry: (i32, i32, u32, u32),
    out: (u32, u32),
    settings: &Settings,
    vaapi: Option<&str>,
    dir: &Path,
    progress: &Path,
) -> Vec<String> {
    let (x, y, w, h) = geometry;
    let (ow, oh) = out;
    let mut a: Vec<String> = ["-hide_banner", "-loglevel", "warning", "-nostdin", "-y"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    if let Some(device) = vaapi {
        a.extend(["-vaapi_device".into(), device.into()]);
    }
    a.extend([
        "-progress".into(),
        progress.display().to_string(),
        "-stats_period".into(),
        "1".into(),
        "-thread_queue_size".into(),
        "512".into(),
        "-f".into(),
        "x11grab".into(),
        "-framerate".into(),
        "30".into(),
        "-video_size".into(),
        format!("{w}x{h}"),
        "-i".into(),
        format!("{display}+{x},{y}"),
    ]);
    let mic = settings.audio == "mic" || settings.audio == "both";
    let desk = settings.audio == "desktop" || settings.audio == "both";
    if mic {
        a.extend([
            "-thread_queue_size".into(),
            "512".into(),
            "-f".into(),
            "pulse".into(),
            "-i".into(),
            settings
                .mic_source
                .clone()
                .unwrap_or_else(|| "@DEFAULT_SOURCE@".into()),
        ]);
    }
    if desk {
        a.extend([
            "-thread_queue_size".into(),
            "512".into(),
            "-f".into(),
            "pulse".into(),
            "-i".into(),
            "@DEFAULT_MONITOR@".into(),
        ]);
    }
    let scale = format!("scale={ow}:{oh}:flags=bilinear,setsar=1");
    let vf = if vaapi.is_some() {
        format!("{scale},format=nv12,hwupload")
    } else {
        format!("{scale},format=yuv420p")
    };
    a.extend(["-filter:v".into(), vf]);
    if mic && desk {
        a.extend([
            "-filter_complex".into(),
            "[1:a][2:a]amix=inputs=2:normalize=0,alimiter=limit=0.95:level=0[a]".into(),
            "-map".into(),
            "0:v".into(),
            "-map".into(),
            "[a]".into(),
        ]);
    } else {
        a.extend(["-map".into(), "0:v".into()]);
        if mic || desk {
            a.extend(["-map".into(), "1:a".into()]);
        }
    }
    if vaapi.is_some() {
        a.extend([
            "-c:v".into(),
            "h264_vaapi".into(),
            "-rc_mode".into(),
            "CQP".into(),
            "-qp".into(),
            "26".into(),
        ]);
    } else {
        a.extend([
            "-c:v".into(),
            "libx264".into(),
            "-preset".into(),
            "ultrafast".into(),
            "-crf".into(),
            "27".into(),
        ]);
    }
    // A key frame at the start of every piece, so any piece starts a film.
    a.extend([
        "-g".into(),
        (30 * PIECE).to_string(),
        "-force_key_frames".into(),
        format!("expr:gte(t,n_forced*{PIECE})"),
        "-r".into(),
        "30".into(),
    ]);
    if mic || desk {
        a.extend(["-c:a".into(), "aac".into(), "-b:a".into(), "128k".into()]);
    }
    a.extend([
        "-f".into(),
        "segment".into(),
        "-segment_time".into(),
        PIECE.to_string(),
        "-segment_wrap".into(),
        ring_size(settings.seconds).to_string(),
        "-segment_format".into(),
        "mpegts".into(),
        "-reset_timestamps".into(),
        "0".into(),
        dir.join("piece%03d.ts").display().to_string(),
    ]);
    a
}

/// `--replay start|save|stop|status|toggle`.
pub fn command(what: &str, settings: Settings) -> Result<(), String> {
    match what {
        "start" | "on" => start(settings),
        "save" => {
            let state =
                read_state().ok_or("the replay buffer is not running (niruclip --replay start)")?;
            signal(state.pid, libc::SIGUSR1);
            Ok(())
        }
        "stop" | "off" => {
            if let Some(state) = read_state() {
                signal(state.pid, libc::SIGTERM);
                // Wait a little for it to clean up, so a start right after
                // works.
                let deadline = Instant::now() + Duration::from_secs(5);
                while Instant::now() < deadline && read_state().is_some() {
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
            Ok(())
        }
        "toggle" => {
            if read_state().is_some() {
                command("stop", settings)
            } else {
                start(settings)
            }
        }
        "status" => {
            match read_state() {
                Some(state) => println!(
                    "NIRUCLIP replay buffer: on, keeps the last {} s (since {})",
                    state.seconds,
                    crate::clock(crate::now() - state.started)
                ),
                None => println!("NIRUCLIP replay buffer: off"),
            }
            Ok(())
        }
        other => Err(format!(
            "--replay takes start, save, stop, toggle or status, not {other}"
        )),
    }
}

fn signal(pid: u32, sig: libc::c_int) {
    unsafe {
        libc::kill(pid as i32, sig);
    }
}

fn notify(settings: &Settings, body: &str) {
    if !settings.notify || std::env::var("NIRUCLIP_NOTIFY").as_deref() == Ok("0") {
        return;
    }
    let _ = Command::new("notify-send")
        .args(["-a", "NIRUCLIP", "NIRUCLIP replay", body])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|mut c| std::thread::spawn(move || c.wait()));
}

fn start(settings: Settings) -> Result<(), String> {
    if read_state().is_some() {
        return Err("the replay buffer is already running".into());
    }
    let display = crate::current_display()?;
    let g = crate::xrandr_geometry(settings.screen.as_deref())?;
    let (ow, oh) = crate::scaled_screen(g.width, g.height, crate::Preset::Share);
    let ffmpeg = crate::command_path("ffmpeg", "NIRUCLIP_FFMPEG");
    let selection = crate::select_encoder(settings.encoder, &ffmpeg);
    let vaapi = match &selection.encoder {
        crate::Encoder::Vaapi(device) => Some(device.clone()),
        crate::Encoder::Software => None,
    };
    let pid = std::process::id();
    let dir = cache_dir().join(format!("replay-{pid}"));
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    let progress = dir.join("progress");
    unsafe {
        libc::signal(libc::SIGUSR1, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, on_signal as *const () as libc::sighandler_t);
    }
    let state = State {
        pid,
        pid_start: crate::proc_start(pid).unwrap_or(0),
        seconds: settings.seconds,
        started: crate::now(),
        dir: dir.display().to_string(),
        last_saved: None,
    };
    crate::write_atomic(
        &state_path(),
        serde_json::to_string_pretty(&state)
            .unwrap_or_default()
            .as_bytes(),
    )?;
    let mut vaapi = vaapi;
    let mut child = loop {
        let args = ring_args(
            &display,
            (g.x, g.y, g.width, g.height),
            (ow, oh),
            &settings,
            vaapi.as_deref(),
            &dir,
            &progress,
        );
        let log = std::fs::File::create(dir.join("ffmpeg.log")).ok();
        let mut cmd = Command::new(&ffmpeg);
        cmd.args(&args).stdin(Stdio::null()).stdout(Stdio::null());
        match log {
            Some(file) => cmd.stderr(file),
            None => cmd.stderr(Stdio::null()),
        };
        crate::edit::die_with_parent(&mut cmd);
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("could not start ffmpeg: {e}"))?;
        // Wait for the first encoded frame.
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut ok = false;
        while Instant::now() < deadline {
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
            if crate::read_progress(&progress).is_some() {
                ok = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if ok {
            break child;
        }
        let _ = child.kill();
        let _ = child.wait();
        if vaapi.take().is_some() {
            continue; // once more in software
        }
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_file(state_path());
        return Err("the replay buffer could not start: no frames from the screen".into());
    };
    notify(
        &settings,
        &format!(
            "On: {} saves the last {} s",
            settings
                .key
                .as_deref()
                .map(pretty_key)
                .unwrap_or_else(|| "niruclip --replay save".into()),
            settings.seconds
        ),
    );
    eprintln!("NIRUCLIP replay buffer on: the last {} s", settings.seconds);
    let stop = Arc::new(AtomicBool::new(false));
    let hotkey = settings
        .key
        .clone()
        .and_then(|key| crate::input::hotkey_thread(&key, stop.clone()));
    let mut saver: Option<std::thread::JoinHandle<()>> = None;
    let result = loop {
        let sig = SIGNAL.swap(0, Ordering::SeqCst);
        let key = hotkey
            .as_ref()
            .map(|h| h.pressed.swap(false, Ordering::SeqCst))
            .unwrap_or(false);
        if sig == libc::SIGUSR1 || key {
            if saver.as_ref().map_or(true, |s| s.is_finished()) {
                let (dir, settings) = (dir.clone(), settings.clone());
                saver = Some(std::thread::spawn(move || {
                    match save(&dir, settings.seconds) {
                        Ok(path) => {
                            notify(&settings, &format!("Saved {}", path.display()));
                            println!("NIRUCLIP replay saved: {}", path.display());
                            if let Some(mut st) = read_state() {
                                st.last_saved = Some(path.display().to_string());
                                let _ = crate::write_atomic(
                                    &state_path(),
                                    serde_json::to_string_pretty(&st)
                                        .unwrap_or_default()
                                        .as_bytes(),
                                );
                            }
                        }
                        Err(e) => {
                            notify(&settings, &format!("Could not save: {e}"));
                            eprintln!("niruclip: replay: {e}");
                        }
                    }
                }));
            }
        } else if sig != 0 {
            break Ok(());
        }
        if let Ok(Some(status)) = child.try_wait() {
            break Err(format!("ffmpeg stopped ({status})"));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    stop.store(true, Ordering::SeqCst);
    if let Some(s) = saver.take() {
        let _ = s.join();
    }
    unsafe {
        libc::kill(child.id() as i32, libc::SIGINT);
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if let Ok(Some(_)) = child.try_wait() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = child.kill();
    let _ = child.wait();
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::remove_file(state_path());
    notify(&settings, "Off");
    result
}

fn pretty_key(key: &str) -> String {
    key.split('+')
        .map(|p| {
            let mut c = p.chars();
            match c.next() {
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join("+")
}

/// The pieces to join for the last `seconds`: the newest ones, oldest
/// first. `pieces` are (path, modified) pairs.
pub fn newest(mut pieces: Vec<(PathBuf, std::time::SystemTime)>, seconds: u32) -> Vec<PathBuf> {
    pieces.sort_by_key(|(_, t)| *t);
    let want = (seconds.div_ceil(PIECE) + 1) as usize;
    let skip = pieces.len().saturating_sub(want);
    pieces.into_iter().skip(skip).map(|(p, _)| p).collect()
}

fn save(dir: &Path, seconds: u32) -> Result<PathBuf, String> {
    let pieces: Vec<(PathBuf, std::time::SystemTime)> = std::fs::read_dir(dir)
        .map_err(|e| e.to_string())?
        .flatten()
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("ts"))
        .filter_map(|e| Some((e.path(), e.metadata().ok()?.modified().ok()?)))
        .collect();
    let chosen = newest(pieces, seconds);
    if chosen.is_empty() {
        return Err("nothing recorded yet".into());
    }
    // Copies, so the ring can go on overwriting while they are joined. The
    // piece being written may be cut short or still empty: MPEG-TS joins
    // byte for byte (the concat protocol), and a piece too small to hold a
    // frame is left out.
    let work = dir.join(format!("save-{}", crate::now() as u64));
    std::fs::create_dir_all(&work).map_err(|e| e.to_string())?;
    let mut parts = Vec::new();
    for (i, p) in chosen.iter().enumerate() {
        let copy = work.join(format!("{i:03}.ts"));
        if std::fs::copy(p, &copy).is_ok_and(|n| n >= 8192) {
            parts.push(copy.display().to_string());
        }
    }
    if parts.is_empty() {
        let _ = std::fs::remove_dir_all(&work);
        return Err("nothing recorded yet".into());
    }
    let input = format!("concat:{}", parts.join("|"));
    let base = crate::output_path(None)?;
    let name = base
        .file_name()
        .map(|n| n.to_string_lossy().replace("NIRUCLIP-", "NIRUCLIP-replay-"))
        .unwrap_or_else(|| "NIRUCLIP-replay.mkv".into());
    let (target, partial) = crate::unique_pair(&base.with_file_name(name));
    let ffmpeg = crate::command_path("ffmpeg", "NIRUCLIP_FFMPEG");
    let ok = Command::new(&ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-n"])
        .arg("-i")
        .arg(&input)
        .args(["-map", "0", "-c", "copy", "-f", "matroska"])
        .arg(&partial)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    let _ = std::fs::remove_dir_all(&work);
    if !ok || !crate::validate_media(&partial) {
        let _ = std::fs::remove_file(&partial);
        return Err("the pieces could not be joined".into());
    }
    std::fs::rename(&partial, &target).map_err(|e| e.to_string())?;
    Ok(target)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ring_covers_the_seconds() {
        assert_eq!(ring_size(30), 18);
        assert_eq!(ring_size(5), 6);
    }

    #[test]
    fn the_newest_pieces_in_order() {
        let t0 = std::time::UNIX_EPOCH;
        let at = |s: u64| t0 + Duration::from_secs(s);
        let pieces = vec![
            (PathBuf::from("c"), at(30)),
            (PathBuf::from("a"), at(10)),
            (PathBuf::from("d"), at(40)),
            (PathBuf::from("b"), at(20)),
        ];
        assert_eq!(
            newest(pieces, 4),
            vec![PathBuf::from("b"), PathBuf::from("c"), PathBuf::from("d")]
        );
    }

    #[test]
    fn ring_arguments() {
        let s = Settings {
            seconds: 30,
            audio: "both".into(),
            mic_source: None,
            key: None,
            screen: None,
            encoder: crate::EncoderChoice::Software,
            notify: false,
        };
        let a = ring_args(
            ":0",
            (0, 0, 2560, 1440),
            (1920, 1080),
            &s,
            None,
            Path::new("/tmp/r"),
            Path::new("/tmp/r/p"),
        )
        .join(" ");
        assert!(a.contains("-segment_wrap 18"));
        assert!(a.contains("-video_size 2560x1440 -i :0+0,0"));
        assert!(a.contains("scale=1920:1080"));
        assert!(a.contains("amix=inputs=2"));
        assert!(a.contains("ultrafast"));
        assert!(a.ends_with("/tmp/r/piece%03d.ts"));
    }
}
