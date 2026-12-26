//! 主體遮罩: where the subject is, 0 (background) .. 1 (subject), at a small size.
//!
//! Quick estimate (no model), after the Python version:
//! 1. saliency: how far each pixel's colour is from the picture's mean (frequency-tuned) and
//!    from the colours along the border (the border is mostly background);
//! 2. nearness from the depth estimate, and a centre prior;
//! 3. Otsu threshold, softened, then snapped to the photo's edges with a guided filter.
//!
//! Or the optional U²-Net-p model, snapped to the edges the same way.

use super::blur::{Grid, estimate_depth, gauss, gray, guided, normalize, resize};
use crate::models;
use image::RgbaImage;
use rayon::prelude::*;

/// long edge of the mask
const EDGE: u32 = 512;

/// Opponent colour space: luminance and two colour axes, about perceptually even.
fn opponent(p: &[u8]) -> [f32; 3] {
    let [r, g, b] = [p[0], p[1], p[2]].map(|v| v as f32 / 255.0);
    [(r + g + b) / 3.0, (r - g) * 0.7, (r + g - 2.0 * b) * 0.4]
}

fn otsu(v: &[f32]) -> f32 {
    let mut hist = [0f64; 64];
    for &x in v {
        hist[((x.clamp(0.0, 1.0) * 63.0) as usize).min(63)] += 1.0;
    }
    let total: f64 = hist.iter().sum();
    let sum_all: f64 = hist.iter().enumerate().map(|(i, h)| i as f64 * h).sum();
    let (mut w0, mut sum0, mut best, mut at) = (0.0, 0.0, -1.0, 32usize);
    for (i, &h) in hist.iter().enumerate() {
        w0 += h;
        sum0 += i as f64 * h;
        let w1 = total - w0;
        if w0 == 0.0 || w1 == 0.0 {
            continue;
        }
        let (m0, m1) = (sum0 / w0, (sum_all - sum0) / w1);
        let between = w0 * w1 * (m0 - m1) * (m0 - m1);
        if between > best {
            (best, at) = (between, i);
        }
    }
    (at as f32 + 0.5) / 63.0
}

pub fn estimate(img: &RgbaImage) -> Grid {
    let small = crate::imaging::shrunk(img, EDGE);
    let (w, h) = (small.width() as usize, small.height() as usize);
    let lab: Vec<[f32; 3]> = small.as_raw().par_chunks(4).map(opponent).collect();
    // frequency-tuned: distance of a lightly blurred pixel from the mean colour
    let channel = |c: usize| gauss(&Grid { w, h, d: lab.iter().map(|p| p[c]).collect() }, 1.5);
    let blurred = [channel(0), channel(1), channel(2)];
    let mean = [0, 1, 2].map(|c| blurred[c].d.iter().sum::<f32>() / (w * h) as f32);
    let ft = Grid { w, h, d: (0..w * h).into_par_iter().map(|i| (0..3).map(|c| (blurred[c].d[i] - mean[c]).powi(2)).sum::<f32>().sqrt()).collect() };
    // border contrast: distance to the nearest of 48 colours sampled along the edge
    let border: Vec<[f32; 3]> = (0..48)
        .map(|k| {
            let t = k as f32 / 48.0 * 4.0;
            let (x, y) = match t as usize {
                0 => (t.fract() * (w - 1) as f32, 0.0),
                1 => ((w - 1) as f32, t.fract() * (h - 1) as f32),
                2 => ((1.0 - t.fract()) * (w - 1) as f32, (h - 1) as f32),
                _ => (0.0, (1.0 - t.fract()) * (h - 1) as f32),
            };
            let i = y as usize * w + x as usize;
            [blurred[0].d[i], blurred[1].d[i], blurred[2].d[i]]
        })
        .collect();
    let edge = Grid {
        w,
        h,
        d: (0..w * h)
            .into_par_iter()
            .map(|i| {
                let p = [blurred[0].d[i], blurred[1].d[i], blurred[2].d[i]];
                border.iter().map(|b| (0..3).map(|c| (p[c] - b[c]).powi(2)).sum::<f32>()).fold(f32::MAX, f32::min).sqrt()
            })
            .collect(),
    };
    let near = estimate_depth(&small).map(|d| 1.0 - d);
    let near = resize(&near, w, h);
    let (ft, edge) = (normalize(&ft, 1.0, 99.0), normalize(&edge, 1.0, 99.0));
    let center = Grid {
        w,
        h,
        d: (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32 / w as f32 - 0.5, (i / w) as f32 / h as f32 - 0.5);
                (1.0 - (x * x / 0.18 + y * y / 0.22)).max(0.0)
            })
            .collect(),
    };
    let score = Grid { w, h, d: (0..w * h).into_par_iter().map(|i| (0.35 * ft.d[i] + 0.4 * edge.d[i] + 0.25 * near.d[i]) * (0.4 + 0.6 * center.d[i])).collect() };
    let score = normalize(&gauss(&score, 2.0), 1.0, 99.0);
    let t = otsu(&score.d);
    let hard = score.map(|v| ((v - t) / 0.12 + 0.5).clamp(0.0, 1.0));
    refine(&hard, &small)
}

