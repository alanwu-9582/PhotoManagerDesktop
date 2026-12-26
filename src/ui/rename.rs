//! 批次改名: a pattern with tokens, and below it every "old → new" live.
//! Renaming cannot be undone, so every new name is visible first and clashes
//! are flagged; the list is virtual, thousands of rows need no paging.

use super::{App, Dialog, theme};
use crate::ops::{self, BUILTIN_PRESETS, RenameOptions, TOKENS};
use crate::store::Settings;
use eframe::egui::{self, RichText, Ui, vec2};
use serde_json::{Value, json};

pub struct State {
    opts: RenameOptions,
    marked_only: bool,
    presets: Vec<(String, RenameOptions)>,
    preset_name: String,
    rows: Vec<ops::Row>,
    built: Option<(u64, String, bool)>,
    regex_bad: bool,
}

fn default_opts(pattern: &str) -> RenameOptions {
    RenameOptions { pattern: pattern.into(), start: 1, pad: 3, case: "lower".into(), find: String::new(), replace: String::new() }
}

fn load_presets(s: &Settings) -> Vec<(String, RenameOptions)> {
    if let Some(list) = s.get("renamePresets").as_array().filter(|l| !l.is_empty()) {
        let out: Vec<(String, RenameOptions)> = list
            .iter()
            .filter_map(|v| {
                let name = v.get("name")?.as_str()?.to_string();
                let str_of = |k: &str, d: &str| v.get(k).and_then(Value::as_str).unwrap_or(d).to_string();
                Some((
                    name,
                    RenameOptions {
                        pattern: str_of("pattern", ""),
                        start: v.get("start").and_then(Value::as_u64).unwrap_or(1) as u32,
                        pad: v.get("pad").and_then(Value::as_u64).unwrap_or(3).clamp(1, 8) as usize,
                        case: str_of("case", "lower"),
                        find: str_of("find", ""),
                        replace: str_of("replace", ""),
                    },
                ))
            })
            .collect();
        if !out.is_empty() {
            return out;
        }
    }
    BUILTIN_PRESETS.iter().map(|(n, p)| (n.to_string(), default_opts(p))).collect()
}

impl State {
    pub fn new(s: &Settings) -> State {
        State { opts: default_opts("{date}_{camera}_{index}"), marked_only: false, presets: load_presets(s), preset_name: String::new(), rows: vec![], built: None, regex_bad: false }
    }
}

fn save_presets(app: &mut App) {
    let list: Vec<Value> = app
        .rename
        .presets
        .iter()
        .map(|(n, o)| json!({"name": n, "pattern": o.pattern, "start": o.start, "pad": o.pad, "case": o.case, "find": o.find, "replace": o.replace}))
        .collect();
    app.settings.set("renamePresets", Value::Array(list));
}

fn rebuild(app: &mut App) {
    let o = &app.rename.opts;
    let key = (app.lib.version, format!("{}|{}|{}|{}|{}|{}", o.pattern, o.start, o.pad, o.case, o.find, o.replace), app.rename.marked_only);
    if app.rename.built.as_ref() == Some(&key) {
        return;
    }
    app.rename.built = Some(key);
    let regex = ops::parse_regex(&o.find);
    app.rename.regex_bad = regex.is_err();
    let regex = regex.ok().flatten();
    let photos: Vec<&crate::library::Photo> = app.lib.photos.iter().filter(|p| !app.rename.marked_only || p.cat_id.is_some()).collect();
    app.rename.rows = ops::build_plan(&photos, o, regex.as_ref(), &app.lib.root_name);
}

