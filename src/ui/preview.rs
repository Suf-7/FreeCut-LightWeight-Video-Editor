//! The picture in the middle, its transport controls, and dragging clips around on the canvas.

use super::*;
use crate::render::fitted;
use eframe::egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, pos2};

pub struct View {
    tex: Option<egui::TextureHandle>,
    /// Room for the picture, in physical pixels.
    room: (f32, f32),
    pub safe_zones: bool,
    pub grid: bool,
    drag: Option<Drag>,
}

impl Default for View {
    fn default() -> Self {
        Self { tex: None, room: (800.0, 800.0), safe_zones: false, grid: false, drag: None }
    }
}

struct Drag {
    id: Id,
    kind: Grab,
    from: Pos2,
    origin: Arc<Project>,
}

#[derive(Clone, Copy, PartialEq)]
enum Grab {
    Move,
    Scale,
    Rotate,
}

impl App {
    /// Preview resolution: no larger than the screen can show, lowered further by the quality menu.
    pub(super) fn preview_size(&self) -> (usize, usize) {
        let (pw, ph) = (self.project.width as f32, self.project.height as f32);
        let k = (self.pv.room.0 / pw).min(self.pv.room.1 / ph).min(1.0 / self.cfg.preview_div as f32);
        // Rounded to steps, so resizing the window does not reopen files on every pixel.
        let h = ((ph * k / 24.0).ceil() * 24.0).clamp(48.0, ph.max(48.0));
        (((pw * h / ph / 2.0).round() as usize * 2).max(16), (h / 2.0).round() as usize * 2)
    }

    pub(super) fn preview(&mut self, ui: &mut egui::Ui) {
        if let Some((_, b)) = self.engine.take(self.playhead) {
            let img = egui::ColorImage::from_rgba_premultiplied([b.w, b.h], &b.px);
            match &mut self.pv.tex {
                Some(t) => t.set(img, egui::TextureOptions::LINEAR),
                None => self.pv.tex = Some(ui.ctx().load_texture("preview", img, egui::TextureOptions::LINEAR)),
            }
        }
        let bar = 44.0;
        let full = ui.available_rect_before_wrap();
        let area = Rect::from_min_max(full.min, pos2(full.max.x, full.max.y - bar)).shrink(12.0);
        let ppp = ui.ctx().pixels_per_point();
        self.pv.room = (area.width().max(50.0) * ppp, area.height().max(50.0) * ppp);
        let (pw, ph) = (self.project.width as f32, self.project.height as f32);
        let k = (area.width() / pw).min(area.height() / ph).max(0.01);
        let canvas = Rect::from_center_size(area.center(), vec2(pw * k, ph * k));

        let painter = ui.painter_at(full);
        painter.rect_filled(canvas, 0.0, Color32::BLACK);
        if self.project.duration() > 0 {
            if let Some(t) = &self.pv.tex {
                painter.image(t.id(), canvas, Rect::from_min_max(Pos2::ZERO, pos2(1.0, 1.0)), Color32::WHITE);
            }
        } else if self.dialog == Dialog::None {
            let text = "Drop videos here to start";
            painter.text(canvas.center(), Align2::CENTER_CENTER, text, FontId::proportional(15.0), WEAK);
        }
        self.guides(&painter, canvas);
        self.canvas_editing(ui, &painter, canvas, k);

        let controls = Rect::from_min_max(pos2(full.min.x, full.max.y - bar), full.max).shrink2(vec2(10.0, 6.0));
        ui.scope_builder(egui::UiBuilder::new().max_rect(controls), |ui| self.transport(ui));
        ui.advance_cursor_after_rect(full);
    }

