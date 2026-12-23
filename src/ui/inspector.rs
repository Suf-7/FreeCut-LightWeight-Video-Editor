//! The right-hand panel: every setting of the selected clip, or of the project.

use super::*;
use eframe::egui::{Color32, Slider};
use std::ops::RangeInclusive;

/// Copy to `to` whatever differs between `old` and `new`, so an edit reaches the whole selection
/// without flattening their other differences.
fn spread(old: &Props, new: &Props, to: &mut Props) {
    macro_rules! each {
        ($($($f:ident).+),*) => { $( if old.$($f).+ != new.$($f).+ { to.$($f).+ = new.$($f).+.clone(); } )* };
    }
    each!(
        x,
        y,
        scale,
        rotation,
        opacity,
        fit,
        flip_h,
        flip_v,
        crop,
        blend,
        blur_bg,
        gain_db,
        denoise,
        keep_pitch,
        fade_in,
        fade_out,
        grade.exposure,
        grade.contrast,
        grade.highlights,
        grade.shadows,
        grade.temperature,
        grade.tint,
        grade.saturation,
        grade.fade,
        grade.lut,
        grade.lut_mix,
        fx.blur,
        fx.sharpen,
        fx.vignette,
        fx.chroma,
        fx.chroma_color,
        fx.chroma_tolerance,
        fx.chroma_softness,
        transition
    );
}

/// A labelled slider. Double-click the label to reset.
fn row(ui: &mut egui::Ui, label: &str, v: &mut f32, range: RangeInclusive<f32>, reset: f32, suffix: &str, decimals: usize) {
    ui.horizontal(|ui| {
        name(ui, label, || *v = reset);
        slider(ui, v, range, suffix, decimals);
    });
}

fn name(ui: &mut egui::Ui, label: &str, reset: impl FnOnce()) {
    let left = egui::Layout::left_to_right(egui::Align::Center);
    let l = ui
        .allocate_ui_with_layout(vec2(82.0, 24.0), left, |ui| {
            ui.set_min_width(82.0);
            ui.add(egui::Label::new(egui::RichText::new(label).color(WEAK)).truncate().sense(egui::Sense::click()))
        })
        .inner;
    if l.on_hover_text("Double-click to reset").double_clicked() {
        reset();
    }
}

fn slider(ui: &mut egui::Ui, v: &mut f32, range: RangeInclusive<f32>, suffix: &str, decimals: usize) {
    value_slider(ui, v, range, suffix, decimals, 0.0);
}

/// Slider with a value box of fixed width, so rows line up. `spare` is kept free on the right.
fn value_slider(ui: &mut egui::Ui, v: &mut f32, range: RangeInclusive<f32>, suffix: &str, decimals: usize, spare: f32) {
    const BOX: f32 = 62.0;
    ui.spacing_mut().slider_width = (ui.available_width() - BOX - 8.0 - spare).max(30.0);
    let speed = (range.end() - range.start()) / 400.0;
    ui.add(Slider::new(v, range).show_value(false).clamping(egui::SliderClamping::Never));
    ui.add_sized([BOX, 22.0], egui::DragValue::new(v).suffix(suffix).max_decimals(decimals).speed(speed));
}

