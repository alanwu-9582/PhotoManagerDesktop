//! 景深模糊: estimate how far each pixel is (a fast guess from defocus and
//! position, or the optional Depth Anything model), then blur like a lens: in linear light, with an
//! aperture-shaped kernel whose size grows with the distance from the focus
//! range; bright points bloom into bokeh. Preview runs on the 1600 px copy
//! (a 480 px draft while dragging); the job redoes it at full size.

use super::super::theme;
use super::{Job, Latest, Source, Tex, Tool, ai, fit, section, slider};
use crate::models;
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, Ui, pos2, vec2};
use image::{ImageBuffer, Luma, RgbaImage, imageops::FilterType};
use rayon::prelude::*;
use std::sync::Arc;

const DEPTH_EDGE: usize = 512;
const METHODS: [&str; 2] = ["快速估計", "AI 深度（Depth Anything）"];
const DRAFT_EDGE: u32 = 480;
const BINS: usize = 64;
const F_STOPS: [f32; 10] = [1.2, 1.4, 1.8, 2.0, 2.8, 4.0, 5.6, 8.0, 11.0, 16.0];
const BLADES: [(i32, &str); 6] = [(0, "圓形"), (9, "9 葉"), (7, "7 葉"), (6, "6 葉"), (5, "5 葉"), (-1, "圓環")];
/// the front of the focus plane blurs faster than the back (as real lenses do)
const NEAR_GAIN: f32 = 1.3;
const LEVELS: usize = 8;
/// each level is shrunk until the aperture is about this many pixels: drafts and full size get equally crisp bokeh
const LEVEL_KERNEL: f32 = 14.0;
const STOPS: [[f32; 3]; 5] = [[255.0, 224.0, 130.0], [240.0, 120.0, 90.0], [170.0, 60.0, 140.0], [70.0, 40.0, 130.0], [20.0, 20.0, 60.0]];

// ================================================================ float grids

#[derive(Clone)]
pub(super) struct Grid {
    pub w: usize,
    pub h: usize,
    pub d: Vec<f32>,
}

impl Grid {
    pub(super) fn map(&self, f: impl Fn(f32) -> f32 + Sync) -> Grid {
        Grid { w: self.w, h: self.h, d: self.d.par_iter().map(|&v| f(v)).collect() }
    }

    pub(super) fn zip(&self, o: &Grid, f: impl Fn(f32, f32) -> f32 + Sync) -> Grid {
        Grid { w: self.w, h: self.h, d: self.d.par_iter().zip(&o.d).map(|(&a, &b)| f(a, b)).collect() }
    }

    /// Bilinear sample at pixel coordinates (pixel centres on integers), edges clamped.
    pub(super) fn sample(&self, x: f32, y: f32) -> f32 {
        let x = x.clamp(0.0, (self.w - 1) as f32);
        let y = y.clamp(0.0, (self.h - 1) as f32);
        let (x0, y0) = (x as usize, y as usize);
        let (x1, y1) = ((x0 + 1).min(self.w - 1), (y0 + 1).min(self.h - 1));
        let (fx, fy) = (x - x0 as f32, y - y0 as f32);
        let at = |x: usize, y: usize| self.d[y * self.w + x];
        let top = at(x0, y0) + (at(x1, y0) - at(x0, y0)) * fx;
        let bottom = at(x0, y1) + (at(x1, y1) - at(x0, y1)) * fx;
        top + (bottom - top) * fy
    }
}

/// Luma 0..1.
pub(super) fn gray(img: &RgbaImage) -> Grid {
    let d = img.as_raw().par_chunks(4).map(|p| (p[0] as f32 * 0.299 + p[1] as f32 * 0.587 + p[2] as f32 * 0.114) / 255.0).collect();
    Grid { w: img.width() as usize, h: img.height() as usize, d }
}

/// Resize values in 0..1 (the image crate clamps floats to 1).
pub(super) fn resize(g: &Grid, w: usize, h: usize) -> Grid {
    if (g.w, g.h) == (w, h) {
        return g.clone();
    }
    let buf: ImageBuffer<Luma<f32>, Vec<f32>> = ImageBuffer::from_raw(g.w as u32, g.h as u32, g.d.clone()).expect("grid size");
    Grid { w, h, d: image::imageops::resize(&buf, w as u32, h as u32, FilterType::Triangle).into_raw() }
}

/// Mean over a (2r+1) window along rows, edges replicated.
fn box_rows(g: &Grid, r: usize) -> Grid {
    let mut out = vec![0.0; g.d.len()];
    let n = g.w;
    out.par_chunks_mut(n).zip(g.d.par_chunks(n)).for_each(|(o, row)| {
        let at = |i: isize| row[i.clamp(0, n as isize - 1) as usize] as f64;
        let r = r as isize;
        let mut sum: f64 = (-r..=r).map(at).sum();
        for (i, v) in o.iter_mut().enumerate() {
            *v = (sum / (2 * r + 1) as f64) as f32;
            sum += at(i as isize + r + 1) - at(i as isize - r);
        }
    });
    Grid { w: g.w, h: g.h, d: out }
}

/// Mean over a (2r+1) window along columns, edges replicated.
fn box_cols(g: &Grid, r: usize) -> Grid {
    let (w, h) = (g.w, g.h);
    let row = |y: isize| &g.d[y.clamp(0, h as isize - 1) as usize * w..][..w];
    let r = r as isize;
    let mut sum = vec![0.0f64; w];
    for y in -r..=r {
        sum.iter_mut().zip(row(y)).for_each(|(s, &v)| *s += v as f64);
    }
    let mut out = vec![0.0; g.d.len()];
    let k = 1.0 / (2 * r + 1) as f64;
    for (y, o) in out.chunks_mut(w).enumerate() {
        o.iter_mut().zip(&sum).for_each(|(o, s)| *o = (s * k) as f32);
        let (add, sub) = (row(y as isize + r + 1), row(y as isize - r));
        for x in 0..w {
            sum[x] += add[x] as f64 - sub[x] as f64;
        }
    }
    Grid { w, h, d: out }
}

