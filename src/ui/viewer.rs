//! What every photo stage shares: zoom / pan (`View`), the 照片資訊 block in
//! the bottom-left corner (basic info + histogram), and the dark zoom bar in
//! the bottom-right.

use super::theme;
use eframe::egui::{self, Color32, FontId, Pos2, Rect, Response, Sense, Stroke, Ui, Vec2, class::HasClasses as _, pos2, vec2};
use image::RgbaImage;

const HUD_FILL: Color32 = Color32::from_rgba_premultiplied(20, 20, 20, 225);

// ------------------------------------------------------------------ zoom / pan

/// How a picture sits in its area: `zoom` 1 = fitted; `center` is the image
/// point (0–1) shown in the middle of the area.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub zoom: f32,
    pub center: Vec2,
}

impl Default for View {
    fn default() -> Self {
        View { zoom: 1.0, center: vec2(0.5, 0.5) }
    }
}

pub const MAX_ZOOM: f32 = 16.0;

impl View {
    /// Where the image (of `size` pixels) is drawn inside `area`.
    pub fn image_rect(&self, area: Rect, size: Vec2) -> Rect {
        let fit = (area.width() / size.x).min(area.height() / size.y);
        let shown = size * fit * self.zoom;
        let c = self.clamped(area, shown);
        Rect::from_min_size(area.center() - vec2(c.x * shown.x, c.y * shown.y), shown)
    }

    /// A centre that never shows empty space beside a picture larger than the area.
    fn clamped(&self, area: Rect, shown: Vec2) -> Vec2 {
        let axis = |c: f32, view: f32, img: f32| {
            if img <= view {
                0.5
            } else {
                let half = view / 2.0 / img;
                c.clamp(half, 1.0 - half)
            }
        };
        vec2(axis(self.center.x, area.width(), shown.x), axis(self.center.y, area.height(), shown.y))
    }

    /// Zoom by `factor` keeping the image point under `at` still.
    pub fn zoom_at(&mut self, area: Rect, size: Vec2, factor: f32, at: Pos2) {
        let before = self.image_rect(area, size);
        let p = (at - before.min) / before.size();
        self.zoom = (self.zoom * factor).clamp(1.0, MAX_ZOOM);
        let fit = (area.width() / size.x).min(area.height() / size.y);
        let shown = size * fit * self.zoom;
        let min = at - vec2(p.x * shown.x, p.y * shown.y);
        self.center = (area.center() - min) / shown;
        self.center = self.clamped(area, shown);
    }

    /// Wheel / pinch zooms at the pointer, drag pans, double-click fits.
    /// `response` must cover `area` and sense click-and-drag. Returns true on change.
    pub fn handle(&mut self, ui: &Ui, response: &Response, area: Rect, size: Vec2) -> bool {
        let before = *self;
        if response.hovered() {
            let (scroll, pinch, at) = ui.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta(), i.pointer.hover_pos()));
            let factor = (scroll / 300.0).exp() * pinch;
            if (factor - 1.0).abs() > 1e-4 {
                self.zoom_at(area, size, factor, at.unwrap_or(area.center()));
            }
        }
        if response.dragged() && self.zoom > 1.0 {
            let shown = self.image_rect(area, size).size();
            self.center -= response.drag_delta() / shown;
            self.center = self.clamped(area, shown);
        }
        if response.double_clicked() {
            *self = View::default();
        }
        *self != before
    }

    pub fn label(&self, area: Rect, size: Vec2) -> String {
        let shown = self.image_rect(area, size).width();
        format!("{:.0}%", shown / size.x * 100.0)
    }
}

/// Draw `tex` placed by `view`, clipped to `area`.
pub fn show(ui: &Ui, area: Rect, tex: &egui::TextureHandle, view: &View) -> Rect {
    let rect = view.image_rect(area, tex.resolution_vec2());
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    ui.painter().with_clip_rect(area).image(tex.id(), rect, uv, Color32::WHITE);
    rect
}

// ------------------------------------------------------------------ histogram

pub const BINS: usize = 128;

/// Red, green, blue and luminance counts (scaled 0–1), and the share of
/// pixels clipped black / white.
#[derive(Clone)]
pub struct Hist {
    pub bins: [[f32; BINS]; 4],
    pub black: f32,
    pub white: f32,
}

