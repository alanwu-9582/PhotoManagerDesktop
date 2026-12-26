//! 裁切旋轉: turn the photo upright onto a "work canvas" (the bounding box of
//! the rotated photo; its corners are blank), then cut a box out of it. The
//! preview only draws the texture as a rotated mesh; the job does the pixels
//! with the same geometry, so the box on screen is exactly what comes out.
//! Composition guides are drawn on screen only.

use super::super::theme;
use super::blur::{gauss, gray, resize, sorted};
use super::{Job, Latest, Source, Tex, Tool, fit, section, slider};
use eframe::egui::{self, Color32, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2, pos2, vec2};
use image::{RgbaImage, imageops};
use rayon::prelude::*;

/// (width / height, label); 0 = free, -1 = the photo's own
const ASPECTS: [(f32, &str); 9] = [
    (0.0, "自由"),
    (-1.0, "原圖比例"),
    (1.0, "1:1"),
    (1.25, "5:4"),
    (4.0 / 3.0, "4:3"),
    (1.5, "3:2"),
    (1.618_034, "黃金比例 1.618:1"),
    (16.0 / 9.0, "16:9"),
    (2.0, "2:1"),
];
const GUIDES: [&str; 8] = ["無", "九宮格", "黃金比例", "黃金螺旋", "黃金三角", "對角線法", "細格線", "中心十字"];
/// guides that can start from any of the four corners
const DIRECTIONAL: [usize; 4] = [2, 3, 4, 5];
const SCALES: [(f32, &str); 4] = [(1.0, "原尺寸"), (0.75, "75%"), (0.5, "50%"), (0.25, "25%")];
const MIN_PX: f32 = 28.0;
const HANDLE: f32 = 9.0;
const TILT_EDGE: f32 = 800.0;
const MAX_TILT: f32 = 12.0;

// ================================================================ geometry

pub(super) fn rotated_size(w: f32, h: f32, deg: f32) -> (f32, f32) {
    let (s, c) = deg.to_radians().sin_cos();
    let (s, c) = (s.abs(), c.abs());
    (w * c + h * s, w * s + h * c)
}

/// The largest upright rect that stays entirely inside the photo rotated by `deg` (no blank corners).
pub(super) fn largest_inner_rect(w: f32, h: f32, deg: f32) -> (f32, f32) {
    let pi = std::f32::consts::PI;
    let angle = deg.to_radians().abs() % pi;
    let a = if angle > pi / 2.0 { pi - angle } else { angle };
    let (sin, cos) = a.sin_cos();
    let wide = w >= h;
    let (long, short) = if wide { (w, h) } else { (h, w) };
    if short <= 2.0 * sin * cos * long || (sin - cos).abs() < 1e-6 {
        let x = 0.5 * short;
        return if wide { (x / sin, x / cos) } else { (x / cos, x / sin) };
    }
    let cos2a = cos * cos - sin * sin;
    ((w * cos - h * sin) / cos2a, (h * cos - w * sin) / cos2a)
}

/// The largest box of `aspect` (None = any) inside `limit` (0..1 of a cw×ch canvas), centred.
fn fit_crop(cw: f32, ch: f32, aspect: Option<f32>, limit: Rect) -> Rect {
    let (max_w, max_h) = (limit.width() * cw, limit.height() * ch);
    let (mut w, mut h) = (max_w, max_h);
    if let Some(a) = aspect {
        if max_w / max_h > a {
            w = max_h * a;
        } else {
            h = max_w / a;
        }
    }
    Rect::from_min_size(pos2(limit.left() + (max_w - w) / 2.0 / cw, limit.top() + (max_h - h) / 2.0 / ch), vec2(w / cw, h / ch))
}

