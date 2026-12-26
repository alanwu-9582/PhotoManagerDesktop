//! Drawing into an `RgbaImage` off the UI thread: anti-aliased rounded
//! shapes, clipped pastes, and text. The frame and the palette card share it.
//!
//! Text goes through egui's own font stack: a private `Fonts` built from the
//! app's `FontDefinitions` lays the text out and rasterises the glyphs into
//! its CPU-side atlas, and the glyph coverage is blended from there. So the
//! output uses exactly the fonts the UI shows, with no extra dependency.

use eframe::egui::epaint::text::{FontDefinitions, FontFamily, FontId, Fonts, Galley, LayoutJob, TextOptions};
use eframe::egui::epaint::{Color32, FontColorTransferFunction};
use eframe::egui::Rect;
use image::RgbaImage;
use rayon::prelude::*;
use std::sync::Arc;

/// Straight (not premultiplied) RGBA.
pub type Rgba = [u8; 4];

pub fn rgba(c: [u8; 3], a: f32) -> Rgba {
    [c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0).round() as u8]
}

/// Source-over `c` onto `px` with extra coverage `k`.
#[inline]
fn blend(px: &mut [u8], c: Rgba, k: f32) {
    let sa = c[3] as f32 / 255.0 * k;
    if sa <= 0.0 {
        return;
    }
    let da = px[3] as f32 / 255.0;
    let oa = sa + da * (1.0 - sa);
    for i in 0..3 {
        px[i] = ((c[i] as f32 * sa + px[i] as f32 * da * (1.0 - sa)) / oa).round() as u8;
    }
    px[3] = (oa * 255.0).round() as u8;
}

/// A rounded rectangle (an ellipse when `r` is half the size).
#[derive(Clone, Copy, Debug)]
pub struct Shape {
    pub rect: Rect,
    pub r: f32,
}

impl Shape {
    pub fn new(rect: Rect, r: f32) -> Self {
        Shape { rect, r: r.clamp(0.0, rect.width().min(rect.height()) / 2.0) }
    }

    /// Signed distance from the edge (negative inside) at a pixel centre.
    #[inline]
    fn sdf(&self, x: f32, y: f32) -> f32 {
        let c = self.rect.center();
        let qx = (x - c.x).abs() - (self.rect.width() / 2.0 - self.r);
        let qy = (y - c.y).abs() - (self.rect.height() / 2.0 - self.r);
        (qx.max(0.0).hypot(qy.max(0.0))) + qx.max(qy).min(0.0) - self.r
    }

    #[inline]
    fn cover(&self, x: f32, y: f32) -> f32 {
        (0.5 - self.sdf(x, y)).clamp(0.0, 1.0)
    }
}

/// Pixel bounds of `rect` inside the image: x0, y0, x1, y1.
fn bounds(img: &RgbaImage, rect: Rect) -> (u32, u32, u32, u32) {
    let cl = |v: f32, hi: u32| (v.max(0.0) as u32).min(hi);
    (cl(rect.left().floor(), img.width()), cl(rect.top().floor(), img.height()), cl(rect.right().ceil(), img.width()), cl(rect.bottom().ceil(), img.height()))
}

/// Coverage of a pixel by every shape in `clip` (an intersection).
#[inline]
fn cover_all(clip: &[Shape], x: f32, y: f32) -> f32 {
    clip.iter().fold(1.0, |k, s| if k > 0.0 { k * s.cover(x, y) } else { 0.0 })
}

/// Run `f(x, pixel)` over the pixels of `rect`, rows in parallel.
fn each(img: &mut RgbaImage, rect: Rect, f: impl Fn(u32, u32, &mut [u8]) + Sync) {
    let (x0, y0, x1, y1) = bounds(img, rect);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let stride = img.width() as usize * 4;
    img.par_chunks_mut(stride).enumerate().skip(y0 as usize).take((y1 - y0) as usize).for_each(|(y, row)| {
        for x in x0..x1 {
            f(x, y as u32, &mut row[x as usize * 4..x as usize * 4 + 4]);
        }
    });
}

/// Fill the intersection of `clip` (the first shape gives the bounds) with `paint(x, y)`.
pub fn fill_with(img: &mut RgbaImage, clip: &[Shape], paint: impl Fn(u32, u32) -> Rgba + Sync) {
    each(img, clip[0].rect.expand(1.0), |x, y, px| {
        let k = cover_all(clip, x as f32 + 0.5, y as f32 + 0.5);
        if k > 0.0 {
            blend(px, paint(x, y), k);
        }
    });
}

pub fn fill(img: &mut RgbaImage, clip: &[Shape], c: Rgba) {
    fill_with(img, clip, |_, _| c);
}

/// A line of `width` along the edge of `s`.
pub fn stroke(img: &mut RgbaImage, s: Shape, width: f32, c: Rgba) {
    each(img, s.rect.expand(width + 1.0), |x, y, px| {
        let k = (width / 2.0 + 0.5 - s.sdf(x as f32 + 0.5, y as f32 + 0.5).abs()).clamp(0.0, 1.0);
        blend(px, c, k);
    });
}

/// Blend `src` with its top-left at (`x`, `y`), only inside `clip`.
pub fn paste(img: &mut RgbaImage, src: &RgbaImage, x: i64, y: i64, clip: &[Shape]) {
    let area = Rect::from_min_size(eframe::egui::pos2(x as f32, y as f32), eframe::egui::vec2(src.width() as f32, src.height() as f32));
    let area = clip.iter().fold(area, |a, s| a.intersect(s.rect.expand(1.0)));
    each(img, area, |px_x, px_y, px| {
        let (sx, sy) = (px_x as i64 - x, px_y as i64 - y);
        if sx < 0 || sy < 0 || sx >= src.width() as i64 || sy >= src.height() as i64 {
            return;
        }
        let k = cover_all(clip, px_x as f32 + 0.5, px_y as f32 + 0.5);
        if k > 0.0 {
            blend(px, src.get_pixel(sx as u32, sy as u32).0, k);
        }
    });
}