pub fn page(app: &mut App, ui: &mut Ui) {
    // tokens like {camera} need EXIF
    if app.lib.photos.iter().any(|p| p.info_state == crate::library::Load::Idle) {
        app.lib.scan_all_info();
    }
    rebuild(app);
    let changed = app.rename.rows.iter().filter(|r| r.changed).count();
    let dups = app.rename.rows.iter().filter(|r| r.duplicate).count();
    let mut go = false;
    theme::page_header(ui, "RENAME", "批次改名", "", |ui| {
        if ui.add_enabled(changed > 0 && !app.busy() && !app.lib.scanning(), theme::primary(format!("改名（{changed}）"))).clicked() {
            go = true;
        }
        let t = theme::t(ui);
        if dups > 0 {
            ui.label(RichText::new(format!("{dups} 個撞名，會自動加上編號")).color(t.orange));
        }
    });
    if go {
        let items: Vec<(u64, String, String)> = app
            .rename
            .rows
            .iter()
            .filter(|r| r.changed)
            .filter_map(|r| app.lib.by_id(r.id).map(|p| (r.id, p.path.clone(), r.new.clone())))
            .collect();
        app.dialog = Some(Dialog::Rename(items));
    }
    if app.lib.photos.is_empty() {
        theme::empty_state(ui, "rename", "尚未載入照片", "從上方「開啟資料夾」開始。");
        return;
    }

    let avail = ui.available_rect_before_wrap();
    let left_w = 380.0;
    let left = egui::Rect::from_min_size(avail.min, vec2(left_w, avail.height()));
    let right = egui::Rect::from_min_max(egui::pos2(left.right() + 20.0, avail.top()), avail.max);
    let mut l = ui.new_child(egui::UiBuilder::new().max_rect(left).layout(egui::Layout::top_down(egui::Align::Min)));
    egui::ScrollArea::vertical().id_salt("rename-form").auto_shrink([false, false]).show(&mut l, |ui| {
        ui.set_width(left_w - 14.0);
        form(app, ui);
    });

    let mut r = ui.new_child(egui::UiBuilder::new().max_rect(right).layout(egui::Layout::top_down(egui::Align::Min)));
    let t = theme::t(&r);
    let row_h = 26.0;
    let n = app.rename.rows.len();
    // starts like the form beside it: a section title on the same line
    theme::section(&mut r, "預覽");
    r.label(RichText::new(format!("{n} 張 · 會改 {changed} 張")).color(t.secondary));
    egui::ScrollArea::vertical().id_salt("rename-rows").auto_shrink([false, false]).show_rows(&mut r, row_h, n, |ui, range| {
        let w = ui.available_width();
        for i in range {
            let row = &app.rename.rows[i];
            let (rect, resp) = ui.allocate_exact_size(vec2(w, row_h), egui::Sense::hover());
            if i % 2 == 1 {
                ui.painter().rect_filled(rect, 0, t.fill);
            }
            let half = (w - 30.0) / 2.0;
            let font = egui::FontId::monospace(12.0);
            let old_color = if row.changed { t.secondary } else { t.tertiary };
            let new_color = if row.duplicate { t.orange } else if row.changed { t.label } else { t.tertiary };
            let p = ui.painter().with_clip_rect(rect);
            p.text(rect.left_center() + vec2(8.0, 0.0), egui::Align2::LEFT_CENTER, &row.old, font.clone(), old_color);
            p.text(rect.left_center() + vec2(half + 8.0, 0.0), egui::Align2::LEFT_CENTER, "→", font.clone(), t.tertiary);
            p.text(rect.left_center() + vec2(half + 30.0, 0.0), egui::Align2::LEFT_CENTER, &row.new, font, new_color);
            if row.duplicate {
                resp.on_hover_text("撞名：改名時會自動加上 _1、_2…");
            }
        }
    });
}

