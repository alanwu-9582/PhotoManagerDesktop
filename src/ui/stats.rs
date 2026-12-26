//! 統計數據: how this batch was shot. Chart type follows the data:
//!   columns   focal length, ISO — ordered values, the shape matters
//!   share     aperture, white balance, style, format — who has how much
//!   bars      camera, lens, shutter — long names read better sideways
//!   heatmaps  weekday × hour, focal × aperture; scatter shutter × ISO
//! All painted; hovering a mark shows its count.

use super::{App, theme};
use crate::exif::fmt_shutter;
use crate::filters::{exif_datetime, local_time};
use chrono::{Datelike, Timelike};
use eframe::egui::{self, Color32, Rect, RichText, Sense, Ui, pos2, vec2};

#[derive(Default)]
pub struct State {
    built: Option<u64>,
    data: Option<Data>,
}

enum Chart {
    Columns(Vec<(String, usize)>),
    Share(Vec<(String, usize)>),
    Bars(Vec<(String, usize)>),
    Heat { xs: Vec<String>, ys: Vec<String>, cells: Vec<Vec<usize>> },
    Scatter(Vec<(f64, f64, usize)>),
}

struct Card {
    title: &'static str,
    note: &'static str,
    chart: Option<Chart>,
}

struct Data {
    cards: Vec<Card>,
    wide: Card,
}

fn bucket(values: impl Iterator<Item = String>) -> Vec<(String, usize)> {
    let mut map: std::collections::HashMap<String, usize> = Default::default();
    for v in values {
        *map.entry(v).or_default() += 1;
    }
    let mut out: Vec<_> = map.into_iter().collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    out
}

fn some(v: Vec<(String, usize)>) -> Option<Vec<(String, usize)>> {
    (!v.is_empty()).then_some(v)
}