fn box2(g: &Grid, r: usize) -> Grid {
    box_cols(&box_rows(g, r), r)
}

/// Three box passes ≈ gaussian.
pub(super) fn gauss(g: &Grid, sigma: f32) -> Grid {
    let r = ((sigma * 0.94).round() as usize).max(1);
    (0..3).fold(g.clone(), |a, _| box2(&a, r))
}

/// Guided filter: the output follows the edges of `i`, the content of `p`.
pub(super) fn guided(i: &Grid, p: &Grid, r: usize, eps: f32) -> Grid {
    let (mi, mp) = (box2(i, r), box2(p, r));
    let cov = box2(&i.zip(p, |a, b| a * b), r).zip(&mi.zip(&mp, |a, b| a * b), |a, b| a - b);
    let var = box2(&i.map(|a| a * a), r).zip(&mi, |a, m| a - m * m);
    let a = cov.zip(&var, |c, v| c / (v + eps));
    let b = mp.zip(&a.zip(&mi, |a, m| a * m), |p, am| p - am);
    box2(&a, r).zip(i, |a, i| a * i).zip(&box2(&b, r), |ai, b| ai + b)
}

/// numpy-style percentile (linear) of an already sorted slice.
fn pct(sorted: &[f32], p: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let x = p / 100.0 * (sorted.len() - 1) as f32;
    let i = (x as usize).min(sorted.len() - 1);
    let j = (i + 1).min(sorted.len() - 1);
    sorted[i] + (sorted[j] - sorted[i]) * (x - i as f32)
}

pub(super) fn sorted(v: &[f32]) -> Vec<f32> {
    let mut s = v.to_vec();
    s.par_sort_unstable_by(f32::total_cmp);
    s
}

pub(super) fn percentile(v: &[f32], p: f32) -> f32 {
    pct(&sorted(v), p)
}

pub(super) fn normalize(g: &Grid, lo_p: f32, hi_p: f32) -> Grid {
    let s = sorted(&g.d);
    let (lo, hi) = (pct(&s, lo_p), pct(&s, hi_p));
    if hi - lo < 1e-6 {
        return g.map(|_| 0.0);
    }
    g.map(|v| ((v - lo) / (hi - lo)).clamp(0.0, 1.0))
}

// ================================================================ depth

/// 0 (near / sharp) .. 1 (far / blurred), same size as `img`.
///
/// 1. defocus at edges: how much the gradient drops when blurred once more
///    (Zhuo & Sim 2011) — an edge that barely changes was already blurred;
/// 2. spread over the picture (normalized convolution) and snapped to the
///    photo's outlines with a guided filter;
/// 3. mixed with a prior (top is far, the middle is the subject): when the
///    whole photo is sharp, defocus cannot tell near from far.
pub(super) fn estimate_depth(img: &RgbaImage) -> Grid {
    let full = gray(img);
    let k = (DEPTH_EDGE as f32 / full.w.max(full.h) as f32).min(1.0);
    let (sw, sh) = (((full.w as f32 * k).round() as usize).max(8), ((full.h as f32 * k).round() as usize).max(8));
    let g = gauss(&resize(&full, sw, sh), 0.6);
    let g2 = gauss(&g, 1.0);
    let grad = |a: &Grid| {
        let mut m = vec![0.0f32; a.d.len()];
        for y in 1..sh.saturating_sub(1) {
            for x in 1..sw - 1 {
                let i = y * sw + x;
                let gx = (a.d[i + 1] - a.d[i - 1]) * 0.5;
                let gy = (a.d[i + sw] - a.d[i - sw]) * 0.5;
                m[i] = gx.hypot(gy);
            }
        }
        m
    };
    // the borders of a numpy central difference: one row is zero in x, the other in y
    let (m1, m2) = (grad(&g), grad(&g2));
    let thresh = percentile(&m1, 82.0).max(0.015);
    let edge: Vec<f32> = m1.iter().map(|&m| (m > thresh) as u8 as f32).collect();
    let sig: Vec<f32> = m1.iter().zip(&m2).map(|(&a, &b)| {
        let ratio = a / (b + 1e-4);
        (1.0 / (ratio * ratio - 1.0).max(1e-3).sqrt()).clamp(0.0, 6.0)
    }).collect();

    let long = sw.max(sh);
    let s = long as f32 / 16.0;
    let grid = |d: Vec<f32>| Grid { w: sw, h: sh, d };
    let num = gauss(&grid(sig.iter().zip(&edge).map(|(a, b)| a * b).collect()), s);
    let den = gauss(&grid(edge.clone()), s);
    let on_edges: Vec<f32> = sig.iter().zip(&edge).filter(|(_, e)| **e > 0.0).map(|(s, _)| *s).collect();
    let fallback = if on_edges.is_empty() { 0.0 } else { percentile(&on_edges, 50.0) };
    let dense = num.zip(&den, |n, d| if d > 1e-3 { n / d.max(1e-6) } else { fallback });
    let dense = guided(&g, &gauss(&dense, long as f32 / 60.0), (long / 24).max(2), 1e-2);
    let defocus = normalize(&dense, 2.0, 98.0);

    let prior = grid((0..sw * sh).map(|i| {
        let (x, y) = ((i % sw) as f32 / (sw - 1).max(1) as f32, (i / sw) as f32 / (sh - 1).max(1) as f32);
        let center = ((x - 0.5) * 1.2).hypot(y - 0.55) / 0.75;
        0.7 * (1.0 - y) + 0.3 * center.clamp(0.0, 1.0)
    }).collect());
    let prior = normalize(&prior, 0.0, 100.0);
    let mean = defocus.d.iter().sum::<f32>() / defocus.d.len() as f32;
    let spread = (defocus.d.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / defocus.d.len() as f32).sqrt();
    let wd = ((spread - 0.1) / 0.3).clamp(0.1, 0.5);
    let depth = defocus.zip(&prior, |d, p| wd * d + (1.0 - wd) * p);
    let depth = guided(&g, &depth, (long / 40).max(2), 4e-3);
    resize(&normalize(&gauss(&depth, 1.0), 1.0, 99.0), full.w, full.h)
}

