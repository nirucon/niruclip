//! Keyframes: values that change over a clip, with easing.
//!
//! A key sits at a source second of the clip's media (like a marker), so it
//! follows every cut, split and move. Between two keys the value glides with
//! the first key's easing. The same curve is evaluated here (for the panel
//! and the placing view) and written as an ffmpeg expression for the export.
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;

/// The easings, by `Key::ease`. 0 is the default.
pub const EASES: [&str; 5] = ["Ease in and out", "Linear", "Ease in", "Ease out", "Hold"];

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Key {
    /// Source seconds of the clip's media.
    pub at: f64,
    pub v: f64,
    /// How the value moves on to the next key (see `EASES`).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub ease: u8,
}

fn is_zero(v: &u8) -> bool {
    *v == 0
}

/// What a key animates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prop {
    Zoom,
    X,
    Y,
    Opacity,
    Volume,
}

impl Prop {
    pub const ALL: [Prop; 5] = [Prop::Zoom, Prop::X, Prop::Y, Prop::Opacity, Prop::Volume];

    pub fn label(self) -> &'static str {
        match self {
            Prop::Zoom => "Zoom",
            Prop::X => "Position X",
            Prop::Y => "Position Y",
            Prop::Opacity => "Opacity",
            Prop::Volume => "Volume",
        }
    }

    /// (min, max)
    pub fn range(self) -> (f64, f64) {
        match self {
            Prop::Zoom => (1.0, 8.0),
            Prop::X | Prop::Y => (0.0, 100.0),
            Prop::Opacity => (0.0, 1.0),
            Prop::Volume => (0.0, 4.0),
        }
    }
}

/// The share 0..1 of the way from one key to the next after easing.
pub fn ease(kind: u8, u: f64) -> f64 {
    let u = u.clamp(0.0, 1.0);
    match kind {
        1 => u,
        2 => u * u,
        3 => u * (2.0 - u),
        4 => 0.0,
        _ => u * u * (3.0 - 2.0 * u),
    }
}

/// The value of a curve at time `t`. `keys` are (time, value, ease),
/// sorted by time; an empty list is `fallback`.
pub fn value(keys: &[(f64, f64, u8)], t: f64, fallback: f64) -> f64 {
    let Some(first) = keys.first() else {
        return fallback;
    };
    if t <= first.0 {
        return first.1;
    }
    for w in keys.windows(2) {
        let (a, b) = (w[0], w[1]);
        if t < b.0 {
            let span = (b.0 - a.0).max(1e-9);
            return a.1 + (b.1 - a.1) * ease(a.2, (t - a.0) / span);
        }
    }
    keys[keys.len() - 1].1
}

fn num(v: f64) -> String {
    let s = format!("{v:.4}");
    let s = s.trim_end_matches('0').trim_end_matches('.');
    if s == "-0" || s.is_empty() {
        "0".into()
    } else {
        s.to_string()
    }
}

/// The ease of `u` (an expression in 0..1) as an ffmpeg expression.
fn ease_expr(kind: u8, u: &str) -> String {
    match kind {
        1 => u.to_string(),
        2 => format!("{u}*{u}"),
        3 => format!("{u}*(2-{u})"),
        4 => "0".into(),
        _ => format!("{u}*{u}*(3-2*{u})"),
    }
}

/// The curve as an ffmpeg expression of the variable `var` (`t`, `it`,
/// `T`): a chain of `if(lt(var,t1),segment,...)`. Constant segments fold.
/// The expression has no commas outside its parentheses' function calls,
/// so it must be quoted in a filter graph.
pub fn expr(keys: &[(f64, f64, u8)], var: &str, fallback: f64) -> String {
    let Some(first) = keys.first() else {
        return num(fallback);
    };
    if keys.iter().all(|k| (k.1 - first.1).abs() < 1e-9) {
        return num(first.1);
    }
    let mut out = String::new();
    let mut close = 0;
    let _ = write!(out, "if(lt({var},{}),{},", num(first.0), num(first.1));
    close += 1;
    for w in keys.windows(2) {
        let (a, b) = (w[0], w[1]);
        let span = (b.0 - a.0).max(1e-6);
        let seg = if (b.1 - a.1).abs() < 1e-9 || a.2 == 4 {
            num(a.1)
        } else {
            let u = format!("(({var}-{})/{})", num(a.0), num(span));
            format!("{}+{}*{}", num(a.1), num(b.1 - a.1), ease_expr(a.2, &u))
        };
        let _ = write!(out, "if(lt({var},{}),{seg},", num(b.0));
        close += 1;
    }
    out.push_str(&num(keys[keys.len() - 1].1));
    for _ in 0..close {
        out.push(')');
    }
    out
}