/// The output: rotate by `deg` (after the flips) onto the work canvas, then cut `crop` (0..1).
/// Blank corners get `bg` (straight RGBA).
fn render(img: &RgbaImage, deg: f32, flip: (bool, bool), bg: [u8; 4], crop: Rect) -> RgbaImage {
    let (w, h) = (img.width() as f32, img.height() as f32);
    let (ow, oh) = rotated_size(w, h, deg);
    let (cw, ch) = ((ow.round() as u32).max(1), (oh.round() as u32).max(1));
    let sx = ((crop.left() * cw as f32).round() as u32).min(cw - 1);
    let sy = ((crop.top() * ch as f32).round() as u32).min(ch - 1);
    let ow = ((crop.width() * cw as f32).round() as u32).clamp(1, cw - sx);
    let oh = ((crop.height() * ch as f32).round() as u32).clamp(1, ch - sy);
    let (s, c) = deg.to_radians().sin_cos();
    let (fx, fy) = (if flip.0 { -1.0 } else { 1.0 }, if flip.1 { -1.0 } else { 1.0 });
    let bgp = [bg[0] as f32 * bg[3] as f32 / 255.0, bg[1] as f32 * bg[3] as f32 / 255.0, bg[2] as f32 * bg[3] as f32 / 255.0, bg[3] as f32];
    let raw = img.as_raw();
    let (iw, ih) = (img.width() as i64, img.height() as i64);
    // premultiplied, so a transparent background does not darken the edges
    let pixel = |x: i64, y: i64| -> [f32; 4] {
        if x < 0 || y < 0 || x >= iw || y >= ih {
            return bgp;
        }
        let i = ((y * iw + x) * 4) as usize;
        let a = raw[i + 3] as f32;
        [raw[i] as f32 * a / 255.0, raw[i + 1] as f32 * a / 255.0, raw[i + 2] as f32 * a / 255.0, a]
    };
    let mut out = RgbaImage::new(ow, oh);
    out.par_chunks_mut(ow as usize * 4).enumerate().for_each(|(oy, row)| {
        for (ox, o) in row.chunks_mut(4).enumerate() {
            let px = sx as f32 + ox as f32 + 0.5 - cw as f32 / 2.0;
            let py = sy as f32 + oy as f32 + 0.5 - ch as f32 / 2.0;
            // inverse of: flip, then rotate
            let x = (px * c + py * s) * fx + w / 2.0 - 0.5;
            let y = (-px * s + py * c) * fy + h / 2.0 - 0.5;
            let (x0, y0) = (x.floor(), y.floor());
            let (tx, ty) = (x - x0, y - y0);
            let (x0, y0) = (x0 as i64, y0 as i64);
            let (p00, p10, p01, p11) = (pixel(x0, y0), pixel(x0 + 1, y0), pixel(x0, y0 + 1), pixel(x0 + 1, y0 + 1));
            let v: [f32; 4] = std::array::from_fn(|k| (p00[k] * (1.0 - tx) + p10[k] * tx) * (1.0 - ty) + (p01[k] * (1.0 - tx) + p11[k] * tx) * ty);
            let a = v[3];
            let un = |p: f32| if a > 0.0 { (p * 255.0 / a + 0.5).min(255.0) as u8 } else { 0 };
            o.copy_from_slice(&[un(v[0]), un(v[1]), un(v[2]), (a + 0.5).min(255.0) as u8]);
        }
    });
    out
}

/// How far the photo's lines lean from level/plumb (degrees, screen coordinates,
/// positive = sloping down to the right); straighten by rotating the negative.
/// 0 when there are too few lines or they disagree.
fn detect_tilt(img: &RgbaImage) -> f32 {
    let full = gray(img);
    let k = (TILT_EDGE / full.w.max(full.h) as f32).min(1.0);
    let (w, h) = (((full.w as f32 * k).round() as usize).max(16), ((full.h as f32 * k).round() as usize).max(16));
    let g = gauss(&resize(&full, w, h), 1.0);
    // gradients; the border of a shrunk picture is unreliable
    let b = 6;
    let mut grads = vec![(0.0f32, 0.0f32, 0.0f32); w * h];
    for y in b..h.saturating_sub(b) {
        for x in b..w.saturating_sub(b) {
            let i = y * w + x;
            let gx = (g.d[i + 1] - g.d[i - 1]) * 0.5;
            let gy = (g.d[i + w] - g.d[i - w]) * 0.5;
            grads[i] = (gx, gy, gx.hypot(gy));
        }
    }
    let mags: Vec<f32> = grads.iter().map(|g| g.2).collect();
    let thr = pct_sorted(&sorted(&mags), 92.0).max(0.02);
    // (x, y, weight, off level, off plumb)
    let pts: Vec<(f32, f32, f32, f32, f32)> = grads.iter().enumerate().filter(|(_, g)| g.2 > thr).map(|(i, &(gx, gy, m))| {
        let line = (gy.atan2(gx).to_degrees() + 90.0).rem_euclid(180.0);
        ((i % w) as f32, (i / w) as f32, m, (line + 90.0).rem_euclid(180.0) - 90.0, line - 90.0)
    }).collect();
    if pts.len() < 200 {
        return 0.0;
    }
    let bins = (2.0 * MAX_TILT / 0.1).round() as usize;
    let mut hist = vec![0.0f64; bins];
    let mut votes = 0;
    for p in &pts {
        for dev in [p.3, p.4] {
            if dev.abs() <= MAX_TILT {
                hist[(((dev + MAX_TILT) / 0.1) as usize).min(bins - 1)] += p.2 as f64;
                votes += 1;
            }
        }
    }
    if votes < 100 {
        return 0.0;
    }
    let kernel: Vec<f64> = (-12..=12).map(|i| (-0.5 * (i as f64 / 4.0).powi(2)).exp()).collect();
    let ksum: f64 = kernel.iter().sum();
    let smooth: Vec<f64> = (0..bins as isize).map(|i| {
        kernel.iter().enumerate().map(|(j, k)| hist.get((i + j as isize - 12) as usize).copied().unwrap_or(0.0) * k / ksum).sum()
    }).collect();
    let (i, peak) = smooth.iter().enumerate().fold((0, f64::MIN), |best, (i, &v)| if v > best.1 { (i, v) } else { best });
    // the peak must stand well above the average, or the photo has no clear lines
    if peak < smooth.iter().sum::<f64>() / bins as f64 * 3.0 {
        return 0.0;
    }
    let angle = -MAX_TILT + (i as f32 + 0.5) * 0.1;
    // refine: projected along the true angle, the points of one line pile up (sharpest histogram)
    let near_h: Vec<_> = pts.iter().filter(|p| (p.3 - angle).abs() <= 2.0).collect();
    let near_v: Vec<_> = pts.iter().filter(|p| (p.4 - angle).abs() <= 2.0).collect();
    let score = |a: f32| -> f64 {
        let (s, c) = a.to_radians().sin_cos();
        let piled = |set: &[&(f32, f32, f32, f32, f32)], proj: &dyn Fn(f32, f32) -> f32| {
            if set.is_empty() {
                return 0.0;
            }
            let ps: Vec<f32> = set.iter().map(|p| proj(p.0, p.1)).collect();
            let lo = ps.iter().cloned().fold(f32::MAX, f32::min);
            let mut count = vec![0.0f64; (ps.iter().cloned().fold(f32::MIN, f32::max) - lo) as usize + 1];
            for (p, q) in set.iter().zip(&ps) {
                count[(q - lo) as usize] += p.2 as f64;
            }
            count.iter().map(|v| v * v).sum::<f64>()
        };
        piled(&near_h, &|x, y| y * c - x * s) + piled(&near_v, &|x, y| x * c + y * s)
    };
    let best = |from: f32, step: f32, n: usize| (0..n).map(|k| from + k as f32 * step).fold((from, f64::MIN), |b, a| {
        let v = score(a);
        if v > b.1 { (a, v) } else { b }
    }).0;
    let coarse = best(angle - 2.0, 0.25, 17);
    let fine = best(coarse - 0.3, 0.05, 13);
    if fine.abs() > MAX_TILT { 0.0 } else { (fine * 10.0).round() / 10.0 }
}

