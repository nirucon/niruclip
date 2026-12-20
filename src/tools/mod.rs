//! `niruclip tool` and `niruclip tools`: quick video tools without the
//! editor. Trim, compress, convert, extract the sound, rotate, make a GIF,
//! merge and change the speed, from the command line or one small window.
pub mod ops;
pub mod probe;
pub mod run;
mod ui;
mod xdnd;

pub fn ffmpeg() -> String {
    std::env::var("NIRUCLIP_FFMPEG").unwrap_or_else(|_| "ffmpeg".into())
}

pub fn ffprobe() -> String {
    std::env::var("NIRUCLIP_FFPROBE").unwrap_or_else(|_| "ffprobe".into())
}

/// "1:23.4", "12:03:04.5", "0:05.0".
pub fn clock(t: f64) -> String {
    let t = t.max(0.0);
    let ds = (t * 10.0).round() as u64;
    let (h, m, s, d) = (ds / 36000, ds / 600 % 60, ds / 10 % 60, ds % 10);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}.{d}")
    } else {
        format!("{m}:{s:02}.{d}")
    }
}

/// `niruclip tool ARGS`; returns the exit code (0 done, 1 failed, 2 usage).
pub fn cli(args: &[String]) -> i32 {
    if args.is_empty() {
        return match ui::run(Vec::new()) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("niruclip tools: {e}");
                1
            }
        };
    }
    if matches!(args[0].as_str(), "-h" | "--help" | "help") {
        println!("{}", ops::USAGE);
        return 0;
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        if let Some(t) = ops::Tool::parse(&args[0]) {
            let line = ops::USAGE
                .lines()
                .find(|l| l.starts_with(&format!("niruclip tool {} ", t.name())))
                .unwrap_or("");
            println!(
                "{line}\n\n{}\n\n{}",
                t.about(),
                ops::USAGE.split("\n\n").nth(1).unwrap_or("")
            );
            return 0;
        }
    }
    let (mut request, flags) = match ops::parse_args(args) {
        Ok(x) => x,
        Err(e) => {
            eprintln!("niruclip tool: {e}\n\n{}", ops::USAGE);
            return 2;
        }
    };
    // Whole paths, so the result is named and shown in full.
    if let Ok(cwd) = std::env::current_dir() {
        for p in request.inputs.iter_mut().chain(request.output.iter_mut()) {
            if p.is_relative() {
                *p = cwd.join(p.strip_prefix(".").unwrap_or(p));
            }
        }
    }
    run::catch_signals();
    let mut rep = run::Reporter::new(flags.json, flags.progress_file.clone());
    let title = request.tool.title();
    match ops::execute(&request, &mut rep) {
        Ok(out) => {
            rep.done(&out.output, &out.note);
            if flags.notify {
                let name = out
                    .output
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                run::notify(&format!("{title}: done"), &format!("{name}\n{}", out.note));
            }
            0
        }
        Err(e) => {
            rep.fail(&e);
            if !flags.json {
                eprintln!("niruclip tool {}: {e}", request.tool.name());
            }
            if flags.notify {
                run::notify(&format!("{title}: failed"), &e);
            }
            1
        }
    }
}

/// `niruclip tools [FILE...]`: the window.
pub fn window(args: &[String]) -> Result<(), String> {
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("{}", ops::USAGE);
        return Ok(());
    }
    ui::run(args.iter().map(std::path::PathBuf::from).collect())
}
