//! 照片檢視: a virtual-scrolled wall of cards (or a list) with EXIF fields,
//! grouping, filters. Click a card for full info; the button on a hovered
//! card (or right click) sends it to an edit tool, marks it, or shows it in
//! Explorer.

use super::{App, CANVAS, NAV, Page, edit, theme};
use crate::filters::{self, FILTER_FIELDS, Filter, GROUPS};
use crate::library::Load;
use crate::store::{Settings, fmt_bytes};
use eframe::egui::{self, Color32, Rect, RichText, Sense, Ui, pos2, vec2};
use serde_json::json;
use std::collections::HashSet;

enum Row {
    Header { key: String, title: String, count: usize, collapsed: bool },
    Photos(Vec<u64>),
}

pub struct State {
    list: bool,
    columns: usize,
    group: String,
    collapsed: HashSet<String>,
    rows: Vec<Row>,
    shown: usize,
    /// what the rows were built from
    built: Option<(u64, u64, String, String, bool, usize, usize)>,
    filter_open: bool,
    fields_open: bool,
    info: Option<(u64, Option<crate::exif::Extracted>)>,
    sheet: Option<u64>,
    last_first: usize,
}

impl State {
    pub fn new(s: &Settings) -> State {
        State {
            list: s.text("photoDisplay") == "list",
            columns: (s.int("columns").clamp(1, 8)) as usize,
            group: Some(s.text("photoGroup")).filter(|g| GROUPS.iter().any(|(k, _)| k == g)).unwrap_or_else(|| "none".into()),
            collapsed: HashSet::new(),
            rows: vec![],
            shown: 0,
            built: None,
            filter_open: false,
            fields_open: false,
            info: None,
            sheet: None,
            last_first: 0,
        }
    }
}

fn rebuild(app: &mut App) {
    let st = &mut app.photos;
    let key = (app.lib.version, app.cats.version, format!("{:?}", app.filters), st.group.clone(), st.list, st.columns, st.collapsed.len());
    if st.built.as_ref() == Some(&key) {
        return;
    }
    st.built = Some(key);
    let visible: Vec<usize> = (0..app.lib.photos.len()).filter(|i| filters::matches(&app.lib.photos[*i], &app.filters, &app.cats)).collect();
    st.shown = visible.len();
    let per_row = if st.list { 1 } else { st.columns };
    let ids = |idx: &[usize]| idx.iter().map(|i| app.lib.photos[*i].id).collect::<Vec<u64>>();
    let mut rows = vec![];
    if st.group == "none" {
        rows.extend(ids(&visible).chunks(per_row).map(|c| Row::Photos(c.to_vec())));
    } else {
        let subset: Vec<crate::library::Photo> = visible.iter().map(|i| app.lib.photos[*i].clone()).collect();
        for (k, title, members) in filters::group(&subset, &st.group, &app.cats) {
            let collapsed = st.collapsed.contains(&k);
            rows.push(Row::Header { key: k, title, count: members.len(), collapsed });
            if !collapsed {
                let member_ids: Vec<u64> = members.iter().map(|i| subset[*i].id).collect();
                rows.extend(member_ids.chunks(per_row).map(|c| Row::Photos(c.to_vec())));
            }
        }
    }
    st.rows = rows;
}