#[allow(clippy::too_many_arguments)]
/// A slider with keyframe controls. `k` converts the stored value to the one shown.
fn animated(
    ui: &mut egui::Ui,
    label: &str,
    a: &mut Anim,
    t: i64,
    k: f32,
    range: RangeInclusive<f32>,
    reset: f32,
    suffix: &str,
    seek: &mut Option<i64>,
) {
    ui.horizontal(|ui| {
        name(ui, label, || *a = Anim::new(reset / k));
        let old = a.at(t as f64) * k;
        let mut v = old;
        value_slider(ui, &mut v, range, suffix, 1, if a.keys.is_empty() { 22.0 } else { 52.0 });
        if v != old {
            a.set(t, v / k);
        }
        ui.spacing_mut().item_spacing.x = 0.0;
        let small = |i: &str, c: Color32| egui::Button::new(egui::RichText::new(i).color(c).size(13.0)).frame(false);
        if !a.keys.is_empty() && ui.add(small(icon::CARET_LEFT, WEAK)).on_hover_text("Previous keyframe").clicked() {
            *seek = a.keys.iter().rev().find(|k| k.t < t).map(|k| k.t);
        }
        let on = a.key_at(t);
        let c = if on.is_some() {
            ACCENT
        } else if a.keys.is_empty() {
            WEAK
        } else {
            TEXT
        };
        let b = ui.add(small(icon::DIAMOND, c)).on_hover_text(if on.is_some() {
            "Remove keyframe"
        } else {
            "Add a keyframe here to animate"
        });
        if b.clicked() {
            match on {
                Some(i) => a.remove_key(i),
                None => a.set_key(t, v / k),
            }
        }
        if let Some(i) = on {
            b.context_menu(|ui| {
                for (e, n) in [(Ease::Smooth, "Smooth"), (Ease::Linear, "Linear"), (Ease::Hold, "Hold")] {
                    ui.radio_value(&mut a.keys[i].ease, e, n);
                }
            });
        }
        if !a.keys.is_empty() && ui.add(small(icon::CARET_RIGHT, WEAK)).on_hover_text("Next keyframe").clicked() {
            *seek = a.keys.iter().find(|k| k.t > t).map(|k| k.t);
        }
    });
}

fn color(ui: &mut egui::Ui, label: &str, c: &mut [u8; 4]) {
    ui.horizontal(|ui| {
        name(ui, label, || {});
        ui.color_edit_button_srgba_unmultiplied(c);
    });
}

fn section(ui: &mut egui::Ui, title: &str, open: bool, add: impl FnOnce(&mut egui::Ui)) {
    egui::CollapsingHeader::new(egui::RichText::new(title).strong()).default_open(open).show_unindented(ui, |ui| {
        add(ui);
        ui.add_space(6.0);
    });
    ui.separator();
}

fn choice<T: PartialEq + Copy>(ui: &mut egui::Ui, id: &str, label: &str, v: &mut T, all: &[T], text: impl Fn(T) -> &'static str) {
    ui.horizontal(|ui| {
        name(ui, label, || {});
        egui::ComboBox::from_id_salt(id).width(ui.available_width() - 4.0).selected_text(text(*v)).show_ui(ui, |ui| {
            for &o in all {
                ui.selectable_value(v, o, text(o));
            }
        });
    });
}

