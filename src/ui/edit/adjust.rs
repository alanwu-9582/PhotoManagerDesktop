//! 調整: Lightroom-like develop (basic, colour mixer, grading, effects), iPhone-like
//! photographic styles, spotlights and a subject mask. The pixel math is in `develop`.
//! While a control is dragged, a draft renders on a DRAFT_EDGE copy; on release the preview size.

mod develop;

use super::blur::Grid;
use super::{Job, Latest, Source, Tex, Tool, ai, hsl, section, show_fitted, slider, slider_track, subject};
use crate::models;

// slider tracks: what each control does, left to right
const WARM: [Color32; 2] = [Color32::from_rgb(70, 120, 220), Color32::from_rgb(232, 190, 60)];
const TINT: [Color32; 2] = [Color32::from_rgb(70, 170, 80), Color32::from_rgb(200, 80, 190)];
const LIGHT: [Color32; 2] = [Color32::from_rgb(28, 28, 28), Color32::from_rgb(235, 235, 235)];

fn vivid() -> [Color32; 5] {
    [Color32::from_gray(128), hsl(0.0, 0.45, 0.5), hsl(60.0, 0.65, 0.5), hsl(160.0, 0.8, 0.45), hsl(270.0, 0.9, 0.55)]
}

fn rainbow() -> [Color32; 7] {
    [0.0, 60.0, 120.0, 180.0, 240.0, 300.0, 360.0].map(|h| hsl(h, 0.85, 0.55))
}
use crate::ui::theme;
use develop::{BANDS, Params, STYLES, Spot, UNDERTONES};
use eframe::egui::{self, Color32, Pos2, Rect, Response, Sense, Stroke, Ui, pos2, vec2};
use image::RgbaImage;
use std::sync::{Arc, OnceLock};

const DRAFT_EDGE: u32 = 800;
const THUMB_EDGE: u32 = 180;
const HANDLE: f32 = 8.0;
/// how far the rotate handle sits above the shape (px)
const ROT_GAP: f32 = 26.0;
const TABS: [&str; 6] = ["基本", "風格", "色彩", "效果", "聚光燈", "遮罩"];
const SPOT_TAB: usize = 4;
const MASK_METHODS: [&str; 2] = ["快速估計", "AI 主體（U²-Net）"];

/// Develop, then keep the protected part of the picture as it was.
fn render(img: &RgbaImage, p: &Params, weight: Option<&Grid>, progress: &mut dyn FnMut(f32)) -> RgbaImage {
    let mut out = develop::render(img, p, progress);
    if let Some(w) = weight {
        subject::blend(img, &mut out, w);
    }
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Move,
    Rot,
    New,
    Rx,
    Ry,
}

struct SpotDrag {
    grab: Grab,
    start: Pos2,
    base: Spot,
}

/// 0 nothing, 1 draft, 2 final
fn want_of(r: &Response) -> u8 {
    if r.drag_stopped() {
        2
    } else if r.changed() {
        if r.dragged() { 1 } else { 2 }
    } else {
        0
    }
}

#[derive(Default)]
pub struct Adjust {
    /// spotlight frames hidden (spots still apply)
    hide_frames: bool,
    p: Params,
    tab: usize,
    hsl_mode: usize,
    /// shape of the next spotlight
    shape: usize,
    sel: Option<usize>,
    drag: Option<SpotDrag>,
    version: u64,
    tex: Tex,
    preview: Latest<(u64, RgbaImage)>,
    /// `src.preview` shrunk to DRAFT_EDGE, made on first use by a worker
    draft_src: Arc<OnceLock<RgbaImage>>,
    thumbs: Latest<(u64, Vec<RgbaImage>)>,
    thumb_tex: Vec<Tex>,
    auto: Latest<(u64, Params)>,
    /// 0 off, 1 protect the subject, 2 protect the background
    mask_mode: usize,
    mask_shift: f32,
    mask_feather: f32,
    show_mask: bool,
    /// 0 quick estimate, 1 AI
    mask_method: usize,
    /// the subject of the current picture, once detected
    subject: Option<Arc<Grid>>,
    subject_job: Latest<(u64, Grid, Option<String>)>,
    mask_error: Option<String>,
    /// the subject turned into per-pixel adjustment weights (None: no mask)
    weight: Option<Arc<Grid>>,
    overlay: Tex,
    fetch: ai::Fetch,
}

impl Adjust {
    fn refresh(&mut self, ctx: &egui::Context, src: &Source, want: u8) {
        let (p, v, weight) = (self.p.clone(), self.version, self.weight.clone());
        if want == 1 {
            let (cache, preview) = (self.draft_src.clone(), src.preview.clone());
            self.preview.request(ctx, move || {
                let d = cache.get_or_init(|| crate::imaging::shrunk(&preview, DRAFT_EDGE));
                (v, render(d, &p, weight.as_deref(), &mut |_| {}))
            });
        } else if want == 2 {
            let preview = src.preview.clone();
            self.preview.request(ctx, move || (v, render(&preview, &p, weight.as_deref(), &mut |_| {})));
        }
    }