pub fn page(app: &mut App, ui: &mut Ui) {
    rebuild(app);
    let total = app.lib.photos.len();
    let mut set_group = None;
    let mut collapse_all = None;
    theme::page_header(ui, "PHOTOS", "照片檢視", "", |ui| {
        // right to left: the first is rightmost. Nothing here appears or vanishes, so nothing moves when clicked.
        let mut mode = app.photos.list as usize;
        if theme::segmented(ui, &mut mode, &["卡片".to_string(), "列表".to_string()], false).changed() {
            app.photos.list = mode == 1;
            app.settings.set("photoDisplay", json!(if mode == 1 { "list" } else { "card" }));
        }
        let mut cols = app.photos.columns as u32;
        let r = ui.add_enabled(!app.photos.list, egui::DragValue::new(&mut cols).range(1..=8).prefix("每排 "));
        if r.changed() {
            app.photos.columns = cols as usize;
            app.settings.set("columns", json!(cols));
        }
        super::divider(ui);
        let grouped = app.photos.group != "none";
        if theme::icon(ui, "expand", "全部展開", grouped).clicked() {
            collapse_all = Some(false);
        }
        if theme::icon(ui, "collapse", "全部收合", grouped).clicked() {
            collapse_all = Some(true);
        }
        let current = GROUPS.iter().find(|(k, _)| *k == app.photos.group).map(|g| g.1).unwrap_or("不分組");
        egui::ComboBox::from_id_salt("group").selected_text(current).width(110.0).show_ui(ui, |ui| {
            for (k, label) in GROUPS {
                if ui.selectable_label(app.photos.group == k, label).clicked() {
                    set_group = Some(k.to_string());
                }
            }
        })
        .response
        .on_hover_text("群組方式");
        super::divider(ui);
        let active = app.filters.iter().filter(|f| !f.value.is_empty()).count();
        if ui.add(egui::Button::selectable(active > 0, format!("篩選  {active}")).min_size(vec2(76.0, theme::ROW))).clicked() {
            app.photos.filter_open = true;
        }
        let on = app.fields.iter().filter(|f| f.2).count();
        if ui.add(egui::Button::new(format!("EXIF 欄位  {on}/{}", app.fields.len())).min_size(vec2(112.0, theme::ROW))).clicked() {
            app.photos.fields_open = true;
        }
        // last = nearest the title: its changing width moves nothing
        let count = if total == 0 { "—".into() } else if app.photos.shown == total { format!("{total} 張") } else { format!("{} / {total} 張", app.photos.shown) };
        ui.label(RichText::new(count).color(theme::t(ui).secondary));
    });
    if let Some(g) = set_group {
        if matches!(g.as_str(), "date" | "camera" | "lens" | "similar") {
            app.lib.scan_all_info();
        }
        if g == "similar" {
            app.lib.scan_hashes();
        }
        app.settings.set("photoGroup", json!(g));
        app.photos.group = g;
        app.photos.collapsed.clear();
    }
    if let Some(on) = collapse_all {
        app.photos.collapsed = if on { app.photos.rows.iter().filter_map(|r| if let Row::Header { key, .. } = r { Some(key.clone()) } else { None }).collect() } else { HashSet::new() };
        if !on {
            app.photos.built = None;
        }
    }
    rebuild(app);

    if app.photos.rows.is_empty() {
        let (title, line) = if total == 0 { ("尚未載入照片", "從上方「開啟資料夾」開始。") } else { ("沒有符合條件的照片", "調整或清除篩選條件。") };
        theme::empty_state(ui, "image", title, line);
        ui.horizontal(|ui| {
            if total == 0 {
                if ui.add(theme::primary("開啟資料夾…")).clicked() {
                    app.open_folder();
                }
            } else if ui.button("清除篩選").clicked() {
                app.filters.clear();
            }
        });
    } else {
        grid(app, ui);
    }
    filter_dialog(app, ui.ctx());
    fields_dialog(app, ui.ctx());
    info_dialog(app, ui.ctx());
    tool_sheet(app, ui.ctx());
}

const HEADER_H: f32 = 36.0;
const LIST_H: f32 = 58.0;
const GAP: f32 = 12.0;
const CARD_PAD: f32 = 10.0;

