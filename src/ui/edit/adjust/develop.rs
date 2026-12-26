//! 調整的計算（port of tools/adjust/develop.py + styles.py), f32 + rayon.
//!
//! Order (like Lightroom):
//!   detail (first, on the source): noise reduction → sharpening
//!   linear light: white balance → exposure → spotlights (local exposure + dim around)
//!   perceptual:   dehaze → photographic style → highlights / shadows / whites / blacks → contrast → clarity / texture → tone curve
//!   colour:       vibrance / saturation → HSL mixer → colour grading
//!   last:         vignette → grain
//! "Nearby" adjustments (local brightness for highlights / shadows, clarity, dehaze) are computed as
//! smooth maps on a copy with long edge MAP_EDGE and sampled bilinearly, so preview and full size match.

use image::RgbaImage;
use rayon::prelude::*;

const MAP_EDGE: u32 = 640;
/// rows per progress report on the full-size render
const STRIP: usize = 256;
const LUMA: [f32; 3] = [0.2126, 0.7152, 0.0722];

/// The eight hues of the colour mixer (degrees).
pub const BANDS: [(&str, f32); 8] =
    [("紅色", 0.0), ("橙色", 30.0), ("黃色", 60.0), ("綠色", 120.0), ("水藍色", 180.0), ("藍色", 240.0), ("紫色", 270.0), ("洋紅色", 300.0)];
const HUE_X: [f32; 9] = [0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 270.0, 300.0, 360.0];

/// 0 ellipse, 1 rounded rect (super-ellipse), 2 beam (infinite band along `angle`)
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Spot {
    pub shape: usize,
    /// centre as a fraction of width / height
    pub cx: f32,
    pub cy: f32,
    /// radii as a fraction of the long edge
    pub rx: f32,
    pub ry: f32,
    pub angle: f32,
    pub ev: f32,
    pub feather: f32,
    pub warmth: f32,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Params {
    pub temp: f32,
    pub tint: f32,
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub texture: f32,
    pub clarity: f32,
    pub dehaze: f32,
    pub vibrance: f32,
    pub saturation: f32,
    /// per band: hue, saturation, luminance (-100..100)
    pub hsl: [[f32; 3]; 8],
    pub sh_hue: f32,
    pub sh_sat: f32,
    pub hi_hue: f32,
    pub hi_sat: f32,
    pub balance: f32,
    pub vignette: f32,
    pub vig_mid: f32,
    pub vig_feather: f32,
    pub grain: f32,
    pub grain_size: f32,
    pub spots: Vec<Spot>,
    /// how much to darken outside the spotlights
    pub spot_dim: f32,
    /// photographic style: index into STYLES, tone / colour pad, palette strength
    pub style: usize,
    pub tone: f32,
    pub color: f32,
    pub palette: f32,
    /// parametric tone curve: shadows, darks, lights, highlights (-100..100)
    pub curve: [f32; 4],
    /// sharpening amount 0..150, radius 0.5..3 px (at PREVIEW size)
    pub sharpen: f32,
    pub sharpen_radius: f32,
    /// noise reduction: luminance, colour (0..100)
    pub noise: f32,
    pub noise_color: f32,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            temp: 0.0,
            tint: 0.0,
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            texture: 0.0,
            clarity: 0.0,
            dehaze: 0.0,
            vibrance: 0.0,
            saturation: 0.0,
            hsl: [[0.0; 3]; 8],
            sh_hue: 220.0,
            sh_sat: 0.0,
            hi_hue: 40.0,
            hi_sat: 0.0,
            balance: 0.0,
            vignette: 0.0,
            vig_mid: 50.0,
            vig_feather: 50.0,
            grain: 0.0,
            grain_size: 25.0,
            spots: Vec::new(),
            spot_dim: 35.0,
            style: 0,
            tone: 0.0,
            color: 0.0,
            palette: 100.0,
            curve: [0.0; 4],
            sharpen: 0.0,
            sharpen_radius: 1.0,
            noise: 0.0,
            noise_color: 0.0,
        }
    }
}

impl Params {
    pub fn is_identity(&self) -> bool {
        let main = [
            self.temp, self.tint, self.exposure, self.contrast, self.highlights, self.shadows, self.whites, self.blacks, self.texture, self.clarity,
            self.dehaze, self.vibrance, self.saturation, self.vignette, self.grain, self.sh_sat, self.hi_sat,
        ];
        main.iter().all(|v| v.abs() < 1e-9)
            && self.spots.is_empty()
            && self.style_identity()
            && self.hsl.iter().flatten().all(|v| v.abs() < 1e-9)
            && self.curve.iter().all(|v| v.abs() < 1e-9)
            && self.detail_identity()
    }

    fn detail_identity(&self) -> bool {
        self.sharpen == 0.0 && self.noise == 0.0 && self.noise_color == 0.0
    }

    fn style_identity(&self) -> bool {
        self.style == 0 && self.tone.abs() < 1e-9 && self.color.abs() < 1e-9
    }
}

// ============================================================ photographic styles (styles.py)

/// cast: colour added to the midtones; sat: saturation factor; fade: lifted blacks; hi: highlight tint
pub struct Look {
    pub name: &'static str,
    cast: [f32; 3],
    sat: f32,
    contrast: f32,
    bright: f32,
    fade: f32,
    hi: [f32; 3],
    bw: bool,
}

const PLAIN: Look = Look { name: "標準", cast: [0.0; 3], sat: 1.0, contrast: 0.0, bright: 0.0, fade: 0.0, hi: [0.0; 3], bw: false };

