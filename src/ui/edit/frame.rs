//! EXIF 相框: a border with the camera, lens and exposure read from EXIF.
//!
//! The layout only knows "how wide the photo is drawn"; borders, the info bar
//! and font sizes are proportions of it, so the preview and the full-size
//! output look the same.

pub mod draw;

use super::{Job, Latest, Source, Tex, Tool, section, show_fitted, slider};
use crate::exif::Info;
use crate::ui::theme;
use draw::{Anchor, Ink, Shape, fill, luminance, paste, rgba};
use eframe::egui::{self, FontDefinitions, FontFamily, Rect, Ui, pos2, vec2};
use image::RgbaImage;

const MODES: [&str; 5] = ["下框", "上框", "上下框", "全框", "拍立得"];
const BOTTOM: usize = 0;
const TOP: usize = 1;
const BOTH: usize = 2;
const POLAROID: usize = 4;
/// default border (percent) per mode
const MODE_PAD: [f32; 5] = [0.0, 0.0, 0.0, 3.0, 2.5];
const SWATCHES: [[u8; 3]; 4] = [[0xff, 0xff, 0xff], [0xf5, 0xf1, 0xe8], [0x12, 0x12, 0x12], [0x1c, 0x1f, 0x26]];

#[derive(Clone)]
struct Opts {
    mode: usize,
    /// border, percent of the short edge
    pad: f32,
    bar_scale: f32,
    show_bar: bool,
    center: bool,
    bg: [u8; 3],
    text: [u8; 3],
    sub: [u8; 3],
    accent: [u8; 3],
    font_scale: f32,
    mono: bool,
    /// corner radii, percent of the short edge
    radius: f32,
    photo_radius: f32,
    shadow: bool,
    separator: bool,
    title: String,
    model: String,
    date: String,
    brand: String,
    params: String,
}

impl Default for Opts {
    fn default() -> Self {
        Opts {
            mode: BOTTOM,
            pad: 0.0,
            bar_scale: 1.0,
            show_bar: true,
            center: false,
            bg: [0xff; 3],
            text: [0x12; 3],
            sub: [0x8a; 3],
            accent: [0x12; 3],
            font_scale: 1.0,
            mono: false,
            radius: 0.0,
            photo_radius: 0.0,
            shadow: false,
            separator: true,
            title: String::new(),
            model: String::new(),
            date: String::new(),
            brand: String::new(),
            params: String::new(),
        }
    }
}

impl Opts {
    fn family(&self, bold: bool) -> FontFamily {
        if self.mono {
            FontFamily::Monospace
        } else if bold {
            theme::bold_family()
        } else {
            FontFamily::Proportional
        }
    }

    /// Dark background: text turns light, or nothing can be read.
    fn auto_colors(&mut self) {
        let dark = luminance(self.bg) < 0.45;
        self.text = if dark { [0xff; 3] } else { [0x12; 3] };
        self.sub = if dark { [0xb4; 3] } else { [0x8a; 3] };
        self.accent = self.text;
    }
}

struct Layout {
    w: u32,
    h: u32,
    photo: Rect,
    info: Rect,
    title: Option<Rect>,
    pad: f32,
    unit: f32,
}

/// Canvas size and where everything goes, for a photo drawn `w`×`h`.
fn layout(w: u32, h: u32, o: &Opts) -> Layout {
    let base = w.min(h) as f32;
    let pad = (base * (o.pad / 100.0).clamp(0.0, 0.15)).round();
    let bar = if o.show_bar { (base * 0.13 * o.bar_scale.clamp(0.4, 2.4)).round() } else { 0.0 };
    let (mut top, mut bottom) = (pad, pad);
    match o.mode {
        TOP => top += bar,
        BOTH => {
            top += (bar * 0.62).round();
            bottom += bar;
        }
        POLAROID => bottom += (bar * 1.9).round(),
        _ => bottom += bar,
    }
    let (cw, ch) = (w as f32 + pad * 2.0, h as f32 + top + bottom);
    let info = if o.mode == TOP { Rect::from_min_size(pos2(0.0, 0.0), vec2(cw, top)) } else { Rect::from_min_size(pos2(0.0, top + h as f32), vec2(cw, bottom)) };
    Layout {
        w: cw as u32,
        h: ch as u32,
        photo: Rect::from_min_size(pos2(pad, top), vec2(w as f32, h as f32)),
        info,
        title: (o.mode == BOTH).then(|| Rect::from_min_size(pos2(0.0, 0.0), vec2(cw, top))),
        pad,
        unit: if bar > 0.0 { bar } else { (base * 0.1).round() },
    }
}