/// WCAG relative luminance of an sRGB colour.
pub fn luminance(c: [u8; 3]) -> f32 {
    let lin = |v: u8| {
        let s = v as f32 / 255.0;
        if s <= 0.04045 { s / 12.92 } else { ((s + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

// ---------------------------------------------------------------- text

/// Where `y` is on the text.
#[derive(Clone, Copy, PartialEq)]
pub enum Anchor {
    Top,
    Middle,
    Baseline,
}

/// Lays out and draws text. Make one per render: its glyph atlas only grows.
pub struct Ink {
    fonts: Fonts,
}

impl Ink {
    pub fn new(defs: &FontDefinitions) -> Self {
        // raw coverage in the atlas; 4096 wide holds a full-size frame's glyphs
        let options = TextOptions { max_texture_side: 4096, color_transfer_function: FontColorTransferFunction::Off, ..Default::default() };
        Ink { fonts: Fonts::new(options, defs.clone()) }
    }

    /// One line at `size` px with `tracking` px between letters.
    // shortcut: glyphs over epaint's MAX_GLYPH_SIZE (1024 px) are dropped; only reachable on huge frames with every scale maxed.
    pub fn layout(&mut self, text: &str, size: f32, family: FontFamily, tracking: f32) -> Arc<Galley> {
        let mut job = LayoutJob::simple_singleline(text.to_string(), FontId::new(size.max(1.0), family), Color32::WHITE);
        job.sections[0].format.extra_letter_spacing = tracking;
        self.fonts.with_pixels_per_point(1.0).layout_job(job)
    }

    /// Draw `g` with its left at `x - ax * width` (`ax`: 0 left, 0.5 centre, 1 right).
    pub fn draw(&self, img: &mut RgbaImage, g: &Galley, x: f32, y: f32, ax: f32, anchor: Anchor, c: Rgba) {
        let first = g.rows.first().and_then(|r| r.glyphs.first().map(|gl| r.pos.y + gl.pos.y));
        let top = match anchor {
            Anchor::Top => y,
            Anchor::Middle => y - g.size().y / 2.0,
            Anchor::Baseline => y - first.unwrap_or(g.size().y * 0.8),
        };
        let left = x - ax * g.size().x;
        let atlas = self.fonts.texture_atlas().image();
        for row in &g.rows {
            for gl in &row.glyphs {
                let uv = gl.uv_rect;
                if uv.is_nothing() {
                    continue;
                }
                let gx = (left + row.pos.x + gl.pos.x + uv.offset.x).round() as i64;
                let gy = (top + row.pos.y + gl.pos.y + uv.offset.y).round() as i64;
                for v in uv.min[1]..uv.max[1] {
                    let py = gy + (v - uv.min[1]) as i64;
                    if py < 0 || py >= img.height() as i64 {
                        continue;
                    }
                    for u in uv.min[0]..uv.max[0] {
                        let px = gx + (u - uv.min[0]) as i64;
                        if px < 0 || px >= img.width() as i64 {
                            continue;
                        }
                        let k = atlas[(u as usize, v as usize)].a() as f32 / 255.0;
                        if k > 0.0 {
                            blend(&mut img.get_pixel_mut(px as u32, py as u32).0, c, k);
                        }
                    }
                }
            }
        }
    }

    /// Layout and draw in one go; returns the width.
    #[allow(clippy::too_many_arguments)]
    pub fn text(&mut self, img: &mut RgbaImage, text: &str, size: f32, family: FontFamily, x: f32, y: f32, ax: f32, anchor: Anchor, c: Rgba) -> f32 {
        let g = self.layout(text, size, family, 0.0);
        self.draw(img, &g, x, y, ax, anchor, c);
        g.size().x
    }
}

#[cfg(test)]
pub fn test_defs() -> FontDefinitions {
    let mut defs = FontDefinitions::empty();
    let bytes = std::fs::read(r"C:\Windows\Fonts\segoeui.ttf").expect("Segoe UI");
    defs.font_data.insert("latin".into(), eframe::egui::FontData::from_owned(bytes).into());
    for f in [FontFamily::Proportional, FontFamily::Monospace, crate::ui::theme::bold_family()] {
        defs.families.insert(f, vec!["latin".into()]);
    }
    defs
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_lands_in_the_image() {
        let mut img = RgbaImage::from_pixel(200, 60, image::Rgba([255, 255, 255, 255]));
        let mut ink = Ink::new(&test_defs());
        let w = ink.text(&mut img, "X-T4", 32.0, FontFamily::Proportional, 10.0, 30.0, 0.0, Anchor::Middle, [0, 0, 0, 255]);
        assert!(w > 30.0 && w < 120.0, "width {w}");
        let dark = img.pixels().filter(|p| p.0[0] < 100).count();
        assert!(dark > 50, "only {dark} dark pixels");
        assert!(img.get_pixel(190, 5).0[0] == 255, "drew outside the text");
    }

    #[test]
    fn rounded_corner_is_clear() {
        let mut img = RgbaImage::new(40, 40);
        fill(&mut img, &[Shape::new(Rect::from_min_size(Default::default(), eframe::egui::vec2(40.0, 40.0)), 10.0)], [255, 0, 0, 255]);
        assert_eq!(img.get_pixel(0, 0).0[3], 0);
        assert_eq!(img.get_pixel(20, 20).0, [255, 0, 0, 255]);
    }
}
