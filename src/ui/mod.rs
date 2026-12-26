//! The window: command bar, side rail, pages, status bar, toasts, dialogs,
//! shortcuts, and the background file tasks (organize, rename).

pub mod edit;
pub mod icons;
mod organize;
mod photos;
mod rename;
mod settings;
mod stats;
pub mod theme;
mod viewer;

use crate::categories::Categories;
use crate::filters::Filter;
use crate::history::History;
use crate::library::{Library, Mode};
use crate::ops;
use crate::store::{Settings, fmt_bytes};
use eframe::egui::{self, Color32, class::HasClasses as _};
use serde_json::json;
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// The preview canvas: dark in both themes, so photos are not judged against white.
pub const CANVAS: Color32 = Color32::from_rgb(0x11, 0x11, 0x13);

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Photos,
    Stats,
    Organize,
    Rename,
    Crop,
    Adjust,
    Blur,
    Frames,
    Settings,
}

impl Page {
    pub fn is_tool(self) -> bool {
        matches!(self, Page::Crop | Page::Adjust | Page::Blur | Page::Frames)
    }
}

/// (page, icon, label, group) in rail order; Ctrl+1… follows it.
pub const NAV: [(Page, &str, &str, &str); 9] = [
    (Page::Photos, "image", "照片檢視", "照片管理"),
    (Page::Stats, "chart", "統計數據", "照片管理"),
    (Page::Organize, "tags", "整理分類", "照片管理"),
    (Page::Rename, "rename", "批次改名", "照片管理"),
    (Page::Crop, "crop", "裁切旋轉", "照片編輯"),
    (Page::Adjust, "adjust", "調整", "照片編輯"),
    (Page::Blur, "aperture", "景深模糊", "照片編輯"),
    (Page::Frames, "frame", "相框與色卡", "照片編輯"),
    (Page::Settings, "settings", "設定", "其他"),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tone {
    Success,
    Warn,
    Error,
}

pub enum Dialog {
    Message(String, String),
    /// apply the organize plan
    Organize(ops::Plan),
    /// rename: (id, path, new name)
    Rename(Vec<(u64, String, String)>),
    Confirm { title: String, body: String, button: String, action: Confirmed },
}

#[derive(Clone)]
pub enum Confirmed {
    ResetCategories,
    DeleteProfile(String),
    ClearMarks,
    ClearCache,
    DeleteModel(&'static crate::models::Model),
}

enum TaskResult {
    Organize(ops::Outcome),
    Rename(Vec<ops::Renamed>, Vec<(String, String)>),
}

struct Task {
    label: &'static str,
    progress: Arc<Mutex<(usize, usize)>>,
    rx: Receiver<TaskResult>,
}

/// What a native file dialog returned, handled back on the UI thread.
pub enum Picked {
    Folder(std::path::PathBuf),
    Files(Vec<std::path::PathBuf>),
    EditFile(std::path::PathBuf),
    ImportCats(std::path::PathBuf),
    ExportCats(std::path::PathBuf),
}

pub struct App {
    pub settings: Settings,
    pub cats: Categories,
    pub lib: Library,
    pub history: History,
    pub page: Page,
    toast: Option<(String, Tone, Instant)>,
    pub dialog: Option<Dialog>,
    task: Option<Task>,
    /// the photo last picked, shared by the pages
    pub selected: Option<u64>,
    pub filters: Vec<Filter>,
    /// card fields: (key, label, shown)
    pub fields: Vec<(&'static str, &'static str, bool)>,
    pub photos: photos::State,
    pub organize: organize::State,
    pub rename: rename::State,
    pub stats: stats::State,
    pub settings_page: settings::State,
    pub editor: edit::Editor,
    cats_version: u64,
    ctx: egui::Context,
    shown_title: String,
    /// a native file dialog open on its own thread (the window keeps drawing meanwhile)
    picking: Option<std::sync::mpsc::Receiver<Option<Picked>>>,
    /// the page of the last frame, to notice page changes
    last_page: Page,
}

const FIELD_DEFS: [(&str, &str, bool); 17] = [
    ("model", "相機型號", true),
    ("lensModel", "鏡頭", true),
    ("focalLength", "焦段", true),
    ("fNumber", "光圈", true),
    ("exposureTime", "快門", true),
    ("iso", "ISO", true),
    ("exposureBias", "曝光補償", false),
    ("exposureProgram", "曝光模式", false),
    ("meteringMode", "測光模式", false),
    ("whiteBalance", "白平衡", false),
    ("flash", "閃光燈", false),
    ("colorSpace", "色域", false),
    ("focalLength35mm", "35mm等效焦段", false),
    ("sceneCaptureType", "場景類型", false),
    ("dateTimeOriginal", "拍攝時間", false),
    ("make", "製造商", false),
    ("creativeStyle", "創意風格 (Sony)", true),
];

fn load_fonts(ctx: &egui::Context) {
    // Segoe UI for Latin, JhengHei for CJK, Segoe UI Symbol for the rest (no bundled fonts: smaller exe)
    let dir = std::path::Path::new(r"C:\Windows\Fonts");
    let read = |files: &[&str]| files.iter().find_map(|f| std::fs::read(dir.join(f)).ok());
    let mut fonts = egui::FontDefinitions::default();
    let mut add = |name: &str, files: &[&str]| -> Option<String> {
        let bytes = read(files)?;
        let mut data = egui::FontData::from_owned(bytes);
        if name.starts_with("cjk") {
            // JhengHei's ink sits ~0.09 em below Segoe UI's centre line: lift it, so Chinese text
            // and icons share one axis
            data = data.tweak(egui::FontTweak { y_offset_factor: -0.09, ..Default::default() });
        }
        fonts.font_data.insert(name.into(), data.into());
        Some(name.to_string())
    };
    let regular: Vec<String> =
        [add("latin", &["segoeui.ttf"]), add("cjk", &["msjh.ttc", "msyh.ttc", "mingliu.ttc"]), add("symbols", &["seguisym.ttf"]), add("emoji", &["seguiemj.ttf"])].into_iter().flatten().collect();
    let bold: Vec<String> = [add("latin-bold", &["seguisb.ttf", "segoeuib.ttf"]), add("cjk-bold", &["msjhbd.ttc", "msyhbd.ttc"])].into_iter().flatten().collect();
    let mono = add("mono", &["consola.ttf", "CascadiaMono.ttf"]);
    let mut prop = regular.clone();
    prop.extend(fonts.families.get(&egui::FontFamily::Proportional).cloned().unwrap_or_default());
    fonts.families.insert(egui::FontFamily::Proportional, prop.clone());
    fonts.families.insert(theme::bold_family(), bold.into_iter().chain(prop.clone()).collect());
    let mut monospace: Vec<String> = mono.into_iter().collect();
    monospace.extend(prop);
    fonts.families.insert(egui::FontFamily::Monospace, monospace);
    ctx.set_fonts(fonts);
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> App {
        load_fonts(&cc.egui_ctx);
        let settings = Settings::load();
        let saved = settings.get("fields").clone();
        let fields = FIELD_DEFS.iter().map(|(k, l, on)| (*k, *l, saved.get(k).and_then(|v| v.as_bool()).unwrap_or(*on))).collect();
        let mut app = App {
            cats: Categories::load(),
            lib: Library::new(&cc.egui_ctx),
            history: History::default(),
            page: Page::Photos,
            toast: None,
            dialog: None,
            task: None,
            selected: None,
            filters: vec![],
            fields,
            photos: photos::State::new(&settings),
            organize: organize::State::new(&settings),
            rename: rename::State::new(&settings),
            stats: Default::default(),
            settings_page: Default::default(),
            editor: Default::default(),
            cats_version: 0,
            ctx: cc.egui_ctx.clone(),
            shown_title: String::new(),
            picking: None,
            last_page: Page::Photos,
            settings,
        };
        app.apply_theme(&cc.egui_ctx);
        // a folder or files on the command line; else the last folder, if it is still there
        let args: Vec<String> = std::env::args().skip(1).filter(|a| !a.starts_with('-')).collect();
        if let Some(first) = args.first() {
            if std::path::Path::new(first).is_dir() {
                app.scan(first.clone());
            } else {
                app.lib.add_files(&args);
            }
        } else {
            let last = app.settings.text("lastFolder");
            if !last.is_empty() && std::path::Path::new(&last).is_dir() {
                app.scan(last);
            }
        }
        app
    }

    pub fn apply_theme(&self, ctx: &egui::Context) {
        ctx.set_theme(match self.settings.text("theme").as_str() {
            "light" => egui::ThemePreference::Light,
            "dark" => egui::ThemePreference::Dark,
            _ => egui::ThemePreference::System,
        });
        let accent = crate::categories::parse_hex(&self.settings.text("accent")).unwrap_or(Color32::from_rgb(0xff, 0xfa, 0x00));
        theme::apply(ctx, accent);
    }

    pub fn toast(&mut self, text: impl Into<String>, tone: Tone) {
        self.toast = Some((text.into(), tone, Instant::now()));
    }

    pub fn set_field(&mut self, key: &str, on: bool) {
        if let Some(f) = self.fields.iter_mut().find(|f| f.0 == key) {
            f.2 = on;
        }
        let map: serde_json::Map<String, serde_json::Value> = self.fields.iter().map(|(k, _, on)| (k.to_string(), json!(on))).collect();
        self.settings.set("fields", serde_json::Value::Object(map));
    }

    // ------------------------------------------------------------ sources

    pub fn scan(&mut self, path: String) {
        let recursive = self.settings.bool("recursive");
        let skip = if recursive { self.cats.items.iter().map(|c| c.folder.clone()).collect() } else { Default::default() };
        self.lib.scan_folder(&path, recursive, skip);
    }

    /// Show a native file dialog on its own thread: it blocks that thread, never the window.
    /// One at a time; the answer comes back through `poll_pick`.
    pub fn pick(&mut self, dialog: impl FnOnce() -> Option<Picked> + Send + 'static) {
        if self.picking.is_some() {
            return;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(dialog());
            ctx.request_repaint();
        });
        self.picking = Some(rx);
    }

    fn poll_pick(&mut self) {
        let Some(rx) = &self.picking else { return };
        let picked = match rx.try_recv() {
            Ok(p) => p,
            Err(std::sync::mpsc::TryRecvError::Empty) => return,
            Err(_) => None,
        };
        self.picking = None;
        match picked {
            Some(Picked::Folder(p)) => self.scan(p.to_string_lossy().to_string()),
            Some(Picked::Files(files)) => {
                let paths: Vec<String> = files.iter().map(|p| p.to_string_lossy().to_string()).collect();
                let n = self.lib.add_files(&paths);
                if n > 0 && self.selected.is_none() {
                    self.selected = self.lib.photos.first().map(|p| p.id);
                }
            }
            Some(Picked::EditFile(p)) => self.editor.open(&self.ctx, p.to_string_lossy().to_string(), None),
            Some(Picked::ImportCats(p)) => match std::fs::read_to_string(&p).map_err(|e| e.to_string()).and_then(|s| self.cats.import_json(&s)) {
                Ok(()) => {
                    self.lib.drop_missing_categories(&self.cats);
                    self.toast("已匯入分類", Tone::Success);
                }
                Err(e) => self.toast(format!("匯入失敗：{e}"), Tone::Error),
            },
            Some(Picked::ExportCats(p)) => match std::fs::write(&p, self.cats.to_json()) {
                Ok(()) => self.toast("已匯出分類", Tone::Success),
                Err(e) => self.toast(format!("匯出失敗：{e}"), Tone::Error),
            },
            None => {}
        }
    }

    pub fn open_folder(&mut self) {
        let start = self.lib.root.clone().unwrap_or_else(|| self.settings.text("lastFolder"));
        self.pick(move || {
            let mut d = rfd::FileDialog::new().set_title("開啟照片資料夾");
            if !start.is_empty() {
                d = d.set_directory(start);
            }
            d.pick_folder().map(Picked::Folder)
        });
    }

    pub fn pick_files(&mut self) {
        self.pick(|| rfd::FileDialog::new().set_title("選擇照片").add_filter("照片", &["jpg", "jpeg", "tif", "tiff", "heic", "heif"]).pick_files().map(Picked::Files));
    }

    pub fn rescan(&mut self) {
        if let (Mode::Folder, Some(root)) = (self.lib.mode, self.lib.root.clone()) {
            self.scan(root);
        }
    }

    /// Make `id` the picture the edit tools work on, and go to `page`.
    /// From 整理分類 straight to an edit tool: the tool takes the photo being organized
    /// (unless it already has it, so its edits stay).
    fn follow_page(&mut self) {
        let (from, to) = (std::mem::replace(&mut self.last_page, self.page), self.page);
        if from == Page::Organize && to.is_tool() {
            let have = self.editor.source.as_ref().and_then(|s| s.photo_id);
            if let Some(id) = self.selected.filter(|id| have != Some(*id)) {
                self.open_in_tool(to, id);
            }
        }
    }

    pub fn open_in_tool(&mut self, page: Page, id: u64) {
        if let Some(p) = self.lib.by_id(id) {
            self.selected = Some(id);
            self.editor.open(&self.ctx, p.path.clone(), Some(id));
            self.page = page;
        }
    }

    /// Mark a photo, record it, save the marks soon.
    pub fn mark(&mut self, id: u64, cat: Option<String>) {
        let name = self.lib.by_id(id).map(|p| p.name.clone()).unwrap_or_default();
        let cat_name = cat.as_deref().and_then(|c| self.cats.by_id(c)).map(|c| c.name.clone());
        self.lib.set_mark(id, cat);
        self.history.mark(&name, cat_name.as_deref());
    }

    // ------------------------------------------------------------ file tasks

    pub fn busy(&self) -> bool {
        self.task.is_some()
    }

    fn start_task(&mut self, label: &'static str, work: impl FnOnce(&dyn Fn(usize, usize)) -> TaskResult + Send + 'static, ctx: &egui::Context) {
        let progress = Arc::new(Mutex::new((0, 0)));
        let (tx, rx) = std::sync::mpsc::channel();
        let (p, ctx) = (progress.clone(), ctx.clone());
        std::thread::spawn(move || {
            let report = |d: usize, t: usize| {
                *p.lock().unwrap_or_else(|e| e.into_inner()) = (d, t);
                ctx.request_repaint();
            };
            let _ = tx.send(work(&report));
            ctx.request_repaint();
        });
        self.task = Some(Task { label, progress, rx });
    }

    fn poll_task(&mut self) {
        let Some(task) = &self.task else { return };
        let Ok(result) = task.rx.try_recv() else { return };
        self.task = None;
        match result {
            TaskResult::Organize(out) => {
                let mut items = vec![];
                let (mut moved, mut copied) = (0, 0);
                for d in &out.done {
                    if let Some(new_path) = &d.moved_to {
                        moved += 1;
                        let rel = match self.lib.mode {
                            Mode::Folder => format!("{}/{}", d.folder, std::path::Path::new(new_path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()),
                            _ => std::path::Path::new(new_path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
                        };
                        self.lib.relocated(d.id, new_path, &rel);
                    } else {
                        copied += 1;
                    }
                    if let Some(p) = self.lib.by_id_mut(d.id) {
                        p.organized = Some(crate::library::Organized { folder: d.folder.clone(), action: d.action.clone() });
                    }
                    items.push((d.old_name.clone(), d.text.clone()));
                }
                self.lib.save_marks_now();
                let failed = out.failed.len();
                self.history.add("organize", format!("整理 {} 張（移動 {moved}、複製 {copied}）", out.done.len()), items, out.failed.clone());
                if failed > 0 {
                    let list: Vec<String> = out.failed.iter().take(8).map(|(n, e)| format!("{n} — {e}")).collect();
                    self.dialog = Some(Dialog::Message(format!("{failed} 張沒有整理成功"), list.join("\n")));
                } else {
                    self.toast(format!("已整理 {} 張（移動 {moved}、複製 {copied}）", out.done.len()), Tone::Success);
                }
            }
            TaskResult::Rename(done, failed) => {
                let mut items = vec![];
                for r in &done {
                    let rel = self.lib.by_id(r.id).map(|p| match p.rel_path.rsplit_once('/') {
                        Some((dir, _)) => format!("{dir}/{}", r.new),
                        None => r.new.clone(),
                    });
                    if let Some(rel) = rel {
                        self.lib.relocated(r.id, &r.new_path, &rel);
                    }
                    items.push((r.old.clone(), format!("→ {}", r.new)));
                }
                self.lib.save_marks_now();
                self.history.add("rename", format!("改名 {} 張", done.len()), items, failed.clone());
                if failed.is_empty() {
                    self.toast(format!("已改名 {} 張", done.len()), Tone::Success);
                } else {
                    let list: Vec<String> = failed.iter().take(8).map(|(n, e)| format!("{n} — {e}")).collect();
                    self.dialog = Some(Dialog::Message(format!("{} 張沒有改名成功", failed.len()), list.join("\n")));
                }
            }
        }
    }

    // ------------------------------------------------------------ frame parts

    fn shortcuts(&mut self, ctx: &egui::Context) {
        use egui::{Key, KeyboardShortcut, Modifiers};
        let typing = ctx.memory(|m| m.focused().is_some()) && ctx.egui_wants_keyboard_input();
        let hit = |m: Modifiers, k: Key| ctx.input_mut(|i| i.consume_shortcut(&KeyboardShortcut::new(m, k)));
        let ctrl_shift = Modifiers::COMMAND | Modifiers::SHIFT;
        if hit(ctrl_shift, Key::S) && self.page.is_tool() {
            edit::save_or_stash(self, self.page, false);
        }
        if hit(Modifiers::COMMAND, Key::S) && self.page.is_tool() {
            edit::save_or_stash(self, self.page, true);
        }
        if hit(ctrl_shift, Key::O) {
            self.pick_files();
        }
        if hit(Modifiers::COMMAND, Key::O) {
            if self.page.is_tool() { edit::choose_file(self) } else { self.open_folder() }
        }
        if hit(Modifiers::NONE, Key::F5) || hit(Modifiers::COMMAND, Key::R) {
            self.rescan();
        }
        if hit(Modifiers::COMMAND, Key::Backslash) {
            let c = self.settings.bool("sidebarCollapsed");
            self.settings.set("sidebarCollapsed", json!(!c));
        }
        if !typing {
            let keys = [Key::Num1, Key::Num2, Key::Num3, Key::Num4, Key::Num5, Key::Num6, Key::Num7, Key::Num8, Key::Num9];
            for (i, key) in keys.iter().enumerate() {
                if hit(Modifiers::COMMAND, *key) {
                    self.page = NAV[i].0;
                }
            }
        }
    }

    fn command_bar(&mut self, ui: &mut egui::Ui) {
        let t = theme::t(ui);
        ui.horizontal_centered(|ui| {
            ui.label(egui::RichText::new("PHOTO MANAGER").family(theme::bold_family()).size(13.0).color(t.rail_ink));
            divider(ui);
            let busy = self.lib.scanning_folder || self.busy();
            if theme::icon_button(ui, !busy, egui::Button::new(theme::with_icon_room("開啟資料夾")), "folder", false).on_hover_text("Ctrl+O").clicked() {
                self.open_folder();
            }
            if theme::icon_button(ui, !busy, egui::Button::new(theme::with_icon_room("選擇檔案")), "files", false).on_hover_text("Ctrl+Shift+O").clicked() {
                self.pick_files();
            }
            let folder = self.lib.mode == Mode::Folder;
            if theme::icon(ui, "refresh", "重新讀取資料夾  F5", folder && !busy).clicked() {
                self.rescan();
            }
            let recent = self.settings.recent();
            ui.add_enabled_ui(!recent.is_empty() && !busy, |ui| {
                ui.menu_button("最近", |ui| {
                    for path in recent {
                        if ui.button(&path).clicked() {
                            self.scan(path);
                        }
                    }
                });
            });
            let mut recursive = self.settings.bool("recursive");
            if ui.checkbox(&mut recursive, egui::RichText::new("含子資料夾").color(t.rail_text)).changed() {
                self.settings.set("recursive", json!(recursive));
                self.rescan();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let name = if self.lib.mode == Mode::None { "尚未開啟照片".to_string() } else { self.lib.root_name.clone() };
                let tip = self.lib.root.clone().unwrap_or_default();
                ui.label(egui::RichText::new(name).color(t.rail_ink)).on_hover_text(tip);
            });
        });
    }

    fn nav(&mut self, ui: &mut egui::Ui) {
        let collapsed = self.settings.bool("sidebarCollapsed");
        let t = theme::t(ui);
        ui.spacing_mut().item_spacing.y = 2.0;
        let mut group = "";
        for (index, (page, icon, label, g)) in NAV.into_iter().enumerate() {
            if g != group {
                group = g;
                if !collapsed {
                    // the first label starts at the top of the rail, level with the page eyebrow
                    ui.add_space(if index == 0 { 4.0 } else { 12.0 });
                    // indented to the icons' left edge, not flush with the rail
                    ui.horizontal(|ui| {
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new(g).size(11.0).family(theme::bold_family()).color(t.rail_text));
                    });
                } else {
                    ui.add_space(6.0);
                }
            }
            let response = nav_item(ui, icon, label, self.page == page, collapsed);
            let key = index + 1;
            let tip = if collapsed { format!("{label}  Ctrl+{key}") } else { format!("Ctrl+{key}") };
            if response.on_hover_text(tip).clicked() {
                self.page = page;
            }
        }
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(6.0);
            let (glyph, tip) = if collapsed { ("»", "展開側欄  Ctrl+\\") } else { ("«", "收合側欄  Ctrl+\\") };
            if nav_item(ui, glyph, "", false, true).on_hover_text(tip).clicked() {
                self.settings.set("sidebarCollapsed", json!(!collapsed));
            }
            let theme_now = self.settings.text("theme");
            let (icon, next, tip) = match theme_now.as_str() {
                "light" => ("sun", "dark", "淺色（按一下換深色）"),
                "dark" => ("moon", "system", "深色（按一下改跟隨系統）"),
                _ => ("auto", "light", "跟隨系統（按一下換淺色）"),
            };
            if nav_item(ui, icon, "", false, true).on_hover_text(tip).clicked() {
                self.settings.set("theme", json!(next));
                self.apply_theme(ui.ctx());
            }
        });
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let t = theme::t(ui);
        ui.horizontal_centered(|ui| {
            let (total, analysed, marked, organized, bytes) = self.lib.stats();
            let text = if total == 0 {
                "尚未載入照片".to_string()
            } else {
                format!("{total} 張 · {} · 已分析 {analysed} · 已標記 {marked} · 已整理 {organized}", fmt_bytes(bytes))
            };
            ui.label(egui::RichText::new(text).color(t.secondary).size(12.0));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let task = self.task.as_ref().map(|task| {
                    let (d, total) = *task.progress.lock().unwrap_or_else(|e| e.into_inner());
                    (task.label.to_string(), d, total)
                });
                let progress = task.or_else(|| self.lib.progress.as_ref().map(|p| (p.label.clone(), p.done, p.total)));
                if let Some((label, done, total)) = progress {
                    if self.lib.scanning() && ui.small_button("停止").clicked() {
                        self.lib.cancel_scan();
                    }
                    let frac = (total > 0).then(|| done as f32 / total as f32);
                    let (cells, _) = ui.allocate_exact_size(egui::vec2(140.0, 8.0), egui::Sense::hover());
                    theme::progress_cells(ui, cells, frac);
                    let text = match frac {
                        Some(f) => format!("{label} {done}/{total}  {:03.0}%", f * 100.0),
                        None => label,
                    };
                    ui.label(egui::RichText::new(text).color(t.secondary).size(12.0));
                }
            });
        });
    }

    fn show_toast(&mut self, ctx: &egui::Context) {
        let Some((text, tone, at)) = &self.toast else { return };
        if at.elapsed().as_secs_f32() > theme::TOAST_LIFE {
            self.toast = None;
            return;
        }
        let t = theme::tokens(ctx.global_style().visuals.dark_mode, Color32::GRAY);
        let dot = match tone {
            Tone::Error => t.red,
            Tone::Warn => t.orange,
            Tone::Success => t.green,
        };
        theme::toast(ctx, text, dot, at.elapsed().as_secs_f32());
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        let Some(dialog) = self.dialog.take() else { return };
        let mut keep = true;
        let mut run: Option<Box<dyn FnOnce(&mut App)>> = None;
        let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin { left: 28, right: 28, top: 24, bottom: 22 });
        let modal = egui::Modal::new(egui::Id::NULL.with("dialog")).frame(frame).show(ctx, |ui| {
            let t = theme::t(ui);
            ui.set_width(440.0);
            ui.spacing_mut().item_spacing.y = 10.0;
            let title = |ui: &mut egui::Ui, text: &str| {
                ui.label(egui::RichText::new(text).size(18.0).family(theme::bold_family()));
            };
            let buttons = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
                ui.add_space(14.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| add(ui));
            };
            match &dialog {
                Dialog::Message(head, body) => {
                    title(ui, head);
                    if !body.is_empty() {
                        ui.label(egui::RichText::new(body).color(t.secondary));
                    }
                    buttons(ui, &mut |ui| {
                        if ui.add(theme::primary("好")).clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::Organize(plan) => {
                    title(ui, &format!("整理 {} 張照片？", plan.items.len()));
                    ui.label(egui::RichText::new("檔案會在原位置移到對應的子資料夾；同名的檔案會自動加上編號，不會覆蓋。").color(t.secondary));
                    egui::Grid::new("plan").num_columns(3).spacing([16.0, 6.0]).show(ui, |ui| {
                        for (folder, action, count) in &plan.by_folder {
                            ui.label(folder);
                            ui.label(egui::RichText::new(crate::categories::action_label(action)).color(t.secondary));
                            ui.label(format!("{count} 張"));
                            ui.end_row();
                        }
                    });
                    buttons(ui, &mut |ui| {
                        if ui.add(theme::primary("開始整理")).clicked() {
                            keep = false;
                            let items = plan.items.clone();
                            run = Some(Box::new(move |app: &mut App| {
                                let ctx = app.lib_ctx();
                                app.start_task("整理", move |p| TaskResult::Organize(ops::run(items, p)), &ctx);
                            }));
                        }
                        if ui.button("取消").clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::Rename(items) => {
                    title(ui, &format!("改名 {} 張照片？", items.len()));
                    ui.label(egui::RichText::new("檔案系統沒有復原，改名前請確認預覽裡的新檔名。撞名的會自動加上編號。").color(t.secondary));
                    buttons(ui, &mut |ui| {
                        if ui.add(theme::primary("改名")).clicked() {
                            keep = false;
                            let items = items.clone();
                            run = Some(Box::new(move |app: &mut App| {
                                let ctx = app.lib_ctx();
                                app.start_task("改名", move |p| {
                                    let (d, f) = ops::rename(items, p);
                                    TaskResult::Rename(d, f)
                                }, &ctx);
                            }));
                        }
                        let cancel = ui.button("取消");
                        if ui.memory(|m| m.focused().is_none()) {
                            cancel.request_focus();
                        }
                        if cancel.clicked() {
                            keep = false;
                        }
                    });
                }
                Dialog::Confirm { title: head, body, button, action } => {
                    title(ui, head);
                    ui.label(egui::RichText::new(body).color(t.secondary));
                    buttons(ui, &mut |ui| {
                        if ui.add(theme::destructive(button.as_str())).clicked() {
                            keep = false;
                            let action = action.clone();
                            run = Some(Box::new(move |app: &mut App| app.confirmed(action)));
                        }
                        // Enter never confirms a dangerous question
                        let cancel = ui.button("取消");
                        if ui.memory(|m| m.focused().is_none()) {
                            cancel.request_focus();
                        }
                        if cancel.clicked() {
                            keep = false;
                        }
                    });
                }
            }
        });
        if modal.should_close() {
            keep = false;
        }
        if keep && self.dialog.is_none() {
            self.dialog = Some(dialog);
        }
        if let Some(f) = run {
            f(self);
        }
    }

    fn lib_ctx(&self) -> egui::Context {
        self.ctx.clone()
    }

    fn confirmed(&mut self, action: Confirmed) {
        match action {
            Confirmed::ResetCategories => {
                self.cats.reset();
                self.history.add("settings", "分類重設為預設值", vec![], vec![]);
            }
            Confirmed::DeleteProfile(name) => {
                self.cats.delete_profile(&name);
                self.history.add("settings", format!("刪除分類設定檔「{name}」"), vec![], vec![]);
            }
            Confirmed::ClearMarks => {
                let ids: Vec<u64> = self.lib.photos.iter().filter(|p| p.cat_id.is_some()).map(|p| p.id).collect();
                for id in &ids {
                    self.lib.set_mark(*id, None);
                }
                self.history.add("mark", format!("清除 {} 張的標記", ids.len()), vec![], vec![]);
            }
            Confirmed::ClearCache => {
                let _ = std::fs::remove_dir_all(crate::paths::thumbs());
                let _ = std::fs::remove_file(crate::paths::cache().join("exif.jsonl"));
                self.toast("已清除快取", Tone::Success);
            }
            Confirmed::DeleteModel(m) => {
                crate::models::delete(m);
                self.toast(format!("已刪除 {}", m.name), Tone::Success);
            }
        }
    }
}

/// Rail row: icon column, label, the current page a soft accent block with a cut corner.
fn nav_item(ui: &mut egui::Ui, icon: &str, label: &str, selected: bool, collapsed: bool) -> egui::Response {
    const ICON_COL: f32 = 36.0;
    let t = theme::t(ui);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 34.0), egui::Sense::click());
    let painter = ui.painter();
    if selected {
        painter.rect(rect, 0, t.rail_soft, egui::Stroke::new(1.5, t.accent), egui::StrokeKind::Inside);
        theme::cut_corner(ui, rect, Some(t.sidebar));
    } else if response.hovered() {
        painter.rect_filled(rect, 0, t.rail_hover);
    }
    let ink = if selected || response.hovered() { t.rail_ink } else { t.rail_text };
    let center = egui::pos2(rect.left() + ICON_COL / 2.0, rect.center().y);
    if let Some(name) = icons::for_glyph(icon) {
        icons::paint(ui.painter(), egui::Rect::from_center_size(center, egui::vec2(18.0, 18.0)), name, ink);
    }
    if !collapsed && !label.is_empty() {
        let font = if selected { egui::FontId::new(14.0, theme::bold_family()) } else { egui::FontId::proportional(14.0) };
        ui.painter().with_clip_rect(rect).text(egui::pos2(rect.left() + ICON_COL + 4.0, rect.center().y), egui::Align2::LEFT_CENTER, label, font, ink);
    }
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Button, true, selected, label));
    response
}

