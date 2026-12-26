//! 整理分類: the photo large on the left, thumbnails on the right; mark with
//! the keyboard (1 2 3 … / q), arrows move, ⌫ clears, hold Space to peek at
//! the next one. Marks only live in memory and the marks file; files move
//! only when "套用整理" is pressed (after a confirmation listing the folders).

use super::viewer::{self, Hist, View};
use super::{App, CANVAS, Dialog, Tone, edit, theme};
use crate::library::Mode;
use crate::store::Settings;
use eframe::egui::{self, Color32, Key, Rect, RichText, Sense, Ui, Vec2, pos2, vec2};

/// One line of the plan under the thumbnails.
const PLAN_LINE: f32 = 20.0;

/// The organize plan and per-category counts: rebuilt only when marks or categories change,
/// not every frame.
fn cached(app: &mut App) -> (std::rc::Rc<crate::ops::Plan>, Vec<usize>) {
    let key = (app.lib.version, app.cats.version);
    if app.organize.plan.as_ref().is_none_or(|p| p.0 != key) {
        let mut counts = vec![0usize; app.cats.items.len()];
        for p in &app.lib.photos {
            if let Some(i) = p.cat_id.as_deref().and_then(|id| app.cats.items.iter().position(|c| c.id == id)) {
                counts[i] += 1;
            }
        }
        app.organize.plan = Some((key, std::rc::Rc::new(crate::ops::plan(&app.lib, &app.cats)), counts));
    }
    let (_, plan, counts) = app.organize.plan.as_ref().expect("plan just built");
    (plan.clone(), counts.clone())
}
use serde_json::json;

const SIDE_W: f32 = 360.0;
const FULL_EDGE: u32 = 2400;

pub struct State {
    columns: usize,
    hide_done: bool,
    scroll_to: bool,
    /// zoom / pan of the main pane and of the compared one
    view: View,
    other_view: View,
    /// the photo `view` belongs to (a new photo starts fitted)
    view_of: Option<u64>,
    /// side by side with this one
    compare: Option<u64>,
    /// the two panes zoom and pan together
    linked: bool,
    peek_held: bool,
    hist: Option<(u64, Hist)>,
    /// the organize plan and the per-category counts, for (library, categories) versions
    plan: Option<((u64, u64), std::rc::Rc<crate::ops::Plan>, Vec<usize>)>,
}

impl State {
    pub fn new(s: &Settings) -> State {
        State {
            columns: s.int("manageColumns").clamp(2, 6) as usize,
            hide_done: false,
            scroll_to: true,
            view: View::default(),
            other_view: View::default(),
            view_of: None,
            compare: None,
            linked: true,
            peek_held: false,
            hist: None,
            plan: None,
        }
    }
}

fn list(app: &App) -> Vec<u64> {
    app.lib.photos.iter().filter(|p| !app.organize.hide_done || (p.cat_id.is_none() && p.organized.is_none())).map(|p| p.id).collect()
}

fn index_of(ids: &[u64], sel: Option<u64>) -> usize {
    sel.and_then(|s| ids.iter().position(|i| *i == s)).unwrap_or(0)
}

fn mark(app: &mut App, ids: &[u64], cat_id: Option<String>) {
    let i = index_of(ids, app.selected);
    let Some(&id) = ids.get(i) else { return };
    let Some(p) = app.lib.by_id(id) else { return };
    if p.organized.is_some() {
        app.toast("這張已經整理過了", Tone::Warn);
        return;
    }
    // the same key again clears it
    let new = if cat_id.is_some() && p.cat_id == cat_id { None } else { cat_id };
    let marked = new.is_some();
    app.mark(id, new);
    let after = list(app);
    let next = if app.organize.hide_done { i.min(after.len().saturating_sub(1)) } else if marked { (i + 1).min(after.len().saturating_sub(1)) } else { i };
    app.selected = after.get(next).copied();
    app.organize.scroll_to = true;
}