    fn detect_subject(&mut self, ctx: &egui::Context, src: &Source) {
        self.subject = None;
        let (img, v, use_ai) = (src.preview.clone(), self.version, self.mask_method == 1);
        self.subject_job.request(ctx, move || {
            let (m, err) = subject::detect(&img, use_ai);
            (v, m, err)
        });
    }

    /// The weights from the subject and the mask settings, and the red overlay of what is protected.
    fn rebuild_weight(&mut self, ctx: &egui::Context) {
        self.weight = match (&self.subject, self.mask_mode) {
            (Some(s), 1 | 2) => Some(Arc::new(subject::weight(s, self.mask_mode, self.mask_shift, self.mask_feather))),
            _ => None,
        };
        match &self.weight {
            Some(w) => {
                let raw = w.d.iter().flat_map(|&a| [230, 40, 40, ((1.0 - a) * 120.0) as u8]).collect();
                let img = RgbaImage::from_raw(w.w as u32, w.h as u32, raw).expect("overlay size");
                self.overlay.set(ctx, "adjust-mask", &img);
            }
            None => self.overlay.clear(),
        }
    }

    fn poll(&mut self, ctx: &egui::Context, src: &Source) {
        if let Some((v, img)) = self.preview.poll()
            && v == self.version
        {
            self.tex.set(ctx, "adjust-preview", &img);
        }
        if let Some((v, imgs)) = self.thumbs.poll()
            && v == self.version
        {
            self.thumb_tex.resize_with(imgs.len(), Tex::default);
            for (i, (t, img)) in self.thumb_tex.iter_mut().zip(&imgs).enumerate() {
                t.set(ctx, &format!("adjust-style-{i}"), img);
            }
        }
        if let Some((v, p)) = self.auto.poll()
            && v == self.version
        {
            self.p = p;
            self.refresh(ctx, src, 2);
        }
        if let Some((v, m, err)) = self.subject_job.poll()
            && v == self.version
        {
            self.subject = Some(Arc::new(m));
            self.mask_error = err;
            self.rebuild_weight(ctx);
            self.refresh(ctx, src, 2);
        }
    }

    fn mask(&mut self, ui: &mut Ui, src: &Source) -> u8 {
        let ctx = ui.ctx().clone();
        if self.subject.is_none() && !self.subject_job.busy() {
            self.detect_subject(&ctx, src);
        }
        let mut w = 0;
        section(ui, "主體");
        let mut redo = false;
        ui.horizontal(|ui| {
            let r = theme::name_cell(ui, 84.0, "辨識", Sense::hover());
            r.on_hover_text("快速估計：看顏色、遠近與位置猜主體\nAI 主體：U²-Net 模型，邊緣準得多，第一次要下載");
            let before = self.mask_method;
            let w = ui.available_width() - theme::ROW - ui.spacing().item_spacing.x;
            egui::ComboBox::from_id_salt("mask-method").width(w).selected_text(MASK_METHODS[self.mask_method]).show_ui(ui, |ui| {
                for (i, l) in MASK_METHODS.iter().enumerate() {
                    ui.selectable_value(&mut self.mask_method, i, *l);
                }
            });
            redo |= before != self.mask_method;
            redo |= theme::icon(ui, "reset", "重新辨識", self.subject.is_some()).clicked();
        });
        // one fixed row under the choice: download, its progress, or the status
        let status = match (&self.subject, &self.mask_error) {
            (None, _) => "辨識中…".to_string(),
            (Some(_), Some(e)) => format!("改用快速估計：{e}"),
            (Some(_), None) if self.mask_method == 1 => "已用 AI 辨識主體".to_string(),
            (Some(_), None) => "已辨識主體".to_string(),
        };
        ui.horizontal(|ui| {
            ui.add_space(84.0 + ui.spacing().item_spacing.x);
            redo |= self.fetch.slot(ui, &models::SUBJECT, self.mask_method == 1, &status) && self.mask_method == 1;
        });
        if redo {
            self.detect_subject(&ctx, src);
        }
        section(ui, "套用範圍");
        let modes = ["不遮罩".to_string(), "遮罩主體".to_string(), "遮罩背景".to_string()];
        let mut changed = theme::segmented(ui, &mut self.mask_mode, &modes, true)
            .on_hover_text("遮罩主體：調整只套用到背景\n遮罩背景：調整只套用到主體")
            .changed();
        let on = self.mask_mode != 0;
        ui.add_enabled_ui(on, |ui| {
            for (label, v, d) in [("範圍", &mut self.mask_shift, 0.0), ("羽化", &mut self.mask_feather, 30.0)] {
                let range = if label == "範圍" { -100.0..=100.0 } else { 0.0..=100.0 };
                let r = slider(ui, label, v, range, d);
                changed |= r.changed();
                w = w.max(want_of(&r));
            }
            theme::switch_row(ui, "顯示遮罩範圍（紅色是不調整的地方）", &mut self.show_mask);
        });
        if changed {
            self.rebuild_weight(&ctx);
            w = w.max(1);
        }
        w
    }