pub fn divider(ui: &mut egui::Ui) {
    let t = theme::t(ui);
    let color = if ui.stack().has_class(theme::RAIL) { t.rail_tool } else { t.separator_hex };
    let (rect, _) = ui.allocate_exact_size(egui::vec2(13.0, 18.0), egui::Sense::hover());
    ui.painter().line_segment([rect.center_top(), rect.center_bottom()], egui::Stroke::new(1.0, color));
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.lib.poll(&self.cats, &mut self.settings);
        self.poll_pick();
        self.follow_page();
        if let Some((root, count, restored)) = self.lib.opened.take() {
            let name = std::path::Path::new(&root).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(root);
            let extra = if restored > 0 { format!("，還原 {restored} 個標記") } else { String::new() };
            self.toast(format!("已開啟「{name}」：{count} 張{extra}"), Tone::Success);
            self.selected = self.lib.photos.first().map(|p| p.id);
        }
        if self.cats.version != self.cats_version {
            self.cats_version = self.cats.version;
            self.lib.drop_missing_categories(&self.cats);
        }
        self.poll_task();
        self.shortcuts(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let t = theme::t(ui);
        let bar = |fill: Color32| egui::Frame::new().fill(fill).inner_margin(egui::Margin::symmetric(12, 4));
        egui::Panel::top("strip").exact_size(3.0).frame(egui::Frame::new()).show(ui, |ui| {
            let rect = ui.max_rect();
            let third = rect.width() / 3.0;
            for (i, color) in [Color32::from_rgb(0xff, 0x00, 0xf0), t.accent, Color32::from_rgb(0x00, 0xff, 0xa2)].into_iter().enumerate() {
                let x = rect.left() + third * i as f32;
                ui.painter().rect_filled(egui::Rect::from_x_y_ranges(x..=x + third + 1.0, rect.y_range()), 0, color);
            }
        });
        let rail = |ui: &mut egui::Ui, add: &mut dyn FnMut(&mut egui::Ui)| {
            ui.scope_builder(egui::UiBuilder::new().with_class(theme::RAIL), |ui| {
                ui.visuals_mut().widgets.hovered.weak_bg_fill = t.rail_hover;
                ui.visuals_mut().widgets.open.weak_bg_fill = t.rail_hover;
                add(ui)
            });
        };
        egui::Panel::top("command").exact_size(theme::ROW + 16.0).frame(bar(t.sidebar).inner_margin(egui::Margin::symmetric(12, 8))).show(ui, |ui| rail(ui, &mut |ui| self.command_bar(ui)));
        egui::Panel::bottom("status").exact_size(theme::ROW).frame(bar(t.window)).show(ui, |ui| self.status_bar(ui));
        let nav_width = if self.settings.bool("sidebarCollapsed") { 52.0 } else { 168.0 };
        egui::Panel::left("nav")
            .resizable(false)
            .exact_size(nav_width)
            .frame(egui::Frame::new().fill(t.sidebar).inner_margin(egui::Margin::symmetric(8, 4)))
            .show(ui, |ui| rail(ui, &mut |ui| self.nav(ui)));
        let margin = egui::Margin { left: 24, right: 24, top: 14, bottom: 24 };
        egui::CentralPanel::default().frame(egui::Frame::new().fill(t.content).inner_margin(margin)).show(ui, |ui| match self.page {
            Page::Photos => photos::page(self, ui),
            Page::Stats => stats::page(self, ui),
            Page::Organize => organize::page(self, ui),
            Page::Rename => rename::page(self, ui),
            Page::Settings => settings::page(self, ui),
            page => edit::page(self, ui, page),
        });
        self.show_toast(&ctx);
        self.dialogs(&ctx);
        let title = NAV.iter().find(|n| n.0 == self.page).map(|n| n.2).unwrap_or("");
        let want = format!("{title} · Photo Manager");
        if want != self.shown_title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(want.clone()));
            self.shown_title = want;
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.lib.shutdown();
    }
}
