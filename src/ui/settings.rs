//! 設定: categories (profiles, list), the session history, appearance and cache.

use super::{App, Confirmed, Dialog, Tone, theme};
use crate::categories::{self, ACTIONS, DEFAULT_PROFILE, TEMPLATES};
use eframe::egui::{self, Color32, RichText, Ui, vec2};
use serde_json::json;

#[derive(Default)]
pub struct State {
    tab: usize,
    new_profile: String,
    template: usize,
    /// the rename dialog: (old name, new name)
    rename: Option<(String, String)>,
}

/// Label column of every form on this page, so all controls start on one line.
const LABEL_W: f32 = 96.0;
const FIELD_W: f32 = 240.0;
/// The columns after the field: as wide as three square icon buttons, so the
/// ↑ ↓ 🗑 group of a category row ends exactly where these buttons end.
fn cell(ui: &Ui) -> f32 {
    3.0 * theme::ROW + 2.0 * ui.spacing().item_spacing.x
}

fn hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

pub fn page(app: &mut App, ui: &mut Ui) {
    theme::page_header(ui, "SETTINGS", "設定", "分類、操作紀錄、外觀與快取", |_| {});
    let tabs = ["分類設定", "操作紀錄", "外觀與快取"].map(String::from);
    theme::segmented(ui, &mut app.settings_page.tab, &tabs, false);
    ui.add_space(4.0);
    egui::ScrollArea::vertical().id_salt("settings").auto_shrink([false, false]).show(ui, |ui| {
        ui.set_max_width(760.0);
        match app.settings_page.tab {
            0 => categories_tab(app, ui),
            1 => history_tab(app, ui),
            _ => general_tab(app, ui),
        }
    });
    rename_dialog(app, ui.ctx());
}