fn pct_sorted(s: &[f32], p: f32) -> f32 {
    let x = p / 100.0 * (s.len().max(1) - 1) as f32;
    let i = x as usize;
    s.get(i).map_or(0.0, |&a| a + (s.get(i + 1).unwrap_or(&a) - a) * x.fract())
}

// ================================================================ guides

type Line = (Vec<Pos2>, bool);

/// Cut the largest square off the rectangle, again and again: (direction, square (x, y, side), rest before the cut).
fn subdivide(w: f32, h: f32) -> Vec<(usize, (f32, f32, f32), (f32, f32, f32, f32))> {
    let mut r = (0.0, 0.0, w, h);
    let mut cuts = Vec::new();
    for i in 0..12 {
        let (x, y, rw, rh) = r;
        let s = rw.min(rh);
        if s < 1.5 {
            break;
        }
        let d = i % 4;
        let (sq, rest) = match d {
            0 => ((x, y, s), (x + s, y, rw - s, rh)),
            1 => ((x, y, s), (x, y + s, rw, rh - s)),
            2 => ((x + rw - s, y, s), (x, y, rw - s, rh)),
            _ => ((x, y + rh - s, s), (x, y, rw, rh - s)),
        };
        cuts.push((d, sq, r));
        r = rest;
    }
    cuts
}

fn cut_lines(cuts: &[(usize, (f32, f32, f32), (f32, f32, f32, f32))], faint: bool) -> Vec<Line> {
    cuts.iter().map(|&(d, (sx, sy, s), (rx, ry, rw, rh))| {
        let l = match d {
            0 => vec![pos2(sx + s, ry), pos2(sx + s, ry + rh)],
            1 => vec![pos2(rx, sy + s), pos2(rx + rw, sy + s)],
            2 => vec![pos2(sx, ry), pos2(sx, ry + rh)],
            _ => vec![pos2(rx, sy), pos2(rx + rw, sy)],
        };
        (l, faint)
    }).collect()
}

/// Mirror the whole set to start from another corner.
fn oriented(mut lines: Vec<Line>, w: f32, h: f32, variant: u8) -> Vec<Line> {
    let (mx, my) = (matches!(variant, 1 | 2), matches!(variant, 2 | 3));
    for p in lines.iter_mut().flat_map(|l| l.0.iter_mut()) {
        if mx {
            p.x = w - p.x;
        }
        if my {
            p.y = h - p.y;
        }
    }
    lines
}