fn form(app: &mut App, ui: &mut Ui) {
    let t = theme::t(ui);
    theme::section(ui, "命名預設");
    let current = app.rename.presets.iter().position(|(_, o)| *o == app.rename.opts);
    let shown = current.map(|i| app.rename.presets[i].0.clone()).unwrap_or_else(|| "（自訂）".into());
    let mut pick = None;
    // two columns throughout: a field, and a button of CELL beside it
    let gap = ui.spacing().item_spacing.x;
    let cell = 104.0;
    let field_w = ui.available_width() - cell - gap;
    let mut delete = None;
    ui.horizontal(|ui| {
    egui::ComboBox::from_id_salt("presets").selected_text(shown).width(field_w).show_ui(ui, |ui| {
        for (i, (name, o)) in app.rename.presets.iter().enumerate() {
            if ui.selectable_label(current == Some(i), format!("{name}    {}", o.pattern)).clicked() {
                pick = Some(i);
            }
        }
    });
        let del = ui.add_enabled(current.is_some(), theme::danger("刪除").min_size(vec2(cell, theme::ROW)));
        if del.on_hover_text("刪除這個預設").clicked() {
            delete = current;
        }
    });
    if let Some(i) = pick {
        app.rename.opts = app.rename.presets[i].1.clone();
    }
    if let Some(i) = delete {
        app.rename.presets.remove(i);
        save_presets(app);
    }
    ui.horizontal(|ui| {
        ui.add_sized(vec2(field_w, theme::ROW), egui::TextEdit::singleline(&mut app.rename.preset_name).hint_text("預設名稱"));
        if ui.add_enabled(!app.rename.preset_name.trim().is_empty(), egui::Button::new("存成預設").min_size(vec2(cell, theme::ROW))).clicked() {
            let name = app.rename.preset_name.trim().to_string();
            let opts = app.rename.opts.clone();
            match app.rename.presets.iter_mut().find(|(n, _)| *n == name) {
                Some(p) => p.1 = opts,
                None => app.rename.presets.push((name, opts)),
            }
            app.rename.preset_name.clear();
            save_presets(app);
        }
    });

    theme::section(ui, "命名樣式");
    let o = &mut app.rename.opts;
    ui.add_sized(vec2(ui.available_width(), theme::ROW), egui::TextEdit::singleline(&mut o.pattern).font(egui::TextStyle::Monospace));
    let tokens = theme::grid(ui, TOKENS.len(), 3, 8.0, |i, _| (egui::Button::new(RichText::new(format!("{{{}}}", TOKENS[i].0)).monospace().size(12.0)), true));
    for (r, (key, hint)) in tokens.into_iter().zip(TOKENS) {
        if r.on_hover_text(hint).clicked() {
            o.pattern.push_str(&format!("{{{key}}}"));
        }
    }
    theme::section(ui, "流水號與副檔名");
    ui.horizontal(|ui| {
        // two equal halves: name, then the number filling the rest
        let half = (ui.available_width() - gap) / 2.0;
        let num_w = half - 48.0 - gap;
        theme::name_cell(ui, 48.0, "起始", egui::Sense::hover());
        ui.add_sized(vec2(num_w, theme::ROW), egui::DragValue::new(&mut o.start).range(0..=999_999));
        theme::name_cell(ui, 48.0, "位數", egui::Sense::hover());
        ui.add_sized(vec2(num_w, theme::ROW), egui::DragValue::new(&mut o.pad).range(1..=8));
    });
    let cases = ["keep", "lower", "upper"];
    let mut case = cases.iter().position(|c| *c == o.case).unwrap_or(1);
    if theme::segmented(ui, &mut case, &["原樣".to_string(), "小寫".to_string(), "大寫".to_string()], true).changed() {
        o.case = cases[case].into();
    }
    theme::section(ui, "尋找與取代（規則運算式）");
    ui.add_sized(vec2(ui.available_width(), theme::ROW), egui::TextEdit::singleline(&mut o.find).hint_text("/DSC_(\\d+)/i").font(egui::TextStyle::Monospace));
    if app.rename.regex_bad {
        ui.label(RichText::new("規則運算式寫錯了").color(t.red).size(12.0));
    }
    let o = &mut app.rename.opts;
    ui.add_sized(vec2(ui.available_width(), theme::ROW), egui::TextEdit::singleline(&mut o.replace).hint_text("取代成（$1 是第一組括號）").font(egui::TextStyle::Monospace));
    ui.add_space(8.0);
    theme::switch_row(ui, "只改已標記的照片", &mut app.rename.marked_only);
}
