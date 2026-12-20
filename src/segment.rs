//! Who is in front of the camera: a person mask for background blur.
//!
//! A small, local model: MediaPipe's selfie segmentation (landscape,
//! 256x144 input, about 250 KB, Apache License 2.0), built into the
//! program. This file is a minimal TensorFlow Lite interpreter for exactly
//! the operations that model uses (convolutions, depthwise convolutions,
//! squeeze-and-excite blocks, bilinear resizing and MediaPipe's transposed
//! convolution with bias), in plain Rust on the CPU: no runtime, no
//! download, nothing leaves the computer. One mask takes a few
//! milliseconds; masks are made at a reduced rate and smoothed over time.
use std::collections::HashMap;

/// The model, in the program.
pub const MODEL: &[u8] = include_bytes!("../assets/models/selfie_segmentation_landscape.tflite");
pub const IN_W: usize = 256;
pub const IN_H: usize = 144;

// ---------------------------------------------------------------------------
// FlatBuffers reading (just enough of the format for a .tflite file)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Table<'a> {
    buf: &'a [u8],
    pos: usize,
}

fn u16_at(b: &[u8], p: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(p..p + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], p: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?))
}
fn i32_at(b: &[u8], p: usize) -> Option<i32> {
    Some(i32::from_le_bytes(b.get(p..p + 4)?.try_into().ok()?))
}

impl<'a> Table<'a> {
    fn root(buf: &'a [u8]) -> Option<Self> {
        let pos = u32_at(buf, 0)? as usize;
        Some(Self { buf, pos })
    }

    fn field(&self, slot: usize) -> Option<usize> {
        let vt = (self.pos as i64 - i64::from(i32_at(self.buf, self.pos)?)) as usize;
        let vlen = usize::from(u16_at(self.buf, vt)?);
        let at = 4 + 2 * slot;
        if at + 2 > vlen {
            return None;
        }
        let off = usize::from(u16_at(self.buf, vt + at)?);
        (off != 0).then_some(self.pos + off)
    }

    fn u8(&self, slot: usize, default: u8) -> u8 {
        self.field(slot)
            .and_then(|p| self.buf.get(p).copied())
            .unwrap_or(default)
    }

    fn i32(&self, slot: usize, default: i32) -> i32 {
        self.field(slot)
            .and_then(|p| i32_at(self.buf, p))
            .unwrap_or(default)
    }

    fn u32(&self, slot: usize, default: u32) -> u32 {
        self.field(slot)
            .and_then(|p| u32_at(self.buf, p))
            .unwrap_or(default)
    }

    fn indirect(&self, slot: usize) -> Option<usize> {
        let p = self.field(slot)?;
        Some(p + u32_at(self.buf, p)? as usize)
    }

    fn table(&self, slot: usize) -> Option<Table<'a>> {
        Some(Table {
            buf: self.buf,
            pos: self.indirect(slot)?,
        })
    }

    /// A vector's element start and length.
    fn vector(&self, slot: usize) -> Option<(usize, usize)> {
        let p = self.indirect(slot)?;
        Some((p + 4, u32_at(self.buf, p)? as usize))
    }

    fn tables(&self, slot: usize) -> Vec<Table<'a>> {
        let Some((start, n)) = self.vector(slot) else {
            return Vec::new();
        };
        (0..n)
            .filter_map(|i| {
                let p = start + 4 * i;
                Some(Table {
                    buf: self.buf,
                    pos: p + u32_at(self.buf, p)? as usize,
                })
            })
            .collect()
    }

    fn i32s(&self, slot: usize) -> Vec<i32> {
        let Some((start, n)) = self.vector(slot) else {
            return Vec::new();
        };
        (0..n)
            .filter_map(|i| i32_at(self.buf, start + 4 * i))
            .collect()
    }

    fn bytes(&self, slot: usize) -> &'a [u8] {
        match self.vector(slot) {
            Some((start, n)) => self.buf.get(start..start + n).unwrap_or(&[]),
            None => &[],
        }
    }

    fn string(&self, slot: usize) -> String {
        String::from_utf8_lossy(self.bytes(slot)).into_owned()
    }
}