/// Put a key in a sorted list: a key within `near` seconds is replaced.
pub fn upsert(keys: &mut Vec<Key>, at: f64, v: f64, near: f64) {
    if let Some(k) = keys.iter_mut().find(|k| (k.at - at).abs() < near) {
        k.v = v;
        return;
    }
    let ease = keys
        .iter()
        .rev()
        .find(|k| k.at < at)
        .map(|k| k.ease)
        .unwrap_or(0);
    keys.push(Key { at, v, ease });
    keys.sort_by(|a, b| a.at.total_cmp(&b.at));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn eval(expr: &str, var: &str, t: f64) -> f64 {
        // A tiny evaluator for the expressions `expr` writes: if, lt,
        // + - * / and parentheses.
        struct P<'a> {
            s: &'a [u8],
            i: usize,
            var: &'a str,
            t: f64,
        }
        impl P<'_> {
            fn peek(&self) -> u8 {
                *self.s.get(self.i).unwrap_or(&0)
            }
            fn sum(&mut self) -> f64 {
                let mut v = self.prod();
                loop {
                    match self.peek() {
                        b'+' => {
                            self.i += 1;
                            v += self.prod();
                        }
                        b'-' => {
                            self.i += 1;
                            v -= self.prod();
                        }
                        _ => return v,
                    }
                }
            }
            fn prod(&mut self) -> f64 {
                let mut v = self.atom();
                loop {
                    match self.peek() {
                        b'*' => {
                            self.i += 1;
                            v *= self.atom();
                        }
                        b'/' => {
                            self.i += 1;
                            v /= self.atom();
                        }
                        _ => return v,
                    }
                }
            }
            fn args(&mut self) -> Vec<f64> {
                assert_eq!(self.peek(), b'(');
                self.i += 1;
                let mut out = vec![self.sum()];
                while self.peek() == b',' {
                    self.i += 1;
                    out.push(self.sum());
                }
                assert_eq!(self.peek(), b')');
                self.i += 1;
                out
            }
            fn atom(&mut self) -> f64 {
                let rest = std::str::from_utf8(&self.s[self.i..]).unwrap();
                if rest.starts_with("if(") {
                    self.i += 2;
                    let a = self.args();
                    return if a[0] != 0.0 { a[1] } else { a[2] };
                }
                if rest.starts_with("lt(") {
                    self.i += 2;
                    let a = self.args();
                    return f64::from(u8::from(a[0] < a[1]));
                }
                if rest.starts_with(self.var) {
                    self.i += self.var.len();
                    return self.t;
                }
                if self.peek() == b'(' {
                    self.i += 1;
                    let v = self.sum();
                    self.i += 1;
                    return v;
                }
                if self.peek() == b'-' {
                    self.i += 1;
                    return -self.atom();
                }
                let start = self.i;
                while matches!(self.peek(), b'0'..=b'9' | b'.') {
                    self.i += 1;
                }
                std::str::from_utf8(&self.s[start..self.i])
                    .unwrap()
                    .parse()
                    .unwrap()
            }
        }
        let mut p = P {
            s: expr.as_bytes(),
            i: 0,
            var,
            t,
        };
        p.sum()
    }

    #[test]
    fn eases_start_and_end_where_they_should() {
        for k in 0..4 {
            assert!(ease(k, 0.0).abs() < 1e-9);
            assert!((ease(k, 1.0) - 1.0).abs() < 1e-9);
        }
        assert!((ease(0, 0.5) - 0.5).abs() < 1e-9);
        assert!(ease(2, 0.5) < 0.5 && ease(3, 0.5) > 0.5);
        assert_eq!(ease(4, 0.7), 0.0);
    }

    #[test]
    fn the_expression_matches_the_curve() {
        let keys = [
            (1.0, 1.0, 0),
            (3.0, 2.0, 1),
            (5.0, 1.5, 2),
            (6.0, 4.0, 4),
            (7.0, 1.0, 3),
        ];
        let e = expr(&keys, "it", 1.0);
        for k in 0..90 {
            let t = k as f64 * 0.1;
            let want = value(&keys, t, 1.0);
            let got = eval(&e, "it", t);
            assert!(
                (want - got).abs() < 1e-3,
                "t={t} want {want} got {got} in {e}"
            );
        }
    }

    #[test]
    fn constant_curves_fold() {
        assert_eq!(expr(&[], "t", 1.0), "1");
        assert_eq!(expr(&[(1.0, 0.5, 0), (2.0, 0.5, 1)], "t", 1.0), "0.5");
    }

    #[test]
    fn upsert_replaces_a_near_key_and_keeps_order() {
        let mut k = Vec::new();
        upsert(&mut k, 2.0, 1.0, 0.02);
        upsert(&mut k, 1.0, 3.0, 0.02);
        upsert(&mut k, 2.01, 5.0, 0.02);
        assert_eq!(k.len(), 2);
        assert_eq!(k[0].at, 1.0);
        assert_eq!(k[1].v, 5.0);
    }
}