impl Hist {
    pub fn of(img: &RgbaImage) -> Hist {
        let mut counts = [[0u32; BINS]; 4];
        let (mut black, mut white, mut n) = (0u32, 0u32, 0u32);
        // at most ~250k samples: a 24 MP photo costs the same as a preview
        let step = ((img.width() as usize * img.height() as usize) / 250_000).max(1);
        for px in img.pixels().step_by(step) {
            let [r, g, b, _] = px.0;
            let y = (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32) as u8;
            for (c, v) in [r, g, b, y].into_iter().enumerate() {
                counts[c][v as usize * BINS / 256] += 1;
            }
            black += (r.max(g).max(b) <= 2) as u32;
            white += (r.min(g).min(b) >= 253) as u32;
            n += 1;
        }
        // scale to the tallest inner bin, so a clipped spike does not flatten the rest
        let peak = counts.iter().flat_map(|c| c[1..BINS - 1].iter()).copied().max().unwrap_or(1).max(1) as f32;
        let mut bins = [[0f32; BINS]; 4];
        for (c, row) in counts.iter().enumerate() {
            for (i, v) in row.iter().enumerate() {
                bins[c][i] = (*v as f32 / peak).min(1.0);
            }
        }
        let n = n.max(1) as f32;
        Hist { bins, black: black as f32 / n, white: white as f32 / n }
    }

    pub fn paint(&self, painter: &egui::Painter, rect: Rect) {
        painter.rect_filled(rect, 0, Color32::from_black_alpha(90));
        let w = rect.width() / BINS as f32;
        let colors = [
            Color32::from_rgba_unmultiplied(255, 70, 70, 110),
            Color32::from_rgba_unmultiplied(70, 230, 90, 110),
            Color32::from_rgba_unmultiplied(80, 140, 255, 120),
        ];
        for i in 0..BINS {
            let x = rect.left() + i as f32 * w;
            let col = |v: f32| Rect::from_min_max(pos2(x, rect.bottom() - v * rect.height()), pos2(x + w + 0.3, rect.bottom()));
            painter.rect_filled(col(self.bins[3][i]), 0, Color32::from_white_alpha(46));
            for (c, color) in colors.iter().enumerate() {
                painter.rect_filled(col(self.bins[c][i]), 0, *color);
            }
        }
        // clipping: a corner mark when more than 0.5% is lost
        let mark = |x: f32, lost: f32| {
            if lost > 0.005 {
                painter.rect_filled(Rect::from_min_size(pos2(x, rect.top()), vec2(6.0, 6.0)), 0, Color32::from_rgb(240, 180, 60));
            }
        };
        mark(rect.left(), self.black);
        mark(rect.right() - 6.0, self.white);
    }
}

// ------------------------------------------------------------------ the info block

/// 照片資訊 in the bottom-left of `area`: closed, a small dark block; open,
/// the histogram and `lines`. Stays open across photos and pages.
pub fn info(ui: &mut Ui, area: Rect, lines: &[(String, String)], hist: Option<&Hist>) {
    let id = egui::Id::unique("photo-info-open");
    let mut open = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let pad = 12.0;
    let head_h = 28.0;
    let w = if open { 300.0 } else { 112.0 };
    let hist_h = if open && hist.is_some() { 96.0 } else { 0.0 };
    let body_h = if open { hist_h + lines.len() as f32 * 19.0 + 10.0 } else { 0.0 };
    let rect = Rect::from_min_size(pos2(area.left() + pad, area.bottom() - pad - head_h - body_h), vec2(w, head_h + body_h));
    let head = Rect::from_min_size(rect.min, vec2(w, head_h));
    let r = ui.interact(head, ui.scope_id().with("photo-info"), Sense::click()).on_hover_text(if open { "收起照片資訊" } else { "照片資訊、直方圖" });
    if r.clicked() {
        open = !open;
        ui.data_mut(|d| d.insert_temp(id, open));
    }
    let painter = ui.painter().with_clip_rect(area);
    painter.rect_filled(rect, 0, HUD_FILL);
    if r.hovered() {
        painter.rect_filled(head, 0, Color32::from_white_alpha(18));
    }
    super::icons::paint(&painter, Rect::from_min_size(head.min + vec2(10.0, 8.0), Vec2::splat(12.0)), if open { "fold" } else { "right" }, Color32::WHITE);
    painter.text(head.min + vec2(28.0, head_h / 2.0), egui::Align2::LEFT_CENTER, "照片資訊", FontId::new(12.0, theme::bold_family()), Color32::WHITE);
    if !open {
        return;
    }
    let mut y = head.bottom();
    if let Some(h) = hist {
        let hr = Rect::from_min_size(pos2(rect.left() + 12.0, y + 2.0), vec2(w - 24.0, 72.0));
        h.paint(&painter, hr);
        let clip = format!("死黑 {:.1}%   死白 {:.1}%", h.black * 100.0, h.white * 100.0);
        painter.text(pos2(hr.left(), hr.bottom() + 11.0), egui::Align2::LEFT_CENTER, clip, FontId::proportional(11.0), Color32::from_white_alpha(150));
        y += hist_h;
    }
    for (k, v) in lines {
        painter.text(pos2(rect.left() + 12.0, y + 9.5), egui::Align2::LEFT_CENTER, k, FontId::proportional(12.0), Color32::from_white_alpha(140));
        let value_rect = Rect::from_min_max(pos2(rect.left() + 88.0, y), pos2(rect.right() - 10.0, y + 19.0));
        painter.with_clip_rect(value_rect).text(pos2(value_rect.left(), y + 9.5), egui::Align2::LEFT_CENTER, v, FontId::proportional(12.0), Color32::from_white_alpha(235));
        y += 19.0;
    }
}