/// The first UNDERTONES are skin-tone presets, the rest moods.
pub const UNDERTONES: usize = 6;
pub const STYLES: [Look; 15] = [
    PLAIN,
    Look { name: "琥珀色", cast: [0.050, 0.014, -0.050], sat: 1.04, contrast: 0.05, ..PLAIN },
    Look { name: "金色", cast: [0.040, 0.030, -0.070], sat: 1.08, bright: 0.04, hi: [1.0, 0.86, 0.48], ..PLAIN },
    Look { name: "玫瑰金色", cast: [0.052, -0.012, -0.012], hi: [1.0, 0.76, 0.72], ..PLAIN },
    Look { name: "中性", cast: [-0.026, 0.0, 0.024], sat: 0.94, ..PLAIN },
    Look { name: "冷玫瑰色", cast: [0.018, -0.024, 0.042], ..PLAIN },
    Look { name: "鮮明", sat: 1.32, contrast: 0.12, ..PLAIN },
    Look { name: "自然", sat: 1.06, contrast: -0.06, bright: 0.02, ..PLAIN },
    Look { name: "明亮", bright: 0.12, contrast: -0.10, sat: 1.10, fade: 0.015, ..PLAIN },
    Look { name: "戲劇效果", contrast: 0.36, bright: -0.10, sat: 0.88, cast: [-0.010, 0.0, 0.020], ..PLAIN },
    Look { name: "寧靜", contrast: -0.28, fade: 0.07, sat: 0.72, cast: [0.016, 0.008, -0.010], bright: 0.03, ..PLAIN },
    Look { name: "溫馨", cast: [0.056, 0.020, -0.046], bright: -0.07, contrast: 0.10, sat: 1.04, ..PLAIN },
    Look { name: "空靈", bright: 0.10, contrast: -0.30, fade: 0.05, sat: 0.78, cast: [0.020, -0.010, 0.036], hi: [1.0, 0.86, 0.96], ..PLAIN },
    Look { name: "柔和黑白", bw: true, contrast: -0.18, fade: 0.04, ..PLAIN },
    Look { name: "強烈黑白", bw: true, contrast: 0.46, bright: -0.04, ..PLAIN },
];

fn style_apply(g: [f32; 3], s: &Look, pal: f32, tone: f32, col: f32) -> [f32; 3] {
    // 1. light: brightness, contrast (incl. the tone axis), shadows
    let l = luma(g);
    let mut l2 = curve(l * (1.0 + s.bright), s.contrast - 0.32 * tone);
    if tone != 0.0 {
        let sh = (1.0 - l2.clamp(0.0, 1.0)).clamp(0.0, 1.0).powi(3);
        l2 += if tone > 0.0 { 0.09 } else { 0.06 } * tone * sh;
    }
    let k = (l2.max(0.0) + 0.02) / (l.max(0.0) + 0.02);
    let mut g = g.map(|v| s.fade + v * k * (1.0 - s.fade));
    // 2. colour
    let gray = luma(g);
    if s.bw {
        // a lower palette keeps a little of the original colour
        return g.map(|v| gray + (v - gray) * (1.0 - pal) * 0.6);
    }
    let sat = (1.0 + (s.sat - 1.0) * pal) * (1.0 + if col > 0.0 { 0.65 * col } else { 0.85 * col });
    g = g.map(|v| gray + (v - gray) * sat.max(0.0));
    if s.cast != [0.0; 3] {
        let lc = luma(g).clamp(0.0, 1.0);
        let w = (4.0 * lc * (1.0 - lc) * 1.25).clamp(0.0, 1.0); // skin is mostly midtones
        let amt = pal * (1.0 + 0.6 * col);
        g = [0, 1, 2].map(|i| g[i] + s.cast[i] * amt * w);
    }
    if s.hi != [0.0; 3] {
        let lc = luma(g).clamp(0.0, 1.0);
        let whi = ((lc - 0.55) / 0.45).clamp(0.0, 1.0).powi(2);
        let t = luma(s.hi);
        g = [0, 1, 2].map(|i| g[i] + whi * (s.hi[i] - t) * 0.10 * pal);
    }
    g
}

// ============================================================ small helpers

fn luma(c: [f32; 3]) -> f32 {
    c[0] * LUMA[0] + c[1] * LUMA[1] + c[2] * LUMA[2]
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0).max(1e-6)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// S curve around 0.46; c > 0 more contrast, c < 0 softer.
fn curve(l: f32, c: f32) -> f32 {
    if c.abs() < 1e-6 {
        return l;
    }
    let k = (c * 1.1).max(-0.8);
    let piv = 0.46;
    let x = l.clamp(0.0, 1.0);
    let y = if x < piv { piv * (x / piv).powf(1.0 + k) } else { 1.0 - (1.0 - piv) * ((1.0 - x) / (1.0 - piv)).max(0.0).powf(1.0 + k) };
    y + (l - x)
}

/// Above the knee, roll off with tanh so brightened highlights saturate softly.
fn soft_clip(x: f32) -> f32 {
    const KNEE: f32 = 0.88;
    if x > KNEE { KNEE + (1.0 - KNEE) * ((x - KNEE) / (1.0 - KNEE)).tanh() } else { x }
}

/// hue → pure colour (0..1)
fn hue_rgb(deg: f32) -> [f32; 3] {
    let h = deg.rem_euclid(360.0) / 60.0;
    let x = 1.0 - (h % 2.0 - 1.0).abs();
    [[1.0, x, 0.0], [x, 1.0, 0.0], [0.0, 1.0, x], [0.0, x, 1.0], [x, 0.0, 1.0], [1.0, 0.0, x]][h as usize % 6]
}

/// Hue (degrees) as the angle in an opponent space: close to HSV hue, one atan2.
fn hue(g: [f32; 3]) -> f32 {
    let a = g[0] - 0.5 * (g[1] + g[2]);
    let b = 0.866_025_4 * (g[1] - g[2]);
    b.atan2(a).to_degrees().rem_euclid(360.0)
}

/// The eight band values, interpolated linearly at hue `h`.
fn band(h: f32, vals: &[f32; 8]) -> f32 {
    for k in 0..8 {
        if h <= HUE_X[k + 1] {
            let t = (h - HUE_X[k]) / (HUE_X[k + 1] - HUE_X[k]);
            return vals[k] + (vals[(k + 1) % 8] - vals[k]) * t;
        }
    }
    vals[0]
}

/// Rotate the hue around the gray axis (Rodrigues); luminance stays.
fn rotate_hue(g: [f32; 3], l: f32, deg: f32) -> [f32; 3] {
    let (s, c) = deg.to_radians().sin_cos();
    let v = g.map(|x| x - l);
    let k = 0.577_350_27;
    let kxv = [k * (v[2] - v[1]), k * (v[0] - v[2]), k * (v[1] - v[0])];
    let kdv = k * (v[0] + v[1] + v[2]);
    [0, 1, 2].map(|i| v[i] * c + kxv[i] * s + k * kdv * (1.0 - c) + l)
}