/// The guide's lines in a w×h box (box coordinates); `bool` = faint.
fn guide_lines(kind: usize, w: f32, h: f32, variant: u8) -> Vec<Line> {
    if w < 4.0 || h < 4.0 {
        return Vec::new();
    }
    let seg = |a: (f32, f32), b: (f32, f32)| (vec![pos2(a.0, a.1), pos2(b.0, b.1)], false);
    match kind {
        1 => [1.0 / 3.0, 2.0 / 3.0].iter().flat_map(|t| [seg((w * t, 0.0), (w * t, h)), seg((0.0, h * t), (w, h * t))]).collect(),
        2 => oriented(cut_lines(&subdivide(w, h), false), w, h, variant),
        3 => {
            // a quarter arc in each square, all clockwise, so neighbours join smoothly
            let cuts = subdivide(w, h);
            let mut path = Vec::new();
            for &(d, (sx, sy, s), _) in &cuts {
                let (center, start) = match d {
                    0 => (pos2(sx + s, sy + s), 180.0f32),
                    1 => (pos2(sx, sy + s), 90.0),
                    2 => (pos2(sx, sy), 0.0),
                    _ => (pos2(sx + s, sy), 270.0),
                };
                for k in 0..=16 {
                    let a = (start - 90.0 * k as f32 / 16.0).to_radians();
                    path.push(center + vec2(a.cos(), -a.sin()) * s);
                }
            }
            let mut lines = cut_lines(&cuts, true);
            lines.push((path, false));
            oriented(lines, w, h, variant)
        }
        4 => {
            let flip = variant % 2 == 1;
            let ((ax, ay), (bx, by)) = if flip { ((w, 0.0), (0.0, h)) } else { ((0.0, 0.0), (w, h)) };
            let (dx, dy) = (bx - ax, by - ay);
            let len2 = dx * dx + dy * dy;
            let corners = if flip { [(0.0, 0.0), (w, h)] } else { [(w, 0.0), (0.0, h)] };
            let mut lines = vec![seg((ax, ay), (bx, by))];
            for (cx, cy) in corners {
                let t = ((cx - ax) * dx + (cy - ay) * dy) / len2;
                lines.push(seg((cx, cy), (ax + dx * t, ay + dy * t)));
            }
            lines
        }
        5 => {
            let d = w.max(h);
            vec![seg((0.0, 0.0), (d, d)), seg((w, 0.0), (w - d, d)), seg((0.0, h), (d, h - d)), seg((w, h), (w - d, h - d))]
        }
        6 => {
            let cols = 6;
            let rows = ((cols as f32 * h / w).round() as usize).max(3);
            let mut lines: Vec<Line> = (1..cols).map(|i| (vec![pos2(w * i as f32 / cols as f32, 0.0), pos2(w * i as f32 / cols as f32, h)], true)).collect();
            lines.extend((1..rows).map(|i| (vec![pos2(0.0, h * i as f32 / rows as f32), pos2(w, h * i as f32 / rows as f32)], true)));
            lines
        }
        7 => vec![seg((w / 2.0, 0.0), (w / 2.0, h)), seg((0.0, h / 2.0), (w, h / 2.0))],
        _ => Vec::new(),
    }
}

// ================================================================ the tool

/// Which edges a drag moves: west, east, north, south (none = the whole box).
type Edges = [bool; 4];

struct Drag {
    edges: Edges,
    start: Pos2,
    base: Rect,
    frame: Rect,
    aspect: Option<f32>,
}

pub struct Crop {
    /// whole turns (0, 90, 180, 270) and the fine angle, kept apart
    turn: i32,
    fine: f32,
    flip_h: bool,
    flip_v: bool,
    bg: Color32,
    aspect: usize,
    portrait: bool,
    auto_inner: bool,
    guide: usize,
    variant: u8,
    scale: usize,
    /// 0..1 of the work canvas
    crop: Rect,
    /// the full-size photo
    size: Vec2,
    version: u64,
    tex: Tex,
    drag: Option<Drag>,
    /// (picture version, fine angle, then crop)
    tilt: Latest<(u64, f32, bool)>,
    note: String,
    /// show only the result: no dimming, guides or handles
    preview: bool,
}

impl Default for Crop {
    fn default() -> Self {
        Crop {
            turn: 0,
            fine: 0.0,
            flip_h: false,
            flip_v: false,
            bg: Color32::BLACK,
            aspect: 0,
            portrait: false,
            auto_inner: true,
            guide: 1,
            variant: 0,
            scale: 0,
            crop: Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
            size: vec2(1.0, 1.0),
            version: 0,
            tex: Tex::default(),
            drag: None,
            tilt: Latest::default(),
            note: String::new(),
            preview: false,
        }
    }
}

impl Crop {
    fn rotate(&self) -> f32 {
        self.turn as f32 + self.fine
    }

    fn work(&self) -> Vec2 {
        let (w, h) = rotated_size(self.size.x, self.size.y, self.rotate());
        vec2(w, h)
    }

    fn aspect_value(&self) -> Option<f32> {
        let a = ASPECTS[self.aspect].0;
        let r = if a == 0.0 {
            return None;
        } else if a < 0.0 {
            self.size.x / self.size.y
        } else {
            a
        };
        Some(if self.portrait { 1.0 / r } else { r })
    }

    /// The part of the work canvas without blank corners.
    fn inner_box(&self) -> Rect {
        let work = self.work();
        let (iw, ih) = largest_inner_rect(self.size.x, self.size.y, self.rotate());
        let size = vec2((iw / work.x).clamp(0.05, 1.0), (ih / work.y).clamp(0.05, 1.0));
        Rect::from_center_size(pos2(0.5, 0.5), size)
    }

