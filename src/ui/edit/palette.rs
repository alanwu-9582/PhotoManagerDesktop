//! 照片色卡: the photo's representative colours laid out as a postcard.
//!
//! Colours come from median cut (stable: the same photo always gives the same
//! set), optionally snapped to multiples of 16, with look-alikes merged by
//! redmean distance. The card is drawn at its output size (1080 wide); the
//! swatch panel can be dragged (it snaps to centre / top / middle / bottom),
//! the photo dragged and wheel-zoomed inside its box.

use super::frame::draw::{Anchor, Ink, Rgba, Shape, fill, fill_with, luminance, paste, rgba, stroke};
use super::{Job, Latest, Source, Tex, Tool, section, show_fitted};
use crate::ui::theme;
use eframe::egui::{self, FontDefinitions, FontFamily, Pos2, Rect, Ui, Vec2, pos2, vec2};
use image::RgbaImage;
use image::imageops::{self, FilterType};

const SIZES: [(&str, u32, u32); 4] = [("4:5", 1080, 1350), ("3:4", 1080, 1440), ("1:1", 1080, 1080), ("9:16", 1080, 1920)];
const LAYOUTS: [&str; 3] = ["玻璃色卡", "標題留白", "底部色條"];
const GLASS: usize = 0;
const CAPTION: usize = 1;
const STRIP: usize = 2;
const COUNTS: [usize; 4] = [4, 5, 6, 8];
/// background: 0 auto, 1 light, 2 dark, 3 none (the photo bleeds)
const BG_NONE: usize = 3;

// ---------------------------------------------------------------- colours

const SAMPLE_EDGE: u32 = 160;
const MAX_SAMPLES: usize = 24000;
const MERGE_DISTANCE: f32 = 48.0;

#[derive(Clone, Debug, PartialEq)]
pub struct Swatch {
    pub rgb: [u8; 3],
    pub hex: String,
}

fn swatch(rgb: [u8; 3]) -> Swatch {
    Swatch { rgb, hex: format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]) }
}

/// Each channel to a multiple of 16, so codes read like #B06040.
fn snap(c: [u8; 3]) -> [u8; 3] {
    c.map(|v| ((v as f32 / 16.0).round_ties_even().min(15.0) * 16.0) as u8)
}

/// Squared redmean distance: cheap, and closer to the eye than plain RGB.
fn distance2(a: [f32; 3], b: [f32; 3]) -> f32 {
    let rmean = (a[0] + b[0]) / 2.0;
    let (dr, dg, db) = (a[0] - b[0], a[1] - b[1], a[2] - b[2]);
    (2.0 + rmean / 256.0) * dr * dr + 4.0 * dg * dg + (2.0 + (255.0 - rmean) / 256.0) * db * db
}

fn f3(c: [u8; 3]) -> [f32; 3] {
    c.map(|v| v as f32)
}

/// Pixels of a nearest-neighbour thumbnail (smoothing would invent colours the photo does not have).
fn sample(img: &RgbaImage) -> Vec<[f32; 3]> {
    let k = (SAMPLE_EDGE as f32 / img.width().max(img.height()) as f32).min(1.0);
    let small = imageops::resize(img, ((img.width() as f32 * k).round() as u32).max(1), ((img.height() as f32 * k).round() as u32).max(1), FilterType::Nearest);
    let stride = (small.len() / 4 / MAX_SAMPLES).max(1);
    // odd step, so it does not fall in step with a pattern
    let step = if stride % 2 == 0 { stride + 1 } else { stride };
    small.pixels().step_by(step).filter(|p| p.0[3] >= 128).map(|p| [p.0[0] as f32, p.0[1] as f32, p.0[2] as f32]).collect()
}

/// The widest axis of a box and its span.
fn widest(b: &[[f32; 3]]) -> (usize, f32) {
    if b.is_empty() {
        return (0, 0.0);
    }
    let span = |a: usize| b.iter().map(|p| p[a]).fold(f32::MIN, f32::max) - b.iter().map(|p| p[a]).fold(f32::MAX, f32::min);
    (0..3).map(|a| (a, span(a))).fold((0, -1.0), |best, s| if s.1 > best.1 { s } else { best })
}