/// The depth with the chosen method: the AI model when asked for and on disk, else the
/// estimate. The error says why the AI was not used.
fn depth_of(img: &RgbaImage, use_ai: bool) -> (Grid, Option<String>) {
    if use_ai && models::ready(&models::DEPTH) {
        match models::depth(img) {
            Ok((w, h, d)) => return (refine_to(&Grid { w, h, d }, img), None),
            Err(e) => return (refine_to(&estimate_depth(img), img), Some(e)),
        }
    }
    (refine_to(&estimate_depth(img), img), None)
}

/// Scale a depth map to `img` and snap its edges to the photo.
fn refine_to(depth: &Grid, img: &RgbaImage) -> Grid {
    let g = gray(img);
    let d = resize(depth, g.w, g.h);
    guided(&g, &d, (g.w.max(g.h) / 300).max(2), 1e-3).map(|v| v.clamp(0.0, 1.0))
}

fn histogram(depth: &Grid) -> Vec<f32> {
    let mut h = vec![0.0f32; BINS];
    for &v in &depth.d {
        h[((v * BINS as f32) as usize).min(BINS - 1)] += 1.0;
    }
    let max = h.iter().cloned().fold(0.0, f32::max);
    if max > 0.0 {
        h.iter_mut().for_each(|v| *v /= max);
    }
    h
}

/// The median depth around a point (0..1 coordinates): steady even on an edge.
fn focus_at(depth: &Grid, x: f32, y: f32) -> f32 {
    let (cx, cy) = ((x.clamp(0.0, 1.0) * (depth.w - 1) as f32) as usize, (y.clamp(0.0, 1.0) * (depth.h - 1) as f32) as usize);
    let r = (depth.w.max(depth.h) / 80).max(2);
    let mut patch = Vec::new();
    for yy in cy.saturating_sub(r)..(cy + r + 1).min(depth.h) {
        patch.extend_from_slice(&depth.d[yy * depth.w + cx.saturating_sub(r)..yy * depth.w + (cx + r + 1).min(depth.w)]);
    }
    percentile(&patch, 50.0)
}

/// Near = bright yellow, far = deep blue-violet.
fn depth_color(d: f32) -> [f32; 3] {
    let x = d.clamp(0.0, 1.0) * (STOPS.len() - 1) as f32;
    let i = (x as usize).min(STOPS.len() - 2);
    let f = x - i as f32;
    std::array::from_fn(|k| STOPS[i][k] * (1.0 - f) + STOPS[i + 1][k] * f)
}

/// The depth view: outside the focus range dimmed.
fn colorize(depth: &Grid, lo: f32, hi: f32) -> RgbaImage {
    let raw = depth.d.par_iter().flat_map_iter(|&d| {
        let dim = if (lo..=hi).contains(&d) { 1.0 } else { 0.45 };
        let [r, g, b] = depth_color(d).map(|v| (v * dim) as u8);
        [r, g, b, 255]
    }).collect();
    RgbaImage::from_raw(depth.w as u32, depth.h as u32, raw).expect("depth size")
}

// ================================================================ lens blur

#[derive(Clone, Copy, PartialEq)]
struct Params {
    lo: f32,
    hi: f32,
    feather: f32,
    bg_only: bool,
    f_number: f32,
    blades: i32,
    bokeh: f32,
}

/// The largest blur circle: f/1.2 ≈ 5% of the long edge, inversely proportional to the f-number.
fn max_radius(f_number: f32, edge: u32) -> f32 {
    edge as f32 * 0.05 * 1.2 / f_number
}

/// How much each pixel blurs (0..1), as a lens' circle of confusion: sharp
/// inside the focus range, growing with the distance from it.
fn blur_amount(depth: &Grid, p: Params) -> Grid {
    depth.map(|d| {
        let far = (d - p.hi).max(0.0);
        let mut coc = far / (1.0 - p.hi).max(0.12);
        let dist = if p.bg_only {
            far
        } else {
            let near = (p.lo - d).max(0.0);
            coc = coc.max(near * NEAR_GAIN / p.lo.max(0.12));
            far.max(near)
        };
        let t = (dist / p.feather.max(0.01)).clamp(0.0, 1.0);
        coc.clamp(0.0, 1.0) * t * t * (3.0 - 2.0 * t)
    })
}

