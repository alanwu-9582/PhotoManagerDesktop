//! The frame every edit tool shares: the photo on a dark stage on the left,
//! the settings column on the right (only it scrolls), output at its foot.
//!
//! One picture is shared by all tools (`Source`). "Stash" (Ctrl+Shift+S)
//! keeps a full-size result in memory; "Save" (Ctrl+S) writes a file. Either
//! way the result becomes the shared picture, so the next tool continues
//! from it without another JPEG round trip.
//! Full-size work (decode, preview shrink, export) never runs on the UI thread. Hold Space to see the picture as
//! it came in. Slow work never runs on the UI thread: tools preview on a
//! downscaled copy through `Latest`, and the full-size job runs on export.

pub mod adjust;
mod ai;
pub mod blur;
pub mod crop;
pub mod frame;
pub mod palette;
mod subject;

use super::{App, Page, Tone, theme};
use crate::exif::Info;
use crate::imaging;
use eframe::egui::{self, Rect, Ui, Vec2};
use image::RgbaImage;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

/// Long edge of the copy tools preview on.
pub const PREVIEW_EDGE: u32 = 1600;
/// Width of the settings column.
pub const PANEL_W: f32 = 340.0;

/// The full-size render of a tool's current settings. `progress(0..1, what)`.
pub type Job = Box<dyn FnOnce(&RgbaImage, &dyn Fn(f32, &str)) -> RgbaImage + Send>;

/// The picture all tools edit.
#[derive(Clone)]
pub struct Source {
    pub path: String,
    pub photo_id: Option<u64>,
    pub image: Arc<RgbaImage>,
    /// `image` shrunk to PREVIEW_EDGE
    pub preview: Arc<RgbaImage>,
    pub info: Option<Info>,
    /// the original photo's path (before any tool)
    pub origin: String,
    /// which tool made it, if any
    pub made_by: Option<&'static str>,
    /// bumped on every new picture
    pub version: u64,
}

/// What a tool implements.
pub trait Tool {
    fn title(&self) -> &'static str;
    /// file name suffix: photo_<suffix>.jpg
    fn suffix(&self) -> &'static str;
    /// A new picture came in: reset what depends on it (keep the settings).
    fn load(&mut self, ctx: &egui::Context, src: &Source);
    /// The settings column (above the output buttons).
    fn panel(&mut self, ui: &mut Ui, src: &Source);
    /// Draw the preview, and handle pointer input, inside `rect` (already dark).
    fn stage(&mut self, ui: &mut Ui, rect: Rect, src: &Source);
    /// Full-size output of the current settings.
    fn job(&self, src: &Source) -> Job;
    /// The output is PNG only (no format choice).
    fn png_only(&self) -> bool {
        false
    }
    /// The picture on the stage, for the histogram (None: the source picture).
    fn shown(&self) -> Option<&Tex> {
        None
    }
    /// Extra toggles on the stage's dark bar (right to left), e.g. hide frames.
    fn hud(&mut self, _ui: &mut Ui) {}
}

// ---------------------------------------------------------------- helpers for tools

/// A texture that is replaced in place.
/// A texture that is replaced in place, with the histogram of what it shows.
#[derive(Default)]
pub struct Tex(Option<egui::TextureHandle>, Option<super::viewer::Hist>);

impl Tex {
    pub fn set(&mut self, ctx: &egui::Context, name: &str, img: &RgbaImage) {
        let color = crate::library::to_color_image(img);
        match &mut self.0 {
            Some(h) if h.resolution() == [img.width() as usize, img.height() as usize] => h.set(color, egui::TextureOptions::LINEAR),
            _ => self.0 = Some(ctx.load_texture(name, color, egui::TextureOptions::LINEAR)),
        }
        // tiles and thumbnails need none
        self.1 = (img.width().max(img.height()) >= 400).then(|| super::viewer::Hist::of(img));
    }