impl App {
    pub(super) fn inspector(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
            // Room for the scroll bar.
            ui.set_max_width(ui.available_width() - 6.0);
            match self.primary().cloned() {
                Some(c) => self.clip_inspector(ui, c),
                None => self.project_inspector(ui),
            }
        });
    }

    fn project_inspector(&mut self, ui: &mut egui::Ui) {
        ui.heading("Project");
        ui.add_space(4.0);
        heading(ui, "FRAME SIZE");
        for (n, w, h) in dialogs::SIZES {
            let on = (self.project.width, self.project.height) == (w, h);
            if ui.selectable_label(on, format!("{n}   {w} × {h}")).clicked() {
                self.edit(|p| (p.width, p.height) = (w, h));
            }
        }
        let (mut w, mut h) = (self.project.width, self.project.height);
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new("Custom").color(WEAK));
            ui.add(egui::DragValue::new(&mut w).range(64..=7680).speed(2));
            ui.label("×");
            ui.add(egui::DragValue::new(&mut h).range(64..=7680).speed(2));
        });
        if (w, h) != (self.project.width, self.project.height) {
            self.edit(|p| (p.width, p.height) = (w, h));
        }
        ui.add_space(4.0);
        heading(ui, "FRAME RATE");
        let mut fps = self.project.fps;
        egui::ComboBox::from_id_salt("fps").selected_text(format!("{} fps", fps.label())).show_ui(ui, |ui| {
            for f in FPS_PRESETS {
                ui.selectable_value(&mut fps, f, format!("{} fps", f.label()));
            }
        });
        if fps != self.project.fps {
            let secs = self.project.secs(self.playhead);
            self.edit(|p| p.set_fps(fps));
            self.playhead = self.project.frames(secs);
            self.tl.fit = true;
        }
        ui.add_space(4.0);
        heading(ui, "BACKGROUND");
        let mut bg = self.project.background;
        ui.color_edit_button_srgb(&mut bg);
        if bg != self.project.background {
            self.edit(|p| p.background = bg);
        }
        ui.add_space(12.0);
        ui.label(egui::RichText::new("Select a clip to change its settings").color(WEAK));
    }

    fn clip_inspector(&mut self, ui: &mut egui::Ui, mut c: Clip) {
        let before = c.clone();
        let audio = self.project.track_of(c.id).is_some_and(|t| self.project.tracks[t].kind == TrackKind::Audio);
        let t = (self.playhead - c.start).clamp(0, c.dur - 1);
        let mut seek = None;
        let mut speed = c.speed;

        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(content_icon(&c.content, audio)).size(16.0).color(ACCENT));
            ui.add(egui::Label::new(egui::RichText::new(&c.name).strong()).truncate());
        });
        let n = self.sel.len();
        if n > 1 && !(n == 2 && c.link.is_some()) {
            ui.label(egui::RichText::new(format!("{n} clips selected. Changes apply to all of them")).color(WEAK).small());
        }
        ui.separator();

        let props = &mut c.props;
        if audio {
            self.sound_section(ui, props, t, &mut seek, &before);
        } else {
            if let Content::Text(s) = &mut c.content {
                self.text_section(ui, s);
            }
            if let Content::Solid(rgb) = &mut c.content {
                section(ui, "Colour", true, |ui| {
                    ui.color_edit_button_srgb(rgb);
                });
            }
            if !matches!(before.content, Content::Adjustment) {
                section(ui, "Position and size", true, |ui| {
                    animated(ui, "Scale", &mut props.scale, t, 100.0, 1.0..=300.0, 100.0, "%", &mut seek);
                    animated(ui, "Horizontal", &mut props.x, t, self.project.width as f32, -1000.0..=1000.0, 0.0, "", &mut seek);
                    animated(ui, "Vertical", &mut props.y, t, self.project.height as f32, -1000.0..=1000.0, 0.0, "", &mut seek);
                    animated(ui, "Rotation", &mut props.rotation, t, 1.0, -180.0..=180.0, 0.0, "°", &mut seek);
                    animated(ui, "Opacity", &mut props.opacity, t, 100.0, 0.0..=100.0, 100.0, "%", &mut seek);
                    if before.media().is_some() {
                        ui.horizontal(|ui| {
                            name(ui, "Frame", || {});
                            for (f, n, tip) in [
                                (Fit::Fit, "Fit", "Show the whole picture"),
                                (Fit::Fill, "Fill", "Cover the canvas, cutting off the edges"),
                                (Fit::Stretch, "Stretch", "Ignore the picture's shape"),
                            ] {
                                ui.selectable_value(&mut props.fit, f, n).on_hover_text(tip);
                            }
                        });
                        ui.horizontal(|ui| {
                            name(ui, "Flip", || {});
                            if icon_button(ui, icon::FLIP_HORIZONTAL, "Mirror", props.flip_h).clicked() {
                                props.flip_h ^= true;
                            }
                            if icon_button(ui, icon::FLIP_VERTICAL, "Upside down", props.flip_v).clicked() {
                                props.flip_v ^= true;
                            }
                        });
                        ui.checkbox(&mut props.blur_bg, "Fill empty space with a blurred copy");
                    }
                });
            }
            if before.media().is_some() {
                section(ui, "Crop", false, |ui| {
                    for (i, n) in ["Left", "Top", "Right", "Bottom"].into_iter().enumerate() {
                        let mut v = props.crop[i] * 100.0;
                        row(ui, n, &mut v, 0.0..=95.0, 0.0, "%", 1);
                        props.crop[i] = (v / 100.0).clamp(0.0, 0.98);
                    }
                });
            }
            if !matches!(before.content, Content::Text(_)) {
                section(ui, "Colour grading", true, |ui| grade_ui(ui, &mut props.grade));
                section(ui, "Effects", false, |ui| effects_ui(ui, &mut props.fx, before.media().is_some()));
            }
        }
        if before.media().is_some_and(|m| self.project.media(m).is_some_and(|m| m.kind != MediaKind::Image)) {
            section(ui, "Speed", true, |ui| {
                ui.horizontal(|ui| {
                    name(ui, "Speed", || speed = 1.0);
                    let mut v = speed as f32;
                    ui.spacing_mut().slider_width = (ui.available_width() - 70.0).max(30.0);
                    ui.add(Slider::new(&mut v, 0.1..=8.0).logarithmic(true).show_value(false));
                    ui.add_sized(
                        [62.0, 22.0],
                        egui::DragValue::new(&mut v).range(0.1..=16.0).speed(0.01).suffix("×").max_decimals(2),
                    );
                    if (v - speed as f32).abs() > 1e-4 {
                        speed = (v as f64 * 100.0).round() / 100.0;
                    }
                });
                ui.horizontal(|ui| {
                    for s in [0.5, 1.0, 1.5, 2.0, 4.0] {
                        if ui.selectable_label(speed == s, format!("{s}×")).clicked() {
                            speed = s;
                        }
                    }
                });
                if audio {
                    ui.checkbox(&mut c.props.keep_pitch, "Keep the voice's pitch");
                }
            });
        }
        let props = &mut c.props;
        section(ui, "Fades and transition", true, |ui| {
            let fps = self.project.fps.f64() as f32;
            for (n, f) in [("Fade in", &mut props.fade_in), ("Fade out", &mut props.fade_out)] {
                let mut s = *f as f32 / fps;
                row(ui, n, &mut s, 0.0..=3.0, 0.0, " s", 2);
                *f = ((s * fps).round() as i64).clamp(0, before.dur);
            }
            let mut kind = props.transition.map(|t| t.kind);
            ui.horizontal(|ui| {
                name(ui, "Transition", || {});
                egui::ComboBox::from_id_salt("transition")
                    .width(ui.available_width() - 4.0)
                    .selected_text(kind.map_or("None", TransKind::label))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut kind, None, "None");
                        for &k in TransKind::ALL {
                            ui.selectable_value(&mut kind, Some(k), k.label());
                        }
                    });
            });
            let usual = self.project.frames(0.6).clamp(1, before.dur);
            props.transition = kind.map(|kind| Transition { kind, dur: props.transition.map_or(usual, |t| t.dur) });
            if let Some(tr) = &mut props.transition {
                let mut s = tr.dur as f32 / fps;
                row(ui, "Length", &mut s, 0.1..=3.0, 0.6, " s", 2);
                tr.dur = ((s * fps).round() as i64).clamp(1, before.dur);
            }
        });

        if let Some(k) = seek {
            self.seek(before.start + k);
        }
        if speed != before.speed {
            let (sel, ripple) = (self.sel.clone(), true);
            self.edit(|p| p.set_speed(&sel, speed, ripple));
        } else if c != before {
            let sel = self.sel.clone();
            self.edit(|p| {
                if let Some(x) = p.clip_mut(c.id) {
                    *x = c.clone();
                }
                for id in sel.into_iter().filter(|&i| i != c.id) {
                    if let Some(o) = p.clip_mut(id) {
                        spread(&before.props, &c.props, &mut o.props);
                        o.props.fade_in = o.props.fade_in.min(o.dur);
                        o.props.fade_out = o.props.fade_out.min(o.dur);
                        if let (Content::Text(a), Content::Text(b), Content::Text(s)) =
                            (&before.content, &c.content, &mut o.content)
                            && a.text == b.text
                        {
                            // Restyle every selected caption, keeping its words.
                            **s = TextStyle { text: s.text.clone(), ..(**b).clone() };
                        }
                    }
                }
            });
        }
    }

    fn sound_section(&mut self, ui: &mut egui::Ui, props: &mut Props, t: i64, seek: &mut Option<i64>, clip: &Clip) {
        section(ui, "Sound", true, |ui| {
            animated(ui, "Volume", &mut props.gain_db, t, 1.0, -40.0..=12.0, 0.0, " dB", seek);
            ui.horizontal(|ui| {
                if ui
                    .button("Normalise")
                    .on_hover_text("Raise or lower the volume so the loudest moment is just below the limit")
                    .clicked()
                    && let Some(p) = clip.media().and_then(|m| self.lib.peaks(m))
                {
                    let per = crate::media::PEAKS_PER_SEC as f64;
                    let a = ((clip.src_in * per) as usize).min(p.len());
                    let b = (((clip.src_in + self.project.secs(clip.dur) * clip.speed) * per) as usize).clamp(a, p.len());
                    let top = p[a..b].iter().copied().max().unwrap_or(0) as f32 / 255.0;
                    if top > 0.003 {
                        props.gain_db = Anim::new((20.0 * (0.89 / top).log10()).clamp(-24.0, 24.0));
                    }
                }
                if ui.button("Mute").clicked() {
                    props.gain_db = Anim::new(-60.0);
                }
            });
            ui.checkbox(&mut props.denoise, "Reduce background noise");
        });
    }

    fn text_section(&mut self, ui: &mut egui::Ui, s: &mut TextStyle) {
        section(ui, "Text", true, |ui| {
            let e =
                ui.add(egui::TextEdit::multiline(&mut s.text).desired_rows(3).desired_width(f32::INFINITY).id_salt("clip text"));
            if std::mem::take(&mut self.focus_text) {
                e.request_focus();
            }
            ui.horizontal(|ui| {
                name(ui, "Font", || {});
                egui::ComboBox::from_id_salt("font")
                    .width(ui.available_width() - 4.0)
                    .height(320.0)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .selected_text(&s.font)
                    .show_ui(ui, |ui| {
                        ui.add(egui::TextEdit::singleline(&mut self.font_filter).hint_text("Search fonts"));
                        let f = self.font_filter.to_lowercase();
                        for n in self.fonts.iter().filter(|n| n.to_lowercase().contains(&f)) {
                            if ui.selectable_label(s.font == *n, n).clicked() {
                                s.font = n.clone();
                                ui.close();
                            }
                        }
                    });
            });
            row(ui, "Size", &mut s.size, 12.0..=400.0, 96.0, "", 0);
            ui.horizontal(|ui| {
                name(ui, "Style", || {});
                ui.spacing_mut().item_spacing.x = 2.0;
                ui.spacing_mut().button_padding.x = 6.0;
                ui.toggle_value(&mut s.bold, egui::RichText::new("B").strong()).on_hover_text("Bold");
                ui.toggle_value(&mut s.italic, egui::RichText::new("I").italics()).on_hover_text("Italic");
                ui.toggle_value(&mut s.uppercase, "AA").on_hover_text("Capitals");
                for (a, i) in [
                    (TextAlign::Left, icon::TEXT_ALIGN_LEFT),
                    (TextAlign::Center, icon::TEXT_ALIGN_CENTER),
                    (TextAlign::Right, icon::TEXT_ALIGN_RIGHT),
                ] {
                    ui.selectable_value(&mut s.align, a, i);
                }
            });
            color(ui, "Colour", &mut s.color);
            row(ui, "Line height", &mut s.line_height, 0.7..=2.5, 1.15, "", 2);
            row(ui, "Spacing", &mut s.letter_spacing, -10.0..=50.0, 0.0, "", 0);
            let mut w = s.max_width * 100.0;
            row(ui, "Wrap width", &mut w, 10.0..=100.0, 86.0, "%", 0);
            s.max_width = (w / 100.0).clamp(0.05, 4.0);
            s.size = s.size.clamp(4.0, 2000.0);
        });
        section(ui, "Text look", true, |ui| {
            row(ui, "Outline", &mut s.stroke, 0.0..=30.0, 0.0, "", 1);
            if s.stroke > 0.0 {
                color(ui, "Outline colour", &mut s.stroke_color);
            }
            row(ui, "Shadow", &mut s.shadow, 0.0..=40.0, 0.0, "", 1);
            if s.shadow > 0.0 {
                color(ui, "Shadow colour", &mut s.shadow_color);
            }
            ui.checkbox(&mut s.background, "Box behind text");
            if s.background {
                color(ui, "Box colour", &mut s.background_color);
                row(ui, "Corners", &mut s.background_radius, 0.0..=80.0, 18.0, "", 0);
            }
            ui.checkbox(&mut s.highlight, "Highlight words one by one");
            if s.highlight {
                color(ui, "Highlight", &mut s.highlight_color);
            }
            s.stroke = s.stroke.clamp(0.0, 200.0);
            s.shadow = s.shadow.clamp(0.0, 200.0);
        });
        section(ui, "Text animation", true, |ui| {
            choice(ui, "anim in", "In", &mut s.anim_in, TextAnim::ALL, TextAnim::label);
            choice(ui, "anim out", "Out", &mut s.anim_out, TextAnim::ALL, TextAnim::label);
            row(ui, "Length", &mut s.anim_dur, 0.1..=2.0, 0.35, " s", 2);
            s.anim_dur = s.anim_dur.clamp(0.02, 10.0);
        });
    }
}