/// The aperture as rows of spans `(dy, left, right, sign)`, edge at radius `r`.
/// blades 0: circle; ≥3: polygon; -1: ring (a mirror lens blocks the middle).
fn aperture(r: f32, blades: i32) -> Vec<(isize, f32, f32, f32)> {
    let disc = |r: f32, y: f32| {
        let q = r * r - y * y;
        (q > 0.0).then(|| (-q.sqrt(), q.sqrt()))
    };
    let polygon = |y: f32| {
        let seg = std::f32::consts::TAU / blades as f32;
        let v = |k: i32| {
            let a = 0.3 + k as f32 * seg;
            (r * a.cos(), r * a.sin())
        };
        let mut span: Option<(f32, f32)> = None;
        for k in 0..blades {
            let ((x1, y1), (x2, y2)) = (v(k), v(k + 1));
            if (y1 - y) * (y2 - y) <= 0.0 && y1 != y2 {
                let x = x1 + (y - y1) * (x2 - x1) / (y2 - y1);
                span = Some(span.map_or((x, x), |(l, h)| (l.min(x), h.max(x))));
            }
        }
        span.filter(|(l, h)| h > l)
    };
    let n = r.ceil() as isize;
    let mut spans = Vec::new();
    for dy in -n..=n {
        let y = dy as f32;
        if let Some((l, h)) = if blades >= 3 { polygon(y) } else { disc(r, y) } {
            spans.push((dy, l, h, 1.0));
        }
        if blades == -1 {
            if let Some((l, h)) = disc(r * 0.55, y) {
                spans.push((dy, l, h, -1.0));
            }
        }
    }
    spans
}

/// ∫ of a row (pixel i covers [i-0.5, i+0.5], edges extended) from -∞ to x, given its prefix sums.
#[inline]
fn integral(pre: &[[f64; 4]], x: f32) -> [f64; 4] {
    let n = pre.len() - 1;
    let u = x as f64 + 0.5;
    let (base, i, t) = if u <= 0.0 {
        (0, 0, u)
    } else if u >= n as f64 {
        (n, n - 1, u - n as f64)
    } else {
        let i = u as usize;
        (i, i, u - i as f64)
    };
    std::array::from_fn(|c| pre[base][c] + t * (pre[i + 1][c] - pre[i][c]))
}

/// Convolve with the aperture (normalized to sum 1): two prefix-sum lookups per kernel row.
fn convolve(src: &[[f32; 4]], w: usize, h: usize, spans: &[(isize, f32, f32, f32)]) -> Vec<[f32; 4]> {
    let mut pre = vec![[0.0f64; 4]; h * (w + 1)];
    pre.par_chunks_mut(w + 1).zip(src.par_chunks(w)).for_each(|(p, row)| {
        for (x, v) in row.iter().enumerate() {
            p[x + 1] = std::array::from_fn(|c| p[x][c] + v[c] as f64);
        }
    });
    let area: f64 = spans.iter().map(|&(_, l, r, s)| ((r - l) * s) as f64).sum::<f64>().max(1e-6);
    let mut out = vec![[0.0f32; 4]; w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, o)| {
        for (x, o) in o.iter_mut().enumerate() {
            let mut acc = [0.0f64; 4];
            for &(dy, l, r, s) in spans {
                let yy = (y as isize + dy).clamp(0, h as isize - 1) as usize;
                let row = &pre[yy * (w + 1)..(yy + 1) * (w + 1)];
                let (a, b) = (integral(row, x as f32 + r), integral(row, x as f32 + l));
                for c in 0..4 {
                    acc[c] += s as f64 * (a[c] - b[c]);
                }
            }
            *o = acc.map(|v| (v / area) as f32);
        }
    });
    out
}

/// Area-average downscale (separable).
fn shrink4(src: &[[f32; 4]], w: usize, h: usize, nw: usize, nh: usize) -> Vec<[f32; 4]> {
    let weights = |n: usize, m: usize| -> Vec<(usize, Vec<f32>)> {
        let f = n as f64 / m as f64;
        (0..m).map(|j| {
            let (a, b) = (j as f64 * f, ((j + 1) as f64 * f).min(n as f64));
            let i0 = a.floor() as usize;
            let i1 = (b.ceil() as usize).clamp(i0 + 1, n);
            (i0, (i0..i1).map(|i| ((b.min(i as f64 + 1.0) - a.max(i as f64)).max(0.0) / (b - a)) as f32).collect())
        }).collect()
    };
    let (wx, wy) = (weights(w, nw), weights(h, nh));
    let mut tmp = vec![[0.0f32; 4]; nw * h];
    tmp.par_chunks_mut(nw).zip(src.par_chunks(w)).for_each(|(o, row)| {
        for (o, (i0, ws)) in o.iter_mut().zip(&wx) {
            for (k, wt) in ws.iter().enumerate() {
                (0..4).for_each(|c| o[c] += row[i0 + k][c] * wt);
            }
        }
    });
    let mut out = vec![[0.0f32; 4]; nw * nh];
    out.par_chunks_mut(nw).zip(&wy).for_each(|(o, (i0, ws))| {
        for (k, wt) in ws.iter().enumerate() {
            let row = &tmp[(i0 + k) * nw..][..nw];
            o.iter_mut().zip(row).for_each(|(o, v)| (0..4).for_each(|c| o[c] += v[c] * wt));
        }
    });
    out
}