fn f16_to_f32(h: u16) -> f32 {
    let sign = u32::from(h >> 15) << 31;
    let exp = u32::from((h >> 10) & 0x1f);
    let frac = u32::from(h & 0x3ff);
    let bits = if exp == 0 {
        if frac == 0 {
            sign
        } else {
            // Subnormal: normalise.
            let mut e = 127 - 15 + 1;
            let mut f = frac;
            while f & 0x400 == 0 {
                f <<= 1;
                e -= 1;
            }
            sign | (e << 23) | ((f & 0x3ff) << 13)
        }
    } else if exp == 31 {
        sign | 0x7f80_0000 | (frac << 13)
    } else {
        sign | ((exp + 127 - 15) << 23) | (frac << 13)
    };
    f32::from_bits(bits)
}

// ---------------------------------------------------------------------------
// The graph
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq)]
enum Act {
    None,
    Relu,
    Relu6,
}

fn act(code: u8) -> Act {
    match code {
        1 => Act::Relu,
        3 => Act::Relu6,
        _ => Act::None,
    }
}

fn apply(a: Act, v: f32) -> f32 {
    match a {
        Act::None => v,
        Act::Relu => v.max(0.0),
        Act::Relu6 => v.clamp(0.0, 6.0),
    }
}

#[derive(Clone, Debug)]
enum Kind {
    Conv {
        stride: (usize, usize),
        same: bool,
        act: Act,
    },
    Depthwise {
        stride: (usize, usize),
        same: bool,
        act: Act,
    },
    Add(Act),
    Mul(Act),
    Relu,
    HardSwish,
    Logistic,
    Mean,
    Resize {
        align: bool,
        half: bool,
    },
    TransposeConvBias {
        stride: (usize, usize),
    },
    Dequantize,
}

#[derive(Clone, Debug)]
struct Op {
    kind: Kind,
    inputs: Vec<i32>,
    outputs: Vec<i32>,
}

pub struct Model {
    shapes: Vec<Vec<usize>>,
    consts: HashMap<usize, Vec<f32>>,
    ops: Vec<Op>,
    input: usize,
    output: usize,
}

impl Model {
    pub fn load(bytes: &[u8]) -> Result<Self, String> {
        let bad = || "not a model this program can read".to_string();
        let model = Table::root(bytes).ok_or_else(bad)?;
        let codes: Vec<(i32, String)> = model
            .tables(1)
            .iter()
            .map(|c| {
                let deprecated = i32::from(c.u8(0, 0) as i8);
                (deprecated.max(c.i32(3, 0)), c.string(1))
            })
            .collect();
        let graph = model.tables(2).into_iter().next().ok_or_else(bad)?;
        let buffers = model.tables(4);
        let tensors = graph.tables(0);
        let mut shapes = Vec::new();
        let mut consts = HashMap::new();
        for (i, t) in tensors.iter().enumerate() {
            shapes.push(t.i32s(0).iter().map(|&d| d.max(1) as usize).collect());
            let kind = t.u8(1, 0);
            let data = buffers
                .get(t.u32(2, 0) as usize)
                .map(|b| b.bytes(0))
                .unwrap_or(&[]);
            if data.is_empty() {
                continue;
            }
            let values: Vec<f32> = match kind {
                0 => data
                    .chunks_exact(4)
                    .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                    .collect(),
                1 => data
                    .chunks_exact(2)
                    .map(|c| f16_to_f32(u16::from_le_bytes([c[0], c[1]])))
                    .collect(),
                2 => data
                    .chunks_exact(4)
                    .map(|c| i32::from_le_bytes([c[0], c[1], c[2], c[3]]) as f32)
                    .collect(),
                _ => continue,
            };
            consts.insert(i, values);
        }
        let mut ops = Vec::new();
        for o in graph.tables(3) {
            let (code, custom) = codes.get(o.u32(0, 0) as usize).cloned().ok_or_else(bad)?;
            let opts = o.table(4);
            let o_u8 = |slot: usize, d: u8| opts.map(|t| t.u8(slot, d)).unwrap_or(d);
            let o_i32 = |slot: usize, d: i32| opts.map(|t| t.i32(slot, d)).unwrap_or(d);
            let kind = match code {
                0 => Kind::Add(act(o_u8(0, 0))),
                3 => Kind::Conv {
                    same: o_u8(0, 0) == 0,
                    stride: (o_i32(2, 1) as usize, o_i32(1, 1) as usize),
                    act: act(o_u8(3, 0)),
                },
                4 => Kind::Depthwise {
                    same: o_u8(0, 0) == 0,
                    stride: (o_i32(2, 1) as usize, o_i32(1, 1) as usize),
                    act: act(o_u8(4, 0)),
                },
                6 => Kind::Dequantize,
                14 => Kind::Logistic,
                18 => Kind::Mul(act(o_u8(0, 0))),
                19 => Kind::Relu,
                23 => Kind::Resize {
                    align: o_u8(2, 0) != 0,
                    half: o_u8(3, 0) != 0,
                },
                40 => Kind::Mean,
                117 => Kind::HardSwish,
                32 if custom == "Convolution2DTransposeBias" => {
                    let raw = o.bytes(5);
                    let sw = raw.get(4..8).and_then(|b| i32_at(b, 0)).unwrap_or(2);
                    let sh = raw.get(8..12).and_then(|b| i32_at(b, 0)).unwrap_or(2);
                    Kind::TransposeConvBias {
                        stride: (sh.max(1) as usize, sw.max(1) as usize),
                    }
                }
                other => {
                    return Err(format!(
                        "the model uses an unknown operation {other} {custom}"
                    ))
                }
            };
            ops.push(Op {
                kind,
                inputs: o.i32s(1),
                outputs: o.i32s(2),
            });
        }
        let input = *graph.i32s(1).first().ok_or_else(bad)? as usize;
        let output = *graph.i32s(2).first().ok_or_else(bad)? as usize;
        Ok(Self {
            shapes,
            consts,
            ops,
            input,
            output,
        })
    }