fn dehaze(g: [f32; 3], amt: f32, a: [f32; 3], t: f32) -> [f32; 3] {
    if amt > 0.0 {
        let tt = (1.0 - amt * 0.95 * (1.0 - t)).max(0.1);
        [0, 1, 2].map(|i| ((g[i] - a[i]) / tt + a[i]).clamp(0.0, 1.2))
    } else {
        let k = -amt * 0.7 * (0.35 + 0.65 * (1.0 - t));
        [0, 1, 2].map(|i| g[i] + (a[i] - g[i]) * k)
    }
}

/// Bilinear sample of a `w`×`h` map at the pixel (x, y) of a `big_w`×`big_h` image (pixel centres).
fn sample(m: &[f32], w: usize, h: usize, big_w: f32, big_h: f32, x: f32, y: f32) -> f32 {
    let fx = ((x + 0.5) * w as f32 / big_w - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = ((y + 0.5) * h as f32 / big_h - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (fx as usize, fy as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (wx, wy) = (fx - x0 as f32, fy - y0 as f32);
    let top = m[y0 * w + x0] * (1.0 - wx) + m[y0 * w + x1] * wx;
    let bot = m[y1 * w + x0] * (1.0 - wx) + m[y1 * w + x1] * wx;
    top * (1.0 - wy) + bot * wy
}

/// Separable windowed filter with clamped edges: `op` folds the 2r+1 values (mean or min).
fn window(a: &[f32], w: usize, h: usize, r: usize, mean: bool) -> Vec<f32> {
    let n = (2 * r + 1) as f32;
    let fold = |acc: f32, v: f32| if mean { acc + v } else { acc.min(v) };
    let start = if mean { 0.0 } else { f32::INFINITY };
    let mut tmp = vec![0.0f32; w * h];
    tmp.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let src = &a[y * w..(y + 1) * w];
        for (x, o) in row.iter_mut().enumerate() {
            let lo = x as isize - r as isize;
            let v = (lo..=x as isize + r as isize).fold(start, |acc, i| fold(acc, src[i.clamp(0, w as isize - 1) as usize]));
            *o = if mean { v / n } else { v };
        }
    });
    let mut out = vec![start; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        for dy in -(r as isize)..=r as isize {
            let yy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
            for (o, v) in row.iter_mut().zip(&tmp[yy * w..(yy + 1) * w]) {
                *o = fold(*o, *v);
            }
        }
        if mean {
            row.iter_mut().for_each(|o| *o /= n);
        }
    });
    out
}

fn box2(a: &[f32], w: usize, h: usize, r: usize) -> Vec<f32> {
    window(a, w, h, r, true)
}

/// Three box blurs ≈ Gaussian.
fn gauss(a: &[f32], w: usize, h: usize, sigma: f32) -> Vec<f32> {
    let r = ((sigma * 0.94).round() as usize).max(1);
    let b = box2(a, w, h, r);
    let b = box2(&b, w, h, r);
    box2(&b, w, h, r)
}

/// Guided filter: follows the edges of `i`, content from `p`.
fn guided(i: &[f32], p: &[f32], w: usize, h: usize, r: usize, eps: f32) -> Vec<f32> {
    let mul = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| x * y).collect::<Vec<_>>();
    let (mi, mp) = (box2(i, w, h, r), box2(p, w, h, r));
    let (mip, mii) = (box2(&mul(i, p), w, h, r), box2(&mul(i, i), w, h, r));
    let a: Vec<f32> = (0..w * h).map(|k| (mip[k] - mi[k] * mp[k]) / (mii[k] - mi[k] * mi[k] + eps)).collect();
    let b: Vec<f32> = (0..w * h).map(|k| mp[k] - a[k] * mi[k]).collect();
    let (ma, mb) = (box2(&a, w, h, r), box2(&b, w, h, r));
    (0..w * h).map(|k| ma[k] * i[k] + mb[k]).collect()
}

// ============================================================ the pipeline

struct Maps {
    w: usize,
    h: usize,
    /// dehaze: airlight and transmission
    air: [f32; 3],
    t: Option<Vec<f32>>,
    /// local brightness (edge-preserving) for highlights / shadows
    base: Vec<f32>,
    /// band-pass luminance for clarity
    band: Option<Vec<f32>>,
}

/// One spotlight in pixel units of the image being rendered.
struct SpotPx {
    shape: usize,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    ca: f32,
    sa: f32,
    f: f32,
    ev: f32,
    warmth: f32,
}

/// Everything per-pixel work needs, for an image of `w`×`h`.
struct Ctx<'a> {
    p: &'a Params,
    w: f32,
    h: f32,
    lin: [f32; 256],
    wb: [f32; 3],
    gain: f32,
    spots: Vec<SpotPx>,
    look: &'a Look,
    dh: [f32; 8],
    ds: [f32; 8],
    dl: [f32; 8],
}

impl<'a> Ctx<'a> {
    fn new(p: &'a Params, w: u32, h: u32) -> Self {
        let mut lin = [0.0; 256];
        lin.iter_mut().enumerate().for_each(|(i, v)| *v = (i as f32 / 255.0).powf(2.2));
        // white balance keeps luminance, only shifts colour
        let (t, m) = (p.temp / 100.0, p.tint / 100.0);
        let g = [2f32.powf(0.55 * t), 2f32.powf(-0.45 * m), 2f32.powf(-0.55 * t)];
        let norm = luma(g);
        let edge = w.max(h) as f32;
        let spots = p
            .spots
            .iter()
            .map(|s| {
                let (sa, ca) = s.angle.to_radians().sin_cos();
                SpotPx {
                    shape: s.shape,
                    cx: s.cx * w as f32,
                    cy: s.cy * h as f32,
                    rx: (s.rx * edge).max(1.0),
                    ry: (s.ry * edge).max(1.0),
                    ca,
                    sa,
                    f: (s.feather / 100.0).max(0.02),
                    ev: s.ev,
                    warmth: s.warmth,
                }
            })
            .collect();
        let col = |k: usize, scale: f32| -> [f32; 8] { std::array::from_fn(|i| p.hsl[i][k] / 100.0 * scale) };
        Ctx {
            p,
            w: w as f32,
            h: h as f32,
            lin,
            wb: g.map(|v| v / norm),
            gain: 2f32.powf(p.exposure),
            spots,
            look: &STYLES[p.style.min(STYLES.len() - 1)],
            dh: col(0, 30.0),
            ds: col(1, 1.0),
            dl: col(2, 1.0),
        }
    }