/// The photo (already at the size to draw) in its frame.
fn render(img: &RgbaImage, o: &Opts, defs: &FontDefinitions) -> RgbaImage {
    let l = layout(img.width(), img.height(), o);
    let mut out = RgbaImage::new(l.w, l.h);
    let canvas = Rect::from_min_size(pos2(0.0, 0.0), vec2(l.w as f32, l.h as f32));
    fill(&mut out, &[Shape::new(canvas, (canvas.width().min(canvas.height()) * (o.radius / 100.0).clamp(0.0, 0.08)).round())], rgba(o.bg, 1.0));
    let ph = l.photo;
    let photo_r = (ph.width().min(ph.height()) * (o.photo_radius / 100.0).clamp(0.0, 0.08)).round();
    if o.shadow && l.pad > 0.0 {
        // soft shadow: a little lower, a few translucent layers growing outwards
        let (blur, dy, steps) = (l.pad * 0.7, l.pad * 0.16, 10);
        for i in (1..=steps).rev() {
            let grow = blur * i as f32 / steps as f32;
            let a = 0.28 / steps as f32 * 1.6 * (1.0 - i as f32 / (steps + 1) as f32);
            fill(&mut out, &[Shape::new(ph.expand(grow).translate(vec2(0.0, dy)), photo_r + grow)], [0, 0, 0, (255.0 * a) as u8]);
        }
    }
    paste(&mut out, img, ph.left() as i64, ph.top() as i64, &[Shape::new(ph, photo_r)]);

    if o.show_bar {
        let mut ink = Ink::new(defs);
        let (unit, info) = (l.unit, l.info);
        if o.center || o.mode == POLAROID {
            centered(&mut ink, &mut out, o, info, unit);
        } else {
            let cy = info.center().y + if o.mode == TOP { 0.0 } else { l.pad * 0.1 };
            let inset = l.pad.max(unit * 0.42);
            left_block(&mut ink, &mut out, o, info.left() + inset, cy, unit);
            right_block(&mut ink, &mut out, o, info.right() - inset, cy, unit);
        }
        if let Some(t) = l.title.filter(|_| !o.title.is_empty()) {
            ink.text(&mut out, &o.title, unit * 0.26 * o.font_scale, o.family(true), t.center().x, t.center().y + l.pad * 0.2, 0.5, Anchor::Middle, rgba(o.text, 1.0));
        }
    }
    out
}

/// Model over date, left-aligned.
fn left_block(ink: &mut Ink, out: &mut RgbaImage, o: &Opts, x: f32, cy: f32, unit: f32) {
    let big = unit * 0.30 * o.font_scale;
    let small = unit * 0.205 * o.font_scale;
    let gap = big * 0.34;
    let total = if o.date.is_empty() { big } else { big + gap + small };
    let y = cy - total / 2.0;
    if !o.model.is_empty() {
        ink.text(out, &o.model, big, o.family(true), x, y, 0.0, Anchor::Top, rgba(o.text, 1.0));
    }
    if !o.date.is_empty() {
        ink.text(out, &o.date, small, o.family(false), x, y + big + gap, 0.0, Anchor::Top, rgba(o.sub, 1.0));
    }
}