    /// The person mask (0..1, IN_W x IN_H) for an RGB picture of that size
    /// with values 0..1 (row by row, three values per pixel).
    pub fn run(&self, rgb: &[f32]) -> Vec<f32> {
        let mut t: Vec<Option<Vec<f32>>> = vec![None; self.shapes.len()];
        t[self.input] = Some(rgb.to_vec());
        for op in &self.ops {
            let get = |i: i32| -> &[f32] {
                let i = i as usize;
                t.get(i)
                    .and_then(|v| v.as_deref())
                    .or_else(|| self.consts.get(&i).map(|v| v.as_slice()))
                    .unwrap_or(&[])
            };
            let shape = |i: i32| -> &[usize] { &self.shapes[i as usize] };
            let out_i = op.outputs[0];
            let out_shape = shape(out_i).to_vec();
            let result = match &op.kind {
                Kind::Dequantize => get(op.inputs[0]).to_vec(),
                Kind::Conv { stride, same, act } => conv(
                    get(op.inputs[0]),
                    shape(op.inputs[0]),
                    get(op.inputs[1]),
                    shape(op.inputs[1]),
                    op.inputs.get(2).filter(|&&b| b >= 0).map(|&b| get(b)),
                    &out_shape,
                    *stride,
                    *same,
                    *act,
                ),
                Kind::Depthwise { stride, same, act } => depthwise(
                    get(op.inputs[0]),
                    shape(op.inputs[0]),
                    get(op.inputs[1]),
                    shape(op.inputs[1]),
                    op.inputs.get(2).filter(|&&b| b >= 0).map(|&b| get(b)),
                    &out_shape,
                    *stride,
                    *same,
                    *act,
                ),
                Kind::Add(a) => broadcast(
                    get(op.inputs[0]),
                    shape(op.inputs[0]),
                    get(op.inputs[1]),
                    shape(op.inputs[1]),
                    &out_shape,
                    |x, y| x + y,
                    *a,
                ),
                Kind::Mul(a) => broadcast(
                    get(op.inputs[0]),
                    shape(op.inputs[0]),
                    get(op.inputs[1]),
                    shape(op.inputs[1]),
                    &out_shape,
                    |x, y| x * y,
                    *a,
                ),
                Kind::Relu => get(op.inputs[0]).iter().map(|v| v.max(0.0)).collect(),
                Kind::HardSwish => get(op.inputs[0])
                    .iter()
                    .map(|&v| v * (v + 3.0).clamp(0.0, 6.0) / 6.0)
                    .collect(),
                Kind::Logistic => get(op.inputs[0])
                    .iter()
                    .map(|&v| 1.0 / (1.0 + (-v).exp()))
                    .collect(),
                Kind::Mean => mean_hw(get(op.inputs[0]), shape(op.inputs[0])),
                Kind::Resize { align, half } => resize(
                    get(op.inputs[0]),
                    shape(op.inputs[0]),
                    &out_shape,
                    *align,
                    *half,
                ),
                Kind::TransposeConvBias { stride } => transpose_conv(
                    get(op.inputs[0]),
                    shape(op.inputs[0]),
                    get(op.inputs[1]),
                    shape(op.inputs[1]),
                    get(op.inputs[2]),
                    &out_shape,
                    *stride,
                ),
            };
            t[out_i as usize] = Some(result);
            // Free what is not needed any more: the decoder keeps a few.
        }
        t[self.output].take().unwrap_or_default()
    }
}