    // ---------------------------------------------------------------- panel tabs

    fn basic(&mut self, ui: &mut Ui) -> u8 {
        let p = &mut self.p;
        let mut w = 0;
        section(ui, "白平衡");
        w = w.max(want_of(&slider_track(ui, "色溫", &mut p.temp, -100.0..=100.0, 0.0, &WARM)));
        w = w.max(want_of(&slider_track(ui, "色調", &mut p.tint, -100.0..=100.0, 0.0, &TINT)));
        section(ui, "色調");
        for (label, v, lo, hi) in [
            ("曝光", &mut p.exposure, -5.0, 5.0),
            ("對比", &mut p.contrast, -100.0, 100.0),
            ("亮部", &mut p.highlights, -100.0, 100.0),
            ("陰影", &mut p.shadows, -100.0, 100.0),
            ("白色", &mut p.whites, -100.0, 100.0),
            ("黑色", &mut p.blacks, -100.0, 100.0),
        ] {
            let track: &[Color32] = if label == "對比" { &[] } else { &LIGHT };
            w = w.max(want_of(&slider_track(ui, label, v, lo..=hi, 0.0, track)));
        }
        section(ui, "外觀");
        let vivid = vivid();
        for (label, v) in [("紋理", &mut p.texture), ("清晰度", &mut p.clarity), ("去朦朧", &mut p.dehaze), ("細節飽和度", &mut p.vibrance), ("飽和度", &mut p.saturation)] {
            let track: &[Color32] = if label.contains("飽和") { &vivid } else { &[] };
            w = w.max(want_of(&slider_track(ui, label, v, -100.0..=100.0, 0.0, track)));
        }
        w
    }

    /// 自動 and 全部重設, above the tabs: they set values on every tab.
    fn actions(&mut self, ui: &mut Ui, src: &Source) -> u8 {
        let half = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
        let (mut auto, mut reset) = (false, false);
        ui.horizontal(|ui| {
            let b = egui::Button::new(theme::with_icon_room("自動調整")).min_size(vec2(half, theme::ROW));
            auto = theme::icon_button(ui, !self.auto.busy(), b, "auto", false)
                .on_hover_text("依照片調整白平衡、色調（曝光、對比、亮部、陰影、白色、黑色、去朦朧）、外觀（紋理、清晰度、細節飽和度）與色彩混合")
                .clicked();
            let b = egui::Button::new(theme::with_icon_room("全部重設")).min_size(vec2(half, theme::ROW));
            reset = theme::icon_button(ui, true, b, "reset", false).on_hover_text("所有調整回到預設值（遮罩保留）").clicked();
        });
        if auto {
            let (img, p, v) = (src.preview.clone(), self.p.clone(), self.version);
            self.auto.request(ui.ctx(), move || (v, develop::auto_all(&img, &p)));
        }
        if reset {
            self.p = Params::default();
            self.sel = None;
            return 2;
        }
        0
    }