fn build(app: &App) -> Data {
    let infos: Vec<&crate::exif::Info> = app.lib.photos.iter().filter_map(|p| p.info.as_ref()).collect();
    let decade = |v: f64| (v / 10.0).floor() as i64 * 10;
    let mut focal = bucket(infos.iter().filter_map(|i| i.focal_length_raw).map(|v| format!("{}-{}", decade(v), decade(v) + 9)));
    focal.sort_by_key(|(k, _)| k.split('-').next().and_then(|s| s.parse::<i64>().ok()).unwrap_or(0));
    let mut iso = bucket(infos.iter().filter_map(|i| i.iso).map(|v| v.to_string()));
    iso.sort_by_key(|(k, _)| k.parse::<u64>().unwrap_or(0));
    let aperture = bucket(infos.iter().filter_map(|i| i.f_number.clone()));
    let shutter = bucket(infos.iter().filter_map(|i| i.exposure_time_raw).filter_map(fmt_shutter));
    let wb = bucket(infos.iter().filter_map(|i| i.white_balance_raw).map(|v| match v {
        0 => "自動".to_string(),
        1 => "手動".to_string(),
        v => format!("代碼 {v}"),
    }));
    let cams = bucket(infos.iter().filter_map(|i| i.model.clone()));
    let lenses = bucket(infos.iter().filter_map(|i| i.lens_model.clone()));
    let styles = bucket(infos.iter().filter_map(|i| i.creative_style.clone()));
    let formats = bucket(app.lib.photos.iter().map(|p| p.ext()).filter(|e| !e.is_empty()));

    // weekday × hour
    let mut week = vec![vec![0usize; 24]; 7];
    let mut n_week = 0;
    for p in &app.lib.photos {
        let dt = p.field("dateTimeOriginal").and_then(|r| exif_datetime(&r)).or_else(|| (p.mtime > 0.0).then(|| local_time(p.mtime).map(|t| t.naive_local())).flatten());
        if let Some(dt) = dt {
            week[dt.weekday().num_days_from_monday() as usize][dt.hour() as usize] += 1;
            n_week += 1;
        }
    }
    let heat_time = (n_week > 0).then(|| Chart::Heat {
        xs: (0..24).map(|h| h.to_string()).collect(),
        ys: ["週一", "週二", "週三", "週四", "週五", "週六", "週日"].iter().map(|s| s.to_string()).collect(),
        cells: week,
    });
    // focal × aperture
    let fa: Vec<(i64, String)> = infos.iter().filter_map(|i| Some((decade(i.focal_length_raw?), i.f_number.clone()?))).collect();
    let heat_fa = (!fa.is_empty()).then(|| {
        let mut xs: Vec<i64> = fa.iter().map(|(x, _)| *x).collect();
        xs.sort();
        xs.dedup();
        let mut ys: Vec<String> = fa.iter().map(|(_, a)| a.clone()).collect();
        ys.sort_by(|a, b| a[2..].parse::<f64>().unwrap_or(0.0).total_cmp(&b[2..].parse::<f64>().unwrap_or(0.0)));
        ys.dedup();
        let mut cells = vec![vec![0; xs.len()]; ys.len()];
        for (x, a) in &fa {
            let (xi, yi) = (xs.iter().position(|v| v == x).unwrap_or(0), ys.iter().position(|v| v == a).unwrap_or(0));
            cells[yi][xi] += 1;
        }
        Chart::Heat { xs: xs.iter().map(|x| x.to_string()).collect(), ys, cells }
    });
    // shutter × ISO
    let mut si: std::collections::HashMap<(u64, u32), usize> = Default::default();
    for i in &infos {
        if let (Some(s), Some(iso)) = (i.exposure_time_raw, i.iso) {
            *si.entry((s.to_bits(), iso)).or_default() += 1;
        }
    }
    let scatter = (!si.is_empty()).then(|| Chart::Scatter(si.into_iter().map(|((s, i), n)| (f64::from_bits(s), i as f64, n)).collect()));

    let card = |title, note, chart| Card { title, note, chart };
    Data {
        cards: vec![
            card("焦段", "mm", some(focal).map(Chart::Columns)),
            card("ISO", "", some(iso).map(Chart::Columns)),
            card("光圈", "", some(aperture).map(Chart::Share)),
            card("快門", "", some(shutter).map(Chart::Bars)),
            card("白平衡", "", some(wb).map(Chart::Share)),
            card("檔案格式", "", some(formats).map(Chart::Share)),
            card("相機", "", some(cams).map(Chart::Bars)),
            card("鏡頭", "", some(lenses).map(Chart::Bars)),
            card("創意風格", "Sony", some(styles).map(Chart::Share)),
            card("焦段 × 光圈", "mm × f 值", heat_fa),
            card("快門 × ISO", "圓越大 = 越多張", scatter),
        ],
        wide: card("拍攝時段", "星期 × 小時", heat_time),
    }
}

pub fn page(app: &mut App, ui: &mut Ui) {
    let (total, analysed, ..) = app.lib.stats();
    let mut scan = false;
    theme::page_header(ui, "STATISTICS", "統計數據", "", |ui| {
        if ui.add_enabled(total > 0 && analysed < total && !app.lib.scanning(), egui::Button::new("分析全部 EXIF")).clicked() {
            scan = true;
        }
        let t = theme::t(ui);
        ui.label(RichText::new(if total > 0 { format!("已分析 {analysed} / {total}") } else { "—".into() }).color(t.secondary));
    });
    if scan {
        app.lib.scan_all_info();
    }
    if total == 0 {
        theme::empty_state(ui, "chart", "尚未載入照片", "從上方「開啟資料夾」開始。");
        return;
    }
    if app.stats.built != Some(app.lib.version) {
        app.stats.built = Some(app.lib.version);
        app.stats.data = Some(build(app));
    }
    let Some(data) = &app.stats.data else { return };
    egui::ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
        let w = ui.available_width() - 12.0;
        let cols = if w < 760.0 { 1 } else if w < 1180.0 { 2 } else { 3 };
        let gap = 14.0;
        let cw = ((w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
        for row in data.cards.chunks(cols) {
            ui.horizontal_top(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (n, c) in row.iter().enumerate() {
                    // a short last row: its last card takes the rest of the width
                    let width = if n + 1 == row.len() { w - (cw + gap) * n as f32 } else { cw };
                    card(ui, c, width, 240.0);
                }
            });
            ui.add_space(gap);
        }
        card(ui, &data.wide, w, 260.0);
    });
}