    fn reset_crop(&mut self) {
        let limit = if self.auto_inner { self.inner_box() } else { Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)) };
        self.crop = fit_crop(self.work().x, self.work().y, self.aspect_value(), limit);
    }

    fn snap_inside(&mut self) {
        self.crop = fit_crop(self.work().x, self.work().y, self.aspect_value(), self.inner_box());
    }

    /// After the canvas' shape changed (any fine angle does), put the locked aspect back.
    fn refit_crop(&mut self) {
        if self.auto_inner {
            return self.snap_inside();
        }
        let Some(aspect) = self.aspect_value() else { return };
        let (work, c) = (self.work(), self.crop);
        let mut wpx = c.width() * work.x;
        let mut hpx = wpx / aspect;
        if hpx > work.y {
            hpx = work.y;
            wpx = hpx * aspect;
        }
        if wpx > work.x {
            wpx = work.x;
            hpx = wpx / aspect;
        }
        let (w, h) = (wpx / work.x, hpx / work.y);
        let min = pos2((c.center().x - w / 2.0).clamp(0.0, 1.0 - w), (c.center().y - h / 2.0).clamp(0.0, 1.0 - h));
        self.crop = Rect::from_min_size(min, vec2(w, h));
    }

    fn turn_by(&mut self, delta: i32) {
        self.turn = (self.turn + delta).rem_euclid(360);
        self.reset_crop();
    }

    fn auto(&mut self, ctx: &egui::Context, src: &Source, crop: bool) {
        let (img, v, turn, fh, fv) = (src.preview.clone(), src.version, self.turn, self.flip_h, self.flip_v);
        self.note = "分析中…".into();
        self.tilt.request(ctx, move || {
            let mut m = (*img).clone();
            if fh {
                imageops::flip_horizontal_in_place(&mut m);
            }
            if fv {
                imageops::flip_vertical_in_place(&mut m);
            }
            let m = match turn {
                90 => imageops::rotate90(&m),
                180 => imageops::rotate180(&m),
                270 => imageops::rotate270(&m),
                _ => m,
            };
            (v, -detect_tilt(&m), crop)
        });
    }

    fn handles(&self, r: Rect) -> Vec<(Edges, Pos2)> {
        let mut h = vec![
            ([true, false, true, false], r.left_top()),
            ([false, true, true, false], r.right_top()),
            ([false, true, false, true], r.right_bottom()),
            ([true, false, false, true], r.left_bottom()),
        ];
        // with a locked aspect only the corners resize
        if self.aspect_value().is_none() {
            h.extend([
                ([false, false, true, false], r.center_top()),
                ([false, false, false, true], r.center_bottom()),
                ([true, false, false, false], r.left_center()),
                ([false, true, false, false], r.right_center()),
            ]);
        }
        h
    }

    fn hit(&self, r: Rect, p: Pos2) -> Option<Edges> {
        self.handles(r).into_iter().find(|(_, q)| (p.x - q.x).abs() + (p.y - q.y).abs() <= HANDLE + 4.0).map(|h| h.0).or(r.contains(p).then_some([false; 4]))
    }

    fn output_size(&self) -> (f32, f32) {
        let (work, k) = (self.work(), SCALES[self.scale].0);
        ((self.crop.width() * work.x * k).round(), (self.crop.height() * work.y * k).round())
    }
}

/// With a locked aspect the opposite corner stays put and the box shrinks as a
/// whole at the border instead of changing shape. Screen pixels in, 0..1 out.
fn resize_box(edges: Edges, d: Vec2, b: Rect, aspect: Option<f32>, pw: f32, ph: f32) -> Rect {
    let [west, east, north, south] = edges;
    let (mut l, mut t, mut r, mut bt) = (b.left() * pw, b.top() * ph, b.right() * pw, b.bottom() * ph);
    if let Some(aspect) = aspect {
        let (ax, ay) = (if west { r } else { l }, if north { bt } else { t });
        let px = ((if west { l } else { r }) + d.x).clamp(0.0, pw);
        let max_w = if west { ax } else { pw - ax };
        let max_h = if north { ay } else { ph - ay };
        let w = (px - ax).abs().max(MIN_PX).min(max_w.min(max_h * aspect));
        let h = w / aspect;
        (l, r) = if west { (ax - w, ax) } else { (ax, ax + w) };
        (t, bt) = if north { (ay - h, ay) } else { (ay, ay + h) };
    } else {
        if west {
            l = (l + d.x).clamp(0.0, r - MIN_PX);
        }
        if east {
            r = (r + d.x).clamp(l + MIN_PX, pw);
        }
        if north {
            t = (t + d.y).clamp(0.0, bt - MIN_PX);
        }
        if south {
            bt = (bt + d.y).clamp(t + MIN_PX, ph);
        }
    }
    Rect::from_min_max(pos2(l / pw, t / ph), pos2(r / pw, bt / ph))
}

fn cursor_for(edges: Edges) -> egui::CursorIcon {
    use egui::CursorIcon::*;
    match edges {
        [false, false, false, false] => Move,
        [true, false, true, false] | [false, true, false, true] => ResizeNwSe,
        [false, true, true, false] | [true, false, false, true] => ResizeNeSw,
        [true, false, false, false] | [false, true, false, false] => ResizeHorizontal,
        _ => ResizeVertical,
    }
}

