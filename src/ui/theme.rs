use eframe::egui::{self, Color32, CornerRadius, FontFamily, FontId, Margin, Stroke, TextStyle, vec2};
use egui_phosphor::regular as icon;

pub const BG: Color32 = Color32::from_rgb(18, 19, 22);
pub const PANEL: Color32 = Color32::from_rgb(27, 29, 33);
pub const RAISED: Color32 = Color32::from_rgb(41, 44, 50);
pub const HOVER: Color32 = Color32::from_rgb(54, 58, 66);
pub const LINE: Color32 = Color32::from_rgb(12, 13, 15);
pub const TEXT: Color32 = Color32::from_rgb(222, 224, 229);
pub const WEAK: Color32 = Color32::from_rgb(142, 148, 160);
pub const ACCENT: Color32 = Color32::from_rgb(242, 163, 58);
pub const DANGER: Color32 = Color32::from_rgb(232, 92, 84);
pub const OK: Color32 = Color32::from_rgb(98, 190, 128);

pub fn apply(ctx: &egui::Context) {
    let mut f = egui::FontDefinitions::default();
    // The system font looks at home on Windows and costs nothing to ship.
    let dir = std::env::var_os("SystemRoot").map(std::path::PathBuf::from).unwrap_or_default().join("Fonts");
    if let Ok(b) = std::fs::read(dir.join("segoeui.ttf")) {
        f.font_data.insert("segoe".into(), std::sync::Arc::new(egui::FontData::from_owned(b)));
        f.families.entry(FontFamily::Proportional).or_default().insert(0, "segoe".into());
    }
    egui_phosphor::add_to_fonts(&mut f, egui_phosphor::Variant::Regular);
    ctx.set_fonts(f);
    ctx.set_theme(egui::Theme::Dark);
    ctx.all_styles_mut(|s| {
        s.text_styles =
            [(TextStyle::Small, 11.0), (TextStyle::Body, 13.0), (TextStyle::Button, 13.0), (TextStyle::Heading, 18.0)]
                .into_iter()
                .map(|(t, z)| (t, FontId::proportional(z)))
                .chain([(TextStyle::Monospace, FontId::monospace(12.5))])
                .collect();
        s.interaction.selectable_labels = false;
        s.interaction.tooltip_delay = 0.4;
        s.spacing.item_spacing = vec2(6.0, 6.0);
        s.spacing.button_padding = vec2(9.0, 4.0);
        s.spacing.interact_size.y = 24.0;
        s.spacing.menu_margin = Margin::same(6);
        s.spacing.slider_rail_height = 4.0;
        s.spacing.scroll = egui::style::ScrollStyle::thin();
        let v = &mut s.visuals;
        v.panel_fill = PANEL;
        v.window_fill = PANEL;
        v.window_stroke = Stroke::new(1.0, HOVER);
        v.window_corner_radius = CornerRadius::same(8);
        v.menu_corner_radius = CornerRadius::same(6);
        v.extreme_bg_color = BG;
        v.faint_bg_color = RAISED;
        v.override_text_color = None;
        v.weak_text_color = Some(WEAK);
        v.hyperlink_color = ACCENT;
        v.slider_trailing_fill = true;
        v.selection.bg_fill = Color32::from_rgb(132, 86, 26);
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        let w = &mut v.widgets;
        w.noninteractive.bg_fill = PANEL;
        w.noninteractive.weak_bg_fill = PANEL;
        w.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(44, 47, 54));
        w.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
        for (x, c) in [
            (&mut w.inactive, RAISED),
            (&mut w.hovered, HOVER),
            (&mut w.active, Color32::from_rgb(66, 71, 81)),
            (&mut w.open, HOVER),
        ] {
            x.bg_fill = c;
            x.weak_bg_fill = c;
            x.bg_stroke = Stroke::NONE;
            x.fg_stroke = Stroke::new(1.0, TEXT);
            x.corner_radius = CornerRadius::same(5);
            x.expansion = 0.0;
        }
    });
}

/// A square icon button. `on` lights it up.
pub fn icon_button(ui: &mut egui::Ui, icon: &str, tip: &str, on: bool) -> egui::Response {
    let text = egui::RichText::new(icon).size(16.0).color(if on { ACCENT } else { TEXT });
    let r = ui.add(egui::Button::new(text).frame_when_inactive(on).min_size(vec2(28.0, 26.0)));
    if tip.is_empty() { r } else { r.on_hover_text(tip) }
}

pub fn primary(text: impl Into<String>) -> egui::Button<'static> {
    egui::Button::new(egui::RichText::new(text).color(Color32::from_rgb(28, 18, 4)).strong()).fill(ACCENT)
}

pub fn heading(ui: &mut egui::Ui, text: &str) {
    ui.add_space(4.0);
    ui.label(egui::RichText::new(text).size(12.0).color(WEAK).strong());
}

pub fn clip_color(c: &crate::model::Content, audio: bool) -> Color32 {
    use crate::model::Content::*;
    match c {
        _ if audio => Color32::from_rgb(38, 106, 84),
        Media(_) => Color32::from_rgb(44, 86, 128),
        Text(_) => Color32::from_rgb(112, 74, 150),
        Solid(_) => Color32::from_rgb(104, 88, 62),
        Adjustment => Color32::from_rgb(142, 66, 92),
    }
}

pub fn content_icon(c: &crate::model::Content, audio: bool) -> &'static str {
    use crate::model::Content::*;
    match c {
        _ if audio => icon::MUSIC_NOTES,
        Media(_) => icon::FILM_STRIP,
        Text(_) => icon::TEXT_T,
        Solid(_) => icon::SQUARE,
        Adjustment => icon::SLIDERS_HORIZONTAL,
    }
}
