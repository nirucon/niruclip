//! Auto zoom from clicks (Screen Studio style).
//!
//! A recording can have a side file `<name>.input.json` with the mouse
//! pointer and the clicks (written by the recorder). Clicks close together
//! become one zoom: the picture glides in just before the first click,
//! follows the pointer (smoothed) while zoomed, and glides out a moment
//! after the last click. The result is ordinary Zoom and Position keys on
//! the clips of that recording, so everything can be changed by hand.
use super::keys::Key;
use super::project::Project;
use serde::Deserialize;
use std::path::{Path, PathBuf};

/// Zoom levels to choose from; the default is the middle one.
pub const LEVELS: [f64; 3] = [1.5, 1.8, 2.5];

/// Clicks closer than this belong to one zoom, seconds.
const GAP: f64 = 2.5;
/// The glide in ends this long before the first click.
const LEAD: f64 = 0.15;
/// The glides take this long.
const RAMP: f64 = 0.7;
/// The zoom holds this long after the last click.
const HOLD: f64 = 1.5;
/// Position keys while zoomed, this far apart.
const STEP: f64 = 0.5;
/// The pointer's smoothing time constant, seconds.
const TAU: f64 = 0.35;

/// The recorder's side file (schema 1). Unknown fields are ignored.
#[derive(Clone, Debug, Default, Deserialize)]
pub struct Input {
    /// The recorded picture's size.
    pub video: [f64; 2],
    /// [t, x, y]: seconds of the recording, pixels of its picture.
    #[serde(default)]
    pub cursor: Vec<Vec<f64>>,
    /// [t, x, y, button].
    #[serde(default)]
    pub clicks: Vec<Vec<f64>>,
}

/// Where a recording's side file is: beside it, `.input.json`.
pub fn sidecar(media: &Path) -> PathBuf {
    media.with_extension("input.json")
}

pub fn load(media: &Path) -> Result<Input, String> {
    let file = sidecar(media);
    let text = std::fs::read_to_string(&file).map_err(|_| {
        format!(
            "{} has no click data ({} is missing): record with NIRUCLIP to get it",
            media
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
            file.file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default()
        )
    })?;
    let input: Input =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", file.display()))?;
    if input.video[0] < 2.0 || input.video[1] < 2.0 {
        return Err(format!("{}: no picture size", file.display()));
    }
    Ok(input)
}

/// The curves: zoom, x and y keys in the recording's seconds (x and y in
/// percent of the picture).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Curves {
    pub zoom: Vec<Key>,
    pub x: Vec<Key>,
    pub y: Vec<Key>,
}

fn key(at: f64, v: f64) -> Key {
    Key { at, v, ease: 0 }
}

/// The pointer at time t (the last sample at or before it), in percent.
fn pointer(input: &Input, t: f64) -> Option<(f64, f64)> {
    let (w, h) = (input.video[0], input.video[1]);
    let mut last = None;
    for s in &input.cursor {
        if s.len() < 3 {
            continue;
        }
        if s[0] > t {
            break;
        }
        last = Some((s[1], s[2]));
    }
    last.map(|(x, y)| {
        (
            (x / w * 100.0).clamp(0.0, 100.0),
            (y / h * 100.0).clamp(0.0, 100.0),
        )
    })
}

/// Make the zoom curves for a level (e.g. 1.8).
pub fn curves(input: &Input, level: f64) -> Curves {
    let (w, h) = (input.video[0], input.video[1]);
    let mut clicks: Vec<(f64, f64, f64)> = input
        .clicks
        .iter()
        .filter(|c| c.len() >= 3 && c[0].is_finite())
        .map(|c| {
            (
                c[0].max(0.0),
                (c[1] / w * 100.0).clamp(0.0, 100.0),
                (c[2] / h * 100.0).clamp(0.0, 100.0),
            )
        })
        .collect();
    clicks.sort_by(|a, b| a.0.total_cmp(&b.0));
    // Groups of clicks: (first, last, x, y of the first).
    let mut groups: Vec<(f64, f64, f64, f64)> = Vec::new();
    for (t, x, y) in clicks {
        match groups.last_mut() {
            Some(g) if t - g.1 < GAP => g.1 = t,
            _ => groups.push((t, t, x, y)),
        }
    }
    // Zooms that would meet stay zoomed in between.
    let mut spans: Vec<(f64, f64, f64, f64)> = Vec::new();
    for (a, b, x, y) in groups {
        let start = (a - LEAD - RAMP).max(0.0);
        let end = b + HOLD + RAMP;
        match spans.last_mut() {
            Some(s) if start <= s.1 + 0.3 => s.1 = end,
            _ => spans.push((start, end, x, y)),
        }
    }
    let level = level.clamp(1.1, 4.0);
    let mut c = Curves::default();
    for (start, end, x0, y0) in spans {
        let full = start + RAMP;
        let out = (end - RAMP).max(full);
        c.zoom.push(key(start, 1.0));
        c.zoom.push(key(full, level));
        c.zoom.push(key(out, level));
        c.zoom.push(key(end, 1.0));
        // The centre: where the first click was during the glide in, then
        // the pointer, smoothed, while zoomed.
        c.x.push(key(start, x0));
        c.y.push(key(start, y0));
        let (mut px, mut py) = (x0, y0);
        let dt = 0.05;
        let alpha = 1.0 - (-dt / TAU).exp();
        let mut t = full;
        let mut next = full;
        while t <= out + 1e-9 {
            if let Some((x, y)) = pointer(input, t) {
                px += (x - px) * alpha;
                py += (y - py) * alpha;
            }
            if t >= next - 1e-9 {
                c.x.push(key(t, px));
                c.y.push(key(t, py));
                next += STEP;
            }
            t += dt;
        }
        c.x.push(key(end, px));
        c.y.push(key(end, py));
    }
    // Drop position keys that hardly move (fewer, shorter expressions).
    for list in [&mut c.x, &mut c.y] {
        let mut kept: Vec<Key> = Vec::new();
        for (k, item) in list.iter().enumerate() {
            let last = k + 1 == list.len();
            match kept.last() {
                Some(p) if !last && (p.v - item.v).abs() < 0.4 && item.at - p.at < 3.0 => {}
                _ => kept.push(*item),
            }
        }
        *list = kept;
    }
    c
}

