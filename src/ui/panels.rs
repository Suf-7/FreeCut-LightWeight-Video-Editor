//! The left-hand panel: media, text styles, transitions and looks.

use super::*;
use crate::text::TextEngine;
use eframe::egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, pos2};

pub fn caption_style() -> TextStyle {
    TextStyle { size: 72.0, stroke: 7.0, max_width: 0.8, ..Default::default() }
}

pub fn text_presets() -> Vec<(&'static str, TextStyle)> {
    let d = TextStyle::default;
    vec![
        (
            "Title",
            TextStyle {
                text: "Your title".into(),
                size: 130.0,
                shadow: 10.0,
                anim_in: TextAnim::Fade,
                anim_out: TextAnim::Fade,
                ..d()
            },
        ),
        (
            "Reel caption",
            TextStyle {
                text: "Bold caption".into(),
                font: "Arial Black".into(),
                bold: false,
                uppercase: true,
                anim_in: TextAnim::Pop,
                anim_dur: 0.25,
                size: 84.0,
                stroke: 9.0,
                ..d()
            },
        ),
        (
            "Word highlight",
            TextStyle {
                text: "Every word lights up".into(),
                font: "Arial Black".into(),
                bold: false,
                size: 80.0,
                stroke: 8.0,
                highlight: true,
                max_width: 0.8,
                ..d()
            },
        ),
        (
            "Box",
            TextStyle {
                text: "Text in a box".into(),
                size: 72.0,
                color: [20, 20, 22, 255],
                background: true,
                background_color: [255, 255, 255, 255],
                anim_in: TextAnim::SlideUp,
                ..d()
            },
        ),
        (
            "Typewriter",
            TextStyle {
                text: "Typing this out".into(),
                font: "Consolas".into(),
                size: 72.0,
                background: true,
                background_radius: 6.0,
                anim_in: TextAnim::Typewriter,
                ..d()
            },
        ),
        (
            "Glow",
            TextStyle {
                text: "Glow".into(),
                size: 130.0,
                color: [255, 236, 250, 255],
                shadow: 26.0,
                shadow_color: [255, 40, 170, 255],
                anim_in: TextAnim::Fade,
                ..d()
            },
        ),
        (
            "Quote",
            TextStyle {
                text: "Something worth\nrepeating".into(),
                font: "Georgia".into(),
                bold: false,
                italic: true,
                size: 84.0,
                shadow: 6.0,
                anim_in: TextAnim::Words,
                ..d()
            },
        ),
        ("Subtitle", TextStyle { text: "A quiet subtitle".into(), bold: false, size: 58.0, shadow: 5.0, ..d() }),
    ]
}

fn looks() -> Vec<(&'static str, Grade)> {
    let g = Grade::default;
    vec![
        ("None", g()),
        ("Vivid", Grade { contrast: 18.0, saturation: 32.0, exposure: 0.08, ..g() }),
        ("Warm", Grade { temperature: 34.0, saturation: 8.0, shadows: 10.0, ..g() }),
        ("Cool", Grade { temperature: -32.0, contrast: 10.0, ..g() }),
        (
            "Cinema",
            Grade { contrast: 26.0, temperature: 14.0, tint: -8.0, saturation: -12.0, highlights: -24.0, fade: 14.0, ..g() },
        ),
        ("Faded film", Grade { fade: 62.0, contrast: -8.0, saturation: -22.0, temperature: 12.0, ..g() }),
        ("Moody", Grade { exposure: -0.35, contrast: 30.0, saturation: -28.0, shadows: -18.0, temperature: -10.0, ..g() }),
        ("Bright", Grade { exposure: 0.4, shadows: 30.0, highlights: -14.0, saturation: 10.0, ..g() }),
        ("Golden", Grade { temperature: 58.0, tint: 8.0, contrast: 12.0, saturation: 14.0, exposure: 0.1, ..g() }),
        ("Black and white", Grade { saturation: -100.0, contrast: 22.0, ..g() }),
        ("Punchy mono", Grade { saturation: -100.0, contrast: 70.0, exposure: 0.1, ..g() }),
        ("Teal night", Grade { temperature: -52.0, tint: -22.0, exposure: -0.2, contrast: 24.0, ..g() }),
    ]
}