fn grid(app: &mut App, ui: &mut Ui) {
    let width = ui.available_width() - 12.0;
    let list = app.photos.list;
    let cols = app.photos.columns as f32;
    let card_w = ((width - GAP * (cols - 1.0)) / cols).floor();
    let thumb_h = (card_w * 0.75).floor();
    let text_lines = app.fields.iter().any(|f| f.2) as u8 as f32 * 2.0 + 1.0;
    // text sits on the card's own panel, CARD_PAD in from every edge
    let card_h = thumb_h + 2.0 * CARD_PAD + text_lines * 17.0;
    let heights: Vec<f32> = app.photos.rows.iter().map(|r| match r {
        Row::Header { .. } => HEADER_H,
        Row::Photos(_) => if list { LIST_H } else { card_h + GAP },
    }).collect();
    let mut tops = Vec::with_capacity(heights.len() + 1);
    let mut y = 0.0;
    for h in &heights {
        tops.push(y);
        y += h;
    }
    let total_h = y;
    let mut clicked = None;
    let mut tool = None;
    let mut toggle = None;
    let mut context: Option<(u64, MenuPick)> = None;
    egui::ScrollArea::vertical().id_salt("photo-wall").auto_shrink([false, false]).show_viewport(ui, |ui, viewport| {
        ui.set_height(total_h);
        ui.set_width(width);
        let origin = ui.min_rect().min;
        let first = tops.partition_point(|t| *t + 0.1 < viewport.top()).saturating_sub(1);
        // a jump of several screens: what was queued for the old place is not needed
        if first.abs_diff(app.photos.last_first) > 30 {
            app.lib.drop_thumb_queue();
        }
        app.photos.last_first = first;
        let t = theme::t(ui);
        for i in first..app.photos.rows.len() {
            if tops[i] > viewport.bottom() {
                break;
            }
            let top = origin.y + tops[i];
            match &app.photos.rows[i] {
                Row::Header { key, title, count, collapsed } => {
                    let rect = Rect::from_min_size(pos2(origin.x, top), vec2(width, HEADER_H));
                    let r = ui.interact(rect, ui.scope_id().with(("hdr", key)), Sense::click());
                    let glyph = if *collapsed { "right" } else { "fold" };
                    super::icons::paint(ui.painter(), Rect::from_center_size(pos2(rect.left() + 9.0, rect.center().y), vec2(16.0, 16.0)), glyph, t.secondary);
                    ui.painter().text(pos2(rect.left() + 24.0, rect.center().y), egui::Align2::LEFT_CENTER, title, egui::FontId::new(14.0, theme::bold_family()), t.label);
                    ui.painter().text(pos2(rect.right(), rect.center().y), egui::Align2::RIGHT_CENTER, format!("{count} 張"), egui::FontId::proportional(12.0), t.secondary);
                    ui.painter().hline(rect.x_range(), rect.bottom() - 4.0, egui::Stroke::new(1.0, t.separator_hex));
                    if r.clicked() {
                        toggle = Some(key.clone());
                    }
                }
                Row::Photos(ids) => {
                    for (n, id) in ids.clone().into_iter().enumerate() {
                        let rect = if list {
                            Rect::from_min_size(pos2(origin.x, top), vec2(width, LIST_H - 4.0))
                        } else {
                            Rect::from_min_size(pos2(origin.x + n as f32 * (card_w + GAP), top), vec2(card_w, card_h))
                        };
                        let thumb = if list { Rect::from_min_size(rect.min + vec2(CARD_PAD, 5.0), vec2(64.0, 48.0)) } else { Rect::from_min_size(rect.min, vec2(card_w, thumb_h)) };
                        let r = ui.interact(rect, ui.scope_id().with(("card", id)), Sense::click());
                        let (pick, open_tool) = card(app, ui, id, rect, thumb, list, &r);
                        if r.clicked() && !open_tool {
                            clicked = Some(id);
                        }
                        if open_tool {
                            tool = Some(id);
                        }
                        if let Some(p) = pick {
                            context = Some((id, p));
                        }
                    }
                }
            }
        }
    });
    if let Some(key) = toggle {
        if !app.photos.collapsed.remove(&key) {
            app.photos.collapsed.insert(key);
        }
    }
    if let Some(id) = clicked {
        app.selected = Some(id);
        let ex = app.lib.read_info_now(id);
        app.lib.request_full(id, 1400, true);
        app.photos.info = Some((id, ex));
    }
    if let Some(id) = tool {
        app.selected = Some(id);
        app.photos.sheet = Some(id);
    }
    if let Some((id, pick)) = context {
        apply_pick(app, id, pick);
    }
}

#[derive(Clone)]
enum MenuPick {
    Info,
    Tool(Page),
    Mark(Option<String>),
    Reveal,
}