/// Split the box that is both big and varied along its widest axis, until `wanted` boxes.
fn median_cut(pixels: Vec<[f32; 3]>, wanted: usize) -> Vec<Vec<[f32; 3]>> {
    let mut boxes = vec![pixels];
    let mut meta = vec![widest(&boxes[0])];
    while boxes.len() < wanted {
        let mut best = None;
        let mut best_score = 0.0;
        for (i, b) in boxes.iter().enumerate() {
            let score = meta[i].1 * b.len() as f32;
            if b.len() >= 2 && meta[i].1 > 0.0 && score > best_score {
                (best, best_score) = (Some(i), score);
            }
        }
        let Some(i) = best else { break };
        let axis = meta[i].0;
        boxes[i].sort_by(|a, b| a[axis].total_cmp(&b[axis]));
        let half = boxes[i].len() / 2;
        let upper = boxes[i].split_off(half);
        meta[i] = widest(&boxes[i]);
        meta.insert(i + 1, widest(&upper));
        boxes.insert(i + 1, upper);
    }
    boxes
}

/// Up to `count` representative colours, the most common first.
pub fn extract(img: &RgbaImage, count: usize, snapped: bool) -> Vec<Swatch> {
    let pixels = sample(img);
    if pixels.is_empty() {
        return vec![];
    }
    let mut candidates: Vec<([u8; 3], usize)> = median_cut(pixels.clone(), count * 4)
        .into_iter()
        .filter(|b| !b.is_empty())
        .map(|b| {
            let n = b.len() as f32;
            let sum = b.iter().fold([0.0f32; 3], |s, p| [s[0] + p[0], s[1] + p[1], s[2] + p[2]]);
            (sum.map(|v| (v / n).round_ties_even() as u8), b.len())
        })
        .collect();
    candidates.sort_by(|a, b| b.1.cmp(&a.1));
    // relax the threshold step by step: distinct colours first, settle only if there are not enough
    let mut picked: Vec<[u8; 3]> = vec![];
    for threshold in [MERGE_DISTANCE, MERGE_DISTANCE / 2.0, MERGE_DISTANCE / 4.0, 0.0] {
        picked.clear();
        for &(c, _) in &candidates {
            let rgb = if snapped { snap(c) } else { c };
            if picked.iter().any(|p| distance2(f3(*p), f3(rgb)) <= threshold * threshold) {
                continue;
            }
            picked.push(rgb);
            if picked.len() == count {
                break;
            }
        }
        if picked.len() == count {
            break;
        }
    }
    // the real share: every sampled pixel goes to its nearest picked colour
    let mut counts = vec![0usize; picked.len()];
    for p in &pixels {
        let nearest = (0..picked.len()).min_by(|&a, &b| distance2(*p, f3(picked[a])).total_cmp(&distance2(*p, f3(picked[b])))).unwrap_or(0);
        counts[nearest] += 1;
    }
    let mut order: Vec<usize> = (0..picked.len()).collect();
    order.sort_by(|&a, &b| counts[b].cmp(&counts[a]));
    order.into_iter().map(|i| swatch(picked[i])).collect()
}

fn contrast(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    (la.max(lb) + 0.05) / (la.min(lb) + 0.05)
}

/// Towards white (`amount` > 0) or black.
fn shade(c: [u8; 3], amount: f32) -> [u8; 3] {
    let target = if amount >= 0.0 { 255.0 } else { 0.0 };
    c.map(|v| (v as f32 + (target - v as f32) * amount.abs()).round() as u8)
}

fn background_color(colors: &[Swatch], mode: usize) -> [u8; 3] {
    let by_lum = |a: &&Swatch, b: &&Swatch| luminance(a.rgb).total_cmp(&luminance(b.rgb));
    match mode {
        _ if colors.is_empty() => [224; 3],
        1 => colors.iter().max_by(by_lum).map(|c| c.rgb).unwrap_or([224; 3]),
        2 => colors.iter().min_by(by_lum).map(|c| c.rgb).unwrap_or([224; 3]),
        _ => colors[0].rgb,
    }
}

/// The palette colour that reads best on `base`, or near-black / near-white.
fn readable_on(colors: &[Swatch], base: [u8; 3]) -> [u8; 3] {
    let best = colors.iter().map(|c| (c.rgb, contrast(c.rgb, base))).fold(([0; 3], 0.0), |a, b| if b.1 > a.1 { b } else { a });
    if best.1 >= 4.0 {
        best.0
    } else if luminance(base) > 0.4 {
        [32; 3]
    } else {
        [240; 3]
    }
}

// ---------------------------------------------------------------- layout

/// The settings a render needs.
#[derive(Clone)]
struct Card {
    layout: usize,
    size: usize,
    count: usize,
    snap: bool,
    background: usize,
    title: String,
    subtitle: String,
    /// the panel's centre relative to the card; None = bottom centre
    panel: Option<Pos2>,
    /// -1..1 of the photo's slack
    pan: Vec2,
    zoom: f32,
    colors: Vec<Swatch>,
}

