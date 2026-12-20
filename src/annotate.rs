//! Draw on the screen (`niruclip --annotate`), for a recording or a talk.
//!
//! One override-redirect window covers the whole screen; its X Shape is
//! exactly the strokes, so the rest of the desktop shows through without a
//! compositor, and the pointer passes through it (an empty input shape).
//! While drawing, the pointer and keyboard are grabbed, so a stroke never
//! clicks into a program underneath. The strokes are in a screen recording
//! because they are on the screen.
//!
//! The same command (and the annotate key while recording, Super+Alt+A by
//! default) starts drawing, and again draws more after Esc. Keys while
//! drawing: 1-6 colour, P pen, A arrow, R rectangle, E ellipse, + and -
//! width, Z or a right click undo, C clear, Esc keep the drawing and use the
//! mouse again, Q clear and close.
use crate::input::Keymap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, Ordering};
use std::time::{Duration, Instant};
use x11rb::connection::Connection;
use x11rb::protocol::shape::{self, ConnectionExt as _};
use x11rb::protocol::xproto::{
    self, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask, GrabMode, GrabStatus, Point,
    WindowClass,
};
use x11rb::protocol::Event;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

static SIGNAL: AtomicI32 = AtomicI32::new(0);

extern "C" fn on_signal(signal: libc::c_int) {
    SIGNAL.store(signal, Ordering::SeqCst);
}

fn pid_path() -> PathBuf {
    let dir = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    dir.join("niruclip-annotate.pid")
}

/// The running annotate process, if any.
fn running() -> Option<i32> {
    let text = std::fs::read_to_string(pid_path()).ok()?;
    let pid: i32 = text.split_whitespace().next()?.parse().ok()?;
    let cmdline = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let alive = cmdline.split(|b| *b == 0).any(|arg| arg == b"--annotate");
    alive.then_some(pid)
}

/// Close the drawing (the recording ends, or `--annotate off`).
pub fn quit() {
    if let Some(pid) = running() {
        unsafe {
            libc::kill(pid, libc::SIGTERM);
        }
    }
}