    fn style(&mut self, ui: &mut Ui) -> u8 {
        let mut w = 0;
        for (title, range) in [("膚色基調", 0..UNDERTONES), ("氛圍", UNDERTONES..STYLES.len())] {
            section(ui, title);
            let gap = 6.0;
            let tw = ((ui.available_width() - gap * 2.0) / 3.0).floor();
            let idx: Vec<usize> = range.collect();
            for row in idx.chunks(3) {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for &i in row {
                        if self.tile(ui, i, tw).clicked() && self.p.style != i {
                            self.p.style = i;
                            w = 2;
                        }
                    }
                });
            }
        }
        section(ui, "微調");
        ui.horizontal(|ui| {
            w = w.max(self.pad(ui));
            ui.vertical(|ui| {
                let t = theme::t(ui);
                ui.label(STYLES[self.p.style].name);
                ui.label(egui::RichText::new(format!("色調 {:+.0}\n色彩 {:+.0}", self.p.tone, self.p.color)).color(t.secondary));
            });
        });
        let r = slider(ui, "色盤", &mut self.p.palette, 0.0..=100.0, 100.0).on_hover_text("風格的顏色有多強");
        w.max(want_of(&r))
    }

    /// A style: its look on this photo + its name. Selected: accent outline.
    fn tile(&self, ui: &mut Ui, i: usize, tw: f32) -> Response {
        let name = STYLES[i].name;
        let (rect, r) = ui.allocate_exact_size(vec2(tw, 92.0), Sense::click());
        let t = theme::t(ui);
        let thumb = Rect::from_min_size(rect.min + vec2(3.0, 3.0), vec2(tw - 6.0, 64.0));
        let painter = ui.painter();
        painter.rect_filled(thumb, 0, t.fill);
        if let Some(tex) = self.thumb_tex.get(i).and_then(|t| t.get()) {
            // cover: crop to the tile's aspect, centred
            let [pw, ph] = tex.resolution().map(|v| v as f32);
            let k = (thumb.width() / pw).max(thumb.height() / ph);
            let (su, sv) = (thumb.width() / k / pw, thumb.height() / k / ph);
            let uv = Rect::from_min_max(pos2((1.0 - su) / 2.0, (1.0 - sv) / 2.0), pos2((1.0 + su) / 2.0, (1.0 + sv) / 2.0));
            painter.image(tex.id(), thumb, uv, Color32::WHITE);
        }
        let on = self.p.style == i;
        if on {
            painter.rect_stroke(thumb.expand(1.5), 0, Stroke::new(2.5, t.accent), egui::StrokeKind::Middle);
        } else if r.hovered() {
            painter.rect_stroke(thumb, 0, Stroke::new(1.2, t.tertiary), egui::StrokeKind::Inside);
        }
        let font = if on { egui::FontId::new(12.0, theme::bold_family()) } else { egui::FontId::proportional(12.0) };
        painter.text(pos2(rect.center().x, thumb.bottom() + 6.0), egui::Align2::CENTER_TOP, name, font, if on { t.label } else { t.secondary });
        r.on_hover_text(name)
    }

    /// Square pad: up/down = tone, left/right = colour, each -100..100. Double-click: centre.
    fn pad(&mut self, ui: &mut Ui) -> u8 {
        const SIZE: f32 = 188.0;
        let (rect, r) = ui.allocate_exact_size(vec2(SIZE, SIZE), Sense::click_and_drag());
        let r = r.on_hover_text("上下：色調（往上陰影變亮、往下陰影變深）\n左右：色彩（往左淡、往右濃）\n按兩下回到中間");
        let area = rect.shrink(14.0);
        let mut w = 0;
        if r.double_clicked() {
            (self.p.tone, self.p.color) = (0.0, 0.0);
            w = 2;
        } else if r.is_pointer_button_down_on()
            && let Some(pos) = r.interact_pointer_pos()
        {
            let col = ((pos.x - area.center().x) / (area.width() / 2.0) * 100.0).clamp(-100.0, 100.0).round();
            let tone = (-(pos.y - area.center().y) / (area.height() / 2.0) * 100.0).clamp(-100.0, 100.0).round();
            if (tone, col) != (self.p.tone, self.p.color) {
                (self.p.tone, self.p.color) = (tone, col);
                w = 1;
            }
        }
        if r.drag_stopped() || r.clicked() {
            w = 2;
        }
        if r.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Crosshair);
        }
        let t = theme::t(ui);
        let painter = ui.painter();
        painter.rect_filled(rect, 0, t.content);
        // faint hint of the axes: pale left, rich (warm) right, light top, deep bottom
        let mut mesh = egui::Mesh::default();
        for (p, c) in [
            (rect.left_top(), Color32::from_rgba_unmultiplied(200, 200, 200, 40)),
            (rect.right_top(), Color32::from_rgba_unmultiplied(255, 170, 120, 60)),
            (rect.right_bottom(), Color32::from_rgba_unmultiplied(120, 50, 20, 70)),
            (rect.left_bottom(), Color32::from_rgba_unmultiplied(40, 40, 40, 70)),
        ] {
            mesh.colored_vertex(p, c);
        }
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(mesh);
        painter.rect_stroke(rect, 0, Stroke::new(1.0, t.separator_hex), egui::StrokeKind::Inside);
        let n = 11;
        for i in 0..n {
            for j in 0..n {
                let p = pos2(area.left() + area.width() * i as f32 / (n - 1) as f32, area.top() + area.height() * j as f32 / (n - 1) as f32);
                let rad = if i == n / 2 || j == n / 2 { 2.0 } else { 1.3 };
                painter.circle_filled(p, rad, t.tertiary.gamma_multiply(0.55));
            }
        }
        let font = egui::FontId::new(11.0, theme::bold_family());
        painter.text(pos2(rect.center().x, rect.top() + 1.0), egui::Align2::CENTER_TOP, "亮", font.clone(), t.secondary);
        painter.text(pos2(rect.center().x, rect.bottom() - 1.0), egui::Align2::CENTER_BOTTOM, "深", font.clone(), t.secondary);
        painter.text(pos2(rect.left() + 7.0, rect.center().y), egui::Align2::CENTER_CENTER, "淡", font.clone(), t.secondary);
        painter.text(pos2(rect.right() - 7.0, rect.center().y), egui::Align2::CENTER_CENTER, "濃", font, t.secondary);
        let c = pos2(area.center().x + self.p.color / 100.0 * area.width() / 2.0, area.center().y - self.p.tone / 100.0 * area.height() / 2.0);
        painter.circle(c, 9.0, Color32::WHITE, Stroke::new(1.0, Color32::from_black_alpha(90)));
        painter.circle_filled(c, 4.0, t.accent);
        w
    }

    fn color(&mut self, ui: &mut Ui) -> u8 {
        let mut w = 0;
        section(ui, "色彩混合");
        let modes = ["色相".to_string(), "飽和度".to_string(), "明亮度".to_string()];
        theme::segmented(ui, &mut self.hsl_mode, &modes, true);
        for (i, (name, h)) in BANDS.iter().enumerate() {
            let track = match self.hsl_mode {
                0 => vec![hsl(h - 30.0, 0.85, 0.5), hsl(*h, 0.85, 0.5), hsl(h + 30.0, 0.85, 0.5)],
                1 => vec![Color32::from_gray(128), hsl(*h, 0.9, 0.5)],
                _ => vec![hsl(*h, 0.8, 0.15), hsl(*h, 0.8, 0.85)],
            };
            w = w.max(want_of(&slider_track(ui, name, &mut self.p.hsl[i][self.hsl_mode], -100.0..=100.0, 0.0, &track)));
        }
        section(ui, "顏色分級");
        let p = &mut self.p;
        let (rainbow, sh, hi) = (rainbow(), [Color32::from_gray(128), hsl(p.sh_hue, 0.9, 0.5)], [Color32::from_gray(128), hsl(p.hi_hue, 0.9, 0.5)]);
        for (label, v, lo, hi_v, d, track) in [
            ("陰影色相", &mut p.sh_hue, 0.0, 360.0, 220.0, &rainbow[..]),
            ("陰影飽和", &mut p.sh_sat, 0.0, 100.0, 0.0, &sh[..]),
            ("亮部色相", &mut p.hi_hue, 0.0, 360.0, 40.0, &rainbow[..]),
            ("亮部飽和", &mut p.hi_sat, 0.0, 100.0, 0.0, &hi[..]),
            ("平衡", &mut p.balance, -100.0, 100.0, 0.0, &LIGHT[..]),
        ] {
            w = w.max(want_of(&slider_track(ui, label, v, lo..=hi_v, d, track)));
        }
        w
    }

    fn effects(&mut self, ui: &mut Ui) -> u8 {
        let p = &mut self.p;
        let mut w = 0;
        section(ui, "色調曲線");
        let [s0, s1, s2, s3] = &mut p.curve;
        for (label, v) in [("陰影區", s0), ("深色調", s1), ("淺色調", s2), ("亮部", s3)] {
            w = w.max(want_of(&slider_track(ui, label, v, -100.0..=100.0, 0.0, &LIGHT)));
        }
        section(ui, "細節");
        w = w.max(want_of(&slider(ui, "銳利化", &mut p.sharpen, 0.0..=150.0, 0.0)));
        w = w.max(want_of(&slider(ui, "半徑", &mut p.sharpen_radius, 0.5..=3.0, 1.0)));
        w = w.max(want_of(&slider(ui, "雜訊抑制", &mut p.noise, 0.0..=100.0, 0.0)));
        w = w.max(want_of(&slider(ui, "顏色雜訊", &mut p.noise_color, 0.0..=100.0, 0.0)));
        section(ui, "暈影");
        w = w.max(want_of(&slider_track(ui, "總量", &mut p.vignette, -100.0..=100.0, 0.0, &LIGHT)));
        w = w.max(want_of(&slider(ui, "中點", &mut p.vig_mid, 0.0..=100.0, 50.0)));
        w = w.max(want_of(&slider(ui, "羽化", &mut p.vig_feather, 0.0..=100.0, 50.0)));
        section(ui, "顆粒");
        w = w.max(want_of(&slider(ui, "總量", &mut p.grain, 0.0..=100.0, 0.0)));
        w = w.max(want_of(&slider(ui, "大小", &mut p.grain_size, 0.0..=100.0, 25.0)));
        w
    }

    fn spots(&mut self, ui: &mut Ui) -> u8 {
        let mut w = 0;
        section(ui, "形狀");
        let shapes = ["橢圓".to_string(), "矩形".to_string(), "光帶".to_string()];
        let r = theme::segmented(ui, &mut self.shape, &shapes, true)
            .on_hover_text("在照片上拖曳畫出聚光燈（光帶沿著拖曳的方向）\n拖中間移動、拖邊上的點改大小、拖上方的圓點旋轉，Delete 刪除");
        // the shape applies to new spotlights, and to the selected one
        if r.changed()
            && let Some(s) = self.sel.and_then(|i| self.p.spots.get_mut(i))
        {
            if self.shape == 2 {
                s.rx = 0.5;
                s.ry = s.ry.min(0.15);
            }
            s.shape = self.shape;
            w = 2;
        }
        let n = self.p.spots.len();
        ui.horizontal(|ui| {
            let info = match self.sel {
                Some(i) => format!("聚光燈 {} / {n}", i + 1),
                None if n == 0 => "還沒有聚光燈".into(),
                None => format!("共 {n} 個"),
            };
            ui.label(egui::RichText::new(info).color(theme::t(ui).secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon(ui, "delete", "刪除選取的聚光燈（Delete）", self.sel.is_some()).clicked() {
                    w = w.max(self.remove_spot());
                }
                if theme::icon(ui, "plus", "在畫面中間加一個聚光燈", true).clicked() {
                    self.add_spot(0.5, 0.5, 0.18, 0.22);
                    w = 2;
                }
            });
        });
        if let Some(s) = self.sel.and_then(|i| self.p.spots.get_mut(i)) {
            section(ui, "選取的聚光燈");
            w = w.max(want_of(&slider_track(ui, "亮度", &mut s.ev, -2.0..=3.0, 0.8, &LIGHT)));
            w = w.max(want_of(&slider(ui, "羽化", &mut s.feather, 0.0..=100.0, 60.0)));
            w = w.max(want_of(&slider_track(ui, "色溫", &mut s.warmth, -100.0..=100.0, 0.0, &WARM)));
            w = w.max(want_of(&slider(ui, "角度", &mut s.angle, -90.0..=90.0, 0.0)));
        }
        section(ui, "周圍");
        ui.add_enabled_ui(n > 0, |ui| {
            w = w.max(want_of(&slider(ui, "周圍壓暗", &mut self.p.spot_dim, 0.0..=100.0, 35.0)));
        });
        w
    }

    // ---------------------------------------------------------------- spotlights on the photo

    fn add_spot(&mut self, cx: f32, cy: f32, rx: f32, ry: f32) {
        let (rx, ry) = if self.shape == 2 { (0.5, ry.max(0.07)) } else { (rx, ry) };
        self.p.spots.push(Spot { shape: self.shape, cx, cy, rx, ry, angle: 0.0, ev: 0.8, feather: 60.0, warmth: 0.0 });
        self.sel = Some(self.p.spots.len() - 1);
    }

    fn remove_spot(&mut self) -> u8 {
        let Some(i) = self.sel.filter(|i| *i < self.p.spots.len()) else { return 0 };
        self.p.spots.remove(i);
        self.sel = self.p.spots.len().checked_sub(1);
        2
    }

    /// Centre and radii on screen.
    fn geo(s: &Spot, r: Rect) -> (Pos2, f32, f32) {
        let edge = r.width().max(r.height());
        (pos2(r.left() + s.cx * r.width(), r.top() + s.cy * r.height()), s.rx * edge, s.ry * edge)
    }

    /// (x, y) in the spot's rotated frame → screen.
    fn at(c: Pos2, angle: f32, x: f32, y: f32) -> Pos2 {
        let (s, co) = angle.to_radians().sin_cos();
        pos2(c.x + x * co - y * s, c.y + x * s + y * co)
    }

    /// Resize handles + the rotate handle. A beam has no length, only width handles.
    fn handles(s: &Spot, r: Rect) -> Vec<(Grab, Pos2)> {
        let (c, rx, ry) = Self::geo(s, r);
        let mut out = vec![(Grab::Ry, Self::at(c, s.angle, 0.0, ry)), (Grab::Ry, Self::at(c, s.angle, 0.0, -ry))];
        if s.shape != 2 {
            out.push((Grab::Rx, Self::at(c, s.angle, rx, 0.0)));
            out.push((Grab::Rx, Self::at(c, s.angle, -rx, 0.0)));
        }
        out.push((Grab::Rot, Self::at(c, s.angle, 0.0, -ry - ROT_GAP)));
        out
    }

    fn hit(&self, r: Rect, pos: Pos2) -> Option<(usize, Grab)> {
        if let Some(i) = self.sel.filter(|i| *i < self.p.spots.len()) {
            for (g, pt) in Self::handles(&self.p.spots[i], r) {
                let d = pos - pt;
                if d.x.abs() + d.y.abs() <= HANDLE + 4.0 {
                    return Some((i, g));
                }
            }
        }
        (0..self.p.spots.len()).rev().find_map(|i| {
            let s = &self.p.spots[i];
            let (c, rx, ry) = Self::geo(s, r);
            let (sa, ca) = s.angle.to_radians().sin_cos();
            let (dx, dy) = (pos.x - c.x, pos.y - c.y);
            let u = (dx * ca + dy * sa) / rx.max(1.0);
            let v = (-dx * sa + dy * ca) / ry.max(1.0);
            let inside = match s.shape {
                2 => v.abs() <= 1.0 && r.contains(pos),
                1 => u.abs().powi(6) + v.abs().powi(6) <= 1.0,
                _ => u * u + v * v <= 1.0,
            };
            inside.then_some((i, Grab::Move))
        })
    }

    /// Pointer input on the photo: draw, move, resize, rotate. Returns the render wanted.
    fn spot_input(&mut self, ui: &mut Ui, stage: Rect, r: Rect) -> u8 {
        let resp = ui.interact(stage, ui.scope_id().with("adjust-spots"), Sense::click_and_drag());
        let (pressed, down, released, pos) = ui.input(|i| (i.pointer.primary_pressed(), i.pointer.primary_down(), i.pointer.primary_released(), i.pointer.interact_pos()));
        let Some(pos) = pos else { return 0 };
        if self.drag.is_none() && resp.hovered() {
            let icon = match self.hit(r, pos) {
                Some((_, Grab::Move)) => egui::CursorIcon::Move,
                Some((_, Grab::Rot)) => egui::CursorIcon::PointingHand,
                Some(_) => egui::CursorIcon::ResizeNwSe,
                None => egui::CursorIcon::Crosshair,
            };
            ui.ctx().set_cursor_icon(icon);
        }
        if pressed && resp.hovered() {
            match self.hit(r, pos) {
                Some((i, grab)) => {
                    self.sel = Some(i);
                    self.drag = Some(SpotDrag { grab, start: pos, base: self.p.spots[i] });
                }
                None if r.contains(pos) => {
                    self.add_spot((pos.x - r.left()) / r.width(), (pos.y - r.top()) / r.height(), 0.02, 0.02);
                    let base = self.p.spots[self.p.spots.len() - 1];
                    self.drag = Some(SpotDrag { grab: Grab::New, start: pos, base });
                }
                None => {}
            }
            return 0;
        }
        let Some(d) = &self.drag else { return 0 };
        let Some(s) = self.sel.and_then(|i| self.p.spots.get_mut(i)) else {
            self.drag = None;
            return 0;
        };
        if released || !down {
            let grab = d.grab;
            self.drag = None;
            if grab == Grab::New && s.shape == 2 {
                (s.rx, s.ry) = (0.5, 0.07);
            } else if grab == Grab::New && s.rx < 0.03 && s.ry < 0.03 {
                // a click without a drag: a default size
                (s.rx, s.ry) = (0.16, 0.2);
            }
            return 2;
        }
        let before = *s;
        let b = &d.base;
        let edge = r.width().max(r.height());
        // fold an angle into -90..90 (a shape turned 180° is the same shape)
        let fold = |a: f32| {
            let a = (a + 180.0).rem_euclid(360.0) - 180.0;
            if a > 90.0 { a - 180.0 } else if a < -90.0 { a + 180.0 } else { a }
        };
        match d.grab {
            Grab::Move => {
                s.cx = (b.cx + (pos.x - d.start.x) / r.width()).clamp(-0.2, 1.2);
                s.cy = (b.cy + (pos.y - d.start.y) / r.height()).clamp(-0.2, 1.2);
            }
            Grab::Rot => {
                let (c, _, _) = Self::geo(b, r);
                s.angle = fold((pos.y - c.y).atan2(pos.x - c.x).to_degrees() + 90.0).round();
            }
            Grab::New if s.shape == 2 => {
                // a beam runs the way the pointer is dragged; its width is changed with the handles later
                let (dx, dy) = (pos.x - d.start.x, pos.y - d.start.y);
                if dx.hypot(dy) > 6.0 {
                    s.angle = fold(dy.atan2(dx).to_degrees()).round();
                }
            }
            grab => {
                let (c, _, _) = Self::geo(b, r);
                let (sa, ca) = b.angle.to_radians().sin_cos();
                let (dx, dy) = (pos.x - c.x, pos.y - c.y);
                let u = (dx * ca + dy * sa).abs() / edge;
                let v = (-dx * sa + dy * ca).abs() / edge;
                if grab != Grab::Ry {
                    s.rx = u.max(0.02);
                }
                if grab != Grab::Rx {
                    s.ry = v.max(0.02);
                }
            }
        }
        if *s != before { 1 } else { 0 }
    }

    fn paint_spots(&self, ui: &Ui, r: Rect) {
        let painter = ui.painter().with_clip_rect(ui.clip_rect());
        let long = r.width().hypot(r.height());
        let dark = Stroke::new(3.0, Color32::from_black_alpha(120));
        for (i, s) in self.p.spots.iter().enumerate() {
            let (c, rx, ry) = Self::geo(s, r);
            let sel = self.sel == Some(i);
            let outline = |k: f32| -> Vec<Vec<Pos2>> {
                let (rx, ry) = (rx * k, ry * k);
                match s.shape {
                    2 => [-ry, ry].iter().map(|y| vec![Self::at(c, s.angle, -long, *y), Self::at(c, s.angle, long, *y)]).collect(),
                    shape => vec![
                        (0..=72)
                            .map(|j| {
                                let (sn, cs) = (j as f32 / 72.0 * std::f32::consts::TAU).sin_cos();
                                // rect: the super-ellipse |u|^6 + |v|^6 = 1 the mask uses
                                let (u, v) = if shape == 1 { (cs.signum() * cs.abs().cbrt(), sn.signum() * sn.abs().cbrt()) } else { (cs, sn) };
                                Self::at(c, s.angle, rx * u, ry * v)
                            })
                            .collect(),
                    ],
                }
            };
            // a beam is infinite: only inside the photo
            let p = if s.shape == 2 { painter.with_clip_rect(r.intersect(ui.clip_rect())) } else { painter.clone() };
            for line in outline(1.0) {
                p.add(egui::Shape::line(line.clone(), dark));
                if sel {
                    p.add(egui::Shape::line(line, Stroke::new(1.4, Color32::from_white_alpha(235))));
                } else {
                    p.extend(egui::Shape::dashed_line(&line, Stroke::new(1.4, Color32::from_white_alpha(150)), 6.0, 4.0));
                }
            }
            if sel {
                let f = (s.feather / 100.0).max(0.02);
                for line in outline(1.0 - f) {
                    p.extend(egui::Shape::dotted_line(&line, Color32::from_white_alpha(90), 4.0, 0.8));
                }
                painter.line_segment([Self::at(c, s.angle, 0.0, -ry), Self::at(c, s.angle, 0.0, -ry - ROT_GAP)], Stroke::new(1.0, Color32::from_white_alpha(170)));
            }
            let edge = Stroke::new(1.0, Color32::from_black_alpha(120));
            painter.circle(c, 4.0, if sel { Color32::from_rgb(255, 214, 10) } else { Color32::from_white_alpha(200) }, edge);
            if sel {
                for (g, pt) in Self::handles(s, r) {
                    if g == Grab::Rot {
                        painter.circle(pt, HANDLE / 2.0 + 1.0, Color32::WHITE, edge);
                    } else {
                        let sq = Rect::from_center_size(pt, vec2(HANDLE, HANDLE));
                        painter.rect(sq, 0, Color32::WHITE, edge, egui::StrokeKind::Inside);
                    }
                }
            }
        }
    }
}

