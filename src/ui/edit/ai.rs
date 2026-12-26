//! The one-row slot under an AI model choice: download button, download progress, or a status
//! line. Always exactly one ROW, so appearing or finishing a download moves nothing.

use crate::models::{self, Model};
use crate::ui::theme;
use eframe::egui::{self, Ui};

#[derive(Default)]
pub struct Fetch {
    seen: u32,
}

impl Fetch {
    /// `want_ai`: the AI method is chosen. `status`: what to say when there is nothing to download.
    /// True once, when a download of `m` just finished (from here or from settings).
    pub fn slot(&mut self, ui: &mut Ui, m: &'static Model, want_ai: bool, status: &str) -> bool {
        let d = models::download_state(m);
        let finished = d.done != self.seen;
        self.seen = d.done;
        let w = ui.available_width();
        if d.busy {
            theme::progress(ui, w, Some(d.frac), "下載模型");
        } else if want_ai && !models::ready(m) {
            let label = match &d.error {
                Some(_) => format!("下載失敗，重試（{:.0} MB）", models::download_mb(m).ceil()),
                None => format!("下載模型（{:.0} MB）", models::download_mb(m).ceil()),
            };
            // the label stays short: a button wider than the panel would widen the whole panel
            let mut tip = format!("{}\n{}\n來源：{}\n存到快取資料夾的 models；設定 → AI 模型可管理", m.name, m.purpose, models::sources(m));
            if let Some(e) = &d.error {
                tip = format!("{e}\n\n{tip}");
            }
            let button = egui::Button::new(theme::with_icon_room(&label)).min_size(egui::vec2(w, theme::ROW));
            if theme::icon_button(ui, true, button, "download", false).on_hover_text(tip).clicked() {
                models::start_download(m, ui.ctx());
            }
        } else {
            let t = theme::t(ui);
            ui.add_sized(egui::vec2(w, theme::ROW), egui::Label::new(egui::RichText::new(status).size(12.0).color(t.secondary)).truncate().halign(egui::Align::Min))
                .on_hover_text(status);
        }
        finished
    }
}