impl App {
    pub(super) fn library(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 2.0;
            for (t, i, n) in [
                (Tab::Media, icon::FILM_STRIP, "Media"),
                (Tab::Text, icon::TEXT_T, "Text"),
                (Tab::Transitions, icon::SWAP, "Transitions"),
                (Tab::Looks, icon::SPARKLE, "Looks"),
            ] {
                let on = self.tab == t;
                let text = egui::RichText::new(if on { format!("{i} {n}") } else { i.to_string() }).color(if on {
                    ACCENT
                } else {
                    TEXT
                });
                if ui.add(egui::Button::new(text).frame_when_inactive(on).min_size(vec2(34.0, 28.0))).on_hover_text(n).clicked() {
                    self.tab = t;
                }
            }
        });
        ui.separator();
        match self.tab {
            Tab::Media => self.media_tab(ui),
            Tab::Text => self.text_tab(ui),
            Tab::Transitions => self.transitions_tab(ui),
            Tab::Looks => self.looks_tab(ui),
        }
    }

    /// Lay out cards in as many columns as fit.
    fn cards(ui: &mut egui::Ui, n: usize, min: f32, h: f32, mut draw: impl FnMut(&mut egui::Ui, usize, egui::Response)) {
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            let w = ui.available_width() - 6.0;
            let cols = ((w + 6.0) / (min + 6.0)).floor().max(1.0);
            let cw = ((w - (cols - 1.0) * 6.0) / cols).floor();
            for from in (0..n).step_by(cols as usize) {
                ui.horizontal(|ui| {
                    for i in from..(from + cols as usize).min(n) {
                        let (_, r) = ui.allocate_exact_size(vec2(cw, h), Sense::click_and_drag());
                        draw(ui, i, r);
                    }
                });
            }
        });
    }

    fn drag_ghost(ui: &egui::Ui, r: &egui::Response, text: &str) {
        if r.dragged()
            && let Some(p) = ui.ctx().pointer_latest_pos()
        {
            let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("ghost")));
            let g = painter.layout_no_wrap(text.to_string(), FontId::proportional(12.0), Color32::WHITE);
            let b = Rect::from_min_size(p + vec2(12.0, 10.0), g.size() + vec2(14.0, 8.0));
            painter.rect_filled(b, 4.0, HOVER);
            painter.galley(b.min + vec2(7.0, 4.0), g, Color32::WHITE);
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        }
    }

    fn media_tab(&mut self, ui: &mut egui::Ui) {
        if ui.add_sized([ui.available_width(), 30.0], egui::Button::new(format!("{}  Import media", icon::PLUS))).clicked() {
            self.pick_media();
        }
        if self.project.media.is_empty() {
            ui.add_space(24.0);
            ui.vertical_centered(|ui| {
                ui.label(egui::RichText::new(icon::DOWNLOAD_SIMPLE).size(30.0).color(WEAK));
                ui.label("Drop videos, music or pictures here");
                ui.label(egui::RichText::new("Almost any format works").color(WEAK).small());
            });
            return;
        }
        let list: Vec<Media> = self.project.media.clone();
        let mut todo = None;
        let used: HashSet<Id> = self.project.clips().filter_map(Clip::media).collect();
        Self::cards(ui, list.len(), 116.0, 92.0, |ui, i, r| {
            let m = &list[i];
            let p = ui.painter_at(r.rect);
            let thumb = Rect::from_min_max(r.rect.min, pos2(r.rect.max.x, r.rect.max.y - 20.0));
            p.rect_filled(thumb, 5.0, BG);
            if let (Some(t), Some(s)) = (self.strip_texture(m.id), self.lib.strip(m.id)) {
                let k = (thumb.width() / s.w as f32).min(thumb.height() / s.h as f32);
                let at = Rect::from_center_size(thumb.center(), vec2(s.w as f32 * k, s.h as f32 * k));
                // Moving the mouse across a thumbnail skims through the video.
                let n = r
                    .hover_pos()
                    .filter(|_| s.count > 1)
                    .map_or(s.count / 4, |h| (((h.x - thumb.min.x) / thumb.width()).clamp(0.0, 0.999) * s.count as f32) as u32);
                let uv = Rect::from_min_max(pos2(0.0, n as f32 / s.count as f32), pos2(1.0, (n + 1) as f32 / s.count as f32));
                p.image(t, at, uv, Color32::WHITE);
            } else {
                let i = if m.kind == MediaKind::Audio { icon::MUSIC_NOTES } else { icon::FILM_STRIP };
                p.text(thumb.center(), Align2::CENTER_CENTER, i, FontId::proportional(24.0), WEAK);
            }
            let missing = !self.lib.exists(m);
            if missing {
                p.rect_filled(thumb, 5.0, Color32::from_black_alpha(170));
                p.text(thumb.center(), Align2::CENTER_CENTER, "Missing", FontId::proportional(12.0), DANGER);
            } else if m.duration > 0.0 {
                let s = m.duration.round() as i64;
                let g = p.layout_no_wrap(format!("{}:{:02}", s / 60, s % 60), FontId::proportional(10.5), Color32::WHITE);
                let b = Rect::from_min_size(thumb.max - g.size() - vec2(10.0, 6.0), g.size() + vec2(6.0, 2.0));
                p.rect_filled(b, 3.0, Color32::from_black_alpha(170));
                p.galley(b.min + vec2(3.0, 1.0), g, Color32::WHITE);
            }
            if used.contains(&m.id) {
                p.circle_filled(thumb.min + vec2(9.0, 9.0), 3.5, ACCENT);
            }
            if r.hovered() {
                p.rect_stroke(thumb, 5.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
            }
            label_below(&p, r.rect, &m.name);
            Self::drag_ghost(ui, &r, &m.name);
            r.dnd_set_drag_payload(DragItem::Media(m.id));
            if r.double_clicked() {
                todo = Some((m.id, "add"));
            }
            r.context_menu(|ui| {
                for (n, a) in [
                    ("Add at playhead", "add"),
                    ("Add to the end", "end"),
                    ("Relink…", "relink"),
                    ("Show in folder", "show"),
                    ("Remove", "remove"),
                ] {
                    if ui.button(n).clicked() {
                        todo = Some((m.id, a));
                    }
                }
            });
            let size = if m.width > 0 { format!("{} × {}, {:.4} fps, ", m.width, m.height, m.fps) } else { String::new() };
            let extra = if m.hdr { ", HDR" } else { "" };
            if !r.dragged() {
                r.on_hover_text(format!("{}\n{size}{}{extra}\nDrag to the timeline, or double-click to add", m.name, m.codec));
            }
        });
        match todo {
            Some((id, "add")) => {
                self.drop_at = self.playhead;
                self.match_first_clip(id);
                let at = self.playhead;
                self.sel = self.edit(|p| p.place_media(id, at, None)).into_iter().collect();
            }
            Some((id, "end")) => {
                self.drop_at = self
                    .project
                    .tracks
                    .iter()
                    .filter_map(|t| t.clips.iter().filter(|c| c.media().is_some()).map(Clip::end).max())
                    .max()
                    .unwrap_or(0);
                self.place_next(id, usize::MAX);
            }
            Some((id, "relink")) => self.relink(id),
            Some((id, "show")) => {
                if let Some(m) = self.project.media(id) {
                    ff::reveal(&m.path);
                }
            }
            Some((id, _)) => {
                self.edit(|p| p.remove_media(id));
            }
            None => {}
        }
    }

    fn text_tab(&mut self, ui: &mut egui::Ui) {
        let presets = text_presets();
        if self.presets.is_empty() && !self.fonts.is_empty() {
            let mut e = TextEngine::new();
            for (_, s) in &presets {
                let (w, h) = (300usize, 150usize);
                let mut pixels = vec![BG; w * h];
                let s = TextStyle { size: s.size * 2.3, max_width: 0.95, ..s.clone() };
                if let Some(b) = e.draw(&s, w as u32, h as u32, 1.0, None, Some(1)) {
                    // Centre the drawing on the card, blending over its background.
                    let (ox, oy) = ((w as i64 - b.w as i64) / 2, (h as i64 - b.h as i64) / 2);
                    for y in 0..h as i64 {
                        for x in 0..w as i64 {
                            let (sx, sy) = (x - ox, y - oy);
                            if sx >= 0 && sy >= 0 && sx < b.w as i64 && sy < b.h as i64 {
                                let i = (sy as usize * b.w + sx as usize) * 4;
                                let c = Color32::from_rgba_premultiplied(b.px[i], b.px[i + 1], b.px[i + 2], b.px[i + 3]);
                                pixels[y as usize * w + x as usize] = BG.blend(c);
                            }
                        }
                    }
                }
                self.presets.push(self.ctx.load_texture(
                    "preset",
                    egui::ColorImage::new([w, h], pixels),
                    egui::TextureOptions::LINEAR,
                ));
            }
        }
        ui.label(egui::RichText::new("Click to add at the playhead, or drag to the timeline").color(WEAK).small());
        let mut add = None;
        Self::cards(ui, presets.len(), 116.0, 82.0, |ui, i, r| {
            let (n, s) = &presets[i];
            let p = ui.painter_at(r.rect);
            let box_ = Rect::from_min_max(r.rect.min, pos2(r.rect.max.x, r.rect.max.y - 20.0));
            p.rect_filled(box_, 5.0, BG);
            if let Some(t) = self.presets.get(i) {
                let k = (box_.width() / 300.0).min(box_.height() / 150.0);
                p.image(
                    t.id(),
                    Rect::from_center_size(box_.center(), vec2(300.0 * k, 150.0 * k)),
                    Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            if r.hovered() {
                p.rect_stroke(box_, 5.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
            }
            label_below(&p, r.rect, n);
            Self::drag_ghost(ui, &r, n);
            r.dnd_set_drag_payload(DragItem::Generator((*n).into(), Content::Text(Box::new(s.clone()))));
            if r.clicked() {
                add = Some(i);
            }
        });
        if let Some(i) = add {
            let (n, s) = &presets[i];
            self.add_generator(n, Content::Text(Box::new(s.clone())), None);
            self.focus_text = true;
        }
    }

    fn transitions_tab(&mut self, ui: &mut egui::Ui) {
        ui.label(egui::RichText::new("Drag onto a cut, or click to add to the selected clip").color(WEAK).small());
        let mut add = None;
        let time = ui.input(|i| i.time);
        Self::cards(ui, TransKind::ALL.len(), 80.0, 72.0, |ui, i, r| {
            let k = TransKind::ALL[i];
            let p = ui.painter_at(r.rect);
            let b = Rect::from_min_max(r.rect.min, pos2(r.rect.max.x, r.rect.max.y - 20.0));
            // Hovering plays the transition.
            let t = if r.hovered() {
                ui.ctx().request_repaint();
                ((time * 0.8) % 1.0) as f32
            } else {
                0.45
            };
            sample(&p, b, k, t);
            if r.hovered() {
                p.rect_stroke(b, 0.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
            }
            label_below(&p, r.rect, k.label());
            Self::drag_ghost(ui, &r, k.label());
            r.dnd_set_drag_payload(DragItem::Transition(k));
            if r.clicked() {
                add = Some(k);
            }
        });
        if let Some(k) = add {
            self.add_transition(k);
        }
    }

    fn looks_tab(&mut self, ui: &mut egui::Ui) {
        let looks = looks();
        ui.label(
            egui::RichText::new("Click to grade the selected clips. Nothing selected adds an adjustment layer")
                .color(WEAK)
                .small(),
        );
        ui.horizontal(|ui| {
            if ui.button("Adjustment layer").on_hover_text("Grades everything below it").clicked() {
                self.add_generator("Adjustment", Content::Adjustment, None);
            }
            if ui.button("Colour").on_hover_text("A plain colour background").clicked() {
                self.add_generator("Colour", Content::Solid([32, 34, 40]), None);
            }
        });
        let current = self.primary().map(|c| c.props.grade.clone());
        let mut set = None;
        Self::cards(ui, looks.len(), 80.0, 72.0, |ui, i, r| {
            let (n, g) = &looks[i];
            let p = ui.painter_at(r.rect);
            let b = Rect::from_min_max(r.rect.min, pos2(r.rect.max.x, r.rect.max.y - 20.0));
            swatch(&p, b, g);
            if r.hovered() || current.as_ref() == Some(g) {
                p.rect_stroke(b, 0.0, Stroke::new(1.5, ACCENT), StrokeKind::Inside);
            }
            label_below(&p, r.rect, n);
            if r.clicked() {
                set = Some(g.clone());
            }
        });
        if let Some(g) = set {
            if self.primary().is_none() {
                self.add_generator("Adjustment", Content::Adjustment, None);
            }
            let sel = self.sel.clone();
            self.edit(|p| {
                for id in sel {
                    if let Some(c) = p.clip_mut(id) {
                        let lut = c.props.grade.lut.clone();
                        c.props.grade = Grade { lut, lut_mix: c.props.grade.lut_mix, ..g.clone() };
                    }
                }
            });
        }
    }
}

fn label_below(p: &egui::Painter, r: Rect, text: &str) {
    let mut job = egui::text::LayoutJob::simple_singleline(text.into(), FontId::proportional(11.5), TEXT);
    job.wrap = egui::text::TextWrapping::truncate_at_width(r.width() - 4.0);
    let g = p.layout_job(job);
    p.galley(pos2(r.center().x - g.size().x / 2.0, r.max.y - 17.0), g, TEXT);
}

/// A little scene run through a grade: sky, sun, skin and grass.
fn swatch(p: &egui::Painter, r: Rect, g: &Grade) {
    let c = |rgb: [u8; 3]| {
        let v = crate::render::grade_color(g, rgb);
        Color32::from_rgb(v[0], v[1], v[2])
    };
    let mut m = egui::Mesh::default();
    let quad = |m: &mut egui::Mesh, r: Rect, top: Color32, low: Color32| {
        let i = m.vertices.len() as u32;
        m.colored_vertex(r.left_top(), top);
        m.colored_vertex(r.right_top(), top);
        m.colored_vertex(r.left_bottom(), low);
        m.colored_vertex(r.right_bottom(), low);
        m.add_triangle(i, i + 1, i + 2);
        m.add_triangle(i + 1, i + 2, i + 3);
    };
    let horizon = r.min.y + r.height() * 0.62;
    quad(&mut m, Rect::from_min_max(r.min, pos2(r.max.x, horizon)), c([74, 128, 196]), c([238, 190, 150]));
    quad(&mut m, Rect::from_min_max(pos2(r.min.x, horizon), r.max), c([96, 128, 70]), c([34, 54, 34]));
    p.add(egui::Shape::mesh(m));
    p.circle_filled(pos2(r.min.x + r.width() * 0.72, horizon - r.height() * 0.2), r.height() * 0.12, c([255, 236, 190]));
    let head = pos2(r.min.x + r.width() * 0.32, horizon - r.height() * 0.1);
    p.rect_filled(
        Rect::from_min_max(head + vec2(-r.height() * 0.17, r.height() * 0.12), pos2(head.x + r.height() * 0.17, r.max.y)),
        4.0,
        c([172, 58, 52]),
    );
    p.circle_filled(head, r.height() * 0.14, c([214, 160, 128]));
}

/// Two flat pictures part-way through a transition.
fn sample(p: &egui::Painter, r: Rect, k: TransKind, t: f32) {
    use TransKind::*;
    let (a, b) = (Color32::from_rgb(64, 96, 138), Color32::from_rgb(214, 146, 66));
    let p = p.with_clip_rect(r);
    let mix = |x: Color32, y: Color32, t: f32| x.lerp_to_gamma(y, t.clamp(0.0, 1.0));
    let (w, h) = (r.width(), r.height());
    let letter = |o: egui::Vec2, s: f32, l: &str, alpha: f32| {
        p.text(
            r.center() + o,
            Align2::CENTER_CENTER,
            l,
            FontId::proportional(20.0 * s),
            Color32::WHITE.gamma_multiply(alpha.clamp(0.0, 1.0)),
        );
    };
    let full = |o: egui::Vec2, c: Color32| p.rect_filled(r.translate(o), 0.0, c);
    match k {
        Dissolve | Blur | Zoom => {
            full(vec2(0.0, 0.0), mix(a, b, t));
            let z = if k == Zoom { (1.0 + t, 1.6 - 0.6 * t) } else { (1.0, 1.0) };
            letter(vec2(0.0, 0.0), z.0, "A", 1.0 - t);
            letter(vec2(0.0, 0.0), z.1, "B", t);
            if k == Blur {
                let v = 1.0 - (t * 2.0 - 1.0).abs();
                p.rect_filled(r, 0.0, mix(a, b, t).gamma_multiply(v * 0.8));
            }
        }
        DipBlack | DipWhite => {
            let mid = if k == DipBlack { Color32::BLACK } else { Color32::WHITE };
            full(vec2(0.0, 0.0), if t < 0.5 { mix(a, mid, t * 2.0) } else { mix(mid, b, t * 2.0 - 1.0) });
            letter(vec2(0.0, 0.0), 1.0, if t < 0.5 { "A" } else { "B" }, (t * 2.0 - 1.0).abs());
        }
        Iris => {
            full(vec2(0.0, 0.0), a);
            letter(vec2(0.0, 0.0), 1.0, "A", 1.0);
            p.circle_filled(r.center(), t * w * 0.62, b);
            letter(vec2(0.0, 0.0), 1.0, "B", t * 2.0 - 0.3);
        }
        WipeLeft | WipeRight | WipeUp | WipeDown => {
            full(vec2(0.0, 0.0), a);
            letter(vec2(0.0, 0.0), 1.0, "A", 1.0);
            let part = match k {
                WipeLeft => Rect::from_min_max(pos2(r.max.x - w * t, r.min.y), r.max),
                WipeRight => Rect::from_min_max(r.min, pos2(r.min.x + w * t, r.max.y)),
                WipeUp => Rect::from_min_max(pos2(r.min.x, r.max.y - h * t), r.max),
                _ => Rect::from_min_max(r.min, pos2(r.max.x, r.min.y + h * t)),
            };
            let q = p.with_clip_rect(part);
            q.rect_filled(r, 0.0, b);
            q.text(r.center(), Align2::CENTER_CENTER, "B", FontId::proportional(20.0), Color32::WHITE);
        }
        SlideLeft | SlideRight | SlideUp | PushLeft | PushUp => {
            let dir = match k {
                SlideLeft | PushLeft => vec2(w, 0.0),
                SlideRight => vec2(-w, 0.0),
                _ => vec2(0.0, h),
            };
            let old = if matches!(k, PushLeft | PushUp) { -dir * t } else { vec2(0.0, 0.0) };
            full(old, a);
            letter(old, 1.0, "A", 1.0);
            full(dir * (1.0 - t), b);
            letter(dir * (1.0 - t), 1.0, "B", 1.0);
        }
    }
}