    /// sRGB u8 → linear: white balance, exposure, spotlights → back to gamma. (x, y) is the pixel centre.
    fn linear(&self, px: [u8; 3], x: f32, y: f32) -> [f32; 3] {
        let mut c = [0, 1, 2].map(|i| self.lin[px[i] as usize] * self.wb[i] * self.gain);
        if !self.spots.is_empty() {
            let mut union = 0.0f32;
            for s in &self.spots {
                let (dx, dy) = (x - s.cx, y - s.cy);
                let u = (dx * s.ca + dy * s.sa) / s.rx;
                let v = (-dx * s.sa + dy * s.ca) / s.ry;
                let d = match s.shape {
                    2 => v.abs(),
                    1 => (u.abs().powi(6) + v.abs().powi(6)).powf(1.0 / 6.0),
                    _ => (u * u + v * v).sqrt(),
                };
                let m = 1.0 - smoothstep(1.0 - s.f, 1.0 + s.f * 0.25, d);
                if s.ev != 0.0 {
                    let k = 2f32.powf(s.ev * m);
                    c = c.map(|v| v * k);
                }
                if s.warmth != 0.0 {
                    let w = s.warmth / 100.0 * m;
                    c[0] *= 2f32.powf(0.5 * w);
                    c[2] *= 2f32.powf(-0.5 * w);
                }
                union = union.max(m);
            }
            if self.p.spot_dim != 0.0 {
                let k = 2f32.powf(-2.6 * self.p.spot_dim / 100.0 * (1.0 - union));
                c = c.map(|v| v * k);
            }
        }
        c.map(|v| v.max(0.0).powf(1.0 / 2.2))
    }

    fn style(&self, g: [f32; 3]) -> [f32; 3] {
        let p = self.p;
        if p.style_identity() { g } else { style_apply(g, self.look, p.palette / 100.0, p.tone / 100.0, p.color / 100.0) }
    }

    /// Everything before the tone sliders: linear stage, dehaze, style.
    fn front(&self, maps: &Maps, px: [u8; 3], x: f32, y: f32) -> [f32; 3] {
        let mut g = self.linear(px, x + 0.5, y + 0.5);
        if let Some(t) = &maps.t {
            g = dehaze(g, self.p.dehaze / 100.0, maps.air, sample(t, maps.w, maps.h, self.w, self.h, x, y));
        }
        self.style(g)
    }

    fn tone(&self, mut l: f32, base: f32) -> f32 {
        let p = self.p;
        if p.shadows != 0.0 {
            l *= 2f32.powf(p.shadows / 100.0 * 1.25 * (1.0 - smoothstep(0.0, 0.55, base)));
        }
        if p.highlights != 0.0 {
            l *= 2f32.powf(p.highlights / 100.0 * 0.85 * smoothstep(0.4, 1.0, base));
        }
        if p.whites != 0.0 {
            l += p.whites / 100.0 * 0.35 * l.clamp(0.0, 1.2).powi(3);
        }
        if p.blacks != 0.0 {
            l += p.blacks / 100.0 * 0.18 * (1.0 - l).clamp(0.0, 1.0).powi(3);
        }
        curve(l, p.contrast / 100.0)
    }

    fn color(&self, mut g: [f32; 3], l: f32) -> [f32; 3] {
        let p = self.p;
        if p.vibrance != 0.0 || p.saturation != 0.0 {
            let sat = g[0].max(g[1]).max(g[2]) - g[0].min(g[1]).min(g[2]);
            let mut f = 1.0 + p.saturation / 100.0;
            let v = p.vibrance / 100.0;
            f += if v > 0.0 { v * (1.0 - sat.clamp(0.0, 1.0)).powi(2) } else { v };
            g = g.map(|c| l + (c - l) * f.max(0.0));
        }
        let (any_h, any_s, any_l) = (self.dh.iter().any(|v| *v != 0.0), self.ds.iter().any(|v| *v != 0.0), self.dl.iter().any(|v| *v != 0.0));
        if any_h || any_s || any_l {
            let h = hue(g);
            let (mx, mn) = (g[0].max(g[1]).max(g[2]), g[0].min(g[1]).min(g[2]));
            let chroma = ((mx - mn) / mx.max(1e-3)).clamp(0.0, 1.0); // grayer pixels change less
            if any_h {
                g = rotate_hue(g, luma(g), band(h, &self.dh) * chroma);
            }
            if any_s {
                let lg = luma(g);
                let k = (1.0 + band(h, &self.ds)).max(0.0);
                g = g.map(|c| lg + (c - lg) * k);
            }
            if any_l {
                let k = 2f32.powf(band(h, &self.dl) * 1.1 * chroma);
                g = g.map(|c| c * k);
            }
        }
        if p.sh_sat != 0.0 || p.hi_sat != 0.0 {
            let bal = p.balance / 100.0;
            let lc = l.clamp(0.0, 1.0);
            let wsh = 1.0 - smoothstep(0.0, 0.6 + 0.3 * bal, lc);
            let whi = smoothstep(0.35 + 0.3 * bal, 1.0, lc);
            for (w, hue, sat) in [(wsh, p.sh_hue, p.sh_sat), (whi, p.hi_hue, p.hi_sat)] {
                if sat != 0.0 {
                    let t = hue_rgb(hue);
                    let lt = luma(t); // colour only, no brightness
                    g = [0, 1, 2].map(|i| g[i] + w * (t[i] - lt) * (sat / 100.0 * 0.25));
                }
            }
        }
        g
    }
}