pub fn page(app: &mut App, ui: &mut Ui) {
    let ids = list(app);
    if app.selected.is_none_or(|s| !ids.contains(&s)) {
        app.selected = ids.first().copied();
    }
    let i = index_of(&ids, app.selected);
    let current = ids.get(i).copied();

    // keyboard (not while a field has focus or a dialog is open)
    let ctx = ui.ctx().clone();
    let free = ctx.memory(|m| m.focused().is_none()) && app.dialog.is_none();
    let mut peek = false;
    if free && !ids.is_empty() {
        let cols = app.organize.columns as isize;
        let (moves, clear, typed, space) = ctx.input(|inp| {
            let mut d = 0isize;
            for (k, v) in [(Key::ArrowRight, 1), (Key::ArrowLeft, -1), (Key::ArrowDown, cols), (Key::ArrowUp, -cols)] {
                if inp.key_pressed(k) {
                    d += v;
                }
            }
            let typed: Vec<String> = inp.events.iter().filter_map(|e| if let egui::Event::Text(t) = e { Some(t.clone()) } else { None }).collect();
            (d, inp.key_pressed(Key::Backspace) || inp.key_pressed(Key::Delete), typed, inp.key_down(Key::Space))
        });
        if typed.iter().any(|t| t == "0") && app.cats.by_key("0").is_none() {
            app.organize.view = View::default();
            app.organize.other_view = View::default();
        }
        if moves != 0 {
            let j = (i as isize + moves).clamp(0, ids.len() as isize - 1) as usize;
            app.selected = Some(ids[j]);
            app.organize.scroll_to = true;
        }
        if clear {
            if let Some(id) = current {
                if app.lib.by_id(id).is_some_and(|p| p.organized.is_none() && p.cat_id.is_some()) {
                    app.mark(id, None);
                }
            }
        }
        for t in typed {
            if let Some(cat) = app.cats.by_key(&t).map(|c| c.id.clone()) {
                mark(app, &ids, Some(cat));
            }
        }
        peek = space;
    }

    let plan = cached(app).0;
    let mut apply = false;
    theme::page_header(ui, "ORGANIZE", "整理分類", "鍵盤：1 2 3…／q 標記、方向鍵切換、⌫ 清除、按住空白鍵偷看下一張", |ui| {
        let plan_total = plan.items.len();
        if ui.add_enabled(plan_total > 0 && !app.busy(), theme::primary(format!("套用整理（{plan_total}）"))).on_hover_text("把標記好的照片搬進分類資料夾").clicked() {
            apply = true;
        }
    });
    if apply {
        app.dialog = Some(Dialog::Organize((*plan).clone()));
    }
    if ids.is_empty() {
        let (title, line) = if app.lib.photos.is_empty() { ("尚未載入照片", "從上方「開啟資料夾」開始。") } else { ("全部都標記好了", "關掉「只看未標記」可以再看一次。") };
        theme::empty_state(ui, "tags", title, line);
        if !app.lib.photos.is_empty() {
            ui.horizontal(|ui| {
                if ui.button("顯示全部").clicked() {
                    app.organize.hide_done = false;
                }
            });
        }
        return;
    }

    let avail = ui.available_rect_before_wrap();
    let side = Rect::from_min_max(pos2(avail.right() - SIDE_W, avail.top()), avail.max);
    let legend_h = legend_height(app, avail.width() - SIDE_W - 16.0);
    let stage = Rect::from_min_max(avail.min, pos2(side.left() - 16.0, avail.bottom() - legend_h - 10.0));
    let legend = Rect::from_min_max(pos2(avail.left(), stage.bottom() + 10.0), pos2(stage.right(), avail.bottom()));

    // the photo (two panes when comparing)
    let peek = peek || app.organize.peek_held;
    let shown = if peek { ids.get(i + 1).copied().or(current) } else { current };
    if shown != app.organize.view_of {
        app.organize.view_of = shown;
        app.organize.view = View::default();
        if app.organize.linked {
            app.organize.other_view = View::default();
        }
    }
    let compare = app.organize.compare.filter(|c| Some(*c) != current && app.lib.by_id(*c).is_some());
    app.organize.compare = compare;
    let (main_rect, other_rect) = match compare {
        Some(_) => {
            let half = (stage.width() - 8.0) / 2.0;
            (Rect::from_min_size(stage.min, vec2(half, stage.height())), Some(Rect::from_min_max(pos2(stage.right() - half, stage.top()), stage.max)))
        }
        None => (stage, None),
    };
    if let Some(id) = shown {
        app.lib.request_full(id, FULL_EDGE, true);
        let mut pin = vec![id];
        pin.extend(compare);
        app.lib.pin_full(&pin);
        app.lib.preload_around(&ids, i, 3, 1, FULL_EDGE);
    }
    let main_resp = pane(app, ui, main_rect, shown, peek.then_some("下一張"), Some((i + 1, ids.len())), false);
    let mut close_other = false;
    if let (Some(rect), Some(other)) = (other_rect, compare) {
        app.lib.request_full(other, FULL_EDGE, false);
        pane(app, ui, rect, Some(other), None, None, true);
        let close = Rect::from_min_size(pos2(rect.right() - 40.0, rect.bottom() - 40.0), Vec2::splat(28.0));
        let mut bar = ui.new_child(egui::UiBuilder::new().max_rect(close));
        bar.painter().rect_filled(close, 0, Color32::from_rgba_premultiplied(20, 20, 20, 225));
        close_other = viewer::hud_icon(&mut bar, "close", "結束並排比較", true);
    }
    if close_other {
        app.organize.compare = None;
    }
    // a thumbnail dropped on the photo: compare with it
    if let Some(dropped) = main_resp.as_ref().and_then(|r| r.dnd_release_payload::<u64>()) {
        if Some(*dropped) != current {
            app.organize.compare = Some(*dropped);
            app.organize.other_view = app.organize.view;
        }
    }
    if main_resp.as_ref().is_some_and(|r| r.dnd_hover_payload::<u64>().is_some()) {
        let t = theme::t(ui);
        ui.painter().rect_filled(main_rect, 0, t.accent.gamma_multiply(0.12));
        viewer::outline(ui, main_rect, t.accent);
        ui.painter().text(main_rect.center(), egui::Align2::CENTER_CENTER, "放開以並排比較", egui::FontId::new(16.0, theme::bold_family()), Color32::WHITE);
    }
    // info (with histogram) bottom-left, zoom bar bottom-right
    if let Some(id) = shown {
        if app.organize.hist.as_ref().is_none_or(|(h, _)| *h != id) {
            if let Some((img, _)) = app.lib.full(id, FULL_EDGE) {
                app.organize.hist = Some((id, Hist::of(&img)));
            }
        }
        let hist = app.organize.hist.as_ref().filter(|(h, _)| *h == id).map(|(_, h)| h.clone());
        if let Some(p) = app.lib.by_id(id) {
            let extra = [("檔案".to_string(), p.name.clone()), ("大小".to_string(), crate::store::fmt_bytes(p.size))];
            let lines = viewer::lines(|k| p.field(k), &extra);
            viewer::info(ui, main_rect, &lines, hist.as_ref());
        }
        let size = app.lib.full_any(id).map(|(_, t)| t.resolution_vec2()).or_else(|| app.lib.thumb(id).map(|t| t.resolution_vec2())).unwrap_or(vec2(3.0, 2.0));
        let comparing = compare.is_some();
        let (mut view, mut linked, mut held) = (app.organize.view, app.organize.linked, false);
        viewer::zoom_bar(ui, main_rect, &mut view, size, |bar| {
            if comparing && viewer::hud_toggle(bar, "layers", if linked { "兩張一起縮放平移：開" } else { "兩張一起縮放平移：關" }, true, linked) {
                linked = !linked;
            }
            let (r, resp) = bar.allocate_exact_size(Vec2::splat(28.0), Sense::click_and_drag());
            held = resp.is_pointer_button_down_on();
            if held || resp.hovered() {
                bar.painter().rect_filled(r, 0, Color32::from_white_alpha(30));
            }
            super::icons::paint(bar.painter(), r.shrink(7.0), "play", Color32::WHITE);
            resp.on_hover_text("按住看下一張（空白鍵）");
        });
        if view != app.organize.view && linked {
            app.organize.other_view = view;
        }
        app.organize.view = view;
        app.organize.linked = linked;
        app.organize.peek_held = held;
    }

    // legend: one block per category; click marks
    // Align::Center: a ROW-tall button centres its text; Align::Min would hug the top
    let mut legend_ui = ui.new_child(egui::UiBuilder::new().max_rect(legend).layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true)));
    let counts = cached(app).1;
    let current_cat = current.and_then(|id| app.lib.by_id(id)).and_then(|p| p.cat_id.clone());
    let mut picked = None;
    let mut cleared = false;
    let t = theme::t(&legend_ui);
    for (c, n) in app.cats.items.clone().iter().zip(counts) {
        let text = format!("       {}  {n}", c.name);
        let lit = current_cat.as_deref() == Some(c.id.as_str());
        let button = theme::tinted(t.content, egui::Button::new(text).min_size(vec2(0.0, theme::ROW)), c.color32(), lit, false);
        let r = legend_ui.add(button);
        let key = Rect::from_min_size(pos2(r.rect.left() + 7.0, r.rect.center().y - 9.0), vec2(18.0, 18.0));
        legend_ui.painter().rect_filled(key, 0, c.color32());
        legend_ui.painter().text(key.center(), egui::Align2::CENTER_CENTER, c.key.to_uppercase(), egui::FontId::new(12.0, theme::bold_family()), Color32::BLACK);
        if r.on_hover_text(format!("{}（{}）", crate::categories::action_label(&c.action), c.folder)).clicked() {
            picked = Some(c.id.clone());
        }
    }
    if theme::icon_button(&mut legend_ui, true, egui::Button::new(theme::with_icon_room("清除")).min_size(vec2(0.0, theme::ROW)), "close", false).on_hover_text("清除標記（⌫）").clicked() {
        cleared = true;
    }
    if let Some(c) = picked {
        mark(app, &ids, Some(c));
    }
    if cleared {
        if let Some(id) = current {
            app.mark(id, None);
        }
    }

    side_panel(app, ui, side, &ids);
}

