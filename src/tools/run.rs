//! Running ffmpeg for a tool: progress on a terminal, as JSON lines or in
//! a file the window reads, cancelling on a signal, and the notification.
use super::ops::Request;
use std::io::{BufRead, BufReader, IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

static CANCEL: AtomicBool = AtomicBool::new(false);

extern "C" fn on_signal(_: libc::c_int) {
    CANCEL.store(true, Ordering::SeqCst);
}

/// SIGINT, SIGTERM and SIGHUP stop the job cleanly: ffmpeg is stopped and
/// the part file removed.
pub fn catch_signals() {
    // SAFETY: the handler only stores to an atomic.
    unsafe {
        for sig in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            libc::signal(sig, on_signal as *const () as libc::sighandler_t);
        }
    }
}

pub fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

pub struct Reporter {
    json: bool,
    tty: bool,
    file: Option<PathBuf>,
    tool: String,
    title: String,
    inputs: Vec<String>,
    output: String,
    started: f64,
    pub fraction: f64,
    stage: String,
    last: Instant,
    width: usize,
}

impl Reporter {
    pub fn new(json: bool, file: Option<PathBuf>) -> Self {
        Self {
            json,
            tty: !json && std::io::stderr().is_terminal(),
            file,
            tool: String::new(),
            title: String::new(),
            inputs: Vec::new(),
            output: String::new(),
            started: now(),
            fraction: 0.0,
            stage: String::new(),
            last: Instant::now() - Duration::from_secs(5),
            width: 0,
        }
    }

    pub fn begin(&mut self, r: &Request, target: &Path) {
        self.tool = r.tool.name().into();
        self.title = r.tool.title().into();
        self.inputs = r.inputs.iter().map(|p| p.display().to_string()).collect();
        self.output = target.display().to_string();
        self.stage = "Working".into();
        if !self.tty && !self.json {
            eprintln!("niruclip {}: {}", self.tool, self.output);
        }
        self.show(true);
    }

    pub fn stage(&mut self, text: &str) {
        self.stage = text.to_string();
        self.show(true);
    }

    pub fn progress(&mut self, f: f64) {
        self.fraction = f.clamp(0.0, 1.0).max(self.fraction);
        self.show(false);
    }

    fn show(&mut self, force: bool) {
        if !force && self.last.elapsed() < Duration::from_millis(250) {
            return;
        }
        self.last = Instant::now();
        let pct = (self.fraction * 100.0).floor() as u32;
        if self.tty {
            let filled = (self.fraction * 24.0).round() as usize;
            let line = format!(
                "\r{}: [{}{}] {pct:3} %  {}",
                self.tool,
                "#".repeat(filled),
                "-".repeat(24 - filled.min(24)),
                self.stage
            );
            let pad = self.width.saturating_sub(line.chars().count());
            self.width = line.chars().count();
            eprint!("{line}{}", " ".repeat(pad));
            let _ = std::io::stderr().flush();
        } else if self.json {
            println!(
                "{}",
                serde_json::json!({"progress": (self.fraction * 1000.0).round() / 1000.0, "stage": self.stage})
            );
        }
        self.write_file("running", None);
    }

    fn write_file(&self, state: &str, message: Option<&str>) {
        let Some(file) = &self.file else { return };
        let v = serde_json::json!({
            "pid": std::process::id(),
            "tool": self.tool,
            "title": self.title,
            "inputs": self.inputs,
            "output": self.output,
            "fraction": self.fraction,
            "stage": self.stage,
            "state": state,
            "message": message,
            "started": self.started,
            "updated": now(),
        });
        let tmp = file.with_extension("tmp");
        if std::fs::write(&tmp, v.to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }

    pub fn done(&mut self, output: &Path, note: &str) {
        self.fraction = 1.0;
        self.output = output.display().to_string();
        if self.tty {
            eprintln!();
        }
        if self.json {
            println!(
                "{}",
                serde_json::json!({"done": true, "output": self.output, "note": note})
            );
        } else {
            println!("{}", self.output);
            eprintln!("{note}");
        }
        self.stage = "Done".into();
        self.write_file("done", Some(note));
    }

    pub fn fail(&mut self, error: &str) {
        let cancelled = CANCEL.load(Ordering::SeqCst);
        if self.tty {
            eprintln!();
        }
        if self.json {
            println!("{}", serde_json::json!({"error": error}));
        }
        self.stage = if cancelled { "Cancelled" } else { "Failed" }.into();
        self.write_file(if cancelled { "cancelled" } else { "failed" }, Some(error));
    }

    /// One ffmpeg run that makes `expect` seconds of output, shown as the
    /// share `weight` after `base` of the whole job.
    pub fn run(
        &mut self,
        args: &[String],
        expect: f64,
        base: f64,
        weight: f64,
    ) -> Result<(), String> {
        self.run_inner(args, expect, base, weight)
    }

    fn run_inner(
        &mut self,
        args: &[String],
        expect: f64,
        base: f64,
        weight: f64,
    ) -> Result<(), String> {
        if CANCEL.load(Ordering::SeqCst) {
            return Err("cancelled".into());
        }
        if std::env::var_os("NIRUCLIP_TOOL_DEBUG").is_some() {
            eprintln!("\nffmpeg {}", args.join(" "));
        }
        let mut child = crate::edit::die_with_parent(&mut Command::new(super::ffmpeg()))
            .args([
                "-hide_banner",
                "-nostdin",
                "-y",
                "-loglevel",
                "error",
                "-progress",
                "pipe:1",
                "-nostats",
            ])
            .args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| format!("ffmpeg could not start: {e}"))?;
        let stdout = child.stdout.take().ok_or("no ffmpeg output")?;
        let mut stderr = child.stderr.take().ok_or("no ffmpeg errors")?;
        let errors = std::thread::spawn(move || {
            let mut s = String::new();
            let _ = stderr.read_to_string(&mut s);
            s
        });
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines() {
                let Ok(line) = line else { break };
                if let Some(us) = line.strip_prefix("out_time_us=") {
                    if let Ok(us) = us.trim().parse::<f64>() {
                        if tx.send(us / 1e6).is_err() {
                            break;
                        }
                    }
                }
            }
        });
        let total = expect.max(0.001);
        let status = loop {
            while let Ok(t) = rx.try_recv() {
                self.progress(base + (t / total).clamp(0.0, 1.0) * weight);
            }
            if CANCEL.load(Ordering::SeqCst) {
                let _ = child.kill();
                let _ = child.wait();
                return Err("cancelled".into());
            }
            match child.try_wait() {
                Ok(Some(s)) => break s,
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => return Err(e.to_string()),
            }
        };
        let log = errors.join().unwrap_or_default();
        if !status.success() {
            let last = log
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("ffmpeg failed")
                .trim()
                .to_string();
            return Err(format!("ffmpeg: {last}"));
        }
        self.progress(base + weight);
        Ok(())
    }
}

pub fn notify(title: &str, body: &str) {
    let _ = Command::new("notify-send")
        .args(["-a", "NIRUCLIP", "-i", "niruclip", title, body])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}