fn apply_pick(app: &mut App, id: u64, pick: MenuPick) {
    match pick {
        MenuPick::Info => {
            let ex = app.lib.read_info_now(id);
            app.lib.request_full(id, 1400, true);
            app.photos.info = Some((id, ex));
        }
        MenuPick::Tool(page) => app.open_in_tool(page, id),
        MenuPick::Mark(cat) => app.mark(id, cat),
        MenuPick::Reveal => {
            if let Some(p) = app.lib.by_id(id) {
                reveal(&p.path);
            }
        }
    }
}

pub fn reveal(path: &str) {
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.replace('/', "\\"))).spawn();
}

/// One card / list row. Returns (context-menu pick, tool button clicked).
fn card(app: &mut App, ui: &mut Ui, id: u64, rect: Rect, thumb: Rect, list: bool, r: &egui::Response) -> (Option<MenuPick>, bool) {
    let t = theme::t(ui);
    app.lib.request_thumb(id);
    let tex = app.lib.thumb(id);
    let Some(p) = app.lib.by_id(id) else { return (None, false) };
    let selected = app.selected == Some(id);
    let painter = ui.painter();
    // the tool button covers part of the card, so ask the pointer, not `r.hovered()` (that flickers)
    let hot = ui.rect_contains_pointer(rect) && ui.ctx().dragged_id().is_none();
    if list && (hot || selected) {
        painter.rect_filled(rect, 0, t.fill);
    } else if !list {
        painter.rect_filled(rect, 0, if hot { t.fill } else { t.content });
    }
    painter.rect_filled(thumb, 0, CANVAS);
    match (&tex, p.thumb_state) {
        (Some(tex), _) => {
            edit::show_fitted(ui, thumb, tex);
        }
        (None, Load::Error) => {
            painter.text(thumb.center(), egui::Align2::CENTER_CENTER, "無法預覽", egui::FontId::proportional(12.0), Color32::from_gray(150));
        }
        _ => {}
    }
    // category: a tag with its name on the thumbnail (cards) or before the size (list)
    let cat = p.cat_id.as_deref().and_then(|c| app.cats.by_id(c));
    if let (Some(c), false) = (cat, list) {
        theme::tag(painter, thumb.min + vec2(6.0, 6.0), thumb.width() - 12.0, &c.name, c.color32());
    }
    let fields: Vec<String> = app.fields.iter().filter(|f| f.2).filter_map(|(k, _, _)| p.field(k).map(|v| if *k == "iso" { format!("ISO {v}") } else { v })).collect();
    let line = fields.join(" · ");
    if list {
        let x = thumb.right() + 12.0;
        painter.text(pos2(x, rect.top() + 16.0), egui::Align2::LEFT_CENTER, &p.name, egui::FontId::new(13.0, theme::bold_family()), t.label);
        let sub = format!("{}   {}", if p.folder().is_empty() { "" } else { p.folder() }, line);
        // stops before the tag slot (96) and the size column (~70)
        let clip = Rect::from_min_max(rect.min, pos2(rect.right() - 44.0 - 70.0 - 12.0 - 96.0 - 12.0, rect.bottom()));
        painter.with_clip_rect(clip).text(pos2(x, rect.top() + 36.0), egui::Align2::LEFT_CENTER, sub.trim(), egui::FontId::proportional(12.0), t.secondary);
        let size = painter.text(pos2(rect.right() - 44.0, rect.center().y), egui::Align2::RIGHT_CENTER, fmt_bytes(p.size), egui::FontId::proportional(12.0), t.tertiary);
        if let Some(c) = cat {
            // fixed slot left of the size column, so rows with and without a tag line up
            theme::tag(painter, pos2(size.left() - 12.0 - 96.0, rect.center().y - 10.0), 96.0, &c.name, c.color32());
        }
    } else {
        let text_rect = Rect::from_min_max(pos2(rect.left() + CARD_PAD, thumb.bottom() + CARD_PAD), rect.max - vec2(CARD_PAD, 0.0));
        let p2 = painter.with_clip_rect(text_rect);
        p2.text(text_rect.min, egui::Align2::LEFT_TOP, &p.name, egui::FontId::new(13.0, theme::bold_family()), t.label);
        if !line.is_empty() {
            let galley = ui.painter().layout(line, egui::FontId::proportional(12.0), t.secondary, text_rect.width());
            p2.galley(text_rect.min + vec2(0.0, 18.0), galley, t.secondary);
        }
    }
    if selected {
        ui.painter().rect_stroke(if list { rect } else { thumb }, 0, theme::selection_stroke(ui), egui::StrokeKind::Inside);
    }
    // the tool button on the hovered card
    let mut open_tool = false;
    if hot {
        let b = Rect::from_min_size(if list { pos2(rect.right() - 36.0, rect.center().y - 14.0) } else { thumb.right_bottom() - vec2(34.0, 34.0) }, vec2(28.0, 28.0));
        let br = ui.interact(b, ui.scope_id().with(("tool", id)), Sense::click());
        ui.painter().rect_filled(b, 0, if br.hovered() { t.accent } else { Color32::from_rgba_unmultiplied(22, 22, 22, 220) });
        super::icons::paint(ui.painter(), b.shrink(6.0), "adjust", if br.hovered() { t.on_accent } else { Color32::WHITE });
        open_tool = br.on_hover_text("編輯工具、完整資訊…").clicked();
    }
    let mut pick = None;
    let name = p.name.clone();
    let cats: Vec<(String, String, String)> = app.cats.items.iter().map(|c| (c.id.clone(), c.name.clone(), c.key.clone())).collect();
    let current = p.cat_id.clone();
    r.context_menu(|ui| {
        ui.label(RichText::new(&name).color(t.secondary));
        if ui.button("完整資訊").clicked() {
            pick = Some(MenuPick::Info);
        }
        ui.menu_button("用編輯工具開啟", |ui| {
            for (page, _, label, _) in NAV.iter().filter(|n| n.0.is_tool()) {
                if ui.button(*label).clicked() {
                    pick = Some(MenuPick::Tool(*page));
                }
            }
        });
        ui.menu_button("標記分類", |ui| {
            for (cid, cname, key) in &cats {
                if ui.add(egui::Button::selectable(current.as_deref() == Some(cid.as_str()), format!("{cname}    {}", key.to_uppercase()))).clicked() {
                    pick = Some(MenuPick::Mark(Some(cid.clone())));
                }
            }
            if ui.button("清除標記").clicked() {
                pick = Some(MenuPick::Mark(None));
            }
        });
        if ui.button("在檔案總管中顯示").clicked() {
            pick = Some(MenuPick::Reveal);
        }
    });
    (pick, open_tool)
}