fn categories_tab(app: &mut App, ui: &mut Ui) {
    let t = theme::t(ui);
    theme::section(ui, "設定檔");
    let names: Vec<String> = app.cats.profiles.iter().map(|(n, _)| n.clone()).collect();
    let active = app.cats.active.clone();
    theme::form_row(ui, LABEL_W, "目前設定檔", "每個設定檔是一組分類；換場合（旅遊、活動…）時切換", |ui| {
        let mut pick = None;
        egui::ComboBox::from_id_salt("profile").selected_text(&active).width(FIELD_W).show_ui(ui, |ui| {
            for name in &names {
                if ui.selectable_label(*name == active, name).clicked() {
                    pick = Some(name.clone());
                }
            }
        });
        if let Some(name) = pick.filter(|n| *n != active) {
            app.cats.switch(&name);
        }
        let cell = cell(ui);
        if ui.add(egui::Button::new("重新命名…").min_size(vec2(cell, theme::ROW))).clicked() {
            app.settings_page.rename = Some((active.clone(), active.clone()));
        }
        let only = names.len() <= 1;
        let del = ui.add_enabled(!only, theme::danger("刪除").min_size(vec2(cell, theme::ROW)));
        let del = if only { del.on_disabled_hover_text("至少要留一個設定檔") } else { del };
        if del.clicked() {
            app.dialog = Some(Dialog::Confirm { title: format!("刪除設定檔「{active}」？"), body: "這組分類會刪除；照片上的標記若用到它的分類會一併清除。".into(), button: "刪除".into(), action: Confirmed::DeleteProfile(active.clone()) });
        }
    });
    let mut sources = vec!["空白".to_string(), "複製目前".to_string(), DEFAULT_PROFILE.to_string()];
    sources.extend(TEMPLATES.iter().map(|(n, _)| n.to_string()));
    theme::form_row(ui, LABEL_W, "新增設定檔", "名稱與起始分類", |ui| {
        let st = &mut app.settings_page;
        ui.add_sized(vec2(FIELD_W, theme::ROW), egui::TextEdit::singleline(&mut st.new_profile).hint_text("名稱"));
        egui::ComboBox::from_id_salt("profile-template").selected_text(&sources[st.template]).width(cell(ui)).show_index(ui, &mut st.template, sources.len(), |i| sources[i].clone()).on_hover_text("起始分類");
        if ui.add_enabled(!st.new_profile.trim().is_empty(), theme::primary("新增").min_size(vec2(cell(ui), theme::ROW))).clicked() {
            let (copy, tpl) = match st.template {
                0 => (false, None),
                1 => (true, None),
                i => (false, Some(sources[i].as_str())),
            };
            let name = app.cats.create_profile(st.new_profile.trim(), tpl, copy);
            st.new_profile.clear();
            app.history.add("settings", format!("新增分類設定檔「{name}」"), vec![], vec![]);
        }
    });

    theme::section(ui, "分類");
    ui.label(RichText::new("按鍵是整理時的快速鍵；動作決定套用整理時檔案要移動、複製或只標記。").color(t.secondary));
    ui.add_space(6.0);
    let actions: Vec<String> = ACTIONS.iter().map(|a| categories::action_label(a).to_string()).collect();
    let items = app.cats.items.clone();
    let n = items.len();
    // one grid: key | colour | name | action | up | down | delete — every row has every cell
    for (i, c) in items.iter().enumerate() {
        ui.horizontal(|ui| {
            // key and colour share the label column, so the name lines up with the fields above
            let start = ui.cursor().left();
            let (key, _) = ui.allocate_exact_size(vec2(28.0, theme::ROW), egui::Sense::hover());
            ui.painter().text(key.left_center(), egui::Align2::LEFT_CENTER, c.key.to_uppercase(), egui::FontId::new(13.0, theme::bold_family()), t.secondary);
            let mut color = c.color32();
            if theme::color_button(ui, &mut color, egui::color_picker::Alpha::Opaque, LABEL_W - 28.0 - ui.spacing().item_spacing.x).changed() {
                app.cats.update(&c.id, None, Some(&hex(color)), None);
            }
            let used = ui.cursor().left() - start;
            ui.add_space((LABEL_W + ui.spacing().item_spacing.x - used).max(0.0));
            let mut name = c.name.clone();
            if ui.add_sized(vec2(FIELD_W, theme::ROW), egui::TextEdit::singleline(&mut name)).changed() && !name.trim().is_empty() {
                app.cats.update(&c.id, Some(&name), None, None);
            }
            let editable = !c.is_trash;
            let mut a = ACTIONS.iter().position(|x| *x == c.action).unwrap_or(0);
            let shown = if c.is_trash { "移到垃圾桶".to_string() } else { actions[a].clone() };
            ui.add_enabled_ui(editable, |ui| {
                let combo = egui::ComboBox::from_id_salt(("cat-action", &c.id)).width(cell(ui));
                if !editable {
                    combo.selected_text(shown).show_ui(ui, |_| {});
                } else if combo.show_index(ui, &mut a, actions.len(), |k| actions[k].clone()).changed() {
                    app.cats.update(&c.id, None, None, Some(ACTIONS[a]));
                }
            });
            if theme::icon(ui, "up", "上移", editable && i > 0).clicked() {
                app.cats.move_by(&c.id, -1);
            }
            if theme::icon(ui, "down", "下移", editable && i + 1 < n && !items[i + 1].is_trash).clicked() {
                app.cats.move_by(&c.id, 1);
            }
            if theme::icon(ui, "delete", if editable { "刪除分類" } else { "垃圾桶分類固定保留" }, editable).clicked() {
                app.cats.remove(&c.id);
                app.lib.drop_missing_categories(&app.cats);
            }
        });
    }
    ui.add_space(12.0);
    // on the same columns as the rows above: reset under the key column, add under the names
    ui.horizontal(|ui| {
        let cell = cell(ui);
        if ui.add(theme::danger("重設預設").min_size(vec2(LABEL_W, theme::ROW))).on_hover_text("目前設定檔的分類換回內建的預設分類").clicked() {
            app.dialog = Some(Dialog::Confirm { title: "把分類重設為預設值？".into(), body: "目前設定檔的分類會換回內建的預設分類。".into(), button: "重設".into(), action: Confirmed::ResetCategories });
        }
        if theme::icon_button(ui, true, egui::Button::new(theme::with_icon_room("新增分類")).min_size(vec2(FIELD_W, theme::ROW)), "plus", false).clicked() {
            app.cats.add();
        }
        if ui.add(egui::Button::new("匯入 JSON…").min_size(vec2(cell, theme::ROW))).clicked() {
            app.pick(|| rfd::FileDialog::new().add_filter("JSON", &["json"]).pick_file().map(super::Picked::ImportCats));
        }
        if ui.add(egui::Button::new("匯出 JSON…").min_size(vec2(cell, theme::ROW))).clicked() {
            app.pick(|| rfd::FileDialog::new().add_filter("JSON", &["json"]).set_file_name("categories.json").save_file().map(super::Picked::ExportCats));
        }
    });
}