impl Default for Card {
    fn default() -> Self {
        Card { layout: GLASS, size: 0, count: 2, snap: false, background: 0, title: String::new(), subtitle: String::new(), panel: None, pan: Vec2::ZERO, zoom: 1.0, colors: vec![] }
    }
}

/// `v` within lo..hi, hi winning when they cross.
fn clamp(v: f32, lo: f32, hi: f32) -> f32 {
    v.max(lo).min(hi)
}

struct Panel {
    rect: Rect,
    pad_x: f32,
    pad_y: f32,
    cols: usize,
    cell: f32,
    circle: f32,
    label: f32,
    label_gap: f32,
    row_gap: f32,
    row_h: f32,
}

struct Geo {
    w: f32,
    h: f32,
    bleed: bool,
    card: Rect,
    radius: f32,
    panel: Option<Panel>,
    photo: Rect,
}

fn panel_metrics(card: Rect, count: usize) -> Panel {
    let w = card.width() * 0.888;
    let pad_x = w * 0.025;
    let cols = match count {
        0..=3 => count.max(1),
        4 => 2,
        5 | 6 => 3,
        _ => 4,
    };
    let rows = count.div_ceil(cols).max(1);
    let cell = (w - pad_x * 2.0) / cols as f32;
    let circle = cell * 0.5;
    let (label, label_gap, row_gap, pad_y) = (circle * 0.21, circle * 0.31, circle * 0.2, circle * 0.26);
    let row_h = circle + label_gap + label;
    let h = pad_y * 2.0 + rows as f32 * row_h + (rows - 1) as f32 * row_gap;
    Panel { rect: Rect::from_min_size(Pos2::ZERO, vec2(w, h)), pad_x, pad_y, cols, cell, circle, label, label_gap, row_gap, row_h }
}

fn panel_margin(card: Rect) -> f32 {
    card.width() * 0.045
}

fn geometry(c: &Card) -> Geo {
    let (_, w, h) = SIZES[c.size];
    let (w, h) = (w as f32, h as f32);
    let bleed = c.background == BG_NONE;
    let pad = if bleed { 0.0 } else { w * 0.042 };
    let card = Rect::from_min_max(pos2(pad, pad), pos2(w - pad, h - pad));
    let panel = (c.layout == GLASS).then(|| {
        let mut p = panel_metrics(card, c.colors.len());
        let size = p.rect.size();
        let cx = c.panel.map_or(card.center().x, |at| card.left() + at.x * card.width());
        let cy = c.panel.map_or(card.bottom() - panel_margin(card) - size.y / 2.0, |at| card.top() + at.y * card.height());
        let min = pos2(clamp(cx - size.x / 2.0, card.left(), card.right() - size.x), clamp(cy - size.y / 2.0, card.top(), card.bottom() - size.y));
        p.rect = Rect::from_min_size(min, size);
        p
    });
    let photo = match c.layout {
        CAPTION => Rect::from_min_max(pos2(card.left(), card.top() + card.height() * 0.45), card.max),
        STRIP => Rect::from_min_size(card.min, vec2(card.width(), card.height() * 0.875)),
        _ => card,
    };
    Geo { w, h, bleed, card, radius: if bleed { 0.0 } else { w * 0.032 }, panel, photo }
}

/// How far the cover-fitted photo overhangs `box_` on each side, and its drawn size.
fn slack(img: [u32; 2], box_: Rect, zoom: f32) -> (Vec2, Vec2) {
    if img[0] == 0 || img[1] == 0 {
        return (Vec2::ZERO, Vec2::ZERO);
    }
    let size = vec2(img[0] as f32, img[1] as f32);
    let scale = (box_.width() / size.x).max(box_.height() / size.y) * zoom.max(1.0);
    let drawn = size * scale;
    ((drawn - box_.size()) / 2.0, drawn)
}

/// Snap the dragged panel centre to the horizontal centre and to top / middle / bottom.
/// Returns the centre relative to the card and the guides hit (vertical?, at).
fn snap_panel(c: &Card, center: Pos2) -> (Pos2, Vec<(bool, f32)>) {
    let g = geometry(c);
    let (card, Some(panel)) = (g.card, g.panel) else { return (c.panel.unwrap_or(pos2(0.5, 0.5)), vec![]) };
    let margin = panel_margin(card);
    let tol = g.w * 0.018;
    let mut guides = vec![];
    let mut stick = |v: f32, targets: &[f32], vertical: bool| {
        let hit = targets.iter().copied().filter(|t| (v - t).abs() < tol).min_by(|a, b| (v - a).abs().total_cmp(&(v - b).abs()));
        if let Some(t) = hit {
            guides.push((vertical, t));
        }
        hit.unwrap_or(v)
    };
    let half = panel.rect.height() / 2.0;
    let cx = stick(center.x, &[card.center().x], true);
    let cy = stick(center.y, &[card.top() + margin + half, card.center().y, card.bottom() - margin - half], false);
    (pos2(((cx - card.left()) / card.width()).clamp(0.0, 1.0), ((cy - card.top()) / card.height()).clamp(0.0, 1.0)), guides)
}