/// One photo pane: picture placed by its view, name tag top-left, category top-right.
/// Returns the pane's response (for drops) — None when there is no photo.
fn pane(app: &mut App, ui: &mut Ui, rect: Rect, id: Option<u64>, note: Option<&str>, pos: Option<(usize, usize)>, other: bool) -> Option<egui::Response> {
    ui.painter().rect_filled(rect, 0, CANVAS);
    let id = id?;
    let resp = ui.interact(rect, ui.scope_id().with(("organize-pane", other)), Sense::click_and_drag());
    let tex = app.lib.full(id, FULL_EDGE).or_else(|| app.lib.full_any(id)).map(|(_, t)| t).or_else(|| app.lib.thumb(id));
    let Some(tex) = tex else {
        app.lib.request_thumb(id);
        return Some(resp);
    };
    let area = rect.shrink(12.0);
    let size = tex.resolution_vec2();
    let st = &mut app.organize;
    let (view, twin) = if other { (&mut st.other_view, &mut st.view) } else { (&mut st.view, &mut st.other_view) };
    if view.handle(ui, &resp, area, size) && st.linked && st.compare.is_some() {
        *twin = *view;
    }
    let view = if other { st.other_view } else { st.view };
    viewer::show(ui, area, &tex, &view);
    if view.zoom > 1.0 {
        ui.ctx().set_cursor_icon(if resp.dragged() { egui::CursorIcon::Grabbing } else { egui::CursorIcon::Grab });
    }
    let Some(p) = app.lib.by_id(id) else { return Some(resp) };
    let tag = match (note, pos) {
        (Some(n), _) => format!("{n} · {}", p.name),
        (None, Some((k, n))) => format!("{k} / {n} · {}", p.name),
        _ => p.name.clone(),
    };
    let galley = ui.painter().layout_no_wrap(tag, egui::FontId::proportional(12.0), Color32::WHITE);
    let r = Rect::from_min_size(rect.min + vec2(12.0, 12.0), galley.size() + vec2(16.0, 10.0));
    ui.painter().rect_filled(r, 0, Color32::from_rgba_unmultiplied(22, 22, 22, 214));
    ui.painter().galley(r.min + vec2(8.0, 5.0), galley, Color32::WHITE);
    if let Some(c) = p.cat_id.as_deref().and_then(|c| app.cats.by_id(c)) {
        let text = match &p.organized {
            Some(o) => format!("已整理 · {}", o.folder),
            None => c.name.clone(),
        };
        let g = ui.painter().layout_no_wrap(text, egui::FontId::new(13.0, theme::bold_family()), Color32::BLACK);
        let r = Rect::from_min_size(pos2(rect.right() - 12.0 - g.size().x - 20.0, rect.top() + 12.0), g.size() + vec2(20.0, 10.0));
        ui.painter().rect_filled(r, 0, c.color32());
        ui.painter().galley(r.min + vec2(10.0, 5.0), g, Color32::BLACK);
    }
    Some(resp)
}