/// Blur `img`: `amount` is each pixel's blur circle over `max_radius` (0..1).
/// In linear light the photo is blurred into LEVELS layers (radius k/LEVELS of
/// the max); each pixel blends the two layers around its own blur circle.
/// Sharp pixels barely take part (normalized convolution), so a blurred
/// background does not bleed the subject's colour.
fn render(img: &RgbaImage, amount: &Grid, max_radius: f32, blades: i32, bokeh: f32, progress: &dyn Fn(usize, usize)) -> RgbaImage {
    let max_amount = amount.d.par_iter().cloned().reduce(|| 0.0, f32::max);
    if max_radius < 0.5 || max_amount < 1e-3 {
        return img.clone();
    }
    let (w, h) = (img.width() as usize, img.height() as usize);
    let lut: [f32; 256] = std::array::from_fn(|i| (i as f32 / 255.0).powf(2.2));
    let lin = |p: &[u8]| [lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]];
    let raw = img.as_raw();
    // a near-white point light was far brighter than recorded: push up small
    // highlights (not big bright areas like sky) so they bloom into bokeh
    let peak = Grid { w, h, d: raw.par_chunks(4).map(|p| lin(p).into_iter().fold(0.0, f32::max)).collect() };
    let (lw, lh) = (((w as f32 / 8.0).round() as usize).max(4), ((h as f32 / 8.0).round() as usize).max(4));
    let local = gauss(&resize(&peak, lw, lh), lw.max(lh) as f32 / 40.0);
    let (kx, ky) = (lw as f32 / w as f32, lh as f32 / h as f32);
    let src: Vec<[f32; 4]> = raw.par_chunks(4).zip(&amount.d).zip(&peak.d).enumerate().map(|(i, ((p, &a), &pk))| {
        let (x, y) = ((i % w) as f32, (i / w) as f32);
        let loc = local.sample((x + 0.5) * kx - 0.5, (y + 0.5) * ky - 0.5);
        let spec = ((pk - loc) / 0.3).clamp(0.0, 1.0);
        let boost = 1.0 + bokeh * 30.0 * ((pk - 0.7) / 0.3).clamp(0.0, 1.0).powi(3) * spec;
        let wt = 0.04 + 0.96 * a;
        let [r, g, b] = lin(p);
        [r * boost * wt, g * boost * wt, b * boost * wt, wt]
    }).collect();
    let mut out: Vec<[f32; 3]> = raw.par_chunks(4).zip(&amount.d).map(|(p, &a)| lin(p).map(|v| v * (1.0 - a * LEVELS as f32).clamp(0.0, 1.0))).collect();

    for k in 1..=LEVELS {
        let hat = |a: f32| (1.0 - (a * LEVELS as f32 - k as f32).abs()).clamp(0.0, 1.0);
        if amount.d.par_iter().any(|&a| hat(a) > 0.0) {
            let r = max_radius * k as f32 / LEVELS as f32;
            let f = (r / LEVEL_KERNEL).max(1.0);
            let (sw, sh) = (((w as f32 / f).round() as usize).max(4).min(w), ((h as f32 / f).round() as usize).max(4).min(h));
            let small = if (sw, sh) == (w, h) { src.clone() } else { shrink4(&src, w, h, sw, sh) };
            let conv = convolve(&small, sw, sh, &aperture((r / f).max(0.8), blades));
            let (kx, ky) = (sw as f32 / w as f32, sh as f32 / h as f32);
            out.par_chunks_mut(w).zip(amount.d.par_chunks(w)).enumerate().for_each(|(y, (o, a))| {
                let sy = ((y as f32 + 0.5) * ky - 0.5).clamp(0.0, (sh - 1) as f32);
                let (y0, fy) = (sy as usize, sy.fract());
                let y1 = (y0 + 1).min(sh - 1);
                for (x, (o, &a)) in o.iter_mut().zip(a).enumerate() {
                    let t = hat(a);
                    if t <= 0.0 {
                        continue;
                    }
                    let sx = ((x as f32 + 0.5) * kx - 0.5).clamp(0.0, (sw - 1) as f32);
                    let (x0, fx) = (sx as usize, sx.fract());
                    let x1 = (x0 + 1).min(sw - 1);
                    let v: [f32; 4] = std::array::from_fn(|c| {
                        let top = conv[y0 * sw + x0][c] * (1.0 - fx) + conv[y0 * sw + x1][c] * fx;
                        let bottom = conv[y1 * sw + x0][c] * (1.0 - fx) + conv[y1 * sw + x1][c] * fx;
                        top * (1.0 - fy) + bottom * fy
                    });
                    let scale = t / v[3].max(1e-4);
                    (0..3).for_each(|c| o[c] += v[c] * scale);
                }
            });
        }
        progress(k, LEVELS);
    }
    // boosted bokeh above 1 is clipped: a highlight becomes a solid disc with a crisp edge
    let raw = out.par_iter().zip(raw.par_chunks(4)).flat_map_iter(|(o, p)| {
        let c = |v: f32| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
        [c(o[0]), c(o[1]), c(o[2]), p[3]]
    }).collect();
    RgbaImage::from_raw(w as u32, h as u32, raw).expect("blur size")
}

fn blur_image(img: &RgbaImage, depth: &Grid, p: Params, progress: &dyn Fn(usize, usize)) -> RgbaImage {
    let amount = blur_amount(depth, p);
    render(img, &amount, max_radius(p.f_number, img.width().max(img.height())), p.blades, p.bokeh, progress)
}

// ================================================================ the tool

/// The depth of the current picture, at preview and draft size.
struct Depth {
    map: Grid,
    draft: Grid,
    draft_img: Arc<RgbaImage>,
    hist: Vec<f32>,
}

#[derive(Clone, Copy)]
enum RangeDrag {
    Lo,
    Hi,
    Move { x0: f32, lo0: f32, hi0: f32 },
}

pub struct Blur {
    lo: f32,
    hi: f32,
    /// 過渡, percent
    feather: f32,
    bg_only: bool,
    f_stop: usize,
    blades: usize,
    /// 散景亮點, 0..100
    bokeh: f32,
    /// 0 成品, 1 深度圖, 2 原圖
    view: usize,
    version: u64,
    depth: Option<Arc<Depth>>,
    depth_job: Latest<(u64, Arc<Depth>, Option<String>)>,
    render: Latest<(u64, RgbaImage)>,
    shown: Tex,
    has_shown: bool,
    original: Tex,
    marker: Option<Pos2>,
    /// focus frame hidden (clicks still refocus)
    hide_marker: bool,
    range_drag: Option<RangeDrag>,
    /// 0 quick estimate, 1 AI model
    method: usize,
    fetch: ai::Fetch,
    /// why the AI depth fell back to the estimate
    ai_error: Option<String>,
}