/// Info lines from any `field(key)` lookup (photo or EXIF record).
pub fn lines(field: impl Fn(&str) -> Option<String>, extra: &[(String, String)]) -> Vec<(String, String)> {
    const KEYS: [(&str, &str); 9] = [
        ("dateTimeOriginal", "拍攝時間"),
        ("model", "相機"),
        ("lensModel", "鏡頭"),
        ("focalLength", "焦段"),
        ("fNumber", "光圈"),
        ("exposureTime", "快門"),
        ("iso", "ISO"),
        ("exposureBias", "曝光補償"),
        ("creativeStyle", "創意風格"),
    ];
    let mut out = extra.to_vec();
    out.extend(KEYS.iter().filter_map(|(k, label)| field(k).map(|v| (label.to_string(), v))));
    out
}

// ------------------------------------------------------------------ the zoom bar

/// Dark bar in the bottom-right of `area`: `extra` buttons, fit, zoom %.
pub fn zoom_bar(ui: &mut Ui, area: Rect, view: &mut View, size: Vec2, extra: impl FnOnce(&mut Ui)) {
    let w = 240.0;
    let rect = Rect::from_min_size(area.right_bottom() - vec2(w + 12.0, 28.0 + 12.0), vec2(w, 28.0));
    let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(rect).layout(egui::Layout::right_to_left(egui::Align::Center)).with_class(theme::RAIL));
    // the fill goes under the buttons but is sized after them: only as wide as its content
    let fill = bar.painter().add(egui::Shape::Noop);
    bar.spacing_mut().item_spacing.x = 2.0;
    bar.add_space(8.0);
    bar.add_sized(vec2(44.0, 28.0), egui::Label::new(egui::RichText::new(view.label(area, size)).size(12.0).color(Color32::WHITE)));
    if hud_icon(&mut bar, "reset", "符合視窗（雙擊照片、0）", view.zoom > 1.0) {
        *view = View::default();
    }
    extra(&mut bar);
    bar.add_space(2.0);
    let used = Rect::from_min_max(pos2(bar.min_rect().left(), rect.top()), rect.max);
    bar.painter().set(fill, egui::Shape::rect_filled(used, 0, HUD_FILL));
}

/// A 28 px square icon on the dark bars over a photo.
pub fn hud_icon(ui: &mut Ui, glyph: &str, tip: &str, enabled: bool) -> bool {
    hud_toggle(ui, glyph, tip, enabled, false)
}

pub fn hud_toggle(ui: &mut Ui, glyph: &str, tip: &str, enabled: bool, on: bool) -> bool {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(28.0), if enabled { Sense::click() } else { Sense::hover() });
    let t = theme::t(ui);
    if on {
        ui.painter().rect_filled(rect, 0, t.accent);
    } else if r.hovered() && enabled {
        ui.painter().rect_filled(rect, 0, Color32::from_white_alpha(30));
    }
    let color = if on { t.on_accent } else if enabled { Color32::WHITE } else { Color32::from_white_alpha(70) };
    super::icons::paint(ui.painter(), rect.shrink(7.0), glyph, color);
    let r = r.on_hover_text(tip);
    enabled && r.clicked()
}

/// A thin frame around a pane (the one keys act on, in a compare).
pub fn outline(ui: &Ui, rect: Rect, color: Color32) {
    ui.painter().rect_stroke(rect, 0, Stroke::new(2.0, color), egui::StrokeKind::Inside);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zoom_keeps_point_and_clamps() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 300.0));
        let size = vec2(4000.0, 3000.0);
        let mut v = View::default();
        assert_eq!(v.image_rect(area, size), area);
        let at = pos2(100.0, 75.0);
        let before = (at - v.image_rect(area, size).min) / v.image_rect(area, size).size();
        v.zoom_at(area, size, 2.0, at);
        let r = v.image_rect(area, size);
        let after = (at - r.min) / r.size();
        assert!((before - after).length() < 1e-4);
        // zooming out below fit snaps back to fitted and centred
        v.zoom_at(area, size, 0.1, at);
        assert_eq!(v.image_rect(area, size), area);
    }

    #[test]
    fn histogram_counts_clipping() {
        let mut img = RgbaImage::from_pixel(10, 10, image::Rgba([128, 128, 128, 255]));
        for x in 0..10 {
            img.put_pixel(x, 0, image::Rgba([255, 255, 255, 255]));
        }
        let h = Hist::of(&img);
        assert!((h.white - 0.1).abs() < 1e-6);
        assert_eq!(h.black, 0.0);
        assert!(h.bins[3][128 * BINS / 256] > 0.99);
    }
}