// ---------------------------------------------------------------- drawing

/// The photo cover-fitted into `box_`, panned and zoomed, inside `clip`.
fn draw_cover(canvas: &mut RgbaImage, img: &RgbaImage, box_: Rect, pan: Vec2, zoom: f32, clip: &[Shape]) {
    let (s, drawn) = slack([img.width(), img.height()], box_, zoom);
    if drawn.x <= 0.0 {
        return;
    }
    let scale = drawn.x / img.width() as f32;
    let origin = box_.min - s + vec2(pan.x.clamp(-1.0, 1.0) * s.x, pan.y.clamp(-1.0, 1.0) * s.y);
    // resize only the visible part (one source pixel extra so the edges stay covered)
    let u0 = (((box_.left() - origin.x) / scale).floor() - 1.0).max(0.0) as u32;
    let v0 = (((box_.top() - origin.y) / scale).floor() - 1.0).max(0.0) as u32;
    let u1 = ((((box_.right() - origin.x) / scale).ceil() + 1.0) as u32).min(img.width());
    let v1 = ((((box_.bottom() - origin.y) / scale).ceil() + 1.0) as u32).min(img.height());
    if u1 <= u0 || v1 <= v0 {
        return;
    }
    let part = imageops::crop_imm(img, u0, v0, u1 - u0, v1 - v0).to_image();
    let sized = imageops::resize(&part, (((u1 - u0) as f32 * scale).round() as u32).max(1), (((v1 - v0) as f32 * scale).round() as u32).max(1), FilterType::Triangle);
    paste(canvas, &sized, (origin.x + u0 as f32 * scale).round() as i64, (origin.y + v0 as f32 * scale).round() as i64, clip);
}

/// Frosted glass: blur what is already under `rect`, add a sheen and a rim.
fn frost(canvas: &mut RgbaImage, rect: Rect, radius: f32, sigma: f32) {
    let (alpha, rim) = (0.18, 0.5);
    let grab = (sigma * 1.5).ceil();
    let x0 = (rect.left() - grab).floor().max(0.0) as u32;
    let y0 = (rect.top() - grab).floor().max(0.0) as u32;
    let x1 = ((rect.right() + grab).ceil() as u32).min(canvas.width());
    let y1 = ((rect.bottom() + grab).ceil() as u32).min(canvas.height());
    if x1 < x0 + 2 || y1 < y0 + 2 {
        return;
    }
    let (w, h) = (x1 - x0, y1 - y0);
    let shrink = (sigma / 6.0).round().clamp(1.0, 8.0);
    let part = imageops::crop_imm(canvas, x0, y0, w, h).to_image();
    let small = imageops::resize(&part, ((w as f32 / shrink).round() as u32).max(2), ((h as f32 / shrink).round() as u32).max(2), FilterType::Triangle);
    let blurred = imageops::resize(&imageops::fast_blur(&small, sigma / shrink), w, h, FilterType::Triangle);
    let shape = Shape::new(rect, radius);
    paste(canvas, &blurred, x0 as i64, y0 as i64, &[shape]);
    fill_with(canvas, &[shape], |_, y| {
        let t = ((y as f32 - rect.top()) / rect.height()).clamp(0.0, 1.0);
        let a = if t < 0.45 { 1.6 + (0.75 - 1.6) * t / 0.45 } else { 0.75 + (1.1 - 0.75) * (t - 0.45) / 0.55 };
        rgba([255; 3], alpha * a)
    });
    stroke(canvas, shape, (canvas.width() as f32 * 0.0016).max(1.0), rgba([255; 3], rim));
}

/// Centred text on its baseline, with an optional soft shadow (a few offset copies).
#[allow(clippy::too_many_arguments)]
fn shadowed(ink: &mut Ink, canvas: &mut RgbaImage, text: &str, size: f32, tracking: f32, cx: f32, y: f32, color: Rgba, shadow: Option<Rgba>, blur: f32) {
    let g = ink.layout(text, size, FontFamily::Monospace, tracking);
    if let Some(s) = shadow {
        let n = 6;
        let a = s[3] as f32 / 255.0 / n as f32 * 1.6;
        for i in 0..n {
            let ang = i as f32 / n as f32 * std::f32::consts::TAU;
            let (dx, dy) = (ang.cos() * blur * 0.35, ang.sin() * blur * 0.35 + blur * 0.12);
            ink.draw(canvas, &g, cx + dx, y + dy, 0.5, Anchor::Baseline, rgba([s[0], s[1], s[2]], a));
        }
    }
    ink.draw(canvas, &g, cx, y, 0.5, Anchor::Baseline, color);
}