/// Smooth maps on a copy with long edge MAP_EDGE.
fn prepare(img: &RgbaImage, cx: &Ctx) -> Maps {
    let p = cx.p;
    let (w0, h0) = img.dimensions();
    let k = (MAP_EDGE as f32 / w0.max(h0) as f32).min(1.0);
    let (mw, mh) = (((w0 as f32 * k).round() as u32).max(8), ((h0 as f32 * k).round() as u32).max(8));
    let small = image::imageops::thumbnail(img, mw, mh);
    let (w, h) = (mw as usize, mh as usize);
    let mut g: Vec<[f32; 3]> = small
        .par_chunks(w * 4)
        .enumerate()
        .flat_map_iter(|(y, row)| {
            row.chunks_exact(4)
                .enumerate()
                .map(move |(x, q)| cx.linear([q[0], q[1], q[2]], (x as f32 + 0.5) * cx.w / mw as f32, (y as f32 + 0.5) * cx.h / mh as f32))
        })
        .collect();
    let edge = w.max(h) as f32;
    let mut maps = Maps { w, h, air: [1.0; 3], t: None, base: Vec::new(), band: None };
    if p.dehaze != 0.0 {
        // dark channel prior (He et al. 2009): the thicker the haze, the brighter the darkest channel
        let r = ((edge / 70.0).round() as usize).max(1);
        let dark = window(&g.iter().map(|c| c[0].min(c[1]).min(c[2])).collect::<Vec<_>>(), w, h, r, false);
        let n = (dark.len() / 1000).max(1);
        let mut idx: Vec<usize> = (0..dark.len()).collect();
        idx.select_nth_unstable_by(n - 1, |a, b| dark[*b].total_cmp(&dark[*a]));
        let mut air = [0.0f32; 3];
        for &i in &idx[..n] {
            (0..3).for_each(|c| air[c] += g[i][c] / n as f32);
        }
        let air = air.map(|v| v.clamp(0.35, 1.0));
        let dn = window(&g.iter().map(|c| (0..3).map(|i| c[i] / air[i]).fold(f32::INFINITY, f32::min)).collect::<Vec<_>>(), w, h, r, false);
        let gray: Vec<f32> = g.iter().map(|c| luma(*c)).collect();
        let inv: Vec<f32> = dn.iter().map(|v| 1.0 - v).collect();
        let t: Vec<f32> = guided(&gray, &inv, w, h, ((edge / 40.0).round() as usize).max(2), 1e-3).into_iter().map(|v| v.clamp(0.05, 1.0)).collect();
        g.iter_mut().zip(&t).for_each(|(c, t)| *c = dehaze(*c, p.dehaze / 100.0, air, *t));
        maps.air = air;
        maps.t = Some(t);
    }
    let l: Vec<f32> = g.par_iter().map(|c| luma(cx.style(*c)).clamp(0.0, 1.0)).collect();
    // highlights / shadows look at "this area": edge-preserving, so no halos at borders
    maps.base = guided(&l, &l, w, h, ((edge / 30.0).round() as usize).max(2), 0.02).into_iter().map(|v| v.clamp(0.0, 1.0)).collect();
    if p.clarity != 0.0 {
        let (a, b) = (gauss(&l, w, h, edge / 400.0), gauss(&l, w, h, edge / 70.0));
        maps.band = Some(a.iter().zip(&b).map(|(a, b)| a - b).collect());
    }
    maps
}

/// Fixed-seed gaussian noise field; its cell size follows the long edge so preview and output look alike.
fn grain_field(p: &Params, w: u32, h: u32) -> (Vec<f32>, usize, usize) {
    let long = w.max(h) as f32;
    let cells = (long / (1.2 + p.grain_size / 100.0 * 4.0)).round().max(64.0);
    let gw = ((cells * w as f32 / long).round() as usize).max(8);
    let gh = ((cells * h as f32 / long).round() as usize).max(8);
    let mut s: u64 = 20240517;
    let mut next = || {
        // splitmix64
        s = s.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = s;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) >> 40) as f32 / (1u64 << 24) as f32
    };
    let field = (0..gw * gh).map(|_| (-2.0 * next().max(1e-7).ln()).sqrt() * (std::f32::consts::TAU * next()).cos()).collect();
    (field, gw, gh)
}

/// Render `img` with `p`. `progress(0..1)` is called between strips of rows.
/// The tone curve's four regions: centre and width on 0..1 luminance.
const CURVE_AT: [(f32, f32); 4] = [(0.1, 0.12), (0.35, 0.15), (0.65, 0.15), (0.9, 0.12)];

/// Parametric tone curve; the ends stay put.
fn tone_curve(l: f32, k: &[f32; 4]) -> f32 {
    let c = l.clamp(0.0, 1.0);
    let off: f32 = k.iter().zip(CURVE_AT).map(|(a, (m, w))| a / 100.0 * 0.18 * (-((c - m) / w).powi(2)).exp()).sum();
    l + off * (std::f32::consts::PI * c).sin().max(0.0).sqrt()
}