fn palette(ui: &Ui) -> [Color32; 7] {
    let t = theme::t(ui);
    [t.blue, t.teal, t.green, t.orange, t.purple, t.gray, t.red]
}

fn card(ui: &mut Ui, c: &Card, w: f32, h: f32) {
    let t = theme::t(ui);
    let (rect, _) = ui.allocate_exact_size(vec2(w, h), Sense::hover());
    ui.painter().rect_stroke(rect, 0, egui::Stroke::new(1.0, t.separator_hex), egui::StrokeKind::Inside);
    let p = ui.painter();
    p.text(rect.min + vec2(14.0, 12.0), egui::Align2::LEFT_TOP, c.title, egui::FontId::new(14.0, theme::bold_family()), t.label);
    if !c.note.is_empty() {
        p.text(rect.right_top() + vec2(-14.0, 14.0), egui::Align2::RIGHT_TOP, c.note, egui::FontId::proportional(12.0), t.secondary);
    }
    let body = Rect::from_min_max(rect.min + vec2(14.0, 40.0), rect.max - vec2(14.0, 14.0));
    let Some(chart) = &c.chart else {
        p.text(body.center(), egui::Align2::CENTER_CENTER, "沒有資料", egui::FontId::proportional(13.0), t.tertiary);
        return;
    };
    let hover = ui.input(|i| i.pointer.hover_pos()).filter(|p| body.contains(*p));
    let mut tip: Option<String> = None;
    let small = egui::FontId::proportional(11.0);
    match chart {
        Chart::Columns(items) => {
            let max = items.iter().map(|i| i.1).max().unwrap_or(1) as f32;
            let n = items.len() as f32;
            let bw = body.width() / n;
            let plot = Rect::from_min_max(body.min, body.max - vec2(0.0, 18.0));
            for (i, (k, v)) in items.iter().enumerate() {
                let x = body.left() + bw * i as f32;
                let hgt = plot.height() * *v as f32 / max;
                let bar = Rect::from_min_max(pos2(x + bw * 0.12, plot.bottom() - hgt), pos2(x + bw * 0.88, plot.bottom()));
                let hot = hover.is_some_and(|h| h.x >= x && h.x < x + bw);
                p.rect_filled(bar, 0, if hot { t.label } else { ink(&t) });
                if hot {
                    tip = Some(format!("{k}：{v} 張"));
                }
                if items.len() <= 12 || i % (items.len() / 8).max(1) == 0 {
                    p.text(pos2(x + bw / 2.0, body.bottom()), egui::Align2::CENTER_BOTTOM, k, small.clone(), t.secondary);
                }
            }
        }
        Chart::Share(items) => {
            let total: usize = items.iter().map(|i| i.1).sum();
            let colors = palette(ui);
            // top 6 + the rest
            let mut shown: Vec<(String, usize)> = items.iter().take(6).cloned().collect();
            let rest: usize = items.iter().skip(6).map(|i| i.1).sum();
            if rest > 0 {
                shown.push(("其他".into(), rest));
            }
            let bar = Rect::from_min_size(body.min, vec2(body.width(), 22.0));
            let mut x = bar.left();
            for (i, (k, v)) in shown.iter().enumerate() {
                let wv = bar.width() * *v as f32 / total.max(1) as f32;
                let seg = Rect::from_min_max(pos2(x, bar.top()), pos2(x + wv, bar.bottom()));
                p.rect_filled(seg, 0, colors[i % colors.len()]);
                if hover.is_some_and(|h| seg.contains(h)) {
                    tip = Some(format!("{k}：{v} 張（{:.0}%）", *v as f32 * 100.0 / total as f32));
                }
                x += wv;
            }
            for (i, (k, v)) in shown.iter().enumerate() {
                let y = bar.bottom() + 12.0 + i as f32 * 19.0;
                if y > body.bottom() - 10.0 {
                    break;
                }
                p.rect_filled(Rect::from_min_size(pos2(body.left(), y + 3.0), vec2(10.0, 10.0)), 0, colors[i % colors.len()]);
                p.text(pos2(body.left() + 18.0, y), egui::Align2::LEFT_TOP, k, egui::FontId::proportional(12.0), t.label);
                p.text(pos2(body.right(), y), egui::Align2::RIGHT_TOP, format!("{v}  {:.0}%", *v as f32 * 100.0 / total as f32), egui::FontId::monospace(12.0), t.secondary);
            }
        }
        Chart::Bars(items) => {
            let max = items.iter().map(|i| i.1).max().unwrap_or(1) as f32;
            let row = 22.0;
            let label_w = (body.width() * 0.45).min(190.0);
            for (i, (k, v)) in items.iter().enumerate() {
                let y = body.top() + i as f32 * row;
                if y + row > body.bottom() {
                    break;
                }
                let r = Rect::from_min_size(pos2(body.left(), y), vec2(body.width(), row - 4.0));
                let hot = hover.is_some_and(|h| r.contains(h));
                p.with_clip_rect(Rect::from_min_size(r.min, vec2(label_w - 6.0, row))).text(r.left_center(), egui::Align2::LEFT_CENTER, k, egui::FontId::proportional(12.0), t.label);
                let bw = (body.width() - label_w - 40.0) * *v as f32 / max;
                p.rect_filled(Rect::from_min_size(pos2(body.left() + label_w, y + 3.0), vec2(bw.max(2.0), row - 10.0)), 0, if hot { t.label } else { ink(&t) });
                p.text(pos2(body.left() + label_w + bw + 6.0, r.center().y), egui::Align2::LEFT_CENTER, v.to_string(), egui::FontId::monospace(11.0), t.secondary);
                if hot {
                    tip = Some(format!("{k}：{v} 張"));
                }
            }
        }
        Chart::Heat { xs, ys, cells } => {
            let max = cells.iter().flatten().copied().max().unwrap_or(1).max(1) as f32;
            let left = 44.0;
            let plot = Rect::from_min_max(body.min + vec2(left, 0.0), body.max - vec2(0.0, 16.0));
            let (cw, ch) = (plot.width() / xs.len() as f32, plot.height() / ys.len() as f32);
            let every = (xs.len() / 12).max(1);
            for (yi, y) in ys.iter().enumerate() {
                p.text(pos2(body.left(), plot.top() + ch * (yi as f32 + 0.5)), egui::Align2::LEFT_CENTER, y, small.clone(), t.secondary);
                for (xi, x) in xs.iter().enumerate() {
                    let v = cells[yi][xi];
                    let cell = Rect::from_min_size(pos2(plot.left() + cw * xi as f32, plot.top() + ch * yi as f32), vec2(cw, ch)).shrink(1.0);
                    let k = v as f32 / max;
                    p.rect_filled(cell, 0, if v == 0 { t.fill } else { theme::mix(t.content, t.label, 0.12 + 0.6 * k) });
                    if hover.is_some_and(|h| cell.contains(h)) {
                        tip = Some(format!("{y} · {x}：{v} 張"));
                    }
                }
            }
            for (xi, x) in xs.iter().enumerate().step_by(every) {
                p.text(pos2(plot.left() + cw * (xi as f32 + 0.5), body.bottom()), egui::Align2::CENTER_BOTTOM, x, small.clone(), t.secondary);
            }
        }
        Chart::Scatter(points) => {
            let lx = |s: f64| s.max(1e-5).log2();
            let ly = |i: f64| i.max(1.0).log2();
            let (x0, x1) = points.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(lx(p.0)), b.max(lx(p.0))));
            let (y0, y1) = points.iter().fold((f64::MAX, f64::MIN), |(a, b), p| (a.min(ly(p.1)), b.max(ly(p.1))));
            let max = points.iter().map(|p| p.2).max().unwrap_or(1) as f32;
            // axis text lives in its own column / strip; dots stay a full radius inside the plot,
            // so no dot ever covers a word
            const R_MAX: f32 = 12.0;
            let (axis_w, axis_h) = (46.0, 18.0);
            let plot = Rect::from_min_max(body.min + vec2(axis_w, 0.0), body.max - vec2(0.0, axis_h + 4.0)).shrink(R_MAX);
            let fx = |s: f64| if x1 > x0 { ((lx(s) - x0) / (x1 - x0)) as f32 } else { 0.5 };
            let fy = |i: f64| if y1 > y0 { ((ly(i) - y0) / (y1 - y0)) as f32 } else { 0.5 };
            let at = |s: f64, i: f64| pos2(plot.left() + plot.width() * fx(s), plot.bottom() - plot.height() * fy(i));
            for (s, i, n) in points {
                let c = at(*s, *i);
                let r = 3.0 + (R_MAX - 3.0) * (*n as f32 / max).sqrt();
                p.circle_filled(c, r, ink(&t));
                if hover.is_some_and(|h| h.distance(c) <= r.max(5.0)) {
                    tip = Some(format!("{} · ISO {}：{n} 張", fmt_shutter(*s).unwrap_or_default(), i));
                }
            }
            let mono = egui::FontId::monospace(11.0);
            // y: ISO range, in the left column
            p.text(body.left_top(), egui::Align2::LEFT_TOP, "ISO", small.clone(), t.tertiary);
            let (iso_lo, iso_hi) = (points.iter().map(|p| p.1).fold(f64::MAX, f64::min), points.iter().map(|p| p.1).fold(f64::MIN, f64::max));
            for iso in if iso_hi > iso_lo { vec![iso_lo, iso_hi] } else { vec![iso_lo] } {
                let y = at(points[0].0, iso).y.clamp(body.top() + 22.0, plot.bottom());
                p.text(pos2(body.left() + axis_w - 8.0, y), egui::Align2::RIGHT_CENTER, format!("{iso}"), mono.clone(), t.secondary);
            }
            // x: shutter range, in the bottom strip
            let (s_lo, s_hi) = (points.iter().map(|p| p.0).fold(f64::MAX, f64::min), points.iter().map(|p| p.0).fold(f64::MIN, f64::max));
            let strip_y = body.bottom();
            p.text(pos2(at(s_lo, 1.0).x - R_MAX, strip_y), egui::Align2::LEFT_BOTTOM, fmt_shutter(s_lo).unwrap_or_default(), mono.clone(), t.secondary);
            if s_hi > s_lo {
                p.text(pos2(at(s_hi, 1.0).x + R_MAX, strip_y), egui::Align2::RIGHT_BOTTOM, fmt_shutter(s_hi).unwrap_or_default(), mono, t.secondary);
            }
            p.text(pos2(plot.center().x, strip_y), egui::Align2::CENTER_BOTTOM, "快門", small, t.tertiary);
        }
    }
    if let Some(text) = tip {
        egui::Tooltip::always_open(ui.ctx().clone(), ui.layer_id(), egui::Id::NULL.with(("stat", c.title)), egui::PopupAnchor::Pointer).show(|ui| {
            ui.label(text);
        });
    }
}

/// Bars, dots, cells: a quiet ink, so the accent stays for "here / press".
fn ink(t: &theme::Tokens) -> Color32 {
    theme::mix(t.content, t.label, 0.5)
}