fn swatch_panel(canvas: &mut RgbaImage, ink: &mut Ink, colors: &[Swatch], p: &Panel, w: f32) {
    frost(canvas, p.rect, w * 0.028, w * 0.026);
    let (left, top) = (p.rect.left() + p.pad_x, p.rect.top() + p.pad_y);
    for (i, c) in colors.iter().enumerate() {
        let cx = left + p.cell * ((i % p.cols) as f32 + 0.5);
        let row_top = top + (i / p.cols) as f32 * (p.row_h + p.row_gap);
        let r = p.circle / 2.0;
        fill(canvas, &[Shape::new(Rect::from_center_size(pos2(cx, row_top + r), vec2(p.circle, p.circle)), r)], rgba(c.rgb, 1.0));
        let y = row_top + p.circle + p.label_gap + p.label * 0.8;
        shadowed(ink, canvas, &c.hex, p.label, 0.0, cx, y, [255; 4], Some([0, 0, 0, 100]), p.label * 0.4);
    }
}

fn average_of(canvas: &RgbaImage, rect: Rect) -> [u8; 3] {
    let x0 = rect.left().max(0.0) as u32;
    let y0 = rect.top().max(0.0) as u32;
    let x1 = (rect.right().ceil() as u32).min(canvas.width());
    let y1 = (rect.bottom().ceil() as u32).min(canvas.height());
    if x1 <= x0 || y1 <= y0 {
        return [128; 3];
    }
    let (sx, sy) = (((x1 - x0) / 16).max(1) as usize, ((y1 - y0) / 16).max(1) as usize);
    let (mut sum, mut n) = ([0u64; 3], 0u64);
    for y in (y0..y1).step_by(sy) {
        for x in (x0..x1).step_by(sx) {
            let p = canvas.get_pixel(x, y).0;
            (0..3).for_each(|i| sum[i] += p[i] as u64);
            n += 1;
        }
    }
    sum.map(|v| (v / n) as u8)
}

/// Title and subtitle centred in `rect`: on the photo (`base` None) or on the plain card.
fn headline(canvas: &mut RgbaImage, ink: &mut Ink, c: &Card, rect: Rect, w: f32, base: Option<[u8; 3]>) {
    let (title, subtitle) = (c.title.trim(), c.subtitle.trim());
    if (title.is_empty() && subtitle.is_empty()) || rect.height() < w * 0.08 {
        return;
    }
    let (color, shadow) = match base {
        Some(base) => (readable_on(&c.colors, base), None),
        None => {
            let backdrop = average_of(canvas, rect);
            let light = luminance(backdrop) > 0.42;
            (if light { readable_on(&c.colors, backdrop) } else { [255; 3] }, Some(if light { [255, 255, 255, 140] } else { [0, 0, 0, 115] }))
        }
    };
    let (ts, ss) = (w * 0.034, w * 0.024);
    let gap = ts * 1.6;
    let block = if title.is_empty() { 0.0 } else { ts } + if title.is_empty() || subtitle.is_empty() { 0.0 } else { gap } + if subtitle.is_empty() { 0.0 } else { ss };
    let cx = rect.center().x;
    let mut y = rect.top() + (rect.height() - block) / 2.0 + ts * 0.8;
    if !title.is_empty() {
        shadowed(ink, canvas, title, ts, ts * 0.06, cx, y, rgba(color, 1.0), shadow, ts * 0.7);
        y += gap;
    } else {
        y += ss * 0.8 - ts * 0.8;
    }
    if !subtitle.is_empty() {
        shadowed(ink, canvas, subtitle, ss, ss * 0.14, cx, y, rgba(color, 1.0), shadow, ss * 0.7);
    }
}