    fn guides(&self, p: &egui::Painter, c: Rect) {
        let line = Stroke::new(1.0, Color32::from_white_alpha(70));
        if self.pv.grid {
            for i in 1..3 {
                let t = i as f32 / 3.0;
                p.vline(c.min.x + c.width() * t, c.y_range(), line);
                p.hline(c.x_range(), c.min.y + c.height() * t, line);
            }
        }
        if self.pv.safe_zones {
            // Areas that TikTok, Reels and Shorts cover with buttons and captions.
            let shade = Color32::from_rgba_unmultiplied(232, 92, 84, 46);
            let (w, h) = (c.width(), c.height());
            let top = Rect::from_min_size(c.min, vec2(w, h * 0.11));
            let bottom = Rect::from_min_max(pos2(c.min.x, c.max.y - h * 0.2), c.max);
            let right = Rect::from_min_max(pos2(c.max.x - w * 0.13, c.min.y + h * 0.42), pos2(c.max.x, c.max.y - h * 0.2));
            for r in [top, bottom, right] {
                p.rect_filled(r, 0.0, shade);
            }
        }
    }

    /// Size of a clip on the canvas before scaling, in project pixels.
    fn natural_size(&self, c: &Clip) -> Option<(f32, f32)> {
        let (w, h) = (self.project.width, self.project.height);
        match &c.content {
            Content::Media(m) => {
                let m = self.project.media(*m)?;
                let (a, b) = fitted(c.props.fit, m.width as f64, m.height as f64, w as f64, h as f64);
                Some((a as f32, b as f32))
            }
            Content::Text(s) => Some(crate::text::measure(s, w, h)),
            Content::Solid(_) => Some((w as f32, h as f32)),
            Content::Adjustment => None,
        }
    }