fn rename_dialog(app: &mut App, ctx: &egui::Context) {
    let Some((old, mut new)) = app.settings_page.rename.take() else { return };
    let (mut keep, mut ok) = (true, false);
    let m = egui::Modal::new(egui::Id::NULL.with("rename-profile")).show(ctx, |ui| {
        ui.set_width(360.0);
        ui.label(RichText::new("重新命名設定檔").size(18.0).family(theme::bold_family()));
        ui.add_space(10.0);
        let r = ui.add_sized(vec2(ui.available_width(), theme::ROW), egui::TextEdit::singleline(&mut new));
        r.request_focus();
        ok = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        ui.add_space(14.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ok |= ui.add_enabled(!new.trim().is_empty(), theme::primary("確定")).clicked();
            keep &= !ui.button("取消").clicked();
        });
    });
    if m.should_close() {
        keep = false;
    }
    if ok && !new.trim().is_empty() {
        app.cats.rename_profile(&old, &new);
    } else if keep {
        app.settings_page.rename = Some((old, new));
    }
}

fn history_tab(app: &mut App, ui: &mut Ui) {
    let t = theme::t(ui);
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("本次開啟以來 {} 筆紀錄", app.history.entries.len())).color(t.secondary));
        if ui.add_enabled(!app.history.entries.is_empty(), egui::Button::new("複製全部")).clicked() {
            ui.ctx().copy_text(app.history.as_text());
            app.toast("已複製操作紀錄", Tone::Success);
        }
    });
    if app.history.entries.is_empty() {
        theme::empty_state(ui, "list", "還沒有紀錄", "標記、整理、改名與存檔都會記在這裡。");
        return;
    }
    for (i, e) in app.history.entries.iter().enumerate().rev() {
        let head = format!("{}  ·  {}  ·  {}", crate::history::clock(e.at), e.label(), e.title);
        let detail = !e.items.is_empty() || !e.failed.is_empty();
        if !detail {
            ui.label(head);
            continue;
        }
        egui::CollapsingHeader::new(head).id_salt(("history", i)).show(ui, |ui| {
            for (a, b) in e.items.iter().take(500) {
                ui.label(RichText::new(format!("{a}  →  {b}")).monospace().size(12.0));
            }
            for (a, why) in &e.failed {
                ui.label(RichText::new(format!("失敗  {a}：{why}")).color(t.red).size(12.0));
            }
        });
    }
}

