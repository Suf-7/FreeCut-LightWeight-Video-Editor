//! The timeline: ruler, tracks, clips and every way of dragging them.

use super::*;
use crate::media::PEAKS_PER_SEC;
use eframe::egui::{
    Align2, Color32, CornerRadius, FontId, Mesh, PointerButton, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, pos2,
};

const HEADER: f32 = 118.0;
const RULER: f32 = 26.0;
const TOOLS: f32 = 36.0;
const VIDEO_H: f32 = 58.0;
const AUDIO_H: f32 = 46.0;
const EDGE: f32 = 7.0;

pub struct View {
    /// Points per frame.
    zoom: f32,
    /// First visible frame.
    scroll: f64,
    down: f32,
    pub fit: bool,
    pub blade: bool,
    drag: Option<Drag>,
    /// Where the mouse went down, for reliable hit testing after a fast flick.
    lanes: Rect,
    menu_at: i64,
    menu_clip: Option<Id>,
    menu_track: Option<usize>,
}

impl Default for View {
    fn default() -> Self {
        Self {
            zoom: 4.0,
            scroll: 0.0,
            down: 0.0,
            fit: true,
            blade: false,
            drag: None,
            lanes: Rect::NOTHING,
            menu_at: 0,
            menu_clip: None,
            menu_track: None,
        }
    }
}

enum Drag {
    Seek,
    Move { ids: HashSet<Id>, grab: Id, origin: Arc<Project>, from: Pos2, track: usize },
    Start { ids: HashSet<Id>, grab: Id, origin: Arc<Project>, from: Pos2 },
    End { ids: HashSet<Id>, grab: Id, origin: Arc<Project>, from: Pos2 },
    Fade { id: Id, head: bool },
    Transition { ids: HashSet<Id>, id: Id },
    Box { from: Pos2, had: HashSet<Id> },
    Pan { from: Pos2, scroll: f64, down: f32 },
}

#[derive(PartialEq, Clone, Copy)]
enum Part {
    Body,
    Start,
    End,
    FadeIn,
    FadeOut,
    Transition,
}

fn height(t: &Track) -> f32 {
    if t.kind == TrackKind::Video { VIDEO_H } else { AUDIO_H }
}

/// Track rows from top to bottom: highest video track first, then sound.
fn rows(p: &Project) -> Vec<(usize, f32)> {
    let mut y = 4.0;
    let mut out = vec![];
    let v = p.tracks_of(TrackKind::Video);
    for i in v.into_iter().rev().chain(p.tracks_of(TrackKind::Audio)) {
        if p.tracks[i].kind == TrackKind::Audio
            && out.last().is_some_and(|&(j, _): &(usize, f32)| p.tracks[j].kind == TrackKind::Video)
        {
            y += 6.0;
        }
        out.push((i, y));
        y += height(&p.tracks[i]) + 3.0;
    }
    out
}

impl View {
    fn x(&self, f: f64) -> f32 {
        self.lanes.min.x + ((f - self.scroll) * self.zoom as f64) as f32
    }
    fn frame(&self, x: f32) -> f64 {
        (x - self.lanes.min.x) as f64 / self.zoom as f64 + self.scroll
    }
    fn track(&self, y: f32, p: &Project) -> Option<usize> {
        let y = y - self.lanes.min.y + self.down;
        rows(p).into_iter().find(|&(i, top)| y >= top - 2.0 && y < top + height(&p.tracks[i]) + 1.0).map(|r| r.0)
    }
    /// Frame and track under a point, if it is over the lanes.
    pub fn locate(&self, pos: Pos2, p: &Project) -> Option<(i64, usize)> {
        self.lanes.contains(pos).then(|| (self.frame(pos.x).round().max(0.0) as i64, self.track(pos.y, p).unwrap_or(usize::MAX)))
    }
    pub fn zoom_by(&mut self, k: f32, around: i64) {
        let x = self.x(around as f64).clamp(self.lanes.min.x, self.lanes.max.x);
        self.zoom_at(k, x);
    }
    fn zoom_at(&mut self, k: f32, x: f32) {
        let f = self.frame(x);
        self.zoom = (self.zoom * k).clamp(0.005, 60.0);
        self.scroll = (f - (x - self.lanes.min.x) as f64 / self.zoom as f64).max(0.0);
    }
    /// Closest snap point within reach of any of `edges`, as an offset to apply.
    fn snap(&self, points: &[i64], edges: &[i64]) -> Option<(i64, i64)> {
        let reach = (9.0 / self.zoom as f64).max(0.5) as i64;
        edges
            .iter()
            .flat_map(|&e| {
                let i = points.partition_point(|&p| p < e);
                [i.checked_sub(1), Some(i)].into_iter().flatten().filter_map(|i| points.get(i)).map(move |&p| (p - e, p))
            })
            .filter(|(d, _)| d.abs() <= reach)
            .min_by_key(|(d, _)| d.abs())
    }
}