fn modal<R>(ctx: &egui::Context, id: &str, width: f32, add: impl FnOnce(&mut Ui) -> R) -> (R, bool) {
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(egui::Margin { left: 24, right: 24, top: 20, bottom: 18 });
    let m = egui::Modal::new(egui::Id::NULL.with(id)).frame(frame).show(ctx, |ui| {
        ui.set_width(width);
        add(ui)
    });
    let close = m.should_close();
    (m.inner, close)
}

fn title(ui: &mut Ui, text: &str) {
    ui.add(egui::Label::new(RichText::new(text).size(18.0).family(theme::bold_family())).truncate()).on_hover_text(text);
    ui.add_space(6.0);
}

fn filter_dialog(app: &mut App, ctx: &egui::Context) {
    if !app.photos.filter_open {
        return;
    }
    let mut done = false;
    let shown = app.lib.photos.iter().filter(|p| filters::matches(p, &app.filters, &app.cats)).count();
    let total = app.lib.photos.len();
    let ((), close) = modal(ctx, "filters", 640.0, |ui| {
        title(ui, "篩選照片");
        if app.filters.is_empty() {
            app.filters.push(Filter { field: String::new(), value: String::new(), exclude: false });
        }
        let mut remove = None;
        egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
            for (i, f) in app.filters.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    let field_label = FILTER_FIELDS.iter().find(|(k, _)| *k == f.field).map(|x| x.1).unwrap_or("選擇欄位");
                    egui::ComboBox::from_id_salt(("ff", i)).selected_text(field_label).width(130.0).show_ui(ui, |ui| {
                        for (k, l) in FILTER_FIELDS {
                            if ui.selectable_label(f.field == k, l).clicked() && f.field != k {
                                f.field = k.into();
                                f.value.clear();
                            }
                        }
                    });
                    let opts = if f.field.is_empty() { vec![] } else { filters::options_for(&f.field, &app.lib.photos, &app.cats) };
                    let value_label = if f.value.is_empty() { if opts.is_empty() { "沒有可選的值".to_string() } else { "選擇值".to_string() } } else { f.value.clone() };
                    ui.add_enabled_ui(!opts.is_empty(), |ui| {
                        egui::ComboBox::from_id_salt(("fv", i)).selected_text(value_label).width(260.0).show_ui(ui, |ui| {
                            for (v, n) in &opts {
                                if ui.selectable_label(f.value == *v, format!("{v}（{n}）")).clicked() {
                                    f.value = v.clone();
                                }
                            }
                        });
                    });
                    let mut mode = f.exclude as usize;
                    if theme::segmented(ui, &mut mode, &["包含".to_string(), "不包含".to_string()], false).changed() {
                        f.exclude = mode == 1;
                    }
                    if theme::icon(ui, "close", "移除這個條件", true).clicked() {
                        remove = Some(i);
                    }
                });
            }
        });
        if let Some(i) = remove {
            app.filters.remove(i);
        }
        if ui.button("＋ 新增條件").clicked() {
            app.filters.push(Filter { field: String::new(), value: String::new(), exclude: false });
        }
        ui.add_space(12.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{shown} / {total} 張")).color(theme::t(ui).secondary));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add(theme::primary("完成")).clicked() {
                    done = true;
                }
                if ui.button("清除全部").clicked() {
                    app.filters.clear();
                }
            });
        });
    });
    if done || close {
        app.photos.filter_open = false;
        app.filters.retain(|f| !f.field.is_empty() && !f.value.is_empty());
    }
    app.photos.built = None;
}