impl Default for Blur {
    fn default() -> Self {
        Blur {
            lo: 0.0,
            hi: 0.25,
            feather: 8.0,
            bg_only: false,
            f_stop: 2,
            blades: 0,
            bokeh: 50.0,
            view: 0,
            version: 0,
            depth: None,
            depth_job: Latest::default(),
            render: Latest::default(),
            shown: Tex::default(),
            has_shown: false,
            original: Tex::default(),
            marker: None,
            hide_marker: false,
            range_drag: None,
            method: models::ready(&models::DEPTH) as usize,
            fetch: ai::Fetch::default(),
            ai_error: None,
        }
    }
}

impl Blur {
    /// (Re)compute the depth of the current picture with the chosen method.
    fn detect(&mut self, ctx: &egui::Context, src: &Source) {
        self.depth = None;
        let (img, v, use_ai) = (src.preview.clone(), src.version, self.method == 1);
        self.depth_job.request(ctx, move || {
            let (map, err) = depth_of(&img, use_ai);
            let draft_img = Arc::new(crate::imaging::shrunk(&img, DRAFT_EDGE));
            let draft = resize(&map, draft_img.width() as usize, draft_img.height() as usize);
            let hist = histogram(&map);
            (v, Arc::new(Depth { map, draft, draft_img, hist }), err)
        });
    }

    fn params(&self) -> Params {
        Params {
            lo: self.lo,
            hi: self.hi,
            feather: self.feather / 100.0,
            bg_only: self.bg_only,
            f_number: F_STOPS[self.f_stop],
            blades: BLADES[self.blades].0,
            bokeh: self.bokeh / 100.0,
        }
    }

    /// Redraw the shown view in the background; `draft`: the small copy (while dragging).
    fn kick(&mut self, ctx: &egui::Context, src: &Source, draft: bool) {
        let Some(depth) = self.depth.clone() else { return };
        let (p, v) = (self.params(), self.version);
        match self.view {
            0 => {
                let img = if draft { depth.draft_img.clone() } else { src.preview.clone() };
                self.render.request(ctx, move || {
                    let d = if draft { &depth.draft } else { &depth.map };
                    (v, blur_image(&img, d, p, &|_, _| {}))
                });
            }
            1 => self.render.request(ctx, move || (v, colorize(&depth.map, p.lo, p.hi))),
            _ => {}
        }
    }

    fn poll(&mut self, ctx: &egui::Context, src: &Source) {
        if let Some((v, depth, err)) = self.depth_job.poll() {
            if v == self.version {
                self.ai_error = err;
                // default focus: a little below the middle, where most subjects are
                let c = focus_at(&depth.map, 0.5, 0.6);
                (self.lo, self.hi) = ((c - 0.11).max(0.0), (c + 0.11).min(1.0));
                self.depth = Some(depth);
                self.kick(ctx, src, false);
            }
        }
        if let Some((v, img)) = self.render.poll() {
            if v == self.version {
                self.shown.set(ctx, "blur-shown", &img);
                self.has_shown = true;
            }
        }
    }

    /// The depth histogram with the focus range: drag the handles, or the middle to move it.
    /// Returns (changed, released).
    fn focus_range(&mut self, ui: &mut Ui, hist: &[f32]) -> (bool, bool) {
        let t = theme::t(ui);
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 118.0), Sense::click_and_drag());
        let plot = Rect::from_min_max(pos2(rect.left() + 8.0, rect.top() + 6.0), pos2(rect.right() - 8.0, rect.bottom() - 26.0));
        let x_of = |v: f32| plot.left() + v * plot.width();
        let v_of = |x: f32| ((x - plot.left()) / plot.width().max(1.0)).clamp(0.0, 1.0);
        let (old_lo, old_hi) = (self.lo, self.hi);
        let (press, pos, down) = ui.input(|i| (i.pointer.press_origin(), i.pointer.latest_pos(), i.pointer.primary_down()));
        let mut released = false;
        if self.range_drag.is_none() && resp.is_pointer_button_down_on() {
            if let Some(p) = press {
                let (x, xl, xh) = (p.x, x_of(self.lo), x_of(self.hi));
                self.range_drag = Some(if (x - xl).abs() <= 8.0 && (x - xl).abs() <= (x - xh).abs() {
                    RangeDrag::Lo
                } else if (x - xh).abs() <= 8.0 {
                    RangeDrag::Hi
                } else if xl < x && x < xh {
                    RangeDrag::Move { x0: x, lo0: self.lo, hi0: self.hi }
                } else if (x - xl).abs() < (x - xh).abs() {
                    // outside the range: pull the nearer handle here
                    RangeDrag::Lo
                } else {
                    RangeDrag::Hi
                });
            }
        }
        if let Some(d) = self.range_drag {
            if !down {
                self.range_drag = None;
                released = true;
            } else if let Some(p) = pos {
                let v = v_of(p.x);
                match d {
                    RangeDrag::Lo => self.lo = v.min(self.hi - 0.01),
                    RangeDrag::Hi => self.hi = v.max(self.lo + 0.01),
                    RangeDrag::Move { x0, lo0, hi0 } => {
                        let d = (v - v_of(x0)).clamp(-lo0, 1.0 - hi0);
                        (self.lo, self.hi) = (lo0 + d, hi0 + d);
                    }
                }
            }
        }
        if let Some(p) = resp.hover_pos() {
            let near = (p.x - x_of(self.lo)).abs().min((p.x - x_of(self.hi)).abs()) <= 8.0;
            ui.ctx().set_cursor_icon(if near { egui::CursorIcon::ResizeHorizontal } else { egui::CursorIcon::PointingHand });
        }

        let painter = ui.painter();
        painter.rect_filled(rect, 0, t.content);
        painter.rect_stroke(rect, 0, Stroke::new(1.0, t.separator_hex), egui::StrokeKind::Inside);
        painter.rect_filled(Rect::from_x_y_ranges(x_of(self.lo)..=x_of(self.hi), plot.y_range()), 0, t.accent.gamma_multiply(0.14));
        let bw = plot.width() / BINS as f32;
        for (i, &v) in hist.iter().enumerate() {
            let bh = (v * (plot.height() - 4.0)).max(1.0);
            let bar = Rect::from_min_size(pos2(plot.left() + i as f32 * bw + 0.5, plot.bottom() - bh), vec2((bw - 1.0).max(1.0), bh));
            let mid = (i as f32 + 0.5) / BINS as f32;
            painter.rect_filled(bar, 0, if (self.lo..=self.hi).contains(&mid) { t.accent } else { t.tertiary });
        }
        // near → far colour strip
        let strip_top = plot.bottom() + 6.0;
        for i in 0..BINS {
            let p = depth_color((i as f32 + 0.5) / BINS as f32).map(|v| v as u8);
            let r = Rect::from_min_size(pos2(plot.left() + i as f32 * bw, strip_top), vec2(bw + 0.5, 10.0));
            painter.rect_filled(r, 0, Color32::from_rgb(p[0], p[1], p[2]));
        }
        for v in [self.lo, self.hi] {
            let r = Rect::from_min_max(pos2(x_of(v) - 3.0, plot.top() - 2.0), pos2(x_of(v) + 3.0, strip_top + 12.0));
            painter.rect_filled(r, 0, t.label);
        }
        resp.on_hover_text("拖兩邊的把手選對焦範圍，或直接點照片上想對焦的地方");
        ((self.lo, self.hi) != (old_lo, old_hi), released)
    }
}