fn legend_height(app: &App, width: f32) -> f32 {
    // rough: blocks ~ name width; enough rows for them all
    let total: f32 = app.cats.items.iter().map(|c| c.name.chars().count() as f32 * 14.0 + 80.0).sum::<f32>() + 80.0;
    let rows = (total / width.max(200.0)).ceil().max(1.0);
    rows * (theme::ROW + 10.0)
}

fn side_panel(app: &mut App, ui: &mut Ui, side: Rect, ids: &[u64]) {
    let mut col = ui.new_child(egui::UiBuilder::new().max_rect(side).layout(egui::Layout::top_down(egui::Align::Min)));
    let t = theme::t(&col);
    col.horizontal(|ui| {
        let mut cols = app.organize.columns as u32;
        if ui.add(egui::DragValue::new(&mut cols).range(2..=6).prefix("每排 ")).changed() {
            app.organize.columns = cols as usize;
            app.settings.set("manageColumns", json!(cols));
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let mut on = app.organize.hide_done;
            if theme::switch(ui, &mut on).changed() {
                app.organize.hide_done = on;
            }
            ui.label("只看未標記");
        });
    });
    col.add_space(6.0);
    // info about the current photo
    // the plan below the grid always gets room for its longest form (1 + 5 lines), so marking
    // photos never shrinks the grid
    let plan = cached(app).0;
    let info_h = 14.0 + 6.0 * PLAN_LINE;
    let grid_h = (side.height() - info_h - 44.0).max(120.0);
    let cols = app.organize.columns;
    let cell = ((SIDE_W - 14.0 - (cols as f32 - 1.0) * 4.0) / cols as f32).floor();
    let rows = ids.len().div_ceil(cols);
    let sel_row = index_of(ids, app.selected) / cols;
    let mut clicked = None;
    let mut compare_with = None;
    let mut area = egui::ScrollArea::vertical().id_salt("organize-thumbs").max_height(grid_h).auto_shrink([false, false]);
    if app.organize.scroll_to {
        app.organize.scroll_to = false;
        // keep the current one in view: centre its row
        area = area.vertical_scroll_offset(((sel_row as f32 + 0.5) * (cell + 4.0) - grid_h / 2.0).max(0.0));
    }
    area.show_rows(&mut col, cell, rows, |ui, range| {
        ui.spacing_mut().item_spacing = vec2(4.0, 4.0);
        for row in range {
            ui.horizontal(|ui| {
                for &id in ids.iter().skip(row * cols).take(cols) {
                    let (rect, r) = ui.allocate_exact_size(vec2(cell, cell), Sense::click_and_drag());
                    // drag onto the photo to compare side by side
                    r.dnd_set_drag_payload(id);
                    ui.painter().rect_filled(rect, 0, CANVAS);
                    app.lib.request_thumb(id);
                    if let Some(tex) = app.lib.thumb(id) {
                        edit::show_fitted(ui, rect, &tex);
                    }
                    if let Some(p) = app.lib.by_id(id) {
                        if let Some(c) = p.cat_id.as_deref().and_then(|c| app.cats.by_id(c)) {
                            if p.organized.is_some() {
                                ui.painter().rect_filled(rect, 0, Color32::from_black_alpha(120));
                            }
                            theme::tag(ui.painter(), rect.min + vec2(3.0, 3.0), cell - 6.0, &c.name, c.color32());
                        }
                    }
                    if app.selected == Some(id) {
                        ui.painter().rect_stroke(rect, 0, theme::selection_stroke(ui), egui::StrokeKind::Inside);
                    } else if r.hovered() {
                        ui.painter().rect_stroke(rect, 0, egui::Stroke::new(1.0, theme::mix(t.content, t.label, 0.3)), egui::StrokeKind::Inside);
                    }
                    let in_pair = app.organize.compare == Some(id);
                    if in_pair {
                        ui.painter().rect_stroke(rect, 0, egui::Stroke::new(2.0, t.label), egui::StrokeKind::Inside);
                    }
                    if r.clicked() {
                        clicked = Some(id);
                    }
                    r.context_menu(|ui| {
                        if ui.add_enabled(app.selected != Some(id), egui::Button::new("並排比較")).clicked() {
                            compare_with = Some(id);
                            ui.close();
                        }
                    });
                }
            });
        }
    });
    if let Some(id) = clicked {
        // in a compare, clicking either of the two keeps that one alone
        if app.organize.compare.is_some() && (app.selected == Some(id) || app.organize.compare == Some(id)) {
            app.organize.compare = None;
        }
        app.selected = Some(id);
    }
    if let Some(id) = compare_with {
        app.organize.compare = Some(id);
        app.organize.other_view = app.organize.view;
    }
    col.add_space(14.0);
    col.spacing_mut().item_spacing.y = PLAN_LINE - 16.0;
    let where_ = if app.lib.mode == Mode::Folder { app.lib.root_name.clone() } else { "各照片所在的資料夾".into() };
    let hint = if plan.items.is_empty() { "沒有待整理的照片".to_string() } else { format!("{} 張 → {where_}", plan.items.len()) };
    col.label(RichText::new(hint).color(t.secondary).size(12.0));
    let more = plan.by_folder.len().saturating_sub(5);
    for (i, (folder, action, n)) in plan.by_folder.iter().take(5).enumerate() {
        if i == 4 && more > 0 {
            col.label(RichText::new(format!("  …還有 {} 個資料夾", more + 1)).size(12.0).color(t.tertiary));
            break;
        }
        col.label(RichText::new(format!("  {n} 張 → {folder}/  {}", crate::categories::action_label(action))).size(12.0).color(t.tertiary));
    }
}