/// Noise reduction and sharpening on luminance (and chroma for colour noise), before anything else.
/// Radii are given at preview size and scaled with the picture, so preview and export match.
pub fn detail(img: &RgbaImage, p: &Params) -> RgbaImage {
    let (w, h) = (img.width() as usize, img.height() as usize);
    let k = w.max(h) as f32 / super::super::PREVIEW_EDGE as f32;
    let px: Vec<[f32; 3]> = img.as_raw().par_chunks(4).map(|q| [q[0], q[1], q[2]].map(|v| v as f32 / 255.0)).collect();
    let y: Vec<f32> = px.par_iter().map(|c| c[0] * LUMA[0] + c[1] * LUMA[1] + c[2] * LUMA[2]).collect();
    let mut ny = y.clone();
    if p.noise > 0.0 {
        let n = p.noise / 100.0;
        // edge-aware: flat areas smooth, outlines stay
        let eps = (0.004 + 0.02 * n) * n;
        let smooth = guided(&y, &y, w, h, ((1.0 + 3.0 * n) * k).round().max(1.0) as usize, eps * eps);
        ny = y.par_iter().zip(&smooth).map(|(a, b)| a + (b - a) * n.sqrt()).collect();
    }
    if p.sharpen > 0.0 {
        let blur = gauss(&ny, w, h, (p.sharpen_radius * k).max(0.5));
        let amt = p.sharpen / 100.0 * 1.2;
        ny = ny.par_iter().zip(&blur).map(|(a, b)| a + amt * (a - b)).collect();
    }
    // colour noise: chroma (colour minus luminance) blurred, luminance kept
    let chroma = (p.noise_color > 0.0).then(|| {
        let s = (1.0 + 5.0 * p.noise_color / 100.0) * k;
        [0, 1, 2].map(|c| gauss(&px.par_iter().zip(&y).map(|(q, l)| q[c] - l).collect::<Vec<f32>>(), w, h, s))
    });
    let mut out = img.clone();
    out.par_chunks_mut(4).enumerate().for_each(|(i, o)| {
        for c in 0..3 {
            let base = match &chroma {
                Some(ch) => ch[c][i] + y[i],
                None => px[i][c],
            };
            o[c] = ((base + ny[i] - y[i]) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
        }
    });
    out
}

pub fn render(img: &RgbaImage, p: &Params, progress: &mut dyn FnMut(f32)) -> RgbaImage {
    if p.is_identity() {
        return img.clone();
    }
    let pre;
    let img = if p.detail_identity() {
        img
    } else {
        pre = detail(img, p);
        &pre
    };
    let (w, h) = img.dimensions();
    let cx = Ctx::new(p, w, h);
    let maps = prepare(img, &cx);
    let (wu, hu) = (w as usize, h as usize);
    let src = img.as_raw();
    let grain = (p.grain != 0.0).then(|| grain_field(p, w, h));
    // texture compares each pixel's luminance with a small blur of it: one pass for the luminance first
    let blur = (p.texture != 0.0).then(|| {
        let mut l = vec![0.0f32; wu * hu];
        l.par_chunks_mut(wu).enumerate().for_each(|(y, row)| {
            for (x, o) in row.iter_mut().enumerate() {
                let q = &src[(y * wu + x) * 4..];
                *o = luma(cx.front(&maps, [q[0], q[1], q[2]], x as f32, y as f32));
            }
        });
        gauss(&l, wu, hu, w.max(h) as f32 / 900.0)
    });
    let mut out = img.clone();
    let row_len = wu * 4;
    for (si, strip) in out.chunks_mut(row_len * STRIP).enumerate() {
        strip.par_chunks_mut(row_len).enumerate().for_each(|(ry, row)| {
            let y = si * STRIP + ry;
            let yf = y as f32;
            for x in 0..wu {
                let o = &mut row[x * 4..x * 4 + 3];
                let xf = x as f32;
                let mut g = cx.front(&maps, [o[0], o[1], o[2]], xf, yf);
                let l = luma(g);
                let mut l2 = cx.tone(l, sample(&maps.base, maps.w, maps.h, cx.w, cx.h, xf, yf));
                if let Some(band) = &maps.band {
                    let c = l2.clamp(0.0, 1.0);
                    let mid = (4.0 * c * (1.0 - c)).clamp(0.0, 1.0).powf(0.6);
                    l2 += p.clarity / 100.0 * 1.6 * sample(band, maps.w, maps.h, cx.w, cx.h, xf, yf) * mid;
                }
                if let Some(b) = &blur {
                    l2 += p.texture / 100.0 * 1.4 * (l - b[y * wu + x]);
                }
                if p.curve != [0.0; 4] {
                    l2 = tone_curve(l2, &p.curve);
                }
                let ratio = (l2.max(0.0) + 0.02) / (l.max(0.0) + 0.02);
                g = cx.color(g.map(|c| c * ratio), l2);
                if p.vignette != 0.0 {
                    let xn = ((xf + 0.5) / cx.w - 0.5) * 2.0;
                    let yn = ((yf + 0.5) / cx.h - 0.5) * 2.0;
                    let r = (xn * xn + yn * yn).sqrt() / std::f32::consts::SQRT_2;
                    let mid = 0.15 + 0.7 * p.vig_mid / 100.0;
                    let fe = 0.05 + 0.8 * p.vig_feather / 100.0;
                    let m = smoothstep(mid - fe / 2.0, mid + fe / 2.0, r);
                    let v = p.vignette / 100.0;
                    g = if v < 0.0 { g.map(|c| c * 2f32.powf(1.8 * v * m)) } else { g.map(|c| c + (1.0 - c) * (v * 0.85 * m)) };
                }
                if let Some((field, gw, gh)) = &grain {
                    let n = sample(field, *gw, *gh, cx.w, cx.h, xf, yf);
                    let lc = luma(g).clamp(0.0, 1.0);
                    let amp = p.grain / 100.0 * 0.07 * (0.35 + 0.65 * 4.0 * lc * (1.0 - lc));
                    g = g.map(|c| c + n * amp);
                }
                for i in 0..3 {
                    o[i] = (soft_clip(g[i]) * 255.0 + 0.5).clamp(0.0, 255.0) as u8;
                }
            }
        });
        progress(((si + 1) * STRIP).min(hu) as f32 / hu as f32);
    }
    out
}

/// 自動色調: apply on a small copy, measure, correct. Fills in rather than flattens: midtones move
/// only part of the way to 0.42, the darkest / brightest 0.5 % go near black / white, contrast only goes up.
/// Returns `p` with exposure, contrast, highlights, shadows, whites, blacks, dehaze and vibrance set.
pub fn auto_tone(img: &RgbaImage, p: &Params) -> Params {
    let small = crate::imaging::shrunk(img, 400);
    let mut q = Params { exposure: 0.0, contrast: 0.0, highlights: 0.0, shadows: 0.0, whites: 0.0, blacks: 0.0, dehaze: 0.0, texture: 0.0, clarity: 0.0, vignette: 0.0, grain: 0.0, spots: Vec::new(), ..p.clone() };
    struct M {
        lo: f32,
        p5: f32,
        p10: f32,
        med: f32,
        p95: f32,
        hi: f32,
        clip: f32,
        sat: f32,
    }
    let measure = |q: &Params| {
        let out = render(&small, q, &mut |_| {});
        let px: Vec<[f32; 3]> = out.pixels().map(|c| [0, 1, 2].map(|i| c[i] as f32 / 255.0)).collect();
        let mut l: Vec<f32> = px.iter().map(|c| luma(*c)).collect();
        l.sort_by(f32::total_cmp);
        let pct = |q: f32| l[((q / 100.0 * (l.len() - 1) as f32).round() as usize).min(l.len() - 1)];
        let n = px.len() as f32;
        M {
            lo: pct(0.5),
            p5: pct(5.0),
            p10: pct(10.0),
            med: pct(50.0),
            p95: pct(95.0),
            hi: pct(99.5),
            clip: px.iter().filter(|c| c[0].max(c[1]).max(c[2]) >= 0.995).count() as f32 / n,
            sat: px.iter().map(|c| c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])).sum::<f32>() / n,
        }
    };
    let mut m = measure(&q);
    // 1. exposure: correct part of the gap, bounded
    let ev = 0.6 * 2.2 * (0.42 / m.med.max(0.02)).log2();
    q.exposure = if ev.abs() > 0.12 { ev.clamp(-1.5, 1.5) } else { 0.0 };
    m = measure(&q);
    while q.exposure > 0.0 && m.clip > 0.02 {
        // brightening must not burn the highlights
        q.exposure = (q.exposure - 0.25).max(0.0);
        m = measure(&q);
    }
    // 2. lifted blacks (haze, backlight): dehaze first
    if m.lo > 0.12 {
        q.dehaze = ((m.lo - 0.05) * 220.0).clamp(0.0, 60.0);
        m = measure(&q);
    }
    // 3. pull highlights only when they already clip (at most -35: what is burnt stays white)
    if m.clip > 0.01 {
        q.highlights = -(m.clip * 500.0).clamp(12.0, 35.0);
        m = measure(&q);
    }
    // 4. black and white points, a few rounds
    for _ in 0..3 {
        if m.lo > 0.035 || m.lo < 0.008 {
            q.blacks = (q.blacks + (0.02 - m.lo) / 0.0018 * 0.8).clamp(-70.0, 25.0);
        }
        if m.hi < 0.9 || m.hi > 0.985 {
            q.whites = (q.whites + (0.95 - m.hi) / (0.0035 * m.hi.powi(3)).max(0.001) * 0.8).clamp(-40.0, 45.0);
        }
        m = measure(&q);
    }
    // 5. contrast only up, when the middle 90 % is narrow
    let spread = m.p95 - m.p5;
    if spread < 0.6 {
        q.contrast = ((0.68 - spread) * 90.0).clamp(0.0, 30.0);
        m = measure(&q);
    }
    // 6. lift shadows a little only when the dark part is invisible
    if m.p10 < 0.05 && m.med < 0.38 {
        q.shadows = ((0.05 - m.p10) * 500.0).clamp(0.0, 30.0);
    }
    // 7. pale colours: a little vibrance
    let vib = if m.sat < 0.13 { ((0.13 - m.sat) * 200.0).clamp(0.0, 20.0) } else { 0.0 };
    Params {
        exposure: (q.exposure * 100.0).round() / 100.0,
        contrast: q.contrast.round(),
        highlights: q.highlights.round(),
        shadows: q.shadows.round(),
        whites: q.whites.round(),
        blacks: q.blacks.round(),
        dehaze: q.dehaze.round(),
        vibrance: vib.round(),
        ..p.clone()
    }
}