/// A thin white line with a dark under-stroke: readable on any photo.
fn overlay_line(painter: &egui::Painter, points: Vec<Pos2>, faint: bool) {
    let (dark, light) = if faint { (70, 120) } else { (120, 230) };
    painter.add(Shape::line(points.clone(), Stroke::new(3.0, Color32::from_black_alpha(dark))));
    painter.add(Shape::line(points, Stroke::new(1.2, Color32::from_white_alpha(light))));
}

fn labeled(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        theme::name_cell(ui, 84.0, label, egui::Sense::hover());
        add(ui);
    });
}

impl Tool for Crop {
    fn title(&self) -> &'static str {
        "裁切旋轉"
    }

    fn suffix(&self) -> &'static str {
        "crop"
    }

    fn load(&mut self, ctx: &egui::Context, src: &Source) {
        self.tex.set(ctx, "crop-preview", &src.preview);
        self.size = vec2(src.image.width() as f32, src.image.height() as f32);
        self.version = src.version;
        (self.turn, self.fine) = (0, 0.0);
        self.drag = None;
        self.note.clear();
        self.reset_crop();
    }

    fn panel(&mut self, ui: &mut Ui, src: &Source) {
        let ctx = ui.ctx().clone();
        if let Some((v, fine, crop)) = self.tilt.poll() {
            if v == self.version {
                self.fine = fine.clamp(-45.0, 45.0);
                if crop {
                    // no subject detection here: the largest box of the aspect, centred, without blank corners
                    let aspect = self.aspect_value().unwrap_or(if self.turn % 180 != 0 { self.size.y / self.size.x } else { self.size.x / self.size.y });
                    self.crop = fit_crop(self.work().x, self.work().y, Some(aspect), self.inner_box());
                    self.note = if self.fine.abs() >= 0.05 { format!("已自動裁切（拉直 {:+.1}°）", self.fine) } else { "已自動裁切".into() };
                } else {
                    self.reset_crop();
                    self.note = if self.fine.abs() >= 0.05 { format!("已拉直 {:+.1}°", self.fine) } else { "照片已經是正的".into() };
                }
            }
        }

        section(ui, "旋轉");
        if slider(ui, "旋轉微調", &mut self.fine, -45.0..=45.0, 0.0).changed() {
            self.refit_crop();
        }
        // one grid: the name column, then equal cells filling the rest
        labeled(ui, "轉向", |ui| {
            let w = theme::cell_width(ui, 5);
            if theme::icon_cell(ui, w, "rotate_left", "向左 90°", true, false).clicked() {
                self.turn_by(-90);
            }
            if theme::icon_cell(ui, w, "rotate_right", "向右 90°", true, false).clicked() {
                self.turn_by(90);
            }
            if theme::icon_cell(ui, w, "flip_h", "水平翻轉", true, self.flip_h).clicked() {
                self.flip_h = !self.flip_h;
            }
            if theme::icon_cell(ui, w, "flip_v", "垂直翻轉", true, self.flip_v).clicked() {
                self.flip_v = !self.flip_v;
            }
            if theme::icon_cell(ui, w, "reset", "角度歸零", true, false).clicked() {
                (self.turn, self.fine) = (0, 0.0);
                self.reset_crop();
            }
        });
        labeled(ui, "自動", |ui| {
            let w = theme::cell_width(ui, 2);
            let busy = self.tilt.busy();
            let r = theme::icon_button(ui, !busy, egui::Button::new(theme::with_icon_room("拉直")).min_size(vec2(w, theme::ROW)), "rotate_right", false);
            if r.on_hover_text("依畫面裡的水平、垂直線把照片轉正").clicked() {
                self.auto(&ctx, src, false);
            }
            let r = theme::icon_button(ui, !busy, theme::primary(theme::with_icon_room("裁切")).min_size(vec2(w, theme::ROW)), "crop", true);
            if r.on_hover_text("轉正、去掉留白，再照目前的比例挑最大的置中框").clicked() {
                self.auto(&ctx, src, true);
            }
        });

        section(ui, "裁切");
        labeled(ui, "比例", |ui| {
            let before = self.aspect;
            let seg = 2.0 * theme::ROW + 16.0;
            egui::ComboBox::from_id_salt("crop-aspect").width(ui.available_width() - seg - ui.spacing().item_spacing.x).selected_text(ASPECTS[self.aspect].1).show_ui(ui, |ui| {
                for (i, (_, l)) in ASPECTS.iter().enumerate() {
                    ui.selectable_value(&mut self.aspect, i, *l);
                }
            });
            let mut o = self.portrait as usize;
            let orient = ui.allocate_ui(vec2(seg, theme::ROW), |ui| theme::segmented(ui, &mut o, &["橫".to_string(), "直".to_string()], true)).inner;
            if orient.changed() || self.aspect != before {
                self.portrait = o == 1;
                self.reset_crop();
            }
        });
        labeled(ui, "裁切框", |ui| {
            let w = theme::cell_width(ui, 2);
            let r = ui.add(egui::Button::new("填滿").min_size(vec2(w, theme::ROW)));
            if r.on_hover_text("裁切框撐滿整張（含留白）").clicked() {
                self.auto_inner = false;
                self.reset_crop();
            }
            let r = ui.add(egui::Button::new("貼齊照片").min_size(vec2(w, theme::ROW)));
            if r.on_hover_text("把裁切框收進不含留白的範圍").clicked() {
                self.snap_inside();
            }
        });
        if theme::switch_row(ui, "自動避開留白", &mut self.auto_inner) && self.auto_inner {
            self.reset_crop();
        }
        labeled(ui, "底色", |ui| {
            let w = ui.available_width();
            theme::color_button(ui, &mut self.bg, egui::color_picker::Alpha::OnlyBlend, w).on_hover_text("轉了角度後四角留白的顏色；存成 PNG 時可以調成透明");
        });

        section(ui, "格線");
        labeled(ui, "格線", |ui| {
            egui::ComboBox::from_id_salt("crop-guide").width(ui.available_width() - theme::ROW - ui.spacing().item_spacing.x).selected_text(GUIDES[self.guide]).show_ui(ui, |ui| {
                for (i, l) in GUIDES.iter().enumerate() {
                    ui.selectable_value(&mut self.guide, i, *l);
                }
            });
            if theme::icon(ui, "rotate_right", "換方向", DIRECTIONAL.contains(&self.guide)).clicked() {
                self.variant = (self.variant + 1) % 4;
            }
        });

        section(ui, "尺寸");
        let labels: Vec<String> = SCALES.iter().map(|s| s.1.to_string()).collect();
        theme::segmented(ui, &mut self.scale, &labels, true);
        let (w, h) = self.output_size();
        let t = theme::t(ui);
        ui.label(egui::RichText::new(format!("輸出 {w} × {h} px · 比例 {:.3}", w / h.max(1.0))).color(t.secondary).size(12.0));
        // the line is always there, empty or not, so a note never moves what is below
        ui.add(egui::Label::new(egui::RichText::new(if self.note.is_empty() { " " } else { &self.note }).color(t.secondary).size(12.0)).truncate());
    }

    fn shown(&self) -> Option<&Tex> {
        Some(&self.tex)
    }

    fn stage(&mut self, ui: &mut Ui, rect: Rect, _src: &Source) {
        let Some(tex) = self.tex.get() else { return };
        let work = self.work();
        let mut frame = fit(work, rect.shrink(18.0));
        if self.preview {
            // place the canvas so the crop box, not the canvas, fills the stage
            let box_px = self.crop.size() * work;
            let shown = fit(box_px, rect.shrink(18.0));
            let k = shown.width() / box_px.x;
            frame = Rect::from_min_size(shown.min - self.crop.min.to_vec2() * work * k, work * k);
        }
        let cr = Rect::from_min_max(frame.lerp_inside(self.crop.min.to_vec2()), frame.lerp_inside(self.crop.max.to_vec2()));
        let painter = ui.painter().with_clip_rect(if self.preview { rect.intersect(cr) } else { rect });
        if self.bg.a() > 0 {
            painter.rect_filled(frame, 0, self.bg);
        }
        // the photo: a rotated, flipped quad on the work canvas
        let k = frame.width() / work.x;
        let (s, c) = self.rotate().to_radians().sin_cos();
        let (fx, fy) = (if self.flip_h { -1.0 } else { 1.0 }, if self.flip_v { -1.0 } else { 1.0 });
        let mut mesh = egui::Mesh::with_texture(tex.id());
        for (u, v) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)] {
            let (x, y) = ((u - 0.5) * self.size.x * fx, (v - 0.5) * self.size.y * fy);
            let p = frame.center() + vec2(x * c - y * s, x * s + y * c) * k;
            mesh.vertices.push(egui::epaint::Vertex { pos: p, uv: pos2(u, v), color: Color32::WHITE });
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(mesh);

        if self.preview {
            return;
        }
        // dim outside the box
        let dim = Color32::from_black_alpha(130);
        painter.rect_filled(Rect::from_x_y_ranges(frame.x_range(), frame.top()..=cr.top()), 0, dim);
        painter.rect_filled(Rect::from_x_y_ranges(frame.x_range(), cr.bottom()..=frame.bottom()), 0, dim);
        painter.rect_filled(Rect::from_x_y_ranges(frame.left()..=cr.left(), cr.y_range()), 0, dim);
        painter.rect_filled(Rect::from_x_y_ranges(cr.right()..=frame.right(), cr.y_range()), 0, dim);
        let guides = painter.with_clip_rect(cr);
        for (points, faint) in guide_lines(self.guide, cr.width(), cr.height(), self.variant) {
            overlay_line(&guides, points.into_iter().map(|p| cr.min + p.to_vec2()).collect(), faint);
        }
        painter.rect_stroke(cr, 0, Stroke::new(3.0, Color32::from_black_alpha(120)), egui::StrokeKind::Middle);
        painter.rect_stroke(cr, 0, Stroke::new(1.5, Color32::from_white_alpha(240)), egui::StrokeKind::Middle);
        for (_, p) in self.handles(cr) {
            let r = Rect::from_center_size(p, Vec2::splat(HANDLE + 1.0));
            painter.rect_filled(r, 0, Color32::WHITE);
            painter.rect_stroke(r, 0, Stroke::new(1.0, Color32::from_black_alpha(110)), egui::StrokeKind::Inside);
        }

        let resp = ui.interact(rect, egui::Id::NULL.with("crop-stage"), Sense::drag());
        if resp.drag_started() {
            if let Some(start) = ui.input(|i| i.pointer.press_origin()) {
                self.drag = self.hit(cr, start).map(|edges| Drag { edges, start, base: self.crop, frame, aspect: self.aspect_value() });
            }
        }
        match (&self.drag, resp.interact_pointer_pos()) {
            (Some(d), Some(p)) if resp.dragged() => {
                ui.ctx().set_cursor_icon(cursor_for(d.edges));
                let delta = p - d.start;
                self.crop = if d.edges == [false; 4] {
                    let (dx, dy) = (delta.x / d.frame.width(), delta.y / d.frame.height());
                    let min = pos2((d.base.left() + dx).clamp(0.0, 1.0 - d.base.width()), (d.base.top() + dy).clamp(0.0, 1.0 - d.base.height()));
                    Rect::from_min_size(min, d.base.size())
                } else {
                    resize_box(d.edges, delta, d.base, d.aspect, d.frame.width(), d.frame.height())
                };
            }
            _ => {
                if let Some(edges) = resp.hover_pos().and_then(|p| self.hit(cr, p)) {
                    ui.ctx().set_cursor_icon(cursor_for(edges));
                }
            }
        }
        if resp.drag_stopped() {
            self.drag = None;
        }
    }

    fn hud(&mut self, ui: &mut Ui) {
        if super::super::viewer::hud_toggle(ui, "crop", "預覽裁切結果", true, self.preview) {
            self.preview = !self.preview;
        }
    }

    fn job(&self, _src: &Source) -> Job {
        let (deg, flip, crop, scale) = (self.rotate(), (self.flip_h, self.flip_v), self.crop, SCALES[self.scale].0);
        let bg = self.bg.to_srgba_unmultiplied();
        Box::new(move |img, progress| {
            let small;
            let img = if scale < 1.0 {
                progress(0.05, "縮小");
                let (w, h) = (((img.width() as f32 * scale).round() as u32).max(1), ((img.height() as f32 * scale).round() as u32).max(1));
                small = imageops::resize(img, w, h, imageops::FilterType::Triangle);
                &small
            } else {
                img
            };
            progress(0.1, "旋轉、翻轉與裁切");
            render(img, deg, flip, bg, crop)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 1e-2 && (a.1 - b.1).abs() < 1e-2
    }

    #[test]
    fn geometry() {
        assert!(close(rotated_size(400.0, 300.0, 0.0), (400.0, 300.0)));
        assert!(close(rotated_size(400.0, 300.0, 90.0), (300.0, 400.0)));
        assert!(close(largest_inner_rect(400.0, 300.0, 0.0), (400.0, 300.0)));
        assert!(close(largest_inner_rect(400.0, 300.0, 90.0), (300.0, 400.0)));
        let s = 100.0 / 2f32.sqrt();
        assert!(close(largest_inner_rect(100.0, 100.0, 45.0), (s, s)));
        // a small tilt loses a little, and the inner rect stays inside the rotated photo
        let (iw, ih) = largest_inner_rect(400.0, 300.0, 5.0);
        assert!(iw < 400.0 && ih < 300.0 && iw > 330.0);
        let r = fit_crop(400.0, 300.0, Some(1.0), Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)));
        assert!((r.width() * 400.0 - 300.0).abs() < 1e-3 && (r.left() - 0.125).abs() < 1e-6);
    }

    #[test]
    fn turns_and_flips_are_exact() {
        let img = RgbaImage::from_fn(5, 3, |x, y| Rgba([(x * 40) as u8, (y * 80) as u8, 7, 255]));
        let all = Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0));
        assert_eq!(render(&img, 0.0, (false, false), [0; 4], all), img);
        assert_eq!(render(&img, 90.0, (false, false), [0; 4], all), imageops::rotate90(&img));
        assert_eq!(render(&img, 0.0, (true, false), [0; 4], all), imageops::flip_horizontal(&img));
        let half = Rect::from_min_max(Pos2::ZERO, pos2(0.4, 1.0));
        assert_eq!(render(&img, 0.0, (false, false), [0; 4], half), imageops::crop_imm(&img, 0, 0, 2, 3).to_image());
    }

    #[test]
    fn finds_a_tilt() {
        // stripes sloping down to the right by 3°
        let slope = 3f32.to_radians().tan();
        let img = RgbaImage::from_fn(600, 400, |x, y| {
            // smooth edges, not stair steps (those read as level lines)
            let v = (128.0 + 100.0 * ((y as f32 - x as f32 * slope) / 80.0 * std::f32::consts::TAU).sin()) as u8;
            Rgba([v, v, v, 255])
        });
        let a = detect_tilt(&img);
        assert!((a - 3.0).abs() <= 0.3, "{a}");
        assert_eq!(detect_tilt(&RgbaImage::from_pixel(300, 200, Rgba([90, 90, 90, 255]))), 0.0);
    }
}