/// NHWC dims of a 4-D shape (batch 1).
fn hwc(s: &[usize]) -> (usize, usize, usize) {
    match s.len() {
        4 => (s[1], s[2], s[3]),
        3 => (s[0], s[1], s[2]),
        2 => (1, s[0], s[1]),
        1 => (1, 1, s[0]),
        _ => (1, 1, 1),
    }
}

fn pad_before(input: usize, out: usize, stride: usize, k: usize, same: bool) -> usize {
    if !same {
        return 0;
    }
    let needed = ((out.max(1) - 1) * stride + k) as i64 - input as i64;
    (needed.max(0) / 2) as usize
}

#[allow(clippy::too_many_arguments)]
fn conv(
    x: &[f32],
    xs: &[usize],
    w: &[f32],
    ws: &[usize],
    bias: Option<&[f32]>,
    os: &[usize],
    stride: (usize, usize),
    same: bool,
    a: Act,
) -> Vec<f32> {
    let (ih, iw, ic) = hwc(xs);
    let (oh, ow, oc) = hwc(os);
    let (kh, kw) = (ws[1], ws[2]);
    let ph = pad_before(ih, oh, stride.0, kh, same);
    let pw = pad_before(iw, ow, stride.1, kw, same);
    let mut out = vec![0.0f32; oh * ow * oc];
    let mut acc = vec![0.0f32; oc];
    for oy in 0..oh {
        for ox in 0..ow {
            match bias {
                Some(b) => acc.copy_from_slice(&b[..oc]),
                None => acc.iter_mut().for_each(|v| *v = 0.0),
            }
            for ky in 0..kh {
                let iy = (oy * stride.0 + ky) as i64 - ph as i64;
                if iy < 0 || iy >= ih as i64 {
                    continue;
                }
                for kx in 0..kw {
                    let ix = (ox * stride.1 + kx) as i64 - pw as i64;
                    if ix < 0 || ix >= iw as i64 {
                        continue;
                    }
                    let px = &x[(iy as usize * iw + ix as usize) * ic..][..ic];
                    for (o, a) in acc.iter_mut().enumerate() {
                        let wk = &w[((o * kh + ky) * kw + kx) * ic..][..ic];
                        let mut s = 0.0f32;
                        for (p, q) in px.iter().zip(wk) {
                            s += p * q;
                        }
                        *a += s;
                    }
                }
            }
            let dst = &mut out[(oy * ow + ox) * oc..][..oc];
            for (d, v) in dst.iter_mut().zip(&acc) {
                *d = apply(a, *v);
            }
        }
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn depthwise(
    x: &[f32],
    xs: &[usize],
    w: &[f32],
    ws: &[usize],
    bias: Option<&[f32]>,
    os: &[usize],
    stride: (usize, usize),
    same: bool,
    a: Act,
) -> Vec<f32> {
    let (ih, iw, ic) = hwc(xs);
    let (oh, ow, oc) = hwc(os);
    let (kh, kw) = (ws[1], ws[2]);
    let mult = (oc / ic.max(1)).max(1);
    let ph = pad_before(ih, oh, stride.0, kh, same);
    let pw = pad_before(iw, ow, stride.1, kw, same);
    let mut out = vec![0.0f32; oh * ow * oc];
    for oy in 0..oh {
        for ox in 0..ow {
            let dst = &mut out[(oy * ow + ox) * oc..][..oc];
            match bias {
                Some(b) => dst.copy_from_slice(&b[..oc]),
                None => dst.iter_mut().for_each(|v| *v = 0.0),
            }
            for ky in 0..kh {
                let iy = (oy * stride.0 + ky) as i64 - ph as i64;
                if iy < 0 || iy >= ih as i64 {
                    continue;
                }
                for kx in 0..kw {
                    let ix = (ox * stride.1 + kx) as i64 - pw as i64;
                    if ix < 0 || ix >= iw as i64 {
                        continue;
                    }
                    let px = &x[(iy as usize * iw + ix as usize) * ic..][..ic];
                    let wk = &w[(ky * kw + kx) * oc..][..oc];
                    for (o, d) in dst.iter_mut().enumerate() {
                        *d += px[o / mult] * wk[o];
                    }
                }
            }
            for d in dst.iter_mut() {
                *d = apply(a, *d);
            }
        }
    }
    out
}

fn broadcast(
    x: &[f32],
    xs: &[usize],
    y: &[f32],
    ys: &[usize],
    os: &[usize],
    f: impl Fn(f32, f32) -> f32,
    a: Act,
) -> Vec<f32> {
    let (oh, ow, oc) = hwc(os);
    let (xh, xw, xc) = hwc(xs);
    let (yh, yw, yc) = hwc(ys);
    let at = |v: &[f32], h: usize, w: usize, c: usize, oy: usize, ox: usize, o: usize| {
        let (yy, xx, cc) = (
            if h == 1 { 0 } else { oy },
            if w == 1 { 0 } else { ox },
            if c == 1 { 0 } else { o },
        );
        v.get((yy * w + xx) * c + cc).copied().unwrap_or(0.0)
    };
    let mut out = Vec::with_capacity(oh * ow * oc);
    for oy in 0..oh {
        for ox in 0..ow {
            for o in 0..oc {
                out.push(apply(
                    a,
                    f(at(x, xh, xw, xc, oy, ox, o), at(y, yh, yw, yc, oy, ox, o)),
                ));
            }
        }
    }
    out
}

fn mean_hw(x: &[f32], xs: &[usize]) -> Vec<f32> {
    let (h, w, c) = hwc(xs);
    let mut out = vec![0.0f32; c];
    for p in 0..h * w {
        for (o, v) in out.iter_mut().zip(&x[p * c..(p + 1) * c]) {
            *o += v;
        }
    }
    let n = (h * w).max(1) as f32;
    out.iter_mut().for_each(|v| *v /= n);
    out
}

fn resize(x: &[f32], xs: &[usize], os: &[usize], align: bool, half: bool) -> Vec<f32> {
    let (ih, iw, c) = hwc(xs);
    let (oh, ow, _) = hwc(os);
    let scale = |i: usize, o: usize| {
        if align && o > 1 {
            (i as f32 - 1.0) / (o as f32 - 1.0)
        } else {
            i as f32 / o as f32
        }
    };
    let (sy, sx) = (scale(ih, oh), scale(iw, ow));
    let src = |o: usize, s: f32| {
        if half {
            ((o as f32 + 0.5) * s - 0.5).max(0.0)
        } else {
            o as f32 * s
        }
    };
    let mut out = Vec::with_capacity(oh * ow * c);
    for oy in 0..oh {
        let fy = src(oy, sy);
        let y0 = (fy.floor() as usize).min(ih - 1);
        let y1 = (y0 + 1).min(ih - 1);
        let dy = fy - y0 as f32;
        for ox in 0..ow {
            let fx = src(ox, sx);
            let x0 = (fx.floor() as usize).min(iw - 1);
            let x1 = (x0 + 1).min(iw - 1);
            let dx = fx - x0 as f32;
            for k in 0..c {
                let v = |yy: usize, xx: usize| x[(yy * iw + xx) * c + k];
                let top = v(y0, x0) + (v(y0, x1) - v(y0, x0)) * dx;
                let bottom = v(y1, x0) + (v(y1, x1) - v(y1, x0)) * dx;
                out.push(top + (bottom - top) * dy);
            }
        }
    }
    out
}

fn transpose_conv(
    x: &[f32],
    xs: &[usize],
    w: &[f32],
    ws: &[usize],
    bias: &[f32],
    os: &[usize],
    stride: (usize, usize),
) -> Vec<f32> {
    let (ih, iw, ic) = hwc(xs);
    let (oh, ow, oc) = hwc(os);
    let (kh, kw) = (ws[1], ws[2]);
    let ph = (((ih.max(1) - 1) * stride.0 + kh) as i64 - oh as i64).max(0) / 2;
    let pw = (((iw.max(1) - 1) * stride.1 + kw) as i64 - ow as i64).max(0) / 2;
    let mut out = vec![0.0f32; oh * ow * oc];
    for (i, v) in out.iter_mut().enumerate() {
        *v = bias.get(i % oc).copied().unwrap_or(0.0);
    }
    for iy in 0..ih {
        for ix in 0..iw {
            let px = &x[(iy * iw + ix) * ic..][..ic];
            for ky in 0..kh {
                let oy = (iy * stride.0 + ky) as i64 - ph;
                if oy < 0 || oy >= oh as i64 {
                    continue;
                }
                for kx in 0..kw {
                    let ox = (ix * stride.1 + kx) as i64 - pw;
                    if ox < 0 || ox >= ow as i64 {
                        continue;
                    }
                    for o in 0..oc {
                        let wk = &w[((o * kh + ky) * kw + kx) * ic..][..ic];
                        let s: f32 = px.iter().zip(wk).map(|(p, q)| p * q).sum();
                        out[(oy as usize * ow + ox as usize) * oc + o] += s;
                    }
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Masks for a video
// ---------------------------------------------------------------------------

/// The person mask of an RGB24 picture of IN_W x IN_H pixels, as 8-bit
/// grey (255 = person).
pub fn mask_of(model: &Model, rgb24: &[u8]) -> Vec<u8> {
    let input: Vec<f32> = rgb24.iter().map(|&b| f32::from(b) / 255.0).collect();
    model
        .run(&input)
        .iter()
        .map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
        .collect()
}

/// Smooth a mask over time so the edge does not flicker: an exponential
/// average with the previous mask, quicker where the picture changes a lot.
pub fn smooth(previous: Option<&[u8]>, mask: &mut [u8]) {
    let Some(prev) = previous else {
        return;
    };
    for (m, p) in mask.iter_mut().zip(prev) {
        let (a, b) = (i32::from(*m), i32::from(*p));
        let weight = if (a - b).abs() > 96 { 3 } else { 1 };
        *m = ((a * weight + b * (4 - weight)) / 4) as u8;
    }
}

/// Make a mask video for `input` (the first video stream, or `stream`): one
/// grey 256x144 picture per frame, lossless (FFV1 in Matroska), at the
/// source's rate. Used by the background blur: the export scales it up,
/// softens its edge and blends a blurred copy of the picture behind the
/// person.
pub fn mask_video(
    input: &std::path::Path,
    stream: usize,
    start: f64,
    length: f64,
    output: &std::path::Path,
    progress: &dyn Fn(f64),
) -> Result<(), String> {
    use std::io::{Read, Write};
    use std::process::{Command, Stdio};
    let model = Model::load(MODEL)?;
    let mut reader = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
        .args(["-ss", &format!("{start:.3}"), "-t", &format!("{length:.3}")])
        .arg("-i")
        .arg(input)
        .args(["-map", &format!("0:v:{stream}")])
        .args([
            "-vf",
            &format!("scale={IN_W}:{IN_H}:flags=area,format=rgb24"),
            "-f",
            "rawvideo",
            "-",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start ffmpeg: {e}"))?;
    let rate = crate::edit::probe::probe(input)
        .ok()
        .map(|m| m.fps)
        .filter(|f| *f > 1.0)
        .unwrap_or(30.0);
    let tmp = output.with_extension("part.mkv");
    let mut writer = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"])
        .args(["-f", "rawvideo", "-pix_fmt", "gray"])
        .args(["-s", &format!("{IN_W}x{IN_H}"), "-r", &format!("{rate:.3}")])
        .args(["-i", "-", "-c:v", "ffv1", "-f", "matroska"])
        .arg(&tmp)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("could not start ffmpeg: {e}"))?;
    let mut src = reader.stdout.take().ok_or("no picture")?;
    let mut dst = writer.stdin.take().ok_or("no output")?;
    let frame_len = IN_W * IN_H * 3;
    let mut frame = vec![0u8; frame_len];
    let mut previous: Option<Vec<u8>> = None;
    let total = (length * rate).max(1.0);
    let mut n = 0usize;
    // A new mask every other frame is plenty for a person at a desk; the
    // frame between reuses it, smoothed.
    let result = loop {
        if src.read_exact(&mut frame).is_err() {
            break Ok(());
        }
        let mask = if n % 2 == 0 || previous.is_none() {
            let mut m = mask_of(&model, &frame);
            smooth(previous.as_deref(), &mut m);
            m
        } else {
            previous.clone().unwrap_or_default()
        };
        if dst.write_all(&mask).is_err() {
            break Err("could not write the mask".to_string());
        }
        previous = Some(mask);
        n += 1;
        if n % 15 == 0 {
            progress((n as f64 / total).min(1.0));
        }
    };
    drop(dst);
    let _ = reader.kill();
    let _ = reader.wait();
    let ok = writer.wait().map(|s| s.success()).unwrap_or(false);
    result?;
    if !ok || n == 0 {
        let _ = std::fs::remove_file(&tmp);
        return Err("no mask was made".into());
    }
    std::fs::rename(&tmp, output).map_err(|e| e.to_string())
}

/// The filter graph that blurs the background of `[src]` with the mask
/// video `[mask]`, giving `[out]`. `strength` 1..3.
pub fn blur_graph(src: &str, mask: &str, out: &str, w: u32, h: u32, strength: u8) -> String {
    let sigma = match strength {
        1 => 8.0,
        3 => 28.0,
        _ => 16.0,
    } * f64::from(h.max(1))
        / 720.0;
    format!(
        "[{src}]format=yuv420p,split=2[bgs{out}][fgs{out}];\
         [bgs{out}]gblur=sigma={sigma:.1}:steps=2[bgb{out}];\
         [{mask}]scale={w}:{h}:flags=bicubic,gblur=sigma={:.1},format=gray[m{out}];\
         [bgb{out}][fgs{out}][m{out}]maskedmerge[{out}]",
        f64::from(h.max(1)) / 240.0
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats() {
        assert_eq!(f16_to_f32(0x3c00), 1.0);
        assert_eq!(f16_to_f32(0xc000), -2.0);
        assert_eq!(f16_to_f32(0x0000), 0.0);
        assert!((f16_to_f32(0x3555) - 0.333_25).abs() < 1e-4);
        assert!((f16_to_f32(0x0001) - 5.960_464_5e-8).abs() < 1e-12);
    }

    #[test]
    fn the_model_loads_and_runs() {
        let model = Model::load(MODEL).unwrap();
        assert_eq!(model.shapes[model.input], vec![1, IN_H, IN_W, 3]);
        let out = model.run(&vec![0.5; IN_W * IN_H * 3]);
        assert_eq!(out.len(), IN_W * IN_H);
        assert!(out.iter().all(|v| (0.0..=1.0).contains(v)));
    }

    /// Compare with the reference runtime: NIRUCLIP_SEG_REF=dir with in.f32
    /// and out.f32 (raw little-endian floats).
    #[test]
    #[ignore]
    fn the_mask_matches_the_reference() {
        let dir = std::path::PathBuf::from(std::env::var("NIRUCLIP_SEG_REF").unwrap());
        let read = |name: &str| -> Vec<f32> {
            std::fs::read(dir.join(name))
                .unwrap()
                .chunks_exact(4)
                .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect()
        };
        let model = Model::load(MODEL).unwrap();
        let start = std::time::Instant::now();
        let out = model.run(&read("in.f32"));
        eprintln!("one mask: {:?}", start.elapsed());
        let reference = read("out.f32");
        let worst = out
            .iter()
            .zip(&reference)
            .map(|(a, b)| (a - b).abs())
            .fold(0.0f32, f32::max);
        eprintln!("largest difference: {worst}");
        assert!(worst < 1e-3, "{worst}");
    }

    /// A mask video for NIRUCLIP_SEG_VIDEO, written beside it.
    #[test]
    #[ignore]
    fn a_mask_video() {
        let input = std::path::PathBuf::from(std::env::var("NIRUCLIP_SEG_VIDEO").unwrap());
        let out = input.with_extension("mask.mkv");
        let start = std::time::Instant::now();
        mask_video(&input, 0, 0.0, 600.0, &out, &|_| {}).unwrap();
        eprintln!("mask video: {:?}", start.elapsed());
    }

    #[test]
    fn the_blur_graph_blends_with_the_mask() {
        let g = blur_graph("cam", "m", "out", 1280, 720, 2);
        assert!(g.contains("maskedmerge[out]"));
        assert!(g.contains("gblur=sigma=16.0"));
        assert!(g.contains("[m]scale=1280:720"));
    }
}