/// Snap a mask to the photo's edges.
fn refine(m: &Grid, img: &RgbaImage) -> Grid {
    let g = gray(img);
    let m = resize(m, g.w, g.h);
    guided(&g, &gauss(&m, 1.0), (g.w.max(g.h) / 100).max(2), 2e-3).map(|v| v.clamp(0.0, 1.0))
}

/// The subject with the chosen method; the error says why the AI was not used.
pub fn detect(img: &RgbaImage, use_ai: bool) -> (Grid, Option<String>) {
    if use_ai && models::ready(&models::SUBJECT) {
        match models::subject(img) {
            Ok((w, h, d)) => {
                let small = crate::imaging::shrunk(img, EDGE);
                return (refine(&Grid { w, h, d }, &small), None);
            }
            Err(e) => return (estimate(img), Some(e)),
        }
    }
    (estimate(img), None)
}

/// How much of the adjustment reaches each pixel. `mode` 1: the subject is protected (only the
/// background changes), 2: the background is. `shift` −100..100 grows the subject,
/// `feather` 0..100 softens the edge.
pub fn weight(subject: &Grid, mode: usize, shift: f32, feather: f32) -> Grid {
    let c = 0.5 - shift / 100.0 * 0.35;
    let half = 0.03 + feather / 100.0 * 0.25;
    let m = subject.map(|s| {
        let x = ((s - (c - half)) / (2.0 * half)).clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    });
    let m = if feather > 0.0 { gauss(&m, feather / 100.0 * subject.w.max(subject.h) as f32 / 80.0) } else { m };
    if mode == 1 { m.map(|v| 1.0 - v) } else { m }
}

/// `edited` where the weight is 1, `original` where it is 0 (same size images).
pub fn blend(original: &RgbaImage, edited: &mut RgbaImage, w: &Grid) {
    let (iw, ih) = (edited.width() as usize, edited.height() as usize);
    let (kx, ky) = (w.w as f32 / iw as f32, w.h as f32 / ih as f32);
    let src = original.as_raw();
    edited.par_chunks_mut(iw * 4).enumerate().for_each(|(y, row)| {
        for x in 0..iw {
            let a = w.sample((x as f32 + 0.5) * kx - 0.5, (y as f32 + 0.5) * ky - 0.5);
            let i = x * 4;
            for c in 0..3 {
                let o = src[(y * iw) * 4 + i + c] as f32;
                row[i + c] = (o + (row[i + c] as f32 - o) * a).round() as u8;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_a_bright_centre_on_a_plain_background() {
        let img = RgbaImage::from_fn(200, 150, |x, y| {
            let d = ((x as f32 - 100.0).powi(2) + (y as f32 - 75.0).powi(2)).sqrt();
            if d < 35.0 { image::Rgba([230, 60, 40, 255]) } else { image::Rgba([60, 90, 70, 255]) }
        });
        let m = estimate(&img);
        let at = |fx: f32, fy: f32| m.sample(fx * (m.w - 1) as f32, fy * (m.h - 1) as f32);
        assert!(at(0.5, 0.5) > 0.6, "centre {}", at(0.5, 0.5));
        assert!(at(0.05, 0.05) < 0.3, "corner {}", at(0.05, 0.05));
    }

    #[test]
    fn weight_modes_are_opposite_and_blend_keeps_protected_pixels() {
        let s = Grid { w: 2, h: 1, d: vec![0.0, 1.0] };
        let (a, b) = (weight(&s, 1, 0.0, 0.0), weight(&s, 2, 0.0, 0.0));
        assert!(a.d[0] > 0.99 && a.d[1] < 0.01 && b.d[0] < 0.01 && b.d[1] > 0.99);
        let orig = RgbaImage::from_pixel(2, 1, image::Rgba([10, 10, 10, 255]));
        let mut edit = RgbaImage::from_pixel(2, 1, image::Rgba([200, 200, 200, 255]));
        blend(&orig, &mut edit, &a);
        assert_eq!((edit.get_pixel(0, 0)[0], edit.get_pixel(1, 0)[0]), (200, 10));
    }
}