/// 自動 (everything): white balance, then `auto_tone`, then presence and the colour mixer.
/// Keeps the style, grading, effects and spotlights of `p`.
pub fn auto_all(img: &RgbaImage, p: &Params) -> Params {
    let small = crate::imaging::shrunk(img, 400);
    let lin = |v: u8| (v as f32 / 255.0).powf(2.2);
    // 1. white balance, grey world over the midtones that are not strongly coloured
    let (mut sum, mut n) = ([0f64; 3], 0usize);
    for c in small.pixels() {
        let g = [c[0], c[1], c[2]].map(lin);
        let (hi, lo) = (g[0].max(g[1]).max(g[2]), g[0].min(g[1]).min(g[2]));
        if (0.03..0.85).contains(&hi) && (hi - lo) / hi < 0.6 {
            (0..3).for_each(|i| sum[i] += g[i] as f64);
            n += 1;
        }
    }
    let (mut temp, mut tint) = (0.0, 0.0);
    if n > small.len() / 4 / 20 {
        let [r, g, b] = sum.map(|v| v.max(1e-6) as f32);
        // the gains in Ctx::new: red 2^(0.55t), blue 2^(-0.55t), green 2^(-0.45m); correct 70 %
        temp = (0.7 * 100.0 * (b / r).log2() / 1.1).clamp(-50.0, 50.0);
        tint = (0.7 * 100.0 * -((r * b).sqrt() / g).log2() / 0.45).clamp(-40.0, 40.0);
        // a near-neutral picture stays as shot
        temp = if temp.abs() < 3.0 { 0.0 } else { temp.round() };
        tint = if tint.abs() < 3.0 { 0.0 } else { tint.round() };
    }
    let base = Params { temp, tint, texture: 0.0, clarity: 0.0, saturation: 0.0, hsl: [[0.0; 3]; 8], sh_hue: 0.0, sh_sat: 0.0, hi_hue: 0.0, hi_sat: 0.0, balance: 0.0, ..p.clone() };
    let mut q = auto_tone(img, &base);
    // 2. presence: local contrast at two scales, raised when the picture is soft
    let out = render(&small, &q, &mut |_| {});
    let (w, h) = (out.width() as usize, out.height() as usize);
    let l: Vec<f32> = out.pixels().map(|c| luma([c[0], c[1], c[2]].map(|v| v as f32 / 255.0))).collect();
    let detail = |sigma: f32| {
        let b = gauss(&l, w, h, sigma);
        l.iter().zip(&b).map(|(a, b)| (a - b).abs()).sum::<f32>() / l.len() as f32
    };
    let (fine, mid) = (detail(1.0), detail(w.max(h) as f32 / 40.0));
    q.texture = ((0.018 - fine) * 1500.0).clamp(0.0, 20.0).round();
    q.clarity = ((0.06 - mid) * 400.0).clamp(0.0, 20.0).round();
    // 3. colour mixer: per hue band, liven bands that are present but dull; skin (red, orange) is left alone
    let mut bands = [(0f32, 0f32, 0f32); 8];
    for c in out.pixels() {
        let g = [c[0], c[1], c[2]].map(|v| v as f32 / 255.0);
        let (hi, lo) = (g[0].max(g[1]).max(g[2]), g[0].min(g[1]).min(g[2]));
        if hi - lo < 0.08 {
            continue;
        }
        let i = HUE_X[..8].iter().enumerate().min_by(|a, b| circ(hue(g), *a.1).total_cmp(&circ(hue(g), *b.1))).map_or(0, |(i, _)| i);
        bands[i].0 += 1.0;
        bands[i].1 += hi - lo;
        bands[i].2 += luma(g);
    }
    let total = (w * h) as f32;
    let mean_sat = |b: (f32, f32, f32)| b.1 / b.0.max(1.0);
    for (i, b) in bands.iter().enumerate() {
        if b.0 / total < 0.04 || i < 2 {
            continue;
        }
        q.hsl[i][1] = ((0.32 - mean_sat(*b)) * 60.0).clamp(-10.0, 15.0).round();
        // a large bright blue area is usually sky: a little deeper
        if i == 5 && b.0 / total > 0.1 && b.2 / b.0 > 0.55 {
            q.hsl[i][2] = -8.0;
        }
    }
    // skin (orange) a touch brighter; foliage (green) a touch toward yellow, as it looks to the eye
    if bands[1].0 / total > 0.04 {
        q.hsl[1][2] = 5.0;
    }
    if bands[3].0 / total > 0.08 {
        q.hsl[3][0] = -8.0;
    }
    // 4. colour grading: cool shadows, warm highlights, gentler on an already colourful picture;
    // a near-grey picture keeps its neutrality
    // (a leftover cast after the 70 % white balance is not "colourful": it is one band, weak)
    let colourful = bands.iter().map(|b| b.0).sum::<f32>() / total;
    let mean = bands.iter().map(|b| b.1).sum::<f32>() / bands.iter().map(|b| b.0).sum::<f32>().max(1.0);
    let used = bands.iter().filter(|b| b.0 / total > 0.04).count();
    if colourful > 0.05 && (used >= 2 || mean > 0.2) {
        let amount = ((0.4 - mean) * 30.0).clamp(4.0, 12.0).round();
        (q.sh_hue, q.sh_sat, q.hi_hue, q.hi_sat) = (210.0, amount, 40.0, (amount * 0.8).round());
    }
    // a vivid picture gets no extra saturation on top of the bands
    q.saturation = if q.vibrance > 0.0 { 0.0 } else { (q.saturation).round() };
    q
}