    pub fn get(&self) -> Option<&egui::TextureHandle> {
        self.0.as_ref()
    }

    pub fn hist(&self) -> Option<&super::viewer::Hist> {
        self.1.as_ref()
    }

    pub fn clear(&mut self) {
        self.0 = None;
        self.1 = None;
    }
}

/// Background work where only the newest request matters: while one runs,
/// a newer request waits (replacing any older waiting one).
pub struct Latest<T: Send + 'static> {
    rx: Option<Receiver<T>>,
    pending: Option<Box<dyn FnOnce() -> T + Send>>,
    ctx: Option<egui::Context>,
}

impl<T: Send + 'static> Default for Latest<T> {
    fn default() -> Self {
        Latest { rx: None, pending: None, ctx: None }
    }
}

impl<T: Send + 'static> Latest<T> {
    pub fn request(&mut self, ctx: &egui::Context, work: impl FnOnce() -> T + Send + 'static) {
        self.ctx = Some(ctx.clone());
        if self.rx.is_some() {
            self.pending = Some(Box::new(work));
        } else {
            self.spawn(Box::new(work));
        }
    }

    fn spawn(&mut self, work: Box<dyn FnOnce() -> T + Send>) {
        let (tx, rx) = channel();
        let ctx = self.ctx.clone();
        rayon::spawn(move || {
            let _ = tx.send(work());
            if let Some(c) = ctx {
                c.request_repaint();
            }
        });
        self.rx = Some(rx);
    }

    /// A finished result, if any (the newest one wins: older ones are dropped).
    pub fn poll(&mut self) -> Option<T> {
        let rx = self.rx.as_ref()?;
        match rx.try_recv() {
            Ok(v) => {
                self.rx = None;
                if let Some(next) = self.pending.take() {
                    // a newer request is waiting: this result is stale, but show it meanwhile
                    self.spawn(next);
                }
                Some(v)
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => None,
            Err(_) => {
                self.rx = None;
                None
            }
        }
    }

    pub fn busy(&self) -> bool {
        self.rx.is_some()
    }
}

/// The largest rect of `size`'s aspect that fits in `area`, centred.
pub fn fit(size: Vec2, area: Rect) -> Rect {
    if size.x <= 0.0 || size.y <= 0.0 {
        return area;
    }
    let k = (area.width() / size.x).min(area.height() / size.y);
    Rect::from_center_size(area.center(), size * k)
}

/// Paint `tex` fitted into `rect`; returns where it went.
pub fn show_fitted(ui: &Ui, rect: Rect, tex: &egui::TextureHandle) -> Rect {
    let at = fit(tex.resolution_vec2(), rect);
    ui.painter().image(tex.id(), at, Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)), egui::Color32::WHITE);
    at
}

/// A labelled slider row: name, track, value. Double-click the name to reset.
/// Returns the slider's response (check `.changed()`, `.dragged()`, `.drag_stopped()`).
pub fn slider(ui: &mut Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, default: f32) -> egui::Response {
    slider_track(ui, label, value, range, default, &[])
}

/// A slider whose rail shows what it changes, left to right (temperature
/// blue → yellow, light dark → bright…); `track` empty = the plain accent rail.
pub fn slider_track(ui: &mut Ui, label: &str, value: &mut f32, range: std::ops::RangeInclusive<f32>, default: f32, track: &[egui::Color32]) -> egui::Response {
    let (lo, hi) = (*range.start(), *range.end());
    let mut out = None;
    ui.horizontal(|ui| {
        // the name column: left-aligned, double-click resets
        let name = theme::name_cell(ui, 84.0, label, egui::Sense::click());
        let reset = name.double_clicked();
        name.on_hover_text("按兩下回到預設值");
        theme::slider_fill(ui);
        let mut r = ui.add(egui::Slider::new(value, range).max_decimals(2));
        // double-click on the name or the rail itself resets (a Slider senses drag only, so ask the pointer)
        let rail = r.hovered() && ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary));
        if (reset || rail) && *value != default {
            *value = default;
            r.mark_changed();
        }
        if track.len() >= 2 {
            paint_track(ui, &r, ((*value - lo) / (hi - lo)).clamp(0.0, 1.0), track);
        }
        out = Some(r);
    });
    out.expect("slider row")
}

