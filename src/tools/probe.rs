//! What a file holds, for the video tools: codecs, sizes, rates and the
//! rotation a player applies, read with ffprobe.
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Video {
    pub codec: String,
    pub profile: String,
    /// Stored size (before the rotation a player applies).
    pub width: u32,
    pub height: u32,
    pub pix_fmt: String,
    /// `r_frame_rate` as ffprobe writes it ("30/1").
    pub rate: String,
    pub fps: f64,
    /// Clockwise degrees a player turns the picture (0, 90, 180, 270).
    pub rotation: u32,
}

impl Video {
    /// The size as a player shows it.
    pub fn shown(&self) -> (u32, u32) {
        if self.rotation % 180 == 90 {
            (self.height, self.width)
        } else {
            (self.width, self.height)
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Audio {
    pub codec: String,
    pub channels: u32,
    pub sample_rate: u32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Info {
    pub path: PathBuf,
    pub format: String,
    pub duration: f64,
    pub start: f64,
    pub size: u64,
    pub bitrate: u64,
    pub video: Option<Video>,
    pub audio: Option<Audio>,
    pub audio_streams: usize,
}

impl Info {
    pub fn summary(&self) -> String {
        let mut parts = vec![super::clock(self.duration)];
        if let Some(v) = &self.video {
            let (w, h) = v.shown();
            parts.push(format!("{w}×{h}"));
            if v.fps > 0.0 {
                let fps = if (v.fps - v.fps.round()).abs() < 0.01 {
                    format!("{}", v.fps.round())
                } else {
                    format!("{:.2}", v.fps)
                };
                parts.push(format!("{fps} fps"));
            }
            parts.push(v.codec.to_uppercase());
            if v.rotation != 0 {
                parts.push(format!("turned {}°", v.rotation));
            }
        }
        if let Some(a) = &self.audio {
            parts.push(format!(
                "{} {}",
                a.codec.to_uppercase(),
                channels(a.channels)
            ));
        } else {
            parts.push("no sound".into());
        }
        parts.push(human_size(self.size));
        parts.join(" · ")
    }
}

fn channels(n: u32) -> String {
    match n {
        1 => "mono".into(),
        2 => "stereo".into(),
        n => format!("{n} ch"),
    }
}

pub fn human_size(n: u64) -> String {
    let n = n as f64;
    if n >= 1e9 {
        format!("{:.2} GB", n / 1e9)
    } else if n >= 1e6 {
        format!("{:.1} MB", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.0} kB", n / 1e3)
    } else {
        format!("{n} B")
    }
}

fn rate(text: &str) -> f64 {
    match text.split_once('/') {
        Some((a, b)) => {
            let a: f64 = a.parse().unwrap_or(0.0);
            let b: f64 = b.parse().unwrap_or(0.0);
            if b > 0.0 {
                a / b
            } else {
                0.0
            }
        }
        None => text.parse().unwrap_or(0.0),
    }
}

pub fn probe(path: &Path) -> Result<Info, String> {
    if !path.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    let out = Command::new(super::ffprobe())
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .output()
        .map_err(|e| format!("ffprobe could not start: {e}"))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        return Err(format!(
            "{} cannot be read: {}",
            path.display(),
            err.lines().last().unwrap_or("unknown format")
        ));
    }
    parse(path, &String::from_utf8_lossy(&out.stdout))
}

pub fn parse(path: &Path, json: &str) -> Result<Info, String> {
    let v: serde_json::Value =
        serde_json::from_str(json).map_err(|e| format!("ffprobe output: {e}"))?;
    let mut info = Info {
        path: path.to_path_buf(),
        format: v["format"]["format_name"]
            .as_str()
            .unwrap_or("")
            .to_string(),
        ..Info::default()
    };
    let num = |x: &serde_json::Value| -> f64 {
        x.as_str()
            .and_then(|s| s.parse().ok())
            .or_else(|| x.as_f64())
            .unwrap_or(0.0)
    };
    info.duration = num(&v["format"]["duration"]);
    info.start = num(&v["format"]["start_time"]);
    info.size = num(&v["format"]["size"]) as u64;
    info.bitrate = num(&v["format"]["bit_rate"]) as u64;
    if info.size == 0 {
        info.size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    }
    for s in v["streams"].as_array().cloned().unwrap_or_default() {
        match s["codec_type"].as_str() {
            Some("video") => {
                if s["disposition"]["attached_pic"].as_i64() == Some(1) || info.video.is_some() {
                    continue;
                }
                let r = rate(s["r_frame_rate"].as_str().unwrap_or("0"));
                let avg = rate(s["avg_frame_rate"].as_str().unwrap_or("0"));
                let fps = if avg > 0.0 && avg < 241.0 { avg } else { r };
                // A player's turn: the display matrix (counter-clockwise in
                // ffprobe's numbers) or the old "rotate" tag (clockwise).
                let side = s["side_data_list"]
                    .as_array()
                    .and_then(|l| l.iter().find_map(|d| d["rotation"].as_f64()));
                let tag = s["tags"]["rotate"]
                    .as_str()
                    .and_then(|t| t.parse::<f64>().ok());
                let rotation = match (side, tag) {
                    (Some(ccw), _) => (-ccw).round() as i64,
                    (None, Some(cw)) => cw.round() as i64,
                    _ => 0,
                };
                let dur = num(&s["duration"]);
                if info.duration <= 0.0 && dur > 0.0 {
                    info.duration = dur;
                }
                info.video = Some(Video {
                    codec: s["codec_name"].as_str().unwrap_or("").to_string(),
                    profile: s["profile"].as_str().unwrap_or("").to_string(),
                    width: s["width"].as_u64().unwrap_or(0) as u32,
                    height: s["height"].as_u64().unwrap_or(0) as u32,
                    pix_fmt: s["pix_fmt"].as_str().unwrap_or("").to_string(),
                    rate: s["r_frame_rate"].as_str().unwrap_or("").to_string(),
                    fps,
                    rotation: (((rotation % 360) + 360) % 360) as u32,
                });
            }
            Some("audio") => {
                info.audio_streams += 1;
                if info.audio.is_none() {
                    info.audio = Some(Audio {
                        codec: s["codec_name"].as_str().unwrap_or("").to_string(),
                        channels: s["channels"].as_u64().unwrap_or(0) as u32,
                        sample_rate: num(&s["sample_rate"]) as u32,
                    });
                }
            }
            _ => {}
        }
    }
    if info.video.is_none() && info.audio.is_none() {
        return Err(format!("{} has no picture or sound", path.display()));
    }
    Ok(info)
}

/// Keyframe times of the first video stream near `points` (file seconds,
/// zero at the file's start), from the packet index: no decoding.
pub fn keyframes(info: &Info, points: &[f64]) -> Vec<f64> {
    let window = 40.0;
    let intervals: Vec<String> = points
        .iter()
        .map(|p| {
            let a = (p + info.start - window).max(0.0);
            format!("{a:.3}%{:.3}", p + info.start + window)
        })
        .collect();
    let out = Command::new(super::ffprobe())
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "packet=pts_time,flags",
            "-of",
            "csv=p=0",
            "-read_intervals",
            &intervals.join(","),
        ])
        .arg(&info.path)
        .output();
    let Ok(out) = out else {
        return Vec::new();
    };
    let mut keys = parse_keyframes(&String::from_utf8_lossy(&out.stdout), info.start);
    // An index that seeks badly (some files) gives nothing: read it all.
    if keys.is_empty() {
        if let Ok(out) = Command::new(super::ffprobe())
            .args([
                "-v",
                "error",
                "-select_streams",
                "v:0",
                "-show_entries",
                "packet=pts_time,flags",
                "-of",
                "csv=p=0",
            ])
            .arg(&info.path)
            .output()
        {
            keys = parse_keyframes(&String::from_utf8_lossy(&out.stdout), info.start);
        }
    }
    keys
}

/// "pts_time,flags" lines: the times of packets flagged K, sorted.
pub fn parse_keyframes(text: &str, start: f64) -> Vec<f64> {
    let mut keys: Vec<f64> = text
        .lines()
        .filter_map(|l| {
            let (t, flags) = l.trim().split_once(',')?;
            if !flags.contains('K') {
                return None;
            }
            t.trim().parse::<f64>().ok().map(|t| (t - start).max(0.0))
        })
        .collect();
    keys.sort_by(|a, b| a.total_cmp(b));
    keys.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_phone_video_is_turned_and_measured() {
        let json = r#"{"format":{"format_name":"mov,mp4","duration":"12.5","start_time":"0.000","size":"1000000"},
          "streams":[{"codec_type":"video","codec_name":"h264","width":1920,"height":1080,"pix_fmt":"yuv420p",
            "r_frame_rate":"30/1","avg_frame_rate":"30/1","side_data_list":[{"rotation":-90}]},
            {"codec_type":"audio","codec_name":"aac","channels":2,"sample_rate":"48000"}]}"#;
        let i = parse(Path::new("/a.mp4"), json).unwrap();
        let v = i.video.as_ref().unwrap();
        assert_eq!(v.rotation, 90);
        assert_eq!(v.shown(), (1080, 1920));
        assert_eq!(i.audio.as_ref().unwrap().channels, 2);
        assert!(i.summary().contains("1080×1920"));
        // The old tag (ffmpeg 4) is clockwise already.
        let json = json.replace(
            r#""side_data_list":[{"rotation":-90}]"#,
            r#""tags":{"rotate":"270"}"#,
        );
        assert_eq!(
            parse(Path::new("/a.mp4"), &json)
                .unwrap()
                .video
                .unwrap()
                .rotation,
            270
        );
    }

    #[test]
    fn keyframes_are_read_from_packet_flags() {
        let text = "0.000000,K__\n0.033,___\n2.000000,K_\n4.0,K\n\n4.0,K\n";
        assert_eq!(parse_keyframes(text, 0.0), vec![0.0, 2.0, 4.0]);
        assert_eq!(parse_keyframes("1.5,K\n3.5,K\n", 1.5), vec![0.0, 2.0]);
    }
}