impl Tool for Adjust {
    fn title(&self) -> &'static str {
        "調整"
    }

    fn suffix(&self) -> &'static str {
        "adjust"
    }

    fn load(&mut self, ctx: &egui::Context, src: &Source) {
        self.version = src.version;
        self.tex.set(ctx, "adjust-preview", &src.preview);
        self.draft_src = Default::default();
        self.drag = None;
        // a new picture starts clean, so a stashed result is never adjusted twice
        self.p = Params::default();
        self.sel = None;
        (self.mask_mode, self.subject, self.weight, self.mask_error) = (0, None, None, None);
        self.overlay.clear();
        // each style on a small copy of this photo, for the tiles
        let (img, v) = (src.preview.clone(), self.version);
        self.thumbs.request(ctx, move || {
            let tiny = crate::imaging::shrunk(&img, THUMB_EDGE);
            (v, (0..STYLES.len()).map(|i| develop::render(&tiny, &Params { style: i, ..Params::default() }, &mut |_| {})).collect())
        });
    }

    fn panel(&mut self, ui: &mut Ui, src: &Source) {
        let first = self.actions(ui, src);
        ui.add_space(8.0);
        let labels = TABS.map(String::from);
        theme::segmented(ui, &mut self.tab, &labels, true);
        let want = match self.tab {
            0 => self.basic(ui),
            1 => self.style(ui),
            2 => self.color(ui),
            3 => self.effects(ui),
            SPOT_TAB => self.spots(ui),
            _ => self.mask(ui, src),
        }
        .max(first);
        let delete = self.tab == SPOT_TAB && ui.ctx().memory(|m| m.focused().is_none()) && ui.input(|i| i.key_pressed(egui::Key::Delete));
        let want = if delete { want.max(self.remove_spot()) } else { want };
        self.refresh(ui.ctx(), src, want);
    }

    fn shown(&self) -> Option<&Tex> {
        Some(&self.tex)
    }

    fn stage(&mut self, ui: &mut Ui, rect: Rect, src: &Source) {
        let ctx = ui.ctx().clone();
        self.poll(&ctx, src);
        let Some(tex) = self.tex.get() else { return };
        let at = show_fitted(ui, rect.shrink(16.0), tex);
        if self.tab == SPOT_TAB && !self.hide_frames {
            let want = self.spot_input(ui, rect, at);
            self.refresh(&ctx, src, want);
            self.paint_spots(ui, at);
        }
        if self.show_mask && self.mask_mode != 0
            && let Some(o) = self.overlay.get()
        {
            ui.painter().image(o.id(), at, Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)), Color32::WHITE);
        }
    }

    fn hud(&mut self, ui: &mut Ui) {
        if self.tab == SPOT_TAB && super::super::viewer::hud_toggle(ui, "eye", "隱藏聚光燈框線（效果照樣套用）", true, self.hide_frames) {
            self.hide_frames = !self.hide_frames;
        }
    }

    fn job(&self, _src: &Source) -> Job {
        let (p, weight) = (self.p.clone(), self.weight.clone());
        Box::new(move |img, progress| {
            progress(0.03, "準備原尺寸");
            render(img, &p, weight.as_deref(), &mut |f| progress(0.05 + 0.85 * f, "套用調整"))
        })
    }
}