/// Paint `stops` over the slider's rail and its handle again on top.
fn paint_track(ui: &Ui, r: &egui::Response, t: f32, stops: &[egui::Color32]) {
    let h = ui.spacing().interact_size.y;
    let rect = Rect::from_min_size(egui::pos2(r.rect.left(), r.rect.center().y - h / 2.0), egui::vec2(ui.spacing().slider_width, h));
    let half = (ui.spacing().slider_rail_height / 2.0).max(1.0);
    let rail = Rect::from_x_y_ranges(rect.x_range(), (rect.center().y - half)..=(rect.center().y + half));
    let mut mesh = egui::Mesh::default();
    let n = stops.len();
    for (i, c) in stops.iter().enumerate() {
        let x = egui::lerp(rail.x_range(), i as f32 / (n - 1) as f32);
        mesh.colored_vertex(egui::pos2(x, rail.top()), *c);
        mesh.colored_vertex(egui::pos2(x, rail.bottom()), *c);
        if i > 0 {
            let k = (i as u32) * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    let painter = ui.painter();
    painter.add(mesh);
    let radius = h / 2.5;
    let aspect = match ui.visuals().handle_shape {
        egui::style::HandleShape::Rect { aspect_ratio } => aspect_ratio,
        egui::style::HandleShape::Circle => 1.0,
    };
    let x = egui::lerp(rect.x_range().shrink(radius * aspect), t);
    let v = ui.style().interact(r);
    let handle = Rect::from_center_size(egui::pos2(x, rect.center().y), egui::vec2(2.0 * radius * aspect, 2.0 * radius));
    painter.rect(handle, v.corner_radius, v.bg_fill, v.fg_stroke, egui::StrokeKind::Inside);
}

/// Hue (degrees), saturation and lightness (0–1) as a colour, for slider tracks.
pub fn hsl(h: f32, s: f32, l: f32) -> egui::Color32 {
    theme::from_hsl(h, s, l)
}

/// Section title inside a panel.
pub fn section(ui: &mut Ui, text: &str) {
    theme::section(ui, text);
}

// ---------------------------------------------------------------- the editor

struct Export {
    rx: Receiver<Result<(RgbaImage, RgbaImage, Option<String>), String>>,
    progress: Arc<std::sync::Mutex<(f32, String)>>,
    tool: &'static str,
    save: bool,
    /// the picture version it was made from; a newer picture makes it stale
    from: u64,
}

pub struct Editor {
    pub source: Option<Source>,
    /// stage zoom/pan, shared by every tool; the "image" is the stage itself, so a tool
    /// fitting its picture into the zoomed rect gets zoomed too
    view: super::viewer::View,
    version: u64,
    loading: Option<Receiver<Result<(String, Option<u64>, RgbaImage, RgbaImage, Option<Info>), String>>>,
    export: Option<Export>,
    /// the tool that made the current picture keeps its settings and does not reload
    loaded: std::collections::HashMap<&'static str, u64>,
    pub status: String,
    pub png: bool,
    pub quality: u8,
    original: Tex,
    picker: bool,
    /// frames page: 0 = EXIF frame, 1 = palette card
    pub frames_tab: usize,
    pub crop: crop::Crop,
    pub adjust: adjust::Adjust,
    pub blur: blur::Blur,
    pub frame: frame::Frame,
    pub palette: palette::Palette,
}

impl Default for Editor {
    fn default() -> Self {
        Editor {
            source: None,
            view: Default::default(),
            version: 0,
            loading: None,
            export: None,
            loaded: Default::default(),
            status: String::new(),
            png: false,
            quality: 92,
            original: Tex::default(),
            picker: false,
            frames_tab: 0,
            crop: Default::default(),
            adjust: Default::default(),
            blur: Default::default(),
            frame: Default::default(),
            palette: Default::default(),
        }
    }
}

impl Editor {
    /// Load a file (in the background) as the shared picture.
    pub fn open(&mut self, ctx: &egui::Context, path: String, photo_id: Option<u64>) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let info = crate::exif::read(&path);
            let _ = tx.send(imaging::decode(&path, None).map(|img| {
                let preview = imaging::shrunk(&img, PREVIEW_EDGE);
                (path, photo_id, img, preview, info)
            }));
            ctx.request_repaint();
        });
        self.loading = Some(rx);
        self.status = "讀取中…".into();
    }

    /// `preview` is `image` shrunk to PREVIEW_EDGE, made by the worker that made `image`.
    #[allow(clippy::too_many_arguments)]
    fn set_source(&mut self, ctx: &egui::Context, path: String, photo_id: Option<u64>, image: RgbaImage, preview: RgbaImage, info: Option<Info>, made_by: Option<&'static str>) {
        self.version += 1;
        let preview = Arc::new(preview);
        self.original.set(ctx, "edit-original", &preview);
        let origin = match (&self.source, made_by) {
            (Some(s), Some(_)) => s.origin.clone(),
            _ => path.clone(),
        };
        self.view = Default::default();
        self.source = Some(Source { path, photo_id, image: Arc::new(image), preview, info, origin, made_by, version: self.version });
    }

    fn poll(&mut self, ctx: &egui::Context) -> Option<(String, Tone)> {
        let mut note = None;
        if let Some(rx) = &self.loading {
            match rx.try_recv() {
                Ok(Ok((path, id, img, preview, info))) => {
                    self.loading = None;
                    self.status = format!("{} · {}×{}", file_name(&path), img.width(), img.height());
                    self.set_source(ctx, path, id, img, preview, info, None);
                }
                Ok(Err(e)) => {
                    self.loading = None;
                    self.status = e.clone();
                    note = Some((e, Tone::Error));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
                Err(_) => self.loading = None,
            }
        }
        if let Some(ex) = &self.export {
            match ex.rx.try_recv() {
                Ok(Ok(_)) if self.source.as_ref().map(|s| s.version) != Some(ex.from) => {
                    // another picture was opened meanwhile: this result belongs to the old one
                    self.export = None;
                }
                Ok(Ok((img, preview, path))) => {
                    let (tool, save) = (ex.tool, ex.save);
                    self.export = None;
                    let src_path = self.source.as_ref().map(|s| s.path.clone()).unwrap_or_default();
                    let (id, info) = self.source.as_ref().map(|s| (s.photo_id, s.info.clone())).unwrap_or((None, None));
                    let size = format!("{}×{}", img.width(), img.height());
                    match path {
                        Some(p) if save => {
                            self.status = format!("已儲存 {size} · {}", file_name(&p));
                            note = Some((format!("已儲存 {}", file_name(&p)), Tone::Success));
                            self.set_source(ctx, p, id, img, preview, info, Some(tool));
                        }
                        _ => {
                            self.status = format!("已暫存 {size}");
                            note = Some(("已暫存；切到其他編輯工具會接著用這張".into(), Tone::Success));
                            self.set_source(ctx, src_path, id, img, preview, info, Some(tool));
                        }
                    }
                    self.loaded.insert(tool, self.version);
                }
                Ok(Err(e)) if e == CANCELLED => self.export = None,
                Ok(Err(e)) => {
                    self.export = None;
                    self.status = format!("輸出失敗：{e}");
                    note = Some((self.status.clone(), Tone::Error));
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => ctx.request_repaint_after(std::time::Duration::from_millis(100)),
                Err(_) => self.export = None,
            }
        }
        note
    }

    /// Run the job at full size; `save`: ask for a file and write it.
    fn start_export(&mut self, job: Job, title: &'static str, suffix: &str, png_only: bool, save: bool) -> Option<(String, Tone)> {
        let Some(src) = &self.source else { return Some(("還沒有照片".into(), Tone::Warn)) };
        if self.export.is_some() {
            return Some(("還在輸出上一張".into(), Tone::Warn));
        }
        let png = self.png || png_only;
        // the save dialog runs on the export thread, so the window keeps drawing while it is open
        let ask = save.then(|| {
            let ext = if png { "png" } else { "jpg" };
            let name = format!("{}_{suffix}.{ext}", safe_name(&src.path));
            let dir = std::path::Path::new(&src.path).parent().map(|d| d.to_path_buf());
            let mut dialog = rfd::FileDialog::new().set_title("儲存").set_file_name(&name);
            if let Some(d) = dir {
                dialog = dialog.set_directory(d);
            }
            if png { dialog.add_filter("PNG", &["png"]) } else { dialog.add_filter("JPEG", &["jpg", "jpeg"]).add_filter("PNG", &["png"]) }
        });
        let (image, from, src_path) = (src.image.clone(), src.version, src.path.clone());
        let quality = self.quality;
        let progress = Arc::new(std::sync::Mutex::new((0.0, if save { "選擇存檔位置" } else { "準備中" }.to_string())));
        let (tx, rx) = channel();
        let p = progress.clone();
        std::thread::spawn(move || {
            let report = |f: f32, text: &str| *p.lock().unwrap_or_else(|e| e.into_inner()) = (f, text.to_string());
            let path = match ask {
                Some(dialog) => match dialog.save_file() {
                    Some(p) => Some(p.to_string_lossy().to_string()),
                    None => {
                        let _ = tx.send(Err(CANCELLED.into()));
                        return;
                    }
                },
                None => None,
            };
            let out = job(&image, &report);
            drop(image);
            report(0.92, "縮圖");
            let preview = imaging::shrunk(&out, PREVIEW_EDGE);
            let result = match &path {
                Some(path) => {
                    report(0.95, "寫入檔案");
                    imaging::save(&out, path, quality, crate::exif::jpeg_block(&src_path)).map(|_| (out, preview, Some(path.clone())))
                }
                None => Ok((out, preview, None)),
            };
            let _ = tx.send(result);
        });
        self.export = Some(Export { rx, progress, tool: title, save, from });
        None
    }
}

/// the save dialog was closed without a file: not an error
const CANCELLED: &str = "cancelled";

pub fn safe_name(path: &str) -> String {
    let stem = std::path::Path::new(path).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let s: String = stem.chars().map(|c| if r#"\/:*?"<>|"#.contains(c) { '-' } else { c }).collect();
    let s = s.trim().to_string();
    if s.is_empty() { "photo".into() } else { s }
}

fn file_name(path: &str) -> String {
    std::path::Path::new(path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()
}

fn tool_of(editor: &mut Editor, page: Page) -> &mut dyn Tool {
    match page {
        Page::Crop => &mut editor.crop,
        Page::Adjust => &mut editor.adjust,
        Page::Blur => &mut editor.blur,
        Page::Frames if editor.frames_tab == 1 => &mut editor.palette,
        _ => &mut editor.frame,
    }
}

/// Ctrl+S / Ctrl+Shift+S from the window.
pub fn save_or_stash(app: &mut App, page: Page, save: bool) {
    let editor = &mut app.editor;
    let note = match editor.source.take() {
        None => Some(("還沒有照片".to_string(), Tone::Warn)),
        Some(src) => {
            let tool = tool_of(editor, page);
            let (job, title, suffix, png_only) = (tool.job(&src), tool.title(), tool.suffix(), tool.png_only());
            editor.source = Some(src);
            editor.start_export(job, title, suffix, png_only, save)
        }
    };
    if let Some((text, tone)) = note {
        app.toast(text, tone);
    }
}

pub fn choose_file(app: &mut App) {
    app.pick(|| rfd::FileDialog::new().set_title("開啟照片").add_filter("圖片", &imaging::IMAGE_EXTS).pick_file().map(super::Picked::EditFile));
}

/// An edit tool's page.
pub fn page(app: &mut App, ui: &mut Ui, page: Page) {
    let ctx = ui.ctx().clone();
    if let Some((text, tone)) = app.editor.poll(&ctx) {
        app.toast(text, tone);
    }
    // the picture changed since this tool last saw it: hand it over
    let version = app.editor.source.as_ref().map(|s| s.version);
    if let Some(v) = version {
        let editor = &mut app.editor;
        let title = tool_of(editor, page).title();
        if editor.loaded.get(title) != Some(&v) {
            editor.loaded.insert(title, v);
            let src = editor.source.take();
            if let Some(src) = &src {
                tool_of(editor, page).load(&ctx, src);
            }
            editor.source = src;
        }
    }

    let (eyebrow, title) = match page {
        Page::Crop => ("CROP", "裁切旋轉"),
        Page::Adjust => ("ADJUST", "調整"),
        Page::Blur => ("DEPTH BLUR", "景深模糊"),
        _ => ("FRAMES", "相框與色卡"),
    };
    let mut open_file = false;
    let mut open_library = false;
    theme::page_header(ui, eyebrow, title, "", |ui| {
        if page == Page::Frames {
            let mut tab = app.editor.frames_tab;
            let labels = ["EXIF 相框".to_string(), "照片色卡".to_string()];
            if theme::segmented(ui, &mut tab, &labels, false).changed() {
                app.editor.frames_tab = tab;
            }
        }
        if theme::icon_button(ui, true, egui::Button::new(theme::with_icon_room("從照片庫挑選")), "images", false).clicked() {
            open_library = true;
        }
        if theme::icon_button(ui, true, egui::Button::new(theme::with_icon_room("開啟檔案")), "files", false).clicked() {
            open_file = true;
        }
    });
    if open_file {
        choose_file(app);
    }
    if open_library {
        app.editor.picker = true;
    }

    // dropped files
    let dropped: Vec<String> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_string_lossy().to_string()).filter(|p| !p.is_empty()).collect());
    if let Some(p) = dropped.into_iter().find(|p| imaging::is_image_file(p)) {
        app.editor.open(&app.ctx, p, None);
    }

    let avail = ui.available_rect_before_wrap();
    let panel_rect = Rect::from_min_max(egui::pos2(avail.right() - PANEL_W, avail.top()), avail.max);
    let stage_rect = Rect::from_min_max(avail.min, egui::pos2(panel_rect.left() - 16.0, avail.bottom()));
    let t = theme::t(ui);
    ui.painter().rect_filled(stage_rect, 0, super::CANVAS);

    let comparing = ctx.input(|i| i.key_down(egui::Key::Space)) && ctx.memory(|m| m.focused().is_none());
    let editor = &mut app.editor;
    let src = editor.source.take();
    let mut stage_ui = ui.new_child(egui::UiBuilder::new().max_rect(stage_rect).layout(egui::Layout::top_down(egui::Align::Center)));
    stage_ui.set_clip_rect(stage_rect);
    // zoom/pan: added before the tool, so a tool's own drags (crop box, spots) sit on top and win;
    // the wheel zooms anywhere on the stage, the middle button pans anywhere
    let stage_size = stage_rect.size();
    let pan = stage_ui.interact(stage_rect, egui::Id::NULL.with("edit-stage-view"), egui::Sense::click_and_drag());
    if src.is_some() && stage_ui.rect_contains_pointer(stage_rect) {
        let (scroll, pinch, at, middle, delta) = ctx.input(|i| (i.smooth_scroll_delta.y, i.zoom_delta(), i.pointer.hover_pos(), i.pointer.middle_down(), i.pointer.delta()));
        let factor = (scroll / 300.0).exp() * pinch;
        if (factor - 1.0).abs() > 1e-4 {
            editor.view.zoom_at(stage_rect, stage_size, factor, at.unwrap_or(stage_rect.center()));
        }
        let drag = if middle { delta } else if pan.dragged_by(egui::PointerButton::Primary) { pan.drag_delta() } else { egui::Vec2::ZERO };
        if drag != egui::Vec2::ZERO && editor.view.zoom > 1.0 {
            editor.view.center -= drag / (stage_size * editor.view.zoom);
            // a factor-1 zoom just clamps the centre back inside
            editor.view.zoom_at(stage_rect, stage_size, 1.0, stage_rect.center());
        }
        if pan.double_clicked() {
            editor.view = Default::default();
        }
    }
    let view_rect = editor.view.image_rect(stage_rect, stage_size);
    match &src {
        Some(s) if comparing => {
            if let Some(tex) = editor.original.get() {
                show_fitted(&stage_ui, view_rect.shrink(16.0), tex);
            }
            let _ = s;
        }
        Some(s) => {
            tool_of(editor, page).stage(&mut stage_ui, view_rect, s);
            let mut view = editor.view;
            let tool = tool_of(editor, page);
            super::viewer::zoom_bar(&mut stage_ui, stage_rect, &mut view, stage_size, |ui| tool.hud(ui));
            editor.view = view;
            let shown = tool_of(editor, page).shown().and_then(|t| t.hist()).cloned();
            let hist = shown.or_else(|| editor.original.hist().cloned());
            let size = format!("{} × {}", s.image.width(), s.image.height());
            let extra = [("檔案".to_string(), file_name(&s.path)), ("尺寸".to_string(), size)];
            let lines = super::viewer::lines(|k| s.info.as_ref().and_then(|i| i.field(k)), &extra);
            super::viewer::info(&mut stage_ui, stage_rect, &lines, hist.as_ref());
        }
        None => {
            let center = stage_rect.center();
            let msg = if editor.loading.is_some() { "讀取中…" } else { "把照片拖進來，或從右上角開啟檔案、從照片庫挑選" };
            stage_ui.painter().text(center, egui::Align2::CENTER_CENTER, msg, egui::FontId::proportional(14.0), egui::Color32::from_gray(170));
        }
    }

    // settings column: scrolls; the output block stays at the foot
    let mut col = ui.new_child(egui::UiBuilder::new().max_rect(panel_rect).layout(egui::Layout::top_down(egui::Align::Min)));
    let output_h = 156.0;
    let scroll_h = (panel_rect.height() - output_h).max(60.0);
    egui::ScrollArea::vertical().id_salt(("edit-panel", page as u8)).max_height(scroll_h).auto_shrink([false, false]).show(&mut col, |ui| {
        ui.set_width(PANEL_W - 14.0);
        match &src {
            Some(s) => tool_of(editor, page).panel(ui, s),
            None => {
                ui.label(egui::RichText::new("還沒有照片").color(t.secondary));
            }
        }
    });
    col.add_space(6.0);
    let mut action = None;
    let png_only = tool_of(editor, page).png_only();
    col.vertical(|ui| {
        ui.set_width(PANEL_W - 14.0);
        theme::section(ui, "輸出");
        if !png_only {
            ui.horizontal(|ui| {
                let mut fmt = editor.png as usize;
                let half = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
                ui.allocate_ui(egui::vec2(half, theme::ROW), |ui| {
                    if theme::segmented(ui, &mut fmt, &["JPEG".to_string(), "PNG".to_string()], true).changed() {
                        editor.png = fmt == 1;
                    }
                });
                ui.add_enabled_ui(!editor.png, |ui| {
                    ui.label("品質");
                    theme::slider_fill(ui);
                    let q = ui.add(egui::Slider::new(&mut editor.quality, 60..=100)).on_hover_text("按兩下回到 92");
                    if q.hovered() && ui.input(|i| i.pointer.button_double_clicked(egui::PointerButton::Primary)) {
                        editor.quality = 92;
                    }
                });
            });
        }
        ui.horizontal(|ui| {
            let busy = editor.export.is_some() || src.is_none();
            let half = (ui.available_width() - ui.spacing().item_spacing.x) / 2.0;
            let stash = theme::icon_button(ui, !busy, egui::Button::new(theme::with_icon_room("暫存")).min_size(egui::vec2(half, theme::ROW)), "stash", false);
            if stash.on_hover_text("只留在記憶體，切到其他編輯工具接著編輯  Ctrl+Shift+S").clicked() {
                action = Some(false);
            }
            let save = theme::icon_button(ui, !busy, theme::primary(theme::with_icon_room("儲存")).min_size(egui::vec2(half, theme::ROW)), "save", true);
            if save.on_hover_text("另存成檔案  Ctrl+S").clicked() {
                action = Some(true);
            }
        });
        // one ROW either way: progress while exporting, else the status line
        let w = ui.available_width();
        match &editor.export {
            Some(ex) => {
                let (f, text) = ex.progress.lock().map(|g| g.clone()).unwrap_or_default();
                theme::progress(ui, w, Some(f), &format!("{}：{text}", if ex.save { "輸出中" } else { "暫存中" }));
            }
            None => {
                let label = egui::Label::new(egui::RichText::new(&editor.status).color(t.secondary).size(12.0)).truncate().halign(egui::Align::Min);
                ui.add_sized(egui::vec2(w, theme::ROW), label);
            }
        }
    });
    editor.source = src;
    if let Some(save) = action {
        save_or_stash(app, page, save);
    }
    if app.editor.picker {
        library_picker(app, &ctx);
    }
}

/// Pick one of the loaded photos.
fn library_picker(app: &mut App, ctx: &egui::Context) {
    let mut chosen = None;
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::NULL.with("library-picker")).frame(egui::Frame::popup(&ctx.global_style()).inner_margin(20)).show(ctx, |ui| {
        ui.set_width(760.0);
        ui.label(egui::RichText::new(format!("已載入的照片（{}）", app.lib.photos.len())).size(18.0).family(theme::bold_family()));
        if app.lib.photos.is_empty() {
            ui.label("還沒有載入照片：先在上方開啟資料夾。");
        }
        let ids: Vec<u64> = app.lib.photos.iter().map(|p| p.id).collect();
        let cell = 116.0;
        let cols = 6;
        egui::ScrollArea::vertical().max_height(480.0).show_rows(ui, cell + 6.0, ids.len().div_ceil(cols), |ui, rows| {
            for row in rows {
                ui.horizontal(|ui| {
                    for &id in ids.iter().skip(row * cols).take(cols) {
                        let (rect, r) = ui.allocate_exact_size(egui::vec2(cell, cell), egui::Sense::click());
                        ui.painter().rect_filled(rect, 0, super::CANVAS);
                        app.lib.request_thumb(id);
                        if let Some(tex) = app.lib.thumb(id) {
                            show_fitted(ui, rect.shrink(2.0), &tex);
                        }
                        if r.hovered() {
                            ui.painter().rect_stroke(rect, 0, egui::Stroke::new(1.5, theme::t(ui).accent), egui::StrokeKind::Inside);
                        }
                        if r.clicked() {
                            chosen = Some(id);
                        }
                    }
                });
            }
        });
        ui.add_space(10.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("取消").clicked() {
                close = true;
            }
        });
    });
    if modal.should_close() || close {
        app.editor.picker = false;
    }
    if let Some(id) = chosen {
        app.editor.picker = false;
        if let Some(p) = app.lib.by_id(id) {
            let path = p.path.clone();
            app.selected = Some(id);
            app.editor.open(&app.ctx, path, Some(id));
        }
    }
}