impl App {
    pub(super) fn timeline(&mut self, ui: &mut egui::Ui) {
        let full = ui.available_rect_before_wrap();
        ui.painter().rect_filled(full, 0.0, BG);
        let tools = Rect::from_min_size(full.min, vec2(full.width(), TOOLS));
        ui.painter().rect_filled(tools, 0.0, PANEL);
        ui.scope_builder(egui::UiBuilder::new().max_rect(tools.shrink2(vec2(8.0, 4.0))), |ui| self.toolbar(ui));
        let ruler = Rect::from_min_max(pos2(full.min.x + HEADER, tools.max.y), pos2(full.max.x, tools.max.y + RULER));
        self.tl.lanes = Rect::from_min_max(pos2(ruler.min.x, ruler.max.y), full.max);

        let len = self.project.duration();
        if self.tl.fit && len > 0 && self.tl.lanes.width() > 50.0 {
            self.tl.zoom = ((self.tl.lanes.width() - 60.0) / len as f32).clamp(0.005, 12.0);
            self.tl.scroll = 0.0;
            self.tl.fit = false;
        }
        self.wheel(ui, full);
        // Keep the playhead in view while playing, unless the user is dragging.
        if self.playing() && self.tl.drag.is_none() {
            let x = self.tl.x(self.playhead as f64);
            if x > self.tl.lanes.max.x - 20.0 || x < self.tl.lanes.min.x {
                self.tl.scroll = (self.playhead as f64 - 20.0 / self.tl.zoom as f64).max(0.0);
            }
        }
        self.draw_ruler(ui, ruler);
        self.headers(ui, Rect::from_min_max(pos2(full.min.x, self.tl.lanes.min.y), pos2(full.min.x + HEADER, full.max.y)));
        self.lanes(ui, ruler);
        ui.advance_cursor_after_rect(full);
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            if icon_button(ui, icon::CURSOR, "Select (V)", !self.tl.blade).clicked() {
                self.tl.blade = false;
            }
            if icon_button(ui, icon::KNIFE, "Blade: click to cut (C)", self.tl.blade).clicked() {
                self.tl.blade = true;
            }
            ui.separator();
            if icon_button(ui, icon::SCISSORS, "Split at playhead (S)", false).clicked() {
                self.split();
            }
            if icon_button(ui, icon::TRASH, "Delete (Del). Hold Shift to close the gap", false).clicked() {
                let shift = ui.input(|i| i.modifiers.shift);
                self.delete(shift || self.cfg.ripple);
            }
            if icon_button(ui, icon::SNOWFLAKE, "Freeze frame", false).clicked() {
                self.freeze();
            }
            if icon_button(ui, icon::FLAG, "Add marker (M)", false).clicked() {
                self.key(K::M, Modifiers::NONE, false);
            }
            ui.separator();
            if icon_button(ui, icon::MAGNET, "Snapping (N)", self.cfg.snap).clicked() {
                self.cfg.snap = !self.cfg.snap;
            }
            if icon_button(ui, icon::ARROWS_IN_LINE_HORIZONTAL, "Ripple: deleting and trimming closes gaps (R)", self.cfg.ripple)
                .clicked()
            {
                self.cfg.ripple = !self.cfg.ripple;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if icon_button(ui, icon::FRAME_CORNERS, "Fit everything (\\)", false).clicked() {
                    self.tl.fit = true;
                }
                if icon_button(ui, icon::MAGNIFYING_GLASS_PLUS, "Zoom in (+)", false).clicked() {
                    self.tl.zoom_by(1.4, self.playhead);
                }
                if icon_button(ui, icon::MAGNIFYING_GLASS_MINUS, "Zoom out (-)", false).clicked() {
                    self.tl.zoom_by(1.0 / 1.4, self.playhead);
                }
            });
        });
    }

    fn wheel(&mut self, ui: &egui::Ui, full: Rect) {
        if !ui.rect_contains_pointer(full) || self.dialog != Dialog::None {
            return;
        }
        let (scroll, zoom, shift, pos) =
            ui.input(|i| (i.smooth_scroll_delta(), i.zoom_delta(), i.modifiers.shift, i.pointer.hover_pos()));
        let Some(pos) = pos else { return };
        if zoom != 1.0 {
            self.tl.zoom_at(zoom, pos.x.max(self.tl.lanes.min.x));
        }
        let content = rows(&self.project).last().map_or(0.0, |&(i, y)| y + height(&self.project.tracks[i]) + 30.0);
        let over = (content - self.tl.lanes.height()).max(0.0);
        if pos.x < self.tl.lanes.min.x && !shift {
            self.tl.down -= scroll.y;
        } else {
            let d = if scroll.x.abs() > scroll.y.abs() { scroll.x } else { scroll.y };
            self.tl.scroll = (self.tl.scroll - (d / self.tl.zoom) as f64).max(0.0);
        }
        self.tl.down = self.tl.down.clamp(0.0, over);
    }

    fn draw_ruler(&mut self, ui: &mut egui::Ui, r: Rect) {
        let p = ui.painter_at(r);
        p.rect_filled(r, 0.0, PANEL);
        let fps = self.project.fps.f64();
        let px_per_sec = self.tl.zoom as f64 * fps;
        // Label spacing: a round number of seconds, or of frames when zoomed right in.
        let step = [1.0, 2.0, 5.0, 10.0, 15.0]
            .map(|f| f / fps)
            .into_iter()
            .chain([1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0, 300.0, 600.0, 1800.0, 3600.0])
            .find(|s| s * px_per_sec >= 74.0)
            .unwrap_or(7200.0);
        let minor = step / 5.0;
        let first = (self.tl.scroll / fps / minor).floor() as i64;
        for i in first.. {
            let t = i as f64 * minor;
            let x = self.tl.x(t * fps);
            if x > r.max.x {
                break;
            }
            if i % 5 == 0 {
                p.vline(x, r.max.y - 9.0..=r.max.y, Stroke::new(1.0, WEAK));
                let f = (t * fps).round() as i64;
                let text = if step < 1.0 {
                    self.project.timecode(f)[3..].to_string()
                } else {
                    let s = t.round() as i64;
                    if s >= 3600 {
                        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
                    } else {
                        format!("{}:{:02}", s / 60, s % 60)
                    }
                };
                p.text(pos2(x + 4.0, r.min.y + 5.0), Align2::LEFT_TOP, text, FontId::proportional(10.5), WEAK);
            } else if minor * px_per_sec > 6.0 {
                p.vline(x, r.max.y - 4.0..=r.max.y, Stroke::new(1.0, HOVER));
            }
        }
        if self.project.range_in.is_some() || self.project.range_out.is_some() {
            let a = self.tl.x(self.project.range_in.unwrap_or(0) as f64);
            let b = self.tl.x(self.project.range_out.unwrap_or(self.project.duration()) as f64);
            p.rect_filled(Rect::from_min_max(pos2(a, r.max.y - 4.0), pos2(b, r.max.y)), 0.0, ACCENT);
        }
        for m in &self.project.markers {
            let x = self.tl.x(m.t as f64);
            let c = Color32::from_rgb(94, 196, 206);
            p.add(Shape::convex_polygon(
                vec![
                    pos2(x - 5.0, r.min.y + 3.0),
                    pos2(x + 5.0, r.min.y + 3.0),
                    pos2(x + 5.0, r.min.y + 10.0),
                    pos2(x, r.min.y + 15.0),
                    pos2(x - 5.0, r.min.y + 10.0),
                ],
                c,
                Stroke::NONE,
            ));
        }
    }

    fn headers(&mut self, ui: &mut egui::Ui, r: Rect) {
        ui.painter().rect_filled(r, 0.0, PANEL);
        let mut change = None;
        ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
            ui.set_clip_rect(r.intersect(ui.clip_rect()));
            for (i, y) in rows(&self.project) {
                let t = &self.project.tracks[i];
                let row = Rect::from_min_size(pos2(r.min.x, r.min.y + y - self.tl.down), vec2(HEADER - 2.0, height(t)));
                ui.painter().rect_filled(row, 0.0, RAISED.gamma_multiply(0.55));
                let video = t.kind == TrackKind::Video;
                let bar = if video { Color32::from_rgb(68, 122, 176) } else { Color32::from_rgb(60, 150, 120) };
                ui.painter().rect_filled(Rect::from_min_size(row.min, vec2(3.0, row.height())), 0.0, bar);
                let area = ui.interact(row, ui.scope_id().with(("track", t.id)), Sense::click());
                area.context_menu(|ui| {
                    if ui.button("Add video track").clicked() {
                        change = Some((i, "add video"));
                    }
                    if ui.button("Add audio track").clicked() {
                        change = Some((i, "add audio"));
                    }
                    if ui.add_enabled(self.project.tracks_of(t.kind).len() > 1, egui::Button::new("Delete track")).clicked() {
                        change = Some((i, "delete"));
                    }
                });
                ui.scope_builder(egui::UiBuilder::new().max_rect(row.shrink2(vec2(9.0, 0.0))), |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.label(egui::RichText::new(self.project.track_name(i)).strong().size(12.0));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let mut b = |ui: &mut egui::Ui, icon: &str, tip: &str, on: bool, what: &'static str| {
                                let text = egui::RichText::new(icon).size(14.0).color(if on { ACCENT } else { WEAK });
                                let b = egui::Button::new(text).frame(false).min_size(vec2(22.0, 22.0));
                                if ui.add(b).on_hover_text(tip).clicked() {
                                    change = Some((i, what));
                                }
                            };
                            b(ui, if t.locked { icon::LOCK } else { icon::LOCK_OPEN }, "Lock", t.locked, "lock");
                            if video {
                                b(ui, if t.muted { icon::EYE_SLASH } else { icon::EYE }, "Show or hide", t.muted, "mute");
                            } else {
                                b(ui, icon::HEADPHONES, "Solo", t.solo, "solo");
                                b(ui, if t.muted { icon::SPEAKER_SLASH } else { icon::SPEAKER_HIGH }, "Mute", t.muted, "mute");
                            }
                        });
                    });
                });
            }
        });
        if let Some((i, what)) = change {
            self.edit(|p| match what {
                "lock" => p.tracks[i].locked ^= true,
                "mute" => p.tracks[i].muted ^= true,
                "solo" => p.tracks[i].solo ^= true,
                "add video" => drop(p.add_track(TrackKind::Video)),
                "add audio" => drop(p.add_track(TrackKind::Audio)),
                _ => drop(p.tracks.remove(i)),
            });
        }
    }

    fn clip_rect(&self, track: usize, c: &Clip) -> Rect {
        let y = rows(&self.project).iter().find(|r| r.0 == track).map_or(0.0, |r| r.1) + self.tl.lanes.min.y - self.tl.down;
        Rect::from_min_max(
            pos2(self.tl.x(c.start as f64), y),
            pos2(self.tl.x(c.end() as f64).max(self.tl.x(c.start as f64) + 2.0), y + height(&self.project.tracks[track])),
        )
    }

    /// Which clip, and which part of it, is under the mouse.
    fn hit(&self, p: Pos2) -> Option<(Id, Part)> {
        let t = self.tl.track(p.y, &self.project)?;
        let track = &self.project.tracks[t];
        // Edges reach slightly outside, but the clip under the mouse wins.
        let near = |c: &&Clip| {
            let r = self.clip_rect(t, c);
            p.x >= r.min.x - 3.0 && p.x <= r.max.x + 3.0
        };
        let c = track
            .clips
            .iter()
            .find(|c| self.clip_rect(t, c).x_range().contains(p.x))
            .or_else(|| track.clips.iter().find(near))?;
        if track.locked {
            return None;
        }
        let r = self.clip_rect(t, c);
        let fade = |f: i64| (f as f32 * self.tl.zoom).min(r.width());
        if r.width() > 36.0 && p.y < r.min.y + 13.0 {
            if (p.x - (r.min.x + fade(c.props.fade_in)).max(r.min.x + 9.0)).abs() < 6.0 {
                return Some((c.id, Part::FadeIn));
            }
            if (p.x - (r.max.x - fade(c.props.fade_out)).min(r.max.x - 9.0)).abs() < 6.0 {
                return Some((c.id, Part::FadeOut));
            }
        }
        if let Some(tr) = c.props.transition
            && (p.x - (r.min.x + fade(tr.dur))).abs() < 5.0
            && fade(tr.dur) > 12.0
        {
            return Some((c.id, Part::Transition));
        }
        let edge = EDGE.min(r.width() / 3.5);
        let part = if p.x < r.min.x + edge {
            Part::Start
        } else if p.x > r.max.x - edge {
            Part::End
        } else {
            Part::Body
        };
        Some((c.id, part))
    }

    fn lanes(&mut self, ui: &mut egui::Ui, ruler: Rect) {
        let lanes = self.tl.lanes;
        let area = ui.interact(ruler.union(lanes), ui.scope_id().with("lanes"), Sense::click_and_drag());
        let p = ui.painter_at(lanes);
        let rows = rows(&self.project);
        for &(i, y) in &rows {
            let t = &self.project.tracks[i];
            let row = Rect::from_min_size(pos2(lanes.min.x, lanes.min.y + y - self.tl.down), vec2(lanes.width(), height(t)));
            p.rect_filled(row, 0.0, PANEL.gamma_multiply(if t.kind == TrackKind::Video { 0.8 } else { 0.65 }));
        }
        for &(i, _) in &rows {
            for c in &self.project.tracks[i].clips.clone() {
                self.draw_clip(&p, i, c);
            }
        }
        if self.project.duration() == 0 && self.project.media.is_empty() {
            p.text(
                lanes.center(),
                Align2::CENTER_CENTER,
                "Your timeline is empty. Import a video, then drag it here",
                FontId::proportional(13.0),
                WEAK,
            );
        }

        let snap_line = self.interact(ui, &area, ruler);
        self.drops(ui, &area, &p);
        if let Some(f) = snap_line {
            p.vline(self.tl.x(f as f64), lanes.y_range(), Stroke::new(1.0, Color32::WHITE));
        }
        if let Some(Drag::Box { from, .. }) = &self.tl.drag
            && let Some(to) = area.interact_pointer_pos()
        {
            p.rect(Rect::from_two_pos(*from, to), 2.0, ACCENT.gamma_multiply(0.12), Stroke::new(1.0, ACCENT), StrokeKind::Inside);
        }

        let x = self.tl.x(self.playhead as f64);
        if x >= lanes.min.x - 1.0 {
            let p = ui.painter_at(ruler.union(lanes));
            p.vline(x, ruler.max.y - 10.0..=lanes.max.y, Stroke::new(1.5, ACCENT));
            let y = ruler.max.y;
            p.add(Shape::convex_polygon(
                vec![
                    pos2(x - 6.0, y - 14.0),
                    pos2(x + 6.0, y - 14.0),
                    pos2(x + 6.0, y - 6.0),
                    pos2(x, y),
                    pos2(x - 6.0, y - 6.0),
                ],
                ACCENT,
                Stroke::NONE,
            ));
        }
        if self.tl.blade
            && let Some(m) = area.hover_pos().filter(|m| lanes.contains(*m))
        {
            p.vline(m.x, lanes.y_range(), Stroke::new(1.0, DANGER));
        }
    }

    /// Mouse handling. Returns a frame to draw a snap line at.
    fn interact(&mut self, ui: &egui::Ui, area: &egui::Response, ruler: Rect) -> Option<i64> {
        let mods = ui.input(|i| i.modifiers);
        let hit = area.hover_pos().filter(|p| self.tl.lanes.contains(*p)).and_then(|p| self.hit(p));
        if self.tl.drag.is_none() && !self.tl.blade {
            match hit {
                Some((_, Part::Start | Part::End | Part::Transition)) => {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal)
                }
                Some((_, Part::FadeIn | Part::FadeOut)) => ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand),
                _ => {}
            }
        }

        if area.secondary_clicked()
            && let Some(p) = area.interact_pointer_pos()
        {
            self.tl.menu_at = self.tl.frame(p.x).max(0.0) as i64;
            self.tl.menu_clip = self.hit(p).map(|h| h.0);
            self.tl.menu_track = self.tl.track(p.y, &self.project);
            if let Some(id) = self.tl.menu_clip.filter(|i| !self.sel.contains(i)) {
                self.sel = self.project.with_linked(&[id].into());
            }
        }
        area.context_menu(|ui| self.clip_menu(ui));

        // Start as soon as the button goes down, so grabbing an edge is exact.
        let press = ui.input(|i| i.pointer.press_origin().filter(|_| i.pointer.any_pressed()));
        if let Some(p) = press.filter(|p| area.is_pointer_button_down_on() && area.rect.contains(*p) && self.tl.drag.is_none()) {
            if ui.input(|i| i.pointer.button_pressed(PointerButton::Middle)) {
                self.tl.drag = Some(Drag::Pan { from: p, scroll: self.tl.scroll, down: self.tl.down });
            } else if ui.input(|i| i.pointer.button_pressed(PointerButton::Primary)) {
                self.press(p, ruler, mods);
            }
        }

        let mut line = None;
        if let Some(p) = area.interact_pointer_pos()
            && self.tl.drag.is_some()
        {
            // Scroll along when dragging past either side.
            if !matches!(self.tl.drag, Some(Drag::Pan { .. })) {
                let past = (p.x - self.tl.lanes.max.x + 12.0).max(0.0) + (p.x - self.tl.lanes.min.x).min(0.0);
                if past != 0.0 && area.dragged() {
                    self.tl.scroll = (self.tl.scroll + (past * 0.25 / self.tl.zoom) as f64).max(0.0);
                    ui.ctx().request_repaint();
                }
            }
            line = self.dragging(p, mods);
        }
        if ui.input(|i| i.key_pressed(K::Escape))
            && let Some(Drag::Move { origin, .. } | Drag::Start { origin, .. } | Drag::End { origin, .. }) = &self.tl.drag
        {
            self.project = origin.clone();
            self.tl.drag = None;
        }
        if !ui.input(|i| i.pointer.any_down()) {
            // A plain click on one of several selected clips narrows the selection to it.
            if let Some(Drag::Move { grab, origin, .. }) = &self.tl.drag
                && Arc::ptr_eq(origin, &self.project)
                && !mods.shift
                && !mods.command
                && !mods.alt
            {
                self.sel = self.project.with_linked(&[*grab].into());
            }
            self.tl.drag = None;
        }
        line
    }

    fn press(&mut self, p: Pos2, ruler: Rect, mods: Modifiers) {
        if ruler.contains(p) {
            self.tl.drag = Some(Drag::Seek);
            return;
        }
        let Some((id, part)) = self.hit(p) else {
            if !mods.shift && !mods.command {
                self.sel.clear();
                self.seek(self.tl.frame(p.x).round() as i64);
            }
            self.tl.drag = Some(Drag::Box { from: p, had: self.sel.clone() });
            return;
        };
        if self.tl.blade {
            let at = self.tl.frame(p.x).round() as i64;
            let only = if mods.shift { None } else { Some([id].into()) };
            self.edit(|pr| pr.split(at, only.as_ref()));
            return;
        }
        // Alt reaches one half of a linked pair.
        let group = if mods.alt { [id].into() } else { self.project.with_linked(&[id].into()) };
        if mods.shift || mods.command {
            if self.sel.contains(&id) {
                self.sel.retain(|i| !group.contains(i));
                return;
            }
            self.sel.extend(&group);
        } else if !self.sel.contains(&id) || mods.alt {
            self.sel = group.clone();
        }
        let origin = self.project.clone();
        self.tl.drag = Some(match part {
            Part::Body => Drag::Move {
                ids: self.sel.clone(),
                grab: id,
                origin,
                from: p,
                track: self.tl.track(p.y, &self.project).unwrap_or(0),
            },
            Part::Start => Drag::Start { ids: group, grab: id, origin, from: p },
            Part::End => Drag::End { ids: group, grab: id, origin, from: p },
            Part::FadeIn => Drag::Fade { id, head: true },
            Part::FadeOut => Drag::Fade { id, head: false },
            Part::Transition => Drag::Transition { ids: group, id },
        });
    }

    fn dragging(&mut self, p: Pos2, mods: Modifiers) -> Option<i64> {
        let snapping = self.cfg.snap && !mods.command;
        let at = self.tl.frame(p.x);
        let zoom = self.tl.zoom;
        // Taken out while in use, so the project can be edited freely.
        let drag = self.tl.drag.take()?;
        let mut line = None;
        let snap = |app: &Self, origin: &Project, skip: &HashSet<Id>, edges: &[i64]| {
            let mut pts = origin.snap_points(skip);
            pts.push(app.playhead);
            pts.sort_unstable();
            app.tl.snap(&pts, edges)
        };
        match &drag {
            Drag::Seek => {
                let mut f = at.round().max(0.0) as i64;
                if snapping && let Some((d, _)) = self.tl.snap(&self.project.snap_points(&HashSet::new()), &[f]) {
                    f += d;
                }
                if f != self.playhead {
                    if self.playing() {
                        self.stop();
                    }
                    self.playhead = f;
                }
            }
            Drag::Move { ids, origin, from, track, .. } => {
                let d = p - *from;
                if d.length() < 4.0 && Arc::ptr_eq(origin, &self.project) {
                    self.tl.drag = Some(drag);
                    return None;
                }
                let mut by = (d.x / zoom).round() as i64;
                if d.x.abs() < 4.0 {
                    by = 0;
                }
                if snapping {
                    let edges: Vec<i64> =
                        ids.iter().filter_map(|&i| origin.clip(i)).flat_map(|c| [c.start + by, c.end() + by]).collect();
                    if let Some((s, l)) = snap(self, origin, ids, &edges) {
                        by += s;
                        line = Some(l);
                    }
                }
                // Tracks count upwards for video and downwards for sound.
                let kind = origin.tracks[*track].kind;
                let to = self.tl.track(p.y, origin).filter(|&t| origin.tracks[t].kind == kind).unwrap_or(*track);
                let mut new = (**origin).clone();
                new.move_clips(ids, by, to as i32 - *track as i32);
                self.project = Arc::new(new);
            }
            Drag::Start { ids, grab, origin, from } | Drag::End { ids, grab, origin, from } => {
                let head = matches!(drag, Drag::Start { .. });
                let Some(c) = origin.clip(*grab) else { return None };
                let mut by = ((p.x - from.x) / zoom).round() as i64;
                let edge = if head { c.start } else { c.end() } + by;
                if snapping && let Some((s, l)) = snap(self, origin, ids, &[edge]) {
                    by += s;
                    line = Some(l);
                }
                let mut new = (**origin).clone();
                if head {
                    new.trim_start(ids, by, self.cfg.ripple);
                } else {
                    new.trim_end(ids, by, self.cfg.ripple);
                }
                self.project = Arc::new(new);
            }
            Drag::Fade { id, head } => {
                let (id, head) = (*id, *head);
                self.edit(|pr| {
                    if let Some(c) = pr.clip_mut(id) {
                        if head {
                            c.props.fade_in = ((at - c.start as f64).round() as i64).clamp(0, c.dur - c.props.fade_out);
                        } else {
                            c.props.fade_out = ((c.end() as f64 - at).round() as i64).clamp(0, c.dur - c.props.fade_in);
                        }
                    }
                });
            }
            Drag::Transition { ids, id } => {
                let start = self.project.clip(*id).map_or(0, |c| c.start);
                let len = ((at - start as f64).round() as i64).max(1);
                self.edit(|pr| {
                    for i in ids {
                        if let Some(c) = pr.clip_mut(*i)
                            && let Some(t) = &mut c.props.transition
                        {
                            t.dur = len.min(c.dur);
                        }
                    }
                });
            }
            Drag::Box { from, had } => {
                let r = Rect::from_two_pos(*from, p);
                if r.width().max(r.height()) > 4.0 {
                    let mut hit = had.clone();
                    for (i, t) in self.project.tracks.iter().enumerate().filter(|(_, t)| !t.locked) {
                        hit.extend(t.clips.iter().filter(|c| self.clip_rect(i, c).intersects(r)).map(|c| c.id));
                    }
                    self.sel = hit;
                }
            }
            Drag::Pan { from, scroll, down } => {
                self.tl.scroll = (scroll - ((p.x - from.x) / zoom) as f64).max(0.0);
                self.tl.down = (down - (p.y - from.y)).max(0.0);
            }
        }
        self.tl.drag = Some(drag);
        line
    }

    fn clip_menu(&mut self, ui: &mut egui::Ui) {
        ui.set_min_width(190.0);
        let at = self.tl.menu_at;
        if let Some(id) = self.tl.menu_clip {
            let Some(c) = self.project.clip(id).cloned() else { return };
            if ui.button("Split here").clicked() {
                self.edit(|p| p.split(at, Some(&[id].into())));
            }
            if ui.button("Copy").clicked() {
                self.copy();
            }
            if ui.add_enabled(self.attributes.is_some(), egui::Button::new("Paste attributes")).clicked() {
                self.paste_attributes();
            }
            if ui.button("Duplicate").clicked() {
                self.duplicate();
            }
            ui.menu_button("Speed", |ui| {
                for s in [0.25, 0.5, 0.75, 1.0, 1.25, 1.5, 2.0, 4.0] {
                    if ui.selectable_label(c.speed == s, format!("{s}×")).clicked() {
                        let (sel, ripple) = (self.sel.clone(), true);
                        self.edit(|p| p.set_speed(&sel, s, ripple));
                    }
                }
            });
            if c.link.is_some() {
                if ui.button("Unlink sound and picture").clicked() {
                    self.unlink();
                }
            } else if self.sel.len() > 1 && ui.button("Link clips").clicked() {
                self.link();
            }
            if c.props.transition.is_some() && ui.button("Remove transition").clicked() {
                let ids = self.project.with_linked(&self.sel);
                self.edit(|p| ids.iter().for_each(|&i| p.clip_mut(i).into_iter().for_each(|c| c.props.transition = None)));
            }
            ui.separator();
            if ui.button("Delete").clicked() {
                self.delete(false);
            }
            if ui.button("Delete and close gap").clicked() {
                self.delete(true);
            }
            return;
        }
        if let Some(t) = self.tl.menu_track {
            let clips = &self.project.tracks[t].clips;
            let next = clips.iter().find(|c| c.start > at).map(|c| c.start);
            let prev = clips.iter().rev().find(|c| c.end() <= at).map_or(0, Clip::end);
            if let Some(next) = next
                && ui.button("Close gap").clicked()
            {
                self.edit(|p| p.close_gap(prev, next));
            }
        }
        if ui.add_enabled(!self.clipboard.is_empty(), egui::Button::new("Paste here")).clicked() {
            self.playhead = at;
            self.paste();
        }
        if ui.button("Add video track").clicked() {
            self.edit(|p| p.add_track(TrackKind::Video));
        }
        if ui.button("Add audio track").clicked() {
            self.edit(|p| p.add_track(TrackKind::Audio));
        }
    }

    /// Things dragged in from the library.
    fn drops(&mut self, ui: &egui::Ui, area: &egui::Response, painter: &egui::Painter) {
        let Some(m) = ui.ctx().pointer_latest_pos().filter(|m| self.tl.lanes.contains(*m)) else { return };
        let Some(item) = area.dnd_hover_payload::<DragItem>().or_else(|| area.dnd_release_payload::<DragItem>()) else { return };
        let released = ui.input(|i| i.pointer.any_released());
        let track = self.tl.track(m.y, &self.project);
        let mut at = self.tl.frame(m.x).round().max(0.0) as i64;
        let len = match &*item {
            DragItem::Media(id) => self
                .project
                .media(*id)
                .map_or(0, |m| if m.duration > 0.0 { self.project.frames(m.duration) } else { self.project.frames(4.0) }),
            DragItem::Generator(..) => self.project.frames(3.0),
            DragItem::Transition(kind) => {
                // Lands on the cut nearest the mouse.
                let near = track.and_then(|t| {
                    self.project.tracks[t].clips.iter().min_by_key(|c| (c.start - at).abs()).map(|c| (t, c.clone()))
                });
                if let Some((t, c)) = near {
                    let r = self.clip_rect(t, &c);
                    let w = (self.project.frames(0.6) as f32 * self.tl.zoom).clamp(10.0, r.width().max(10.0));
                    painter.rect_filled(Rect::from_min_size(r.min, vec2(w, r.height())), 3.0, ACCENT.gamma_multiply(0.6));
                    if released {
                        self.set_transition(&[c.id], *kind);
                        self.sel = [c.id].into();
                    }
                }
                return;
            }
        };
        if self.project.duration() == 0 {
            at = 0;
        } else if self.cfg.snap {
            let mut pts = self.project.snap_points(&HashSet::new());
            pts.push(self.playhead);
            pts.sort_unstable();
            if let Some((d, _)) = self.tl.snap(&pts, &[at, at + len]) {
                at = (at + d).max(0);
            }
        }
        if let Some((_, y)) = track.and_then(|t| rows(&self.project).into_iter().find(|r| r.0 == t)) {
            let h = height(&self.project.tracks[track.unwrap()]);
            let r = Rect::from_min_size(
                pos2(self.tl.x(at as f64), self.tl.lanes.min.y + y - self.tl.down),
                vec2((len as f32 * self.tl.zoom).max(4.0), h),
            );
            painter.rect(r, 4.0, ACCENT.gamma_multiply(0.25), Stroke::new(1.5, ACCENT), StrokeKind::Inside);
        }
        if released {
            match &*item {
                DragItem::Media(id) => {
                    self.drop_at = at;
                    self.place_next(*id, track.unwrap_or(usize::MAX));
                }
                DragItem::Generator(name, content) => self.add_generator(name, content.clone(), Some(at)),
                DragItem::Transition(_) => {}
            }
        }
    }

    // ---- Drawing clips ----

    fn draw_clip(&mut self, p: &egui::Painter, track: usize, c: &Clip) {
        let r = self.clip_rect(track, c);
        let view = p.clip_rect();
        if r.max.x < view.min.x || r.min.x > view.max.x || r.max.y < view.min.y || r.min.y > view.max.y {
            return;
        }
        let project = self.project.clone();
        let t = &project.tracks[track];
        let audio = t.kind == TrackKind::Audio;
        let selected = self.sel.contains(&c.id);
        let off = t.muted || (audio && !t.solo && self.project.tracks.iter().any(|t| t.solo));
        let mut fill = clip_color(&c.content, audio);
        if let Content::Solid(s) = c.content {
            fill = Color32::from_rgb(s[0], s[1], s[2]);
        }
        if off {
            fill = fill.gamma_multiply(0.45);
        }
        let round = CornerRadius::same(if r.width() > 10.0 { 4 } else { 0 });
        p.rect_filled(r, round, fill);
        let inner = p.with_clip_rect(r.shrink(1.0).intersect(view));
        let title_h = 16.0;
        if audio {
            self.draw_wave(&inner, c, Rect::from_min_max(pos2(r.min.x, r.min.y + title_h - 2.0), r.max), off);
        } else if let Content::Media(m) = c.content {
            self.draw_strip(&inner, c, m, Rect::from_min_max(pos2(r.min.x, r.min.y + title_h), r.max));
        }
        if t.locked {
            let mut x = r.min.x.max(view.min.x) - r.height();
            while x < r.max.x.min(view.max.x) {
                inner.line_segment(
                    [pos2(x, r.max.y), pos2(x + r.height(), r.min.y)],
                    Stroke::new(1.0, Color32::from_black_alpha(90)),
                );
                x += 9.0;
            }
        }

        if let Some(tr) = c.props.transition {
            let w = (tr.dur as f32 * self.tl.zoom).min(r.width());
            let b = Rect::from_min_size(r.min, vec2(w, r.height()));
            inner.rect_filled(b, 0.0, Color32::from_black_alpha(120));
            let line = Stroke::new(1.5, ACCENT);
            inner.line_segment([b.left_bottom(), b.right_top()], line);
            inner.vline(b.max.x, b.y_range(), line);
        }
        for (f, head) in [(c.props.fade_in, true), (c.props.fade_out, false)] {
            let w = (f as f32 * self.tl.zoom).min(r.width());
            if w > 1.0 {
                let (edge, tip) = if head { (r.min.x, r.min.x + w) } else { (r.max.x, r.max.x - w) };
                inner.add(Shape::convex_polygon(
                    vec![pos2(edge, r.min.y), pos2(tip, r.min.y), pos2(edge, r.max.y)],
                    Color32::from_black_alpha(130),
                    Stroke::NONE,
                ));
            }
        }
        if r.width() > 26.0 {
            let mut name = format!("{} {}", content_icon(&c.content, audio), c.name);
            if let Content::Text(s) = &c.content {
                name = format!("{} {}", icon::TEXT_T, s.text.replace('\n', " "));
            }
            if c.speed != 1.0 {
                name += &format!("  {}×", (c.speed * 100.0).round() / 100.0);
            }
            let missing = c.media().is_some_and(|m| self.project.media(m).is_none_or(|m| !self.lib.exists(m)));
            if missing {
                name = format!("{} Missing: {}", icon::WARNING, c.name);
            }
            // Keep the name in view when the clip starts off screen, and clear of the fade handle.
            let x = r.min.x.max(view.min.x)
                + if selected && r.min.x >= view.min.x { 17.0 } else { 6.0 }
                + c.props.transition.map_or(0.0, |t| {
                    if r.min.x >= view.min.x { (t.dur as f32 * self.tl.zoom).min(r.width() * 0.6) } else { 0.0 }
                });
            inner.text(
                pos2(x, r.min.y + 1.0),
                Align2::LEFT_TOP,
                name,
                FontId::proportional(11.0),
                if missing { DANGER } else { Color32::from_white_alpha(230) },
            );
        }
        // Keyframes along the bottom.
        let mut keys: Vec<i64> =
            c.props.anims().iter().flat_map(|a| a.keys.iter().map(|k| k.t)).filter(|&t| t >= 0 && t < c.dur).collect();
        keys.sort_unstable();
        keys.dedup();
        for k in keys {
            let o = pos2(self.tl.x((c.start + k) as f64), r.max.y - 6.0);
            inner.add(Shape::convex_polygon(
                vec![o + vec2(0.0, -4.0), o + vec2(4.0, 0.0), o + vec2(0.0, 4.0), o + vec2(-4.0, 0.0)],
                Color32::WHITE,
                Stroke::new(1.0, Color32::BLACK),
            ));
        }
        if selected {
            p.rect_stroke(r, round, Stroke::new(2.0, ACCENT), StrokeKind::Inside);
            if r.width() > 36.0 && !t.locked {
                for x in [
                    (r.min.x + c.props.fade_in as f32 * self.tl.zoom).max(r.min.x + 9.0),
                    (r.max.x - c.props.fade_out as f32 * self.tl.zoom).min(r.max.x - 9.0),
                ] {
                    inner.circle(pos2(x, r.min.y + 7.0), 4.0, Color32::WHITE, Stroke::new(1.0, Color32::BLACK));
                }
            }
        } else {
            p.rect_stroke(r, round, Stroke::new(1.0, Color32::from_black_alpha(150)), StrokeKind::Inside);
        }
    }

    fn draw_strip(&mut self, p: &egui::Painter, c: &Clip, m: Id, r: Rect) {
        let Some(tex) = self.strip_texture(m) else { return };
        let Some(s) = self.lib.strip(m) else { return };
        let w = r.height() * s.w as f32 / s.h as f32;
        let view = p.clip_rect();
        let mut mesh = Mesh::with_texture(tex);
        let spf = self.project.fps.spf();
        let mut i = ((view.min.x - r.min.x) / w).floor().max(0.0);
        loop {
            let x = r.min.x + i * w;
            if x >= r.max.x || x > view.max.x {
                break;
            }
            // Show the picture from the middle of the space it covers.
            let f = ((x + w / 2.0 - r.min.x) / self.tl.zoom) as f64;
            let n = (((c.src_in + f * spf * c.speed) / s.every) as u32).min(s.count - 1);
            let (v0, v1) = (n as f32 / s.count as f32, (n + 1) as f32 / s.count as f32);
            mesh.add_rect_with_uv(
                Rect::from_min_size(pos2(x, r.min.y), vec2(w, r.height())),
                Rect::from_min_max(pos2(0.0, v0), pos2(1.0, v1)),
                Color32::from_gray(215),
            );
            i += 1.0;
        }
        p.add(Shape::mesh(mesh));
    }

    pub(super) fn strip_texture(&mut self, m: Id) -> Option<egui::TextureId> {
        if let Some(t) = self.strips.get(&m) {
            return Some(t.id());
        }
        let s = self.lib.strip(m)?;
        let img = egui::ColorImage::from_rgba_unmultiplied([s.w as usize, (s.h * s.count) as usize], &s.rgba);
        let t = self.ctx.load_texture(format!("strip{m}"), img, egui::TextureOptions::LINEAR);
        let id = t.id();
        self.strips.insert(m, t);
        Some(id)
    }

    fn draw_wave(&self, p: &egui::Painter, c: &Clip, r: Rect, off: bool) {
        let Some(peaks) = c.media().and_then(|m| self.lib.peaks(m)) else { return };
        let view = p.clip_rect();
        let col = Color32::from_rgb(146, 222, 190).gamma_multiply(if off { 0.4 } else { 0.9 });
        let per_px = self.project.fps.spf() * c.speed * PEAKS_PER_SEC as f64 / self.tl.zoom as f64;
        let mut mesh = Mesh::default();
        let mid = r.center().y;
        let mut x = r.min.x.max(view.min.x).floor();
        while x < r.max.x.min(view.max.x) {
            let a = c.src_in * PEAKS_PER_SEC as f64 + (x - r.min.x) as f64 * per_px;
            let (i, j) = (a.max(0.0) as usize, (a + per_px * 2.0).max(0.0).ceil() as usize);
            if i < peaks.len() {
                let v = peaks[i..j.clamp(i + 1, peaks.len())].iter().copied().max().unwrap_or(0) as f32 / 255.0;
                let gain = 10f32.powf(c.props.gain_db.at(((x - r.min.x) / self.tl.zoom) as f64) / 20.0);
                let h = ((v * gain).min(1.0).sqrt() * r.height() * 0.46).max(0.5);
                mesh.add_colored_rect(Rect::from_min_max(pos2(x, mid - h), pos2(x + 1.5, mid + h)), col);
            }
            x += 2.0;
        }
        p.add(Shape::mesh(mesh));
    }
}