/// A labelled row (same label width as `slider`).
fn row(ui: &mut Ui, label: &str, tip: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        let r = theme::name_cell(ui, 84.0, label, egui::Sense::hover());
        if !tip.is_empty() {
            r.on_hover_text(tip);
        }
        add(ui);
    });
}

fn combo(ui: &mut Ui, id: &str, selected: &mut usize, labels: &[String]) -> bool {
    let before = *selected;
    egui::ComboBox::from_id_salt(id).width(ui.available_width()).selected_text(labels[*selected].clone()).show_ui(ui, |ui| {
        for (i, l) in labels.iter().enumerate() {
            ui.selectable_value(selected, i, l);
        }
    });
    *selected != before
}

impl Tool for Blur {
    fn title(&self) -> &'static str {
        "景深模糊"
    }

    fn suffix(&self) -> &'static str {
        "blur"
    }

    fn load(&mut self, ctx: &egui::Context, src: &Source) {
        self.version = src.version;
        self.original.set(ctx, "blur-original", &src.preview);
        self.shown.clear();
        self.has_shown = false;
        self.marker = None;
        self.detect(ctx, src);
    }

    fn panel(&mut self, ui: &mut Ui, src: &Source) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx, src);

        section(ui, "偵測");
        let tip = "快速估計：看位置與清晰度猜遠近，快但不一定準\nAI 深度：Depth Anything V2 模型，準得多，第一次要下載\n不準時直接點照片上想對焦的地方";
        let mut method_changed = false;
        row(ui, "深度", tip, |ui| {
            let labels = METHODS.map(String::from);
            method_changed = combo(ui, "blur-method", &mut self.method, &labels);
        });
        // one fixed row under the choice: download, its progress, or the status
        let status = match (&self.ai_error, self.depth.is_some()) {
            (_, false) => "偵測中…".to_string(),
            (Some(e), true) => format!("改用快速估計：{e}"),
            _ if self.method == 1 => "已用 AI 估計深度".to_string(),
            _ => "已估計深度；不準時點照片上想對焦的地方".to_string(),
        };
        ui.horizontal(|ui| {
            ui.add_space(84.0 + ui.spacing().item_spacing.x);
            method_changed |= self.fetch.slot(ui, &models::DEPTH, self.method == 1, &status) && self.method == 1;
        });
        if method_changed {
            self.detect(&ctx, src);
        }
        row(ui, "顯示", "", |ui| {
            let labels = ["成品".to_string(), "深度圖".to_string(), "原圖".to_string()];
            if theme::segmented(ui, &mut self.view, &labels, true).changed() {
                self.kick(&ctx, src, false);
            }
        });

        section(ui, "對焦範圍");
        let hist = self.depth.as_ref().map(|d| d.hist.clone()).unwrap_or_else(|| vec![0.0; BINS]);
        let (changed, released) = self.focus_range(ui, &hist);
        if changed {
            self.kick(&ctx, src, true);
        }
        if released {
            self.kick(&ctx, src, false);
        }
        if theme::switch_row(ui, "只模糊背景", &mut self.bg_only) {
            self.kick(&ctx, src, false);
        }

        section(ui, "鏡頭");
        let mut lens_changed = false;
        row(ui, "光圈", "光圈值：越小越糊", |ui| {
            let labels: Vec<String> = F_STOPS.iter().map(|f| format!("f/{f}")).collect();
            lens_changed |= combo(ui, "blur-fstop", &mut self.f_stop, &labels);
        });
        row(ui, "光圈形狀", "散景的形狀：圓形、幾片葉片圍出的多邊形，或反射鏡頭的圓環", |ui| {
            let labels: Vec<String> = BLADES.iter().map(|b| b.1.to_string()).collect();
            lens_changed |= combo(ui, "blur-blades", &mut self.blades, &labels);
        });
        if lens_changed {
            self.kick(&ctx, src, false);
        }
        for (label, value, range, default) in [("過渡", 0, 1.0..=50.0, 8.0), ("散景亮點", 1, 0.0..=100.0, 50.0)] {
            let v = if value == 0 { &mut self.feather } else { &mut self.bokeh };
            let r = slider(ui, label, v, range, default);
            if r.dragged() && r.changed() {
                self.kick(&ctx, src, true);
            } else if r.drag_stopped() || r.changed() {
                self.kick(&ctx, src, false);
            }
        }
    }

    fn shown(&self) -> Option<&Tex> {
        Some(&self.shown)
    }


    fn stage(&mut self, ui: &mut Ui, rect: Rect, src: &Source) {
        let tex = match (self.view, self.has_shown) {
            (0 | 1, true) => self.shown.get(),
            _ => self.original.get(),
        };
        let Some(tex) = tex.or(self.original.get()) else { return };
        let at = fit(self.original.get().map_or(tex.resolution_vec2(), |t| t.resolution_vec2()), rect.shrink(16.0));
        ui.painter().image(tex.id(), at, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);

        let resp = ui.interact(at, egui::Id::NULL.with("blur-stage"), Sense::click());
        if resp.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        if let (true, Some(p)) = (resp.clicked(), resp.interact_pointer_pos()) {
            let m = pos2((p.x - at.left()) / at.width(), (p.y - at.top()) / at.height());
            self.marker = Some(m);
            if let Some(depth) = &self.depth {
                let c = focus_at(&depth.map, m.x, m.y);
                let half = ((self.hi - self.lo) / 2.0).max(0.03);
                (self.lo, self.hi) = ((c - half).max(0.0), (c + half).min(1.0));
                self.kick(ui.ctx(), src, false);
            }
        }
        let painter = ui.painter();
        if let (Some(m), false) = (self.marker, self.hide_marker) {
            let c = pos2(at.left() + m.x * at.width(), at.top() + m.y * at.height());
            let r = Rect::from_center_size(c, vec2(28.0, 28.0));
            painter.rect_stroke(r, 0, Stroke::new(3.5, Color32::from_black_alpha(140)), egui::StrokeKind::Middle);
            painter.rect_stroke(r, 0, Stroke::new(1.6, Color32::WHITE), egui::StrokeKind::Middle);
        }
        if self.render.busy() || self.depth_job.busy() {
            let rect = rect.intersect(ui.clip_rect());
            let tag = Rect::from_min_size(pos2(at.right().min(rect.right()) - 92.0, at.top().max(rect.top()) + 10.0), vec2(82.0, 24.0));
            painter.rect_filled(tag, 0, Color32::from_black_alpha(160));
            painter.text(tag.center(), egui::Align2::CENTER_CENTER, "計算中…", egui::FontId::proportional(12.0), Color32::WHITE);
        }
    }

    fn hud(&mut self, ui: &mut Ui) {
        if super::super::viewer::hud_toggle(ui, "eye", "隱藏對焦框（點照片照樣重新對焦）", self.marker.is_some(), self.hide_marker) {
            self.hide_marker = !self.hide_marker;
        }
    }

    fn job(&self, src: &Source) -> Job {
        let (p, depth, preview, use_ai) = (self.params(), self.depth.clone(), src.preview.clone(), self.method == 1);
        Box::new(move |img, progress| {
            progress(0.03, "估計深度");
            let map = match &depth {
                Some(d) => d.map.clone(),
                None => depth_of(&preview, use_ai).0,
            };
            progress(0.1, "對齊深度圖");
            let d = refine_to(&map, img);
            blur_image(img, &d, p, &|k, n| progress(0.25 + 0.6 * k as f32 / n as f32, &format!("模糊第 {k}/{n} 層")))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn noise(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let v = ((x * 7919 + y * 104729) % 251) as u8;
            Rgba([v, v / 2, 255 - v, 255])
        })
    }

    #[test]
    fn zero_blur_is_identity() {
        let img = noise(40, 30);
        let flat = Grid { w: 40, h: 30, d: vec![0.0; 1200] };
        assert_eq!(render(&img, &flat, 10.0, 0, 0.5, &|_, _| {}), img);
    }

    #[test]
    fn kernels_are_normalized() {
        // a flat picture stays flat under every aperture, so the kernel sums to 1
        for (blades, _) in BLADES {
            for r in [0.8, 3.0, 13.7] {
                let src = vec![[0.5f32, 0.25, 1.0, 1.0]; 20 * 15];
                for v in convolve(&src, 20, 15, &aperture(r, blades)) {
                    for (a, b) in v.iter().zip([0.5, 0.25, 1.0, 1.0]) {
                        assert!((a - b).abs() < 1e-4, "blades {blades} r {r}: {v:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn full_blur_keeps_flat_colour_and_moves_detail() {
        let mut img = RgbaImage::from_pixel(60, 40, Rgba([100, 100, 100, 255]));
        img.put_pixel(30, 20, Rgba([255, 255, 255, 255]));
        let all = Grid { w: 60, h: 40, d: vec![1.0; 2400] };
        let out = render(&img, &all, 6.0, 0, 0.0, &|_, _| {});
        assert!((out.get_pixel(5, 5)[0] as i32 - 100).abs() <= 1);
        assert!(out.get_pixel(30, 20)[0] < 200 && out.get_pixel(33, 20)[0] > 100);
    }

    #[test]
    fn box_filter_mean() {
        let g = Grid { w: 5, h: 1, d: vec![0.0, 0.0, 3.0, 0.0, 0.0] };
        let b = box_rows(&g, 1);
        assert_eq!(b.d, vec![0.0, 1.0, 1.0, 1.0, 0.0]);
    }
}