fn fields_dialog(app: &mut App, ctx: &egui::Context) {
    if !app.photos.fields_open {
        return;
    }
    let mut done = false;
    let mut toggles = vec![];
    let ((), close) = modal(ctx, "fields", 500.0, |ui| {
        title(ui, "EXIF 欄位");
        let fields = app.fields.clone();
        let clicks = theme::grid(ui, fields.len(), 4, 8.0, |i, _| (egui::Button::selectable(fields[i].2, fields[i].1), true));
        for (r, (k, _, on)) in clicks.iter().zip(&fields) {
            if r.clicked() {
                toggles.push((*k, !*on));
            }
        }
        ui.add_space(12.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(theme::primary("完成")).clicked() {
                done = true;
            }
            if ui.button("全部關閉").clicked() {
                toggles.extend(app.fields.iter().map(|f| (f.0, false)));
            }
        });
    });
    for (k, on) in toggles {
        app.set_field(k, on);
    }
    if done || close {
        app.photos.fields_open = false;
    }
}

fn info_dialog(app: &mut App, ctx: &egui::Context) {
    let Some((id, ex)) = app.photos.info.take() else { return };
    let mut keep = true;
    let image = app.lib.full(id, 1400).or_else(|| app.lib.full_any(id)).map(|(_, t)| t).or_else(|| app.lib.thumb(id));
    let Some(p) = app.lib.by_id(id).cloned() else { return };
    let mut pick = None;
    let ((), close) = modal(ctx, "info", 860.0, |ui| {
        let t = theme::t(ui);
        ui.horizontal(|ui| {
            title(ui, &p.name);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::icon(ui, "close", "關閉", true).clicked() {
                    keep = false;
                }
                if ui.button("在檔案總管中顯示").clicked() {
                    pick = Some(MenuPick::Reveal);
                }
            });
        });
        ui.horizontal_top(|ui| {
            let (rect, _) = ui.allocate_exact_size(vec2(480.0, 420.0), Sense::hover());
            ui.painter().rect_filled(rect, 0, CANVAS);
            if let Some(tex) = &image {
                edit::show_fitted(ui, rect, tex);
            }
            ui.vertical(|ui| {
                // a fixed column: long values wrap or truncate, so opening the raw list never widens
                // the dialog. Fills the rest of the dialog, so its scrollbar sits on its right edge.
                let col_w = ui.available_width() - 16.0;
                ui.set_width(ui.available_width());
                egui::ScrollArea::vertical().max_height(420.0).auto_shrink([false, true]).show(ui, |ui| {
                    egui::Grid::new("info-grid").num_columns(2).spacing([14.0, 5.0]).min_col_width(64.0).max_col_width(col_w - 64.0 - 14.0).show(ui, |ui| {
                        let mut row = |k: &str, v: String| {
                            if !v.is_empty() {
                                ui.label(RichText::new(k).color(t.secondary));
                                ui.add(egui::Label::new(v).wrap());
                                ui.end_row();
                            }
                        };
                        row("位置", p.rel_path.clone());
                        row("大小", fmt_bytes(p.size));
                        if let Some(info) = ex.as_ref().map(|e| &e.info) {
                            if let (Some(w), Some(h)) = (info.width, info.height) {
                                row("尺寸", format!("{w} × {h}"));
                            }
                            for (k, l, _) in &app.fields {
                                row(l, info.field(k).unwrap_or_default());
                            }
                            row("軟體", info.software.clone().unwrap_or_default());
                            if let Some(g) = &info.gps {
                                row("GPS", format!("{:.6}, {:.6}", g.latitude, g.longitude));
                            }
                        } else {
                            row("EXIF", "沒有 EXIF".into());
                        }
                    });
                    if let Some(ex) = &ex {
                        if !ex.raw.is_empty() {
                            ui.add_space(8.0);
                            egui::CollapsingHeader::new(format!("原始 EXIF（{}）", ex.raw.len())).show(ui, |ui| {
                                let cw = ((col_w - 24.0 - 20.0) / 3.0).floor();
                                egui::Grid::new("raw").num_columns(3).spacing([10.0, 3.0]).min_col_width(cw).max_col_width(cw).show(ui, |ui| {
                                    for r in &ex.raw {
                                        ui.add(egui::Label::new(RichText::new(format!("{} 0x{:04X}", r.section, r.tag)).monospace().size(11.0).color(t.tertiary)).truncate());
                                        ui.add(egui::Label::new(RichText::new(r.name.unwrap_or("—")).size(12.0)).truncate());
                                        ui.add(egui::Label::new(RichText::new(&r.value).monospace().size(11.0)).truncate()).on_hover_text(&r.value);
                                        ui.end_row();
                                    }
                                });
                            });
                        }
                    }
                });
            });
        });
    });
    if let Some(pk) = pick {
        apply_pick(app, id, pk);
    }
    if keep && !close {
        app.photos.info = Some((id, ex));
    }
}

fn tool_sheet(app: &mut App, ctx: &egui::Context) {
    let Some(id) = app.photos.sheet else { return };
    let name = app.lib.by_id(id).map(|p| p.name.clone()).unwrap_or_default();
    let mut pick = None;
    let mut cancel = false;
    let ((), close) = modal(ctx, "tools", 380.0, |ui| {
        title(ui, &name);
        let rows: Vec<(MenuPick, &str, &str)> = NAV
            .iter()
            .filter(|n| n.0.is_tool())
            .map(|n| (MenuPick::Tool(n.0), n.1, n.2))
            .chain([(MenuPick::Info, "info", "完整資訊"), (MenuPick::Reveal, "folder", "在檔案總管中顯示")])
            .collect();
        for (p, icon, label) in rows {
            let r = theme::icon_button(ui, true, egui::Button::new(theme::with_icon_room(label)).min_size(vec2(ui.available_width(), 36.0)), icon, false);
            if r.clicked() {
                pick = Some(p);
            }
        }
        ui.add_space(8.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.button("取消").clicked() {
                cancel = true;
            }
        });
    });
    if pick.is_some() || cancel || close {
        app.photos.sheet = None;
    }
    if let Some(p) = pick {
        apply_pick(app, id, p);
    }
}