/// `--annotate [on|off|toggle]`.
pub fn command(what: &str) -> Result<(), String> {
    match (what, running()) {
        ("off", Some(_)) => {
            quit();
            Ok(())
        }
        ("off", None) => Ok(()),
        (_, Some(pid)) => {
            // Draw (again), or keep the drawing and give the mouse back.
            unsafe {
                libc::kill(pid, libc::SIGUSR1);
            }
            Ok(())
        }
        (_, None) => run(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tool {
    Pen,
    Arrow,
    Rect,
    Ellipse,
}

#[derive(Clone, Debug)]
struct Stroke {
    tool: Tool,
    colour: u32,
    width: u16,
    points: Vec<Point>,
}

/// The head of an arrow from `a` to `b`: two short lines.
pub fn arrow_head(a: (i32, i32), b: (i32, i32), width: u16) -> [(i32, i32); 2] {
    let (dx, dy) = (f64::from(b.0 - a.0), f64::from(b.1 - a.1));
    let len = (dx * dx + dy * dy).sqrt().max(1.0);
    let size = (f64::from(width) * 4.5).max(14.0).min(len * 0.6);
    let (ux, uy) = (dx / len, dy / len);
    let back = (f64::from(b.0) - ux * size, f64::from(b.1) - uy * size);
    let side = size * 0.55;
    [
        (
            (back.0 - uy * side).round() as i32,
            (back.1 + ux * side).round() as i32,
        ),
        (
            (back.0 + uy * side).round() as i32,
            (back.1 - ux * side).round() as i32,
        ),
    ]
}

fn box_of(a: Point, b: Point) -> (i16, i16, u16, u16) {
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    let w = (i32::from(a.x) - i32::from(b.x)).unsigned_abs() as u16;
    let h = (i32::from(a.y) - i32::from(b.y)).unsigned_abs() as u16;
    (x, y, w.max(1), h.max(1))
}

struct Screen {
    c: RustConnection,
    win: u32,
    mask: u32,
    gc: u32,
    mask_gc: u32,
    w: u16,
    h: u16,
    cursor: u32,
}

impl Screen {
    fn draw_stroke(&self, s: &Stroke, colour: Option<u32>) {
        let (drawable, gc) = match colour {
            Some(_) => (self.win, self.gc),
            None => (self.mask, self.mask_gc),
        };
        let fg = colour.unwrap_or(1);
        let _ = self.c.change_gc(
            gc,
            &xproto::ChangeGCAux::new()
                .foreground(fg)
                .line_width(u32::from(s.width))
                .cap_style(xproto::CapStyle::ROUND)
                .join_style(xproto::JoinStyle::ROUND),
        );
        match s.tool {
            Tool::Pen => {
                if s.points.len() == 1 {
                    let p = s.points[0];
                    let r = s.width / 2 + 1;
                    let _ = self.c.poly_fill_arc(
                        drawable,
                        gc,
                        &[xproto::Arc {
                            x: p.x - r as i16,
                            y: p.y - r as i16,
                            width: 2 * r,
                            height: 2 * r,
                            angle1: 0,
                            angle2: 360 * 64,
                        }],
                    );
                } else {
                    let _ = self
                        .c
                        .poly_line(xproto::CoordMode::ORIGIN, drawable, gc, &s.points);
                }
            }
            Tool::Arrow => {
                let (Some(a), Some(b)) = (s.points.first(), s.points.last()) else {
                    return;
                };
                let head = arrow_head(
                    (i32::from(a.x), i32::from(a.y)),
                    (i32::from(b.x), i32::from(b.y)),
                    s.width,
                );
                let mut segs = vec![xproto::Segment {
                    x1: a.x,
                    y1: a.y,
                    x2: b.x,
                    y2: b.y,
                }];
                for (hx, hy) in head {
                    segs.push(xproto::Segment {
                        x1: b.x,
                        y1: b.y,
                        x2: hx as i16,
                        y2: hy as i16,
                    });
                }
                let _ = self.c.poly_segment(drawable, gc, &segs);
            }
            Tool::Rect | Tool::Ellipse => {
                let (Some(a), Some(b)) = (s.points.first(), s.points.last()) else {
                    return;
                };
                let (x, y, w, h) = box_of(*a, *b);
                if s.tool == Tool::Rect {
                    let _ = self.c.poly_rectangle(
                        drawable,
                        gc,
                        &[xproto::Rectangle {
                            x,
                            y,
                            width: w,
                            height: h,
                        }],
                    );
                } else {
                    let _ = self.c.poly_arc(
                        drawable,
                        gc,
                        &[xproto::Arc {
                            x,
                            y,
                            width: w,
                            height: h,
                            angle1: 0,
                            angle2: 360 * 64,
                        }],
                    );
                }
            }
        }
    }

    /// Draw everything again: the picture and its shape.
    fn redraw(&self, strokes: &[Stroke], live: Option<&Stroke>) {
        let _ = self
            .c
            .change_gc(self.mask_gc, &xproto::ChangeGCAux::new().foreground(0));
        let _ = self.c.poly_fill_rectangle(
            self.mask,
            self.mask_gc,
            &[xproto::Rectangle {
                x: 0,
                y: 0,
                width: self.w,
                height: self.h,
            }],
        );
        for s in strokes.iter().chain(live) {
            self.draw_stroke(s, None);
        }
        self.apply_shape();
        for s in strokes.iter().chain(live) {
            self.draw_stroke(s, Some(s.colour));
        }
        let _ = self.c.flush();
    }

    fn apply_shape(&self) {
        let _ = self.c.shape_mask(
            shape::SO::SET,
            shape::SK::BOUNDING,
            self.win,
            0,
            0,
            self.mask,
        );
    }

    fn grab(&self) -> bool {
        for _ in 0..20 {
            let pointer = self
                .c
                .grab_pointer(
                    false,
                    self.win,
                    EventMask::BUTTON_PRESS | EventMask::BUTTON_RELEASE | EventMask::POINTER_MOTION,
                    GrabMode::ASYNC,
                    GrabMode::ASYNC,
                    x11rb::NONE,
                    self.cursor,
                    x11rb::CURRENT_TIME,
                )
                .ok()
                .and_then(|c| c.reply().ok())
                .map(|r| r.status == GrabStatus::SUCCESS)
                .unwrap_or(false);
            let keyboard = pointer
                && self
                    .c
                    .grab_keyboard(
                        false,
                        self.win,
                        x11rb::CURRENT_TIME,
                        GrabMode::ASYNC,
                        GrabMode::ASYNC,
                    )
                    .ok()
                    .and_then(|c| c.reply().ok())
                    .map(|r| r.status == GrabStatus::SUCCESS)
                    .unwrap_or(false);
            if pointer && keyboard {
                return true;
            }
            let _ = self.c.ungrab_pointer(x11rb::CURRENT_TIME);
            let _ = self.c.flush();
            std::thread::sleep(Duration::from_millis(50));
        }
        false
    }

    fn ungrab(&self) {
        let _ = self.c.ungrab_pointer(x11rb::CURRENT_TIME);
        let _ = self.c.ungrab_keyboard(x11rb::CURRENT_TIME);
        let _ = self.c.flush();
    }
}

fn crosshair(c: &RustConnection) -> u32 {
    let font = match c.generate_id() {
        Ok(id) => id,
        Err(_) => return x11rb::NONE,
    };
    if c.open_font(font, b"cursor").is_err() {
        return x11rb::NONE;
    }
    let cursor = c.generate_id().unwrap_or(x11rb::NONE);
    // XC_crosshair is 34 in the cursor font; its mask is the next glyph.
    let ok = c
        .create_glyph_cursor(cursor, font, font, 34, 35, 0xffff, 0xffff, 0xffff, 0, 0, 0)
        .is_ok();
    let _ = c.close_font(font);
    if ok {
        cursor
    } else {
        x11rb::NONE
    }
}

fn run() -> Result<(), String> {
    let (c, screen_num) = x11rb::connect(None).map_err(|e| format!("no X display: {e}"))?;
    let setup = c.setup();
    let screen = &setup.roots[screen_num];
    let (root, depth) = (screen.root, screen.root_depth);
    let (w, h) = (screen.width_in_pixels, screen.height_in_pixels);
    c.shape_query_version()
        .map_err(|e| e.to_string())?
        .reply()
        .map_err(|_| "the X Shape extension is missing".to_string())?;
    let _ = std::fs::write(pid_path(), format!("{}\n", std::process::id()));
    unsafe {
        libc::signal(libc::SIGUSR1, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGINT, on_signal as *const () as libc::sighandler_t);
        libc::signal(libc::SIGHUP, on_signal as *const () as libc::sighandler_t);
    }
    let theme = crate::edit::Theme::load();
    let palette = [
        theme.accent,
        theme.error,
        theme.warning,
        theme.success,
        0xffffff,
        0x101010,
    ];
    let win = c.generate_id().map_err(|e| e.to_string())?;
    c.create_window(
        depth,
        win,
        root,
        0,
        0,
        w,
        h,
        0,
        WindowClass::INPUT_OUTPUT,
        0,
        &CreateWindowAux::new()
            .override_redirect(1)
            .background_pixel(0)
            .event_mask(EventMask::EXPOSURE | EventMask::KEY_PRESS),
    )
    .map_err(|e| e.to_string())?;
    let _ = c.change_property8(
        xproto::PropMode::REPLACE,
        win,
        xproto::AtomEnum::WM_CLASS,
        xproto::AtomEnum::STRING,
        b"niruclip-annotate\0niruclip-annotate\0",
    );
    let mask = c.generate_id().map_err(|e| e.to_string())?;
    c.create_pixmap(1, mask, win, w, h)
        .map_err(|e| e.to_string())?;
    let gc = c.generate_id().map_err(|e| e.to_string())?;
    c.create_gc(gc, win, &CreateGCAux::new())
        .map_err(|e| e.to_string())?;
    let mask_gc = c.generate_id().map_err(|e| e.to_string())?;
    c.create_gc(mask_gc, mask, &CreateGCAux::new().foreground(0))
        .map_err(|e| e.to_string())?;
    let s = Screen {
        cursor: crosshair(&c),
        c,
        win,
        mask,
        gc,
        mask_gc,
        w,
        h,
    };
    // Nothing shows until something is drawn; the pointer passes through.
    let _ = s.c.shape_rectangles(
        shape::SO::SET,
        shape::SK::INPUT,
        xproto::ClipOrdering::UNSORTED,
        win,
        0,
        0,
        &[],
    );
    s.redraw(&[], None);
    let _ = s.c.map_window(win);
    let _ = s.c.flush();
    let keymap = Keymap::load(&s.c);
    let base_width = ((f64::from(h) / 1080.0) * 7.0).round().clamp(3.0, 16.0) as u16;
    let mut strokes: Vec<Stroke> = Vec::new();
    let mut live: Option<Stroke> = None;
    let mut tool = Tool::Pen;
    let mut colour = palette[0];
    let mut width = base_width;
    let mut drawing = s.grab();
    if !drawing {
        let _ = std::fs::remove_file(pid_path());
        return Err("could not take the pointer to draw (another program holds it)".into());
    }
    let mut dirty = false;
    // Everything must be drawn again (an expose, a preview shape).
    let mut full = true;
    let mut last_draw = Instant::now();
    'main: loop {
        match SIGNAL.swap(0, Ordering::SeqCst) {
            0 => {}
            libc::SIGUSR1 => {
                if drawing {
                    drawing = false;
                    s.ungrab();
                    if strokes.is_empty() {
                        break 'main;
                    }
                } else {
                    drawing = s.grab();
                }
            }
            _ => break 'main,
        }
        while let Ok(Some(event)) = s.c.poll_for_event() {
            match event {
                Event::Expose(_) => {
                    dirty = true;
                    full = true;
                }
                Event::ButtonPress(e) if drawing => {
                    let p = Point {
                        x: e.event_x,
                        y: e.event_y,
                    };
                    match e.detail {
                        1 => {
                            live = Some(Stroke {
                                tool,
                                colour,
                                width,
                                points: vec![p, p],
                            });
                            dirty = true;
                        }
                        3 => {
                            strokes.pop();
                            dirty = true;
                            full = true;
                        }
                        _ => {}
                    }
                }
                Event::MotionNotify(e) if drawing => {
                    if let Some(stroke) = live.as_mut() {
                        let p = Point {
                            x: e.event_x,
                            y: e.event_y,
                        };
                        if stroke.tool == Tool::Pen {
                            if stroke.points.last().map(|q| (q.x, q.y)) != Some((p.x, p.y)) {
                                // Draw the new piece at once; the shape
                                // follows with the next redraw.
                                let n = stroke.points.len();
                                let piece = Stroke {
                                    points: vec![stroke.points[n - 1], p],
                                    ..stroke.clone()
                                };
                                s.draw_stroke(&piece, None);
                                s.draw_stroke(&piece, Some(piece.colour));
                                stroke.points.push(p);
                                dirty = true;
                            }
                        } else {
                            stroke.points.truncate(1);
                            stroke.points.push(p);
                            dirty = true;
                            full = true;
                        }
                    }
                }
                Event::ButtonRelease(e) if drawing && e.detail == 1 => {
                    if let Some(stroke) = live.take() {
                        strokes.push(stroke);
                    }
                    dirty = true;
                    full = true;
                }
                Event::KeyPress(e) if drawing => {
                    let sym = keymap.as_ref().map(|k| k.sym(u32::from(e.detail), 0));
                    match sym.unwrap_or(0) {
                        0xff1b => {
                            // Esc: keep the drawing and give the mouse back.
                            live = None;
                            drawing = false;
                            s.ungrab();
                            if strokes.is_empty() {
                                break 'main;
                            }
                            dirty = true;
                        }
                        0x71 => break 'main, // q
                        0x63 => {
                            strokes.clear();
                            dirty = true;
                            full = true;
                        }
                        0x7a => {
                            strokes.pop();
                            dirty = true;
                            full = true;
                        }
                        0x70 => tool = Tool::Pen,
                        0x61 => tool = Tool::Arrow,
                        0x72 => tool = Tool::Rect,
                        0x65 => tool = Tool::Ellipse,
                        0x2b | 0x3d | 0xffab => width = (width + 2).min(40),
                        0x2d | 0xffad => width = width.saturating_sub(2).max(2),
                        d @ 0x31..=0x36 => colour = palette[(d - 0x31) as usize],
                        _ => {}
                    }
                }
                _ => {}
            }
        }
        if dirty && last_draw.elapsed() >= Duration::from_millis(16) {
            dirty = false;
            last_draw = Instant::now();
            if !full && live.as_ref().is_some_and(|l| l.tool == Tool::Pen) {
                // Pieces are drawn already; only the shape is behind.
                let _ =
                    s.c.change_gc(s.mask_gc, &xproto::ChangeGCAux::new().foreground(1));
                s.apply_shape();
                let _ = s.c.flush();
            } else {
                full = false;
                let _ = s.c.clear_area(false, s.win, 0, 0, 0, 0);
                s.redraw(&strokes, live.as_ref());
            }
        }
        std::thread::sleep(Duration::from_millis(8));
    }
    s.ungrab();
    let _ = s.c.destroy_window(s.win);
    let _ = s.c.free_pixmap(s.mask);
    let _ = s.c.flush();
    let _ = std::fs::remove_file(pid_path());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arrow_heads_point_back_along_the_line() {
        let [l, r] = arrow_head((0, 0), (100, 0), 4);
        assert!(l.0 < 100 && r.0 < 100);
        assert_eq!(l.0, r.0);
        assert!(l.1 > 0 && r.1 < 0);
    }

    #[test]
    fn boxes_from_any_corner() {
        let a = Point { x: 50, y: 10 };
        let b = Point { x: 10, y: 40 };
        assert_eq!(box_of(a, b), (10, 10, 40, 30));
    }
}