/// Brand | parameters, right-aligned.
fn right_block(ink: &mut Ink, out: &mut RgbaImage, o: &Opts, right: f32, cy: f32, unit: f32) {
    let gap = unit * 0.16;
    let mut x = right;
    if !o.params.is_empty() {
        x -= ink.text(out, &o.params, unit * 0.26 * o.font_scale, o.family(true), x, cy, 1.0, Anchor::Middle, rgba(o.text, 1.0)) + gap;
    }
    if o.brand.is_empty() {
        return;
    }
    if o.separator && !o.params.is_empty() {
        let (half, w) = (unit * 0.26, (unit * 0.015).max(1.0));
        fill(out, &[Shape::new(Rect::from_min_max(pos2(x - w / 2.0, cy - half), pos2(x + w / 2.0, cy + half)), 0.0)], rgba(o.sub, 0.55));
        x -= gap;
    }
    ink.text(out, &o.brand, unit * 0.30 * o.font_scale, o.family(true), x, cy, 1.0, Anchor::Middle, rgba(o.accent, 1.0));
}

/// "Brand Model" over "params　date", centred.
fn centered(ink: &mut Ink, out: &mut RgbaImage, o: &Opts, rect: Rect, unit: f32) {
    let big = unit * 0.28 * o.font_scale;
    let small = unit * 0.21 * o.font_scale;
    let join = |a: &str, b: &str, sep: &str| [a, b].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(sep);
    let line1 = join(&o.brand, &o.model, " ");
    let line2 = join(&o.params, &o.date, "　");
    let gap = big * 0.42;
    let total = if line1.is_empty() { 0.0 } else { big } + if line1.is_empty() || line2.is_empty() { 0.0 } else { gap } + if line2.is_empty() { 0.0 } else { small };
    let mut y = rect.center().y - total / 2.0;
    let cx = rect.center().x;
    if !line1.is_empty() {
        ink.text(out, &line1, big, o.family(true), cx, y, 0.5, Anchor::Top, rgba(o.text, 1.0));
        y += big + gap;
    }
    if !line2.is_empty() {
        ink.text(out, &line2, small, o.family(false), cx, y, 0.5, Anchor::Top, rgba(o.sub, 1.0));
    }
}

/// "2024:05:16 12:33:10" → "2024-05-16 12:33".
fn format_date(raw: &str) -> String {
    let raw = raw.trim();
    let b = raw.as_bytes();
    let digits = |r: std::ops::Range<usize>| b.get(r.clone()).is_some_and(|s| s.iter().all(u8::is_ascii_digit));
    let ok = digits(0..4) && b.get(4) == Some(&b':') && digits(5..7) && b.get(7) == Some(&b':') && digits(8..10) && matches!(b.get(10), Some(b' ' | b'T')) && digits(11..13) && b.get(13) == Some(&b':') && digits(14..16);
    if ok { format!("{}-{}-{} {}", &raw[0..4], &raw[5..7], &raw[8..10], &raw[11..16]) } else { raw.to_string() }
}

/// model, date, brand, params from EXIF.
fn fields(info: Option<&Info>) -> [String; 4] {
    let Some(info) = info else { return Default::default() };
    let get = |v: &Option<String>| v.as_deref().unwrap_or("").trim().to_string();
    let make = get(&info.make);
    let mut model = get(&info.model);
    // some bodies repeat the make in the model ("NIKON D750")
    if !make.is_empty() && model.to_uppercase().starts_with(&make.to_uppercase()) {
        let rest = model[make.len()..].trim();
        if !rest.is_empty() {
            model = rest.to_string();
        }
    }
    let squash = |v: &Option<String>| v.as_deref().map(|s| s.split_whitespace().collect::<String>());
    let params: Vec<String> = [squash(&info.focal_length), info.f_number.clone(), squash(&info.exposure_time), info.iso.map(|i| format!("ISO{i}"))].into_iter().flatten().filter(|s| !s.is_empty()).collect();
    let date = format_date(info.date_time_original.as_deref().or(info.date_time.as_deref()).unwrap_or(""));
    [model, date, make, params.join(" ")]
}

#[derive(Default)]
pub struct Frame {
    o: Opts,
    manual_colors: bool,
    defs: Option<FontDefinitions>,
    worker: Latest<RgbaImage>,
    tex: Tex,
}

impl Frame {
    fn request(&mut self, ctx: &egui::Context, src: &Source) {
        let (img, o) = (src.preview.clone(), self.o.clone());
        let defs = self.defs.get_or_insert_with(|| ctx.fonts(|f| f.definitions().clone())).clone();
        self.worker.request(ctx, move || render(&img, &o, &defs));
    }
}