/// Keys of `list` that matter for source seconds a..b: those inside, and
/// one on each side.
fn within(list: &[Key], a: f64, b: f64) -> Vec<Key> {
    let first = list.iter().rposition(|k| k.at <= a).unwrap_or(0);
    let last = list
        .iter()
        .position(|k| k.at >= b)
        .unwrap_or(list.len().saturating_sub(1));
    if list.is_empty() {
        return Vec::new();
    }
    list[first..=last.max(first)].to_vec()
}

/// Put the zoom on every clip of media `m`. Returns how many zooms.
pub fn apply(project: &mut Project, m: usize, input: &Input, level: f64) -> usize {
    let c = curves(input, level);
    let zooms = c.zoom.len() / 4;
    for clip in project.clips.iter_mut().filter(|c| c.media == m) {
        if clip.is_freeze() {
            continue;
        }
        let (a, b) = (clip.start, clip.end);
        let z = within(&c.zoom, a, b);
        // A clip without a zoom in it gets no keys at all.
        if z.iter().all(|k| (k.v - 1.0).abs() < 1e-9) {
            clip.motion.zoom_keys.clear();
            clip.motion.x_keys.clear();
            clip.motion.y_keys.clear();
            continue;
        }
        clip.motion.zoom = 1.0;
        clip.motion.zoom_keys = z;
        clip.motion.x_keys = within(&c.x, a, b);
        clip.motion.y_keys = within(&c.y, a, b);
    }
    zooms
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::keys::{value, Prop};
    use crate::edit::project::Media;

    fn sample() -> Input {
        let mut cursor = Vec::new();
        for k in 0..400 {
            let t = k as f64 * 0.05;
            // The pointer moves right from x=400 to 1400 between 2 and 12 s.
            let x = 400.0 + (t - 2.0).clamp(0.0, 10.0) * 100.0;
            cursor.push(vec![t, x, 300.0]);
        }
        Input {
            video: [1920.0, 1080.0],
            cursor,
            clicks: vec![
                vec![3.0, 500.0, 300.0, 1.0],
                vec![4.0, 600.0, 300.0, 1.0],
                vec![12.0, 1400.0, 300.0, 1.0],
                vec![30.0, 5000.0, -20.0, 3.0],
            ],
        }
    }

    #[test]
    fn clicks_close_together_make_one_zoom() {
        let c = curves(&sample(), 1.8);
        // 3 and 4 s together, 12 s alone, 30 s alone.
        assert_eq!(c.zoom.len(), 12);
        let z = |t: f64| {
            let v: Vec<(f64, f64, u8)> = c.zoom.iter().map(|k| (k.at, k.v, k.ease)).collect();
            value(&v, t, 1.0)
        };
        assert!((z(1.0) - 1.0).abs() < 1e-9);
        assert!((z(3.0) - 1.8).abs() < 1e-9, "zoomed at the first click");
        assert!((z(5.4) - 1.8).abs() < 1e-9, "still zoomed after the last");
        assert!((z(8.0) - 1.0).abs() < 1e-9, "out again in between");
        // The click outside the picture is clamped to it.
        let last = c.x.last().unwrap();
        assert!(last.v <= 100.0);
    }

    #[test]
    fn the_centre_follows_the_pointer_smoothly() {
        let c = curves(&sample(), 1.8);
        let x = |t: f64| {
            let v: Vec<(f64, f64, u8)> = c.x.iter().map(|k| (k.at, k.v, k.ease)).collect();
            value(&v, t, 50.0)
        };
        // At the first click near 500 px (26 %); later it has moved on.
        assert!((x(2.3) - 500.0 / 19.2).abs() < 1.0, "{}", x(2.3));
        assert!(x(5.4) > x(3.0));
        assert!(x(5.4) < 40.0, "{}", x(5.4));
    }

    #[test]
    fn apply_puts_keys_only_on_clips_with_a_zoom() {
        let mut p = Project::default();
        let m = p.add_media(Media {
            path: PathBuf::from("/v/rec.mkv"),
            duration: 40.0,
            has_video: true,
            width: 1920,
            height: 1080,
            ..Media::default()
        });
        p.append(m, None);
        p.split(8.0);
        p.split(20.0);
        let n = apply(&mut p, m, &sample(), 1.8);
        assert_eq!(n, 3);
        assert!(!p.clips[0].motion.zoom_keys.is_empty());
        assert!(!p.clips[1].motion.zoom_keys.is_empty());
        assert!(!p.clips[2].motion.zoom_keys.is_empty());
        let c = &p.clips[0];
        assert!((c.value_at(Prop::Zoom, 3.5) - 1.8).abs() < 1e-9);
        // Unknown fields in the side file are fine.
        let text = r#"{"schema":1,"video":[1280,720],"fps":30,"keys":[[1,"Ctrl+S"]],"cursor":[],"clicks":[[1.0,10,10,1]]}"#;
        let i: Input = serde_json::from_str(text).unwrap();
        assert_eq!(curves(&i, 1.5).zoom.len(), 4);
    }
}