/// The card at its output size; `img` is the photo at any size.
fn render(c: &Card, img: &RgbaImage, defs: &FontDefinitions) -> RgbaImage {
    let g = geometry(c);
    let (w, h) = (g.w, g.h);
    let mut canvas = RgbaImage::new(w as u32, h as u32);
    let all = Rect::from_min_size(Pos2::ZERO, vec2(w, h));
    let base = background_color(&c.colors, c.background);
    if g.bleed {
        fill(&mut canvas, &[Shape::new(all, 0.0)], rgba(base, 1.0));
    } else {
        let (top, bottom) = (shade(base, 0.07), shade(base, -0.1));
        fill_with(&mut canvas, &[Shape::new(all, 0.0)], |_, y| {
            let t = y as f32 / h;
            let m = |i: usize| (top[i] as f32 + (bottom[i] as f32 - top[i] as f32) * t).round() as u8;
            [m(0), m(1), m(2), 255]
        });
        // card shadow: a few layers growing outwards, fainter each time
        let sh = shade(base, -0.65);
        for i in (1..=8).rev() {
            let grow = w * 0.03 * i as f32 / 8.0;
            let a = 0.3 / 8.0 * (1.0 - i as f32 / 9.0) * 1.8;
            fill(&mut canvas, &[Shape::new(g.card.expand(grow).translate(vec2(0.0, w * 0.008)), g.radius + grow)], rgba(sh, a));
        }
        fill(&mut canvas, &[Shape::new(g.card, g.radius)], rgba(shade(base, if luminance(base) > 0.5 { -0.06 } else { 0.08 }), 1.0));
    }
    let mut ink = Ink::new(defs);
    let card = Shape::new(g.card, g.radius);
    let photo = [card, Shape::new(g.photo, 0.0)];
    match c.layout {
        CAPTION => {
            fill(&mut canvas, &[card], rgba(base, 1.0));
            draw_cover(&mut canvas, img, g.photo, c.pan, c.zoom, &photo);
            let above = Rect::from_min_max(g.card.min, pos2(g.card.right(), g.photo.top()));
            headline(&mut canvas, &mut ink, c, above, w, Some(base));
        }
        STRIP => {
            draw_cover(&mut canvas, img, g.photo, c.pan, c.zoom, &photo);
            let (band_y, band_h) = (g.photo.bottom(), g.card.bottom() - g.photo.bottom());
            let cell = g.card.width() / c.colors.len().max(1) as f32;
            for (i, s) in c.colors.iter().enumerate() {
                let x = g.card.left() + cell * i as f32;
                fill(&mut canvas, &[Shape::new(Rect::from_min_size(pos2(x, band_y), vec2(cell + 1.0, band_h)), 0.0), card], rgba(s.rgb, 1.0));
                let ink_color = if luminance(s.rgb) > 0.45 { [0, 0, 0, 184] } else { [255, 255, 255, 235] };
                shadowed(&mut ink, &mut canvas, &s.hex, w * 0.018, 0.0, x + cell / 2.0, band_y + band_h / 2.0 + w * 0.007, ink_color, None, 0.0);
            }
            headline(&mut canvas, &mut ink, c, g.photo, w, None);
        }
        _ => {
            draw_cover(&mut canvas, img, g.card, c.pan, c.zoom, &[card]);
            if let Some(p) = &g.panel {
                swatch_panel(&mut canvas, &mut ink, &c.colors, p, w);
                let above = Rect::from_min_max(g.card.min, pos2(g.card.right(), p.rect.top()));
                let below = Rect::from_min_max(pos2(g.card.left(), p.rect.bottom()), g.card.max);
                headline(&mut canvas, &mut ink, c, if above.height() >= below.height() { above } else { below }, w, None);
            }
        }
    }
    canvas
}

// ---------------------------------------------------------------- the tool

enum Drag {
    Panel { from: Pos2, center: Pos2 },
    Photo { from: Pos2, pan: Vec2, slack: Vec2 },
}

#[derive(Default)]
pub struct Palette {
    card: Card,
    defs: Option<FontDefinitions>,
    worker: Latest<RgbaImage>,
    tex: Tex,
    drag: Option<Drag>,
    guides: Vec<(bool, f32)>,
}

impl Palette {
    fn request(&mut self, ctx: &egui::Context, src: &Source) {
        let (img, card) = (src.preview.clone(), self.card.clone());
        let defs = self.defs.get_or_insert_with(|| ctx.fonts(|f| f.definitions().clone())).clone();
        self.worker.request(ctx, move || render(&card, &img, &defs));
    }

    fn recolor(&mut self, src: &Source) {
        self.card.colors = extract(&src.preview, COUNTS[self.card.count], self.card.snap);
    }
}