/// A row of colour buttons; true if any changed.
/// The swatch rows share one grid: 5 equal cells (the picker + 4 presets).
const CELLS: usize = 5;

/// A colour picker button one grid cell wide.
fn picker(ui: &mut Ui, w: f32, c: &mut [u8; 3]) -> egui::Response {
    let mut color = egui::Color32::from_rgb(c[0], c[1], c[2]);
    let r = theme::color_button(ui, &mut color, egui::color_picker::Alpha::Opaque, w);
    *c = [color.r(), color.g(), color.b()];
    r
}

fn colors(ui: &mut Ui, items: [(&mut [u8; 3], &str); 3]) -> bool {
    let mut changed = false;
    let w = theme::cell_width(ui, CELLS);
    for (c, tip) in items {
        changed |= picker(ui, w, c).on_hover_text(tip).changed();
    }
    changed
}

impl Tool for Frame {
    fn title(&self) -> &'static str {
        "EXIF 相框"
    }
    fn suffix(&self) -> &'static str {
        "frame"
    }
    fn load(&mut self, ctx: &egui::Context, src: &Source) {
        [self.o.model, self.o.date, self.o.brand, self.o.params] = fields(src.info.as_ref());
        self.tex.clear();
        self.request(ctx, src);
    }

    fn panel(&mut self, ui: &mut Ui, src: &Source) {
        let o = &mut self.o;
        let mut changed = false;
        section(ui, "相框");
        let mut mode = o.mode;
        if theme::segmented(ui, &mut mode, &MODES.map(String::from), true).changed() {
            o.mode = mode;
            o.pad = MODE_PAD[mode];
            changed = true;
        }
        let mut align = o.center as usize;
        if theme::segmented(ui, &mut align, &["左右排列".to_string(), "置中".to_string()], true).on_hover_text("拍立得一律置中").changed() {
            o.center = align == 1;
            changed = true;
        }
        changed |= slider(ui, "邊框 %", &mut o.pad, 0.0..=12.0, MODE_PAD[o.mode]).changed();
        changed |= slider(ui, "資訊列高度", &mut o.bar_scale, 0.5..=2.2, 1.0).changed();
        changed |= slider(ui, "字級", &mut o.font_scale, 0.6..=1.6, 1.0).changed();
        changed |= slider(ui, "外框圓角 %", &mut o.radius, 0.0..=6.0, 0.0).changed();
        changed |= slider(ui, "照片圓角 %", &mut o.photo_radius, 0.0..=6.0, 0.0).changed();
        changed |= theme::switch_row(ui, "資訊列", &mut o.show_bar);
        changed |= theme::switch_row(ui, "分隔線", &mut o.separator);
        changed |= theme::switch_row(ui, "陰影", &mut o.shadow);

        section(ui, "顏色");
        let mut bg_changed = false;
        theme::form_row(ui, 64.0, "底色", "", |ui| {
            let w = theme::cell_width(ui, CELLS);
            bg_changed |= picker(ui, w, &mut o.bg).on_hover_text("自訂底色").changed();
            for c in SWATCHES {
                let (rect, r) = ui.allocate_exact_size(vec2(w, theme::ROW), egui::Sense::click());
                ui.painter().rect_filled(rect, 0, egui::Color32::from_rgb(c[0], c[1], c[2]));
                ui.painter().rect_stroke(rect, 0, egui::Stroke::new(1.0, theme::t(ui).separator_hex), egui::StrokeKind::Inside);
                if r.on_hover_text(format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])).clicked() {
                    o.bg = c;
                    bg_changed = true;
                }
            }
        });
        let mut auto = !self.manual_colors;
        if theme::switch_row(ui, "文字自動配色", &mut auto) {
            self.manual_colors = !auto;
            bg_changed = true;
        }
        if bg_changed && !self.manual_colors {
            o.auto_colors();
        }
        changed |= bg_changed;
        theme::form_row(ui, 64.0, "文字", "主要文字、次要文字、品牌", |ui| {
            if colors(ui, [(&mut o.text, "主要文字"), (&mut o.sub, "次要文字"), (&mut o.accent, "品牌")]) {
                self.manual_colors = true;
                changed = true;
            }
        });
        theme::form_row(ui, 64.0, "字體", "", |ui| {
            let mut f = o.mono as usize;
            if theme::segmented(ui, &mut f, &["無襯線".to_string(), "等寬".to_string()], true).changed() {
                o.mono = f == 1;
                changed = true;
            }
        });

        section(ui, "文字");
        if src.info.is_none() {
            ui.label(egui::RichText::new("這張照片沒有 EXIF").color(theme::t(ui).secondary));
        }
        for (label, hint, tip, value) in [
            ("型號", "X-T4", "", &mut o.model),
            ("時間", "2024-05-16 12:33", "", &mut o.date),
            ("品牌", "FUJIFILM", "", &mut o.brand),
            ("參數", "53mm f/3.2 1/5800s ISO640", "", &mut o.params),
            ("標題", "", "只有上下框樣式會用到", &mut o.title),
        ] {
            theme::form_row(ui, 64.0, label, tip, |ui| {
                let w = ui.available_width();
                changed |= ui.add_sized(vec2(w, theme::ROW), egui::TextEdit::singleline(value).hint_text(hint)).changed();
            });
        }
        if changed {
            self.request(ui.ctx(), src);
        }
    }

    fn stage(&mut self, ui: &mut Ui, rect: Rect, _src: &Source) {
        if let Some(img) = self.worker.poll() {
            self.tex.set(ui.ctx(), "frame-preview", &img);
        }
        if let Some(t) = self.tex.get() {
            show_fitted(ui, rect.shrink(16.0), t);
        }
    }

    fn job(&self, _src: &Source) -> Job {
        let o = self.o.clone();
        let defs = self.defs.clone().unwrap_or_default();
        Box::new(move |img, progress| {
            progress(0.2, "排版與繪製相框");
            render(img, &o, &defs)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_sizes() {
        let o = Opts::default();
        let l = layout(1000, 800, &o);
        // bottom bar 13% of the short edge, no border
        assert_eq!((l.w, l.h), (1000, 904));
        assert_eq!(l.photo.min, pos2(0.0, 0.0));
        assert_eq!(l.info.top(), 800.0);
        let p = layout(1000, 800, &Opts { mode: POLAROID, pad: 2.5, ..Opts::default() });
        // 20 border all round, the bar 1.9× at the bottom
        assert_eq!((p.w, p.h), (1040, 800 + 20 + 20 + 198));
        let b = layout(1000, 800, &Opts { mode: BOTH, ..Opts::default() });
        assert_eq!((b.photo.top(), b.h), (64.0, 800 + 64 + 104));
    }

    #[test]
    fn date_and_fields() {
        assert_eq!(format_date("2024:05:16 12:33:10"), "2024-05-16 12:33");
        assert_eq!(format_date(" whatever "), "whatever");
        let info = Info { make: Some("NIKON".into()), model: Some("NIKON D750".into()), focal_length: Some("50 mm".into()), f_number: Some("f/1.8".into()), exposure_time: Some("1/200 s".into()), iso: Some(100), ..Default::default() };
        let [model, _, brand, params] = fields(Some(&info));
        assert_eq!((model.as_str(), brand.as_str(), params.as_str()), ("D750", "NIKON", "50mm f/1.8 1/200s ISO100"));
    }

    #[test]
    fn renders_text_into_the_bar() {
        let img = RgbaImage::from_pixel(400, 300, image::Rgba([90, 120, 160, 255]));
        let o = Opts { model: "X-T4".into(), params: "23mm f/2".into(), brand: "FUJIFILM".into(), ..Opts::default() };
        let out = render(&img, &o, &draw::test_defs());
        assert_eq!(out.dimensions(), (400, 339));
        let bar_ink = (300..339).flat_map(|y| (0..400).map(move |x| (x, y))).filter(|&(x, y)| out.get_pixel(x, y).0[0] < 128).count();
        assert!(bar_ink > 50, "no text in the bar ({bar_ink})");
        assert_eq!(out.get_pixel(200, 150).0, [90, 120, 160, 255]);
    }
}