fn grade_ui(ui: &mut egui::Ui, g: &mut Grade) {
    row(ui, "Exposure", &mut g.exposure, -3.0..=3.0, 0.0, "", 2);
    for (n, v) in [
        ("Contrast", &mut g.contrast),
        ("Highlights", &mut g.highlights),
        ("Shadows", &mut g.shadows),
        ("Warmth", &mut g.temperature),
        ("Tint", &mut g.tint),
        ("Saturation", &mut g.saturation),
    ] {
        row(ui, n, v, -100.0..=100.0, 0.0, "", 0);
    }
    row(ui, "Fade", &mut g.fade, 0.0..=100.0, 0.0, "", 0);
    ui.horizontal(|ui| {
        name(ui, "LUT", || {});
        let text =
            g.lut.as_ref().and_then(|l| l.file_stem()).map_or("Load .cube file…".into(), |n| n.to_string_lossy().into_owned());
        if ui.add(egui::Button::new(text).truncate()).clicked()
            && let Some(f) = rfd::FileDialog::new().add_filter("Colour LUT", &["cube"]).pick_file()
        {
            g.lut = Some(f);
        }
        if g.lut.is_some() && icon_button(ui, icon::X, "Remove LUT", false).clicked() {
            g.lut = None;
        }
    });
    if g.lut.is_some() {
        row(ui, "LUT strength", &mut g.lut_mix, 0.0..=100.0, 100.0, "%", 0);
    }
    if ui.button("Reset grading").clicked() {
        *g = Grade::default();
    }
}

fn effects_ui(ui: &mut egui::Ui, f: &mut Effects, footage: bool) {
    row(ui, "Blur", &mut f.blur, 0.0..=100.0, 0.0, "", 0);
    row(ui, "Sharpen", &mut f.sharpen, 0.0..=100.0, 0.0, "", 0);
    row(ui, "Vignette", &mut f.vignette, 0.0..=100.0, 0.0, "", 0);
    f.blur = f.blur.clamp(0.0, 200.0);
    if footage {
        ui.checkbox(&mut f.chroma, "Remove green screen");
        if f.chroma {
            ui.horizontal(|ui| {
                name(ui, "Screen colour", || {});
                ui.color_edit_button_srgb(&mut f.chroma_color);
            });
            row(ui, "Tolerance", &mut f.chroma_tolerance, 0.0..=100.0, 35.0, "", 0);
            row(ui, "Softness", &mut f.chroma_softness, 0.0..=100.0, 15.0, "", 0);
        }
    }
}