fn labels(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

impl Tool for Palette {
    fn title(&self) -> &'static str {
        "照片色卡"
    }
    fn suffix(&self) -> &'static str {
        "palette"
    }
    fn png_only(&self) -> bool {
        true
    }

    fn load(&mut self, ctx: &egui::Context, src: &Source) {
        self.card.pan = Vec2::ZERO;
        self.card.zoom = 1.0;
        self.recolor(src);
        self.tex.clear();
        self.request(ctx, src);
    }

    fn panel(&mut self, ui: &mut Ui, src: &Source) {
        let c = &mut self.card;
        let (mut changed, mut recolor) = (false, false);
        section(ui, "版型");
        changed |= theme::segmented(ui, &mut c.layout, &labels(&LAYOUTS), true).changed();
        theme::form_row(ui, 64.0, "尺寸", "寬 1080：4:5 直式、3:4 明信片、1:1 方形、9:16 限時動態", |ui| {
            changed |= theme::segmented(ui, &mut c.size, &labels(&SIZES.map(|s| s.0)), true).changed();
        });
        theme::form_row(ui, 64.0, "顏色數", "", |ui| {
            recolor |= theme::segmented(ui, &mut c.count, &COUNTS.map(|n| n.to_string()), true).changed();
        });
        theme::form_row(ui, 64.0, "色碼", "整齊：每個通道取 16 的倍數，色碼像 #B06040", |ui| {
            let mut s = c.snap as usize;
            if theme::segmented(ui, &mut s, &labels(&["原色", "整齊"]), true).changed() {
                c.snap = s == 1;
                recolor = true;
            }
        });
        theme::form_row(ui, 64.0, "底色", "取自色卡；無：照片滿版", |ui| {
            changed |= theme::segmented(ui, &mut c.background, &labels(&["自動", "淺", "深", "無"]), true).changed();
        });
        for (label, value, hint) in [("標題", &mut c.title, "Title"), ("副標", &mut c.subtitle, "Subtitle")] {
            theme::form_row(ui, 64.0, label, "", |ui| {
                let w = ui.available_width();
                changed |= ui.add_sized(vec2(w, theme::ROW), egui::TextEdit::singleline(value).hint_text(hint)).changed();
            });
        }

        section(ui, "顏色");
        if c.colors.len() < COUNTS[c.count] {
            ui.label(egui::RichText::new(format!("只挑得出 {} 色", c.colors.len())).color(theme::t(ui).secondary));
        }
        ui.horizontal_wrapped(|ui| {
            for s in &c.colors {
                let fg = if luminance(s.rgb) > 0.4 { egui::Color32::from_gray(17) } else { egui::Color32::WHITE };
                let b = egui::Button::new(egui::RichText::new(&s.hex).monospace().color(fg)).fill(egui::Color32::from_rgb(s.rgb[0], s.rgb[1], s.rgb[2])).min_size(vec2(0.0, theme::ROW));
                if ui.add(b).on_hover_text("複製色碼").clicked() {
                    ui.ctx().copy_text(s.hex.clone());
                }
            }
        });
        ui.horizontal(|ui| {
            let half = vec2((ui.available_width() - ui.spacing().item_spacing.x) / 2.0, theme::ROW);
            if ui.add(egui::Button::new("複製全部").min_size(half)).on_hover_text("每行一個色碼").clicked() {
                ui.ctx().copy_text(c.colors.iter().map(|s| s.hex.as_str()).collect::<Vec<_>>().join("\n"));
            }
            if ui.add(egui::Button::new("重設位置").min_size(half)).on_hover_text("色卡面板與照片回到預設位置").clicked() {
                (c.panel, c.pan, c.zoom) = (None, Vec2::ZERO, 1.0);
                changed = true;
            }
        });
        if recolor {
            self.recolor(src);
        }
        if changed || recolor {
            self.request(ui.ctx(), src);
        }
    }

    fn stage(&mut self, ui: &mut Ui, rect: Rect, src: &Source) {
        if let Some(img) = self.worker.poll() {
            self.tex.set(ui.ctx(), "palette-preview", &img);
        }
        let Some(tex) = self.tex.get() else { return };
        let at = show_fitted(ui, rect.shrink(16.0), tex);
        let g = geometry(&self.card);
        let k = at.width() / g.w;
        let to_canvas = |p: Pos2| pos2((p.x - at.left()) / k, (p.y - at.top()) / k);
        let over_panel = |p: Pos2| g.panel.as_ref().is_some_and(|panel| panel.rect.contains(p));
        let img_size = [src.preview.width(), src.preview.height()];
        let r = ui.interact(at, ui.scope_id().with("palette-card"), egui::Sense::drag());
        let mut moved = false;
        if r.drag_started()
            && let Some(pt) = r.interact_pointer_pos().map(to_canvas)
        {
            self.drag = match &g.panel {
                Some(p) if over_panel(pt) => Some(Drag::Panel { from: pt, center: pos2((p.rect.center().x - g.card.left()) / g.card.width(), (p.rect.center().y - g.card.top()) / g.card.height()) }),
                _ => {
                    let (s, _) = slack(img_size, g.photo, self.card.zoom);
                    (s.x > 0.5 || s.y > 0.5).then_some(Drag::Photo { from: pt, pan: self.card.pan, slack: s })
                }
            };
        }
        if r.dragged()
            && let (Some(d), Some(pt)) = (&self.drag, r.interact_pointer_pos().map(to_canvas))
        {
            match d {
                Drag::Panel { from, center } => {
                    let wanted = pos2(g.card.left() + center.x * g.card.width(), g.card.top() + center.y * g.card.height()) + (pt - *from);
                    let (at, guides) = snap_panel(&self.card, wanted);
                    self.card.panel = Some(at);
                    self.guides = guides;
                }
                Drag::Photo { from, pan, slack } => {
                    let step = |p: f32, d: f32, s: f32| if s > 0.5 { (p + d / s).clamp(-1.0, 1.0) } else { 0.0 };
                    self.card.pan = vec2(step(pan.x, pt.x - from.x, slack.x), step(pan.y, pt.y - from.y, slack.y));
                }
            }
            moved = true;
        }
        if r.drag_stopped() {
            self.drag = None;
            self.guides.clear();
        }
        if let Some(p) = r.hover_pos() {
            let scroll: f32 = ui.input(|i| i.raw.events.iter().map(|e| if let egui::Event::MouseWheel { delta, .. } = e { delta.y } else { 0.0 }).sum());
            if scroll != 0.0 {
                let zoom = (self.card.zoom * if scroll > 0.0 { 1.12 } else { 1.0 / 1.12 }).clamp(1.0, 4.0);
                moved |= zoom != self.card.zoom;
                self.card.zoom = zoom;
            }
            let icon = match &self.drag {
                Some(_) => egui::CursorIcon::Grabbing,
                None if over_panel(to_canvas(p)) => egui::CursorIcon::Move,
                None => egui::CursorIcon::Grab,
            };
            ui.ctx().set_cursor_icon(icon);
        }
        // the guides are on screen only, never in the output
        let stroke = egui::Stroke::new(1.5, egui::Color32::from_white_alpha(240));
        for &(vertical, v) in &self.guides {
            let (a, b) = if vertical { (pos2(v, g.card.top()), pos2(v, g.card.bottom())) } else { (pos2(g.card.left(), v), pos2(g.card.right(), v)) };
            let map = |p: Pos2| at.min + p.to_vec2() * k;
            ui.painter().extend(egui::Shape::dashed_line(&[map(a), map(b)], stroke, 6.0, 4.0));
        }
        if moved {
            self.request(ui.ctx(), src);
        }
    }

    fn job(&self, _src: &Source) -> Job {
        let card = self.card.clone();
        let defs = self.defs.clone().unwrap_or_default();
        Box::new(move |img, progress| {
            progress(0.2, "繪製色卡");
            render(&card, img, &defs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_both_colours_of_a_two_colour_image() {
        // 70% red on the left, blue on the right
        let img = RgbaImage::from_fn(300, 200, |x, _| if x < 210 { image::Rgba([200, 30, 40, 255]) } else { image::Rgba([20, 60, 220, 255]) });
        let got = extract(&img, 6, false);
        assert_eq!(got.iter().map(|s| s.rgb).collect::<Vec<_>>(), vec![[200, 30, 40], [20, 60, 220]]);
        assert_eq!(got[0].hex, "#C81E28");
        // ties round to even, like the Python version: 200/16 = 12.5 → 12
        assert_eq!(extract(&img, 6, true)[0].rgb, [192, 32, 32]);
    }

    #[test]
    fn panel_stays_in_the_card_and_snaps() {
        let mut c = Card { colors: (0..6).map(|i| swatch([i * 40, 0, 0])).collect(), ..Card::default() };
        let g = geometry(&c);
        let p = g.panel.as_ref().expect("glass has a panel");
        assert!(g.card.contains_rect(p.rect));
        // dropped near the middle: snaps to the centre on both axes
        let (at, guides) = snap_panel(&c, g.card.center() + vec2(5.0, -5.0));
        assert_eq!((at, guides.len()), (pos2(0.5, 0.5), 2));
        c.panel = Some(pos2(2.0, -1.0));
        let g = geometry(&c);
        assert!(g.card.contains_rect(g.panel.unwrap().rect));
    }

    #[test]
    fn renders_at_card_size() {
        let img = RgbaImage::from_pixel(64, 48, image::Rgba([40, 90, 160, 255]));
        let c = Card { layout: STRIP, colors: extract(&img, 6, false), ..Card::default() };
        let out = render(&c, &img, &super::super::frame::draw::test_defs());
        assert_eq!(out.dimensions(), (1080, 1350));
        assert!(out.pixels().all(|p| p.0[3] == 255));
    }
}