    fn canvas_editing(&mut self, ui: &mut egui::Ui, painter: &egui::Painter, canvas: Rect, k: f32) {
        let area = ui.interact(
            painter.clip_rect().intersect(canvas.expand(60.0)),
            ui.scope_id().with("canvas"),
            Sense::click_and_drag(),
        );
        if self.playing() {
            if area.clicked() {
                self.stop();
            }
            return;
        }
        let at = self.playhead;
        // Outline of a clip on screen: centre, half size, rotation.
        let outline = |app: &Self, c: &Clip| {
            let (w, h) = app.natural_size(c)?;
            let l = (at - c.start) as f64;
            let s = c.props.scale.at(l);
            let centre = canvas.min + vec2((0.5 + c.props.x.at(l)) * canvas.width(), (0.5 + c.props.y.at(l)) * canvas.height());
            Some((centre, vec2(w * s * k / 2.0, h * s * k / 2.0), c.props.rotation.at(l).to_radians()))
        };
        let turn = |v: egui::Vec2, a: f32| vec2(v.x * a.cos() - v.y * a.sin(), v.x * a.sin() + v.y * a.cos());
        let inside = |p: Pos2, (c, half, a): (Pos2, egui::Vec2, f32)| {
            let d = turn(p - c, -a);
            d.x.abs() <= half.x && d.y.abs() <= half.y
        };
        let visible: Vec<Clip> = self
            .project
            .tracks
            .iter()
            .rev()
            .filter(|t| t.kind == TrackKind::Video && !t.muted && !t.locked)
            .filter_map(|t| t.clip_at(at).cloned())
            .collect();
        let current = visible.iter().find(|c| self.sel.contains(&c.id)).cloned();
        let mut hover = None;
        if let Some(o) = current.as_ref().and_then(|c| outline(self, c)) {
            let (c, half, a) = o;
            let corners = [vec2(-1., -1.), vec2(1., -1.), vec2(1., 1.), vec2(-1., 1.)].map(|s| c + turn(half * s, a));
            let line = Stroke::new(1.5, ACCENT);
            for i in 0..4 {
                painter.line_segment([corners[i], corners[(i + 1) % 4]], line);
            }
            // Keep the rotate handle reachable when a clip fills the canvas.
            // On a small one, such as a caption, it would cover the picture, so it goes above.
            let up = if half.y < 52.0 { half.y + 20.0 } else { half.y - 26.0 };
            let knob = c + turn(vec2(0.0, -up), a);
            painter.circle(knob, 6.0, PANEL, line);
            for p in corners {
                painter.rect(Rect::from_center_size(p, vec2(9.0, 9.0)), 2.0, Color32::WHITE, line, StrokeKind::Inside);
            }
            if let Some(p) = area.hover_pos().or(area.interact_pointer_pos()) {
                hover = if corners.iter().any(|c| c.distance(p) < 12.0) {
                    Some(Grab::Scale)
                } else if knob.distance(p) < 11.0 {
                    Some(Grab::Rotate)
                } else if inside(p, o) {
                    Some(Grab::Move)
                } else {
                    None
                };
            }
        }
        if let Some(g) = self.pv.drag.as_ref().map(|d| d.kind).or(hover) {
            ui.ctx().set_cursor_icon(match g {
                Grab::Move => egui::CursorIcon::Move,
                Grab::Scale => egui::CursorIcon::ResizeNwSe,
                Grab::Rotate => egui::CursorIcon::Grab,
            });
        }

        let press = ui.input(|i| i.pointer.press_origin());
        if area.drag_started()
            && let Some(p) = press
        {
            let kind = hover.unwrap_or(Grab::Move);
            // Grabbing something unselected selects it first.
            let target = if hover.is_some() {
                current.clone()
            } else {
                visible.iter().find(|c| outline(self, c).is_some_and(|o| inside(p, o))).cloned()
            };
            if let Some(c) = target {
                self.sel = self.project.with_linked(&[c.id].into());
                self.pv.drag = Some(Drag { id: c.id, kind, from: p, origin: self.project.clone() });
            }
        }
        if area.clicked()
            && let Some(p) = area.interact_pointer_pos()
        {
            let hit = visible.iter().find(|c| outline(self, c).is_some_and(|o| inside(p, o))).cloned();
            self.sel = hit.as_ref().map(|c| self.project.with_linked(&[c.id].into())).unwrap_or_default();
            if area.double_clicked() && hit.is_some_and(|c| matches!(c.content, Content::Text(_))) {
                self.focus_text = true;
            }
        }
        if let (Some(d), Some(p)) = (&self.pv.drag, area.interact_pointer_pos()) {
            let Some(c) = d.origin.clip(d.id) else { return };
            let l = at - c.start;
            let Some((centre, half, _)) = outline(self, c) else { return };
            let mut new = (*d.origin).clone();
            let Some(n) = new.clip_mut(d.id) else { return };
            let free = ui.input(|i| i.modifiers.command);
            match d.kind {
                Grab::Move => {
                    let by = p - d.from;
                    let mut x = c.props.x.at(l as f64) + by.x / canvas.width();
                    let mut y = c.props.y.at(l as f64) + by.y / canvas.height();
                    if ui.input(|i| i.modifiers.shift) {
                        // Shift keeps the move straight.
                        if by.x.abs() > by.y.abs() { y = c.props.y.at(l as f64) } else { x = c.props.x.at(l as f64) }
                    }
                    if !free {
                        // Stick to the middle, and to edges lining up with the canvas.
                        let guide = Stroke::new(1.0, ACCENT);
                        let (hx, hy) = (half.x / canvas.width(), half.y / canvas.height());
                        for t in [0.0, hx - 0.5, 0.5 - hx] {
                            if (x - t).abs() * canvas.width() < 7.0 {
                                x = t;
                                let gx = if t == 0.0 {
                                    0.5
                                } else if (t < 0.0) == (hx < 0.5) {
                                    0.0
                                } else {
                                    1.0
                                };
                                painter.vline(canvas.min.x + gx * canvas.width(), canvas.y_range(), guide);
                                break;
                            }
                        }
                        for t in [0.0, hy - 0.5, 0.5 - hy] {
                            if (y - t).abs() * canvas.height() < 7.0 {
                                y = t;
                                let gy = if t == 0.0 {
                                    0.5
                                } else if (t < 0.0) == (hy < 0.5) {
                                    0.0
                                } else {
                                    1.0
                                };
                                painter.hline(canvas.x_range(), canvas.min.y + gy * canvas.height(), guide);
                                break;
                            }
                        }
                    }
                    n.props.x.set(l, x);
                    n.props.y.set(l, y);
                }
                Grab::Scale => {
                    let r = p.distance(centre) / d.from.distance(centre).max(1.0);
                    let mut s = (c.props.scale.at(l as f64) * r).clamp(0.02, 20.0);
                    if !free && (s - 1.0).abs() < 0.02 {
                        s = 1.0;
                    }
                    n.props.scale.set(l, s);
                }
                Grab::Rotate => {
                    let a = (p - centre).angle() - (d.from - centre).angle();
                    let mut r = c.props.rotation.at(l as f64) + a.to_degrees();
                    let near = (r / 45.0).round() * 45.0;
                    if !free && (r - near).abs() < 3.0 {
                        r = near;
                    }
                    n.props.rotation.set(l, (r + 180.0).rem_euclid(360.0) - 180.0);
                }
            }
            self.project = Arc::new(new);
        }
        if !ui.input(|i| i.pointer.any_down()) {
            self.pv.drag = None;
        }
    }