/// Distance between two hues in degrees.
fn circ(a: f32, b: f32) -> f32 {
    let d = (a - b).abs() % 360.0;
    d.min(360.0 - d)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gradient() -> RgbaImage {
        RgbaImage::from_fn(64, 48, |x, y| image::Rgba([(x * 4) as u8, (y * 5) as u8, ((x + y) * 2) as u8, 255]))
    }

    #[test]
    fn identity_keeps_pixels() {
        let img = gradient();
        assert_eq!(render(&img, &Params::default(), &mut |_| {}), img);
        // a no-op style path through the full pipeline (palette changes nothing on 標準): only soft_clip may move highlights
        let p = Params { saturation: 1e-6, ..Params::default() };
        let out = render(&img, &p, &mut |_| {});
        for (a, b) in img.pixels().zip(out.pixels()) {
            for i in 0..3 {
                if a[i] < 200 {
                    assert!((a[i] as i32 - b[i] as i32).abs() <= 1, "{a:?} -> {b:?}");
                }
            }
        }
    }

    #[test]
    fn exposure_brightens() {
        let img = RgbaImage::from_pixel(32, 32, image::Rgba([80, 90, 100, 255]));
        let out = render(&img, &Params { exposure: 1.0, ..Params::default() }, &mut |_| {});
        let px = out.get_pixel(16, 16);
        assert!(px[0] > 100 && px[1] > 110 && px[2] > 120, "{px:?}");
    }

    #[test]
    fn auto_all_corrects_a_colour_cast() {
        // a blue-cast grey ramp: auto must warm it
        let img = RgbaImage::from_fn(64, 64, |x, _| {
            let v = 40 + x as u8 * 2;
            image::Rgba([v, v, (v as f32 * 1.35).min(255.0) as u8, 255])
        });
        let q = auto_all(&img, &Params::default());
        assert!(q.temp < -3.0 || q.temp > 3.0, "temp {}", q.temp);
        assert!(q.temp > 0.0, "a blue cast needs warming, got {}", q.temp);
        // a grey ramp gets no colour grading
        assert_eq!(q.sh_sat, 0.0);
        // a colourful picture does
        let q = auto_all(&gradient(), &Params::default());
        assert!(q.sh_sat > 0.0 && q.hi_sat > 0.0, "{} {}", q.sh_sat, q.hi_sat);
    }

    #[test]
    fn detail_and_curve() {
        let img = gradient();
        let sharp = render(&img, &Params { sharpen: 100.0, ..Params::default() }, &mut |_| {});
        assert_eq!(sharp.dimensions(), img.dimensions());
        let p = Params { noise: 60.0, noise_color: 50.0, ..Params::default() };
        assert!(!p.is_identity());
        let _ = render(&img, &p, &mut |_| {});
        // lifting the shadows region brightens a dark value, leaves black and white alone
        let k = [80.0, 0.0, 0.0, 0.0];
        assert!(tone_curve(0.1, &k) > 0.12);
        assert!(tone_curve(0.0, &k).abs() < 1e-6 && (tone_curve(1.0, &k) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn every_path_runs() {
        let img = gradient();
        let mut p = Params {
            temp: 30.0, tint: -20.0, contrast: 40.0, highlights: -50.0, shadows: 50.0, whites: 20.0, blacks: -20.0, texture: 50.0, clarity: 40.0,
            dehaze: 40.0, vibrance: 30.0, sh_sat: 40.0, hi_sat: 30.0, vignette: -40.0, grain: 50.0, style: 12, tone: 30.0, color: -20.0,
            ..Params::default()
        };
        p.hsl[3] = [20.0, -30.0, 10.0];
        p.spots.push(Spot { shape: 1, cx: 0.5, cy: 0.5, rx: 0.2, ry: 0.2, angle: 20.0, ev: 0.8, feather: 60.0, warmth: 30.0 });
        let out = render(&img, &p, &mut |_| {});
        assert_eq!(out.dimensions(), img.dimensions());
        let a = auto_tone(&img, &Params::default());
        assert!(a.exposure.is_finite() && a.whites.is_finite());
    }
}