fn general_tab(app: &mut App, ui: &mut Ui) {
    let t = theme::t(ui);
    theme::section(ui, "外觀");
    let themes = ["system", "light", "dark"];
    let labels = ["跟隨系統", "淺色", "深色"].map(String::from);
    theme::form_row(ui, LABEL_W, "主題", "", |ui| {
        let mut i = themes.iter().position(|x| *x == app.settings.text("theme")).unwrap_or(0);
        let changed = ui.allocate_ui(vec2(FIELD_W, theme::ROW), |ui| theme::segmented(ui, &mut i, &labels, true).changed()).inner;
        if changed {
            app.settings.set("theme", json!(themes[i]));
            app.apply_theme(ui.ctx());
        }
    });
    theme::form_row(ui, LABEL_W, "強調色", "目前所在的頁與主要按鈕的顏色", |ui| {
        let mut c = categories::parse_hex(&app.settings.text("accent")).unwrap_or(Color32::from_rgb(0xff, 0xfa, 0x00));
        // the swatch is as wide as the fields, so 預設 sits in the next column
        let changed = theme::color_button(ui, &mut c, egui::color_picker::Alpha::Opaque, FIELD_W).changed();
        if changed {
            app.settings.set("accent", json!(hex(c)));
            app.apply_theme(ui.ctx());
        }
        if ui.add(egui::Button::new("預設").min_size(vec2(cell(ui), theme::ROW))).clicked() {
            app.settings.set("accent", json!("#fffa00"));
            app.apply_theme(ui.ctx());
        }
    });

    theme::section(ui, "資料");
    theme::form_row(ui, LABEL_W, "設定與標記", "", |ui| {
        ui.label(RichText::new(crate::paths::config().display().to_string()).color(t.secondary));
    });
    theme::form_row(ui, LABEL_W, "快取", "縮圖與 EXIF", |ui| {
        ui.label(RichText::new(crate::paths::cache().display().to_string()).color(t.secondary));
    });
    theme::form_row(ui, LABEL_W, "", "", |ui| {
        let cell = cell(ui);
        if ui.add(egui::Button::new("開啟資料夾").min_size(vec2(FIELD_W, theme::ROW))).clicked() {
            let _ = std::process::Command::new("explorer").arg(crate::paths::config()).spawn();
        }
        if ui.add(theme::danger("清除快取").min_size(vec2(cell, theme::ROW))).on_hover_text("刪除縮圖與 EXIF 快取；下次開啟會重新產生").clicked() {
            app.dialog = Some(Dialog::Confirm { title: "清除快取？".into(), body: "縮圖與 EXIF 快取會刪除，照片與標記不受影響。".into(), button: "清除".into(), action: Confirmed::ClearCache });
        }
        let marked = app.lib.photos.iter().filter(|p| p.cat_id.is_some()).count();
        if ui.add_enabled(marked > 0, theme::danger("清除標記").min_size(vec2(cell, theme::ROW))).on_hover_text(format!("清除目前資料夾 {marked} 張照片的分類標記")).clicked() {
            app.dialog = Some(Dialog::Confirm { title: "清除標記？".into(), body: format!("目前資料夾 {marked} 張照片的分類標記會清除。"), button: "清除".into(), action: Confirmed::ClearMarks });
        }
    });

    theme::section(ui, "AI 模型");
    // optional: each model downloads into the cache with the ONNX Runtime it needs; tools fall back
    // to their quick estimate without it. The status cell is FIELD_W in every state.
    for m in crate::models::ALL {
        theme::form_row(ui, LABEL_W, m.name, m.purpose, |ui| {
            let d = crate::models::download_state(m);
            let size = crate::models::size_on_disk(m);
            if d.busy {
                theme::progress(ui, FIELD_W, Some(d.frac), "下載中");
            } else {
                let text = match (&d.error, size) {
                    (Some(e), 0) => format!("下載失敗：{e}"),
                    (_, 0) => format!("未下載 · {:.0} MB", crate::models::download_mb(m).ceil()),
                    _ => format!("已下載 · {}", crate::store::fmt_bytes(size)),
                };
                ui.add_sized(vec2(FIELD_W, theme::ROW), egui::Label::new(RichText::new(&text).color(t.secondary)).truncate().halign(egui::Align::Min)).on_hover_text(format!("{text}\n來源：{}", m.source));
            }
            let cell = cell(ui);
            if ui.add_enabled(size == 0 && !d.busy, egui::Button::new("下載").min_size(vec2(cell, theme::ROW))).on_hover_text(format!("從 {} 下載", crate::models::sources(m))).clicked() {
                crate::models::start_download(m, ui.ctx());
            }
            if ui.add_enabled(size > 0 && !d.busy, theme::danger("刪除").min_size(vec2(cell, theme::ROW))).clicked() {
                let body = format!("{} 會從快取刪除，之後要用可再下載。", m.name);
                app.dialog = Some(Dialog::Confirm { title: "刪除模型？".into(), body, button: "刪除".into(), action: Confirmed::DeleteModel(m) });
            }
        });
    }
    theme::form_row(ui, LABEL_W, "ONNX Runtime", "執行 AI 模型的程式庫，跟第一個模型一起下載", |ui| {
        let text = if crate::models::runtime_installed() { "已下載" } else { "未下載（下載任一模型時一起下載）" };
        ui.label(RichText::new(text).color(t.secondary));
    });
    theme::form_row(ui, LABEL_W, "位置", "", |ui| {
        ui.label(RichText::new(crate::models::dir().display().to_string()).color(t.secondary));
    });

    theme::section(ui, "關於");
    theme::form_row(ui, LABEL_W, "版本", "", |ui| {
        ui.label(format!("PhotoManager {}（Rust 版）", env!("CARGO_PKG_VERSION")));
    });
    theme::form_row(ui, LABEL_W, "網頁版", "", |ui| {
        ui.hyperlink_to("wayne-1211.github.io/photoManager", "https://wayne-1211.github.io/photoManager/");
    });
}