    fn transport(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            let time = |f| egui::RichText::new(f).monospace();
            ui.label(time(self.project.timecode(self.playhead)).color(ACCENT));
            ui.label(time(self.project.timecode(self.project.duration())).color(WEAK));
            // Centre the play controls.
            let mid = (ui.max_rect().center().x - 78.0).min(ui.max_rect().max.x - 400.0);
            ui.add_space((mid - ui.cursor().min.x).max(4.0));
            if icon_button(ui, icon::SKIP_BACK, "Previous cut (Up)", false).clicked() {
                self.jump_cut(false);
            }
            if icon_button(ui, icon::CARET_LEFT, "Back one frame (Left)", false).clicked() {
                self.nudge(-1);
            }
            let i = if self.playing() { icon::PAUSE } else { icon::PLAY };
            let b = egui::Button::new(egui::RichText::new(i).size(18.0)).min_size(vec2(38.0, 30.0));
            if ui.add(b).on_hover_text("Play or pause (Space)").clicked() {
                self.toggle_play();
            }
            if icon_button(ui, icon::CARET_RIGHT, "Forward one frame (Right)", false).clicked() {
                self.nudge(1);
            }
            if icon_button(ui, icon::SKIP_FORWARD, "Next cut (Down)", false).clicked() {
                self.jump_cut(true);
            }
            if icon_button(ui, icon::REPEAT, "Repeat, or loop the in and out range", self.repeat).clicked() {
                self.repeat = !self.repeat;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                self.meter(ui);
                let name = |d| match d {
                    1 => "Full",
                    2 => "Half",
                    _ => "Quarter",
                };
                egui::ComboBox::from_id_salt("quality")
                    .width(74.0)
                    .selected_text(name(self.cfg.preview_div))
                    .show_ui(ui, |ui| {
                        for d in [1, 2, 4] {
                            ui.selectable_value(&mut self.cfg.preview_div, d, name(d));
                        }
                    })
                    .response
                    .on_hover_text("Preview quality. Lower is faster and does not affect the export");
                if icon_button(ui, icon::DEVICE_MOBILE, "Show Reels and Shorts safe zones", self.pv.safe_zones).clicked() {
                    self.pv.safe_zones = !self.pv.safe_zones;
                }
                if self.playing() && self.engine.dropped() > self.project.fps.f64() as i64 / 2 {
                    ui.label(egui::RichText::new(icon::WARNING).color(ACCENT))
                        .on_hover_text("Skipping frames to keep up. Lower the preview quality for smoother playback");
                }
            });
        });
    }

    fn meter(&self, ui: &mut egui::Ui) {
        let (r, p) = ui.allocate_painter(vec2(64.0, 12.0), Sense::hover());
        for (i, l) in self.player.levels().into_iter().enumerate() {
            let y = r.rect.min.y + i as f32 * 6.5;
            let row = Rect::from_min_size(pos2(r.rect.min.x, y), vec2(r.rect.width(), 4.5));
            p.rect_filled(row, 1.0, RAISED);
            let db = 20.0 * l.max(1e-4).log10();
            let k = ((db + 48.0) / 48.0).clamp(0.0, 1.0);
            let c = if db > -1.0 {
                DANGER
            } else if db > -9.0 {
                ACCENT
            } else {
                OK
            };
            p.rect_filled(Rect::from_min_size(row.min, vec2(row.width() * k, row.height())), 1.0, c);
        }
    }
}
