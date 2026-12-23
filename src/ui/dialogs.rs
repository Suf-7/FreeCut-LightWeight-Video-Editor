//! Windows over the editor: start screen, export, settings and questions.

use super::*;
use crate::export::{Format, Progress, Quality, Settings};
use eframe::egui::{Align2, Id as EId, Modal, RichText};

pub const SIZES: [(&str, u32, u32); 6] = [
    ("Reel, Short, TikTok (9:16)", 1080, 1920),
    ("YouTube (16:9)", 1920, 1080),
    ("YouTube 4K (16:9)", 3840, 2160),
    ("Square (1:1)", 1080, 1080),
    ("Instagram post (4:5)", 1080, 1350),
    ("Cinema (21:9)", 2560, 1080),
];

pub struct ExportForm {
    set: Settings,
    /// Short side in pixels, or zero for a custom size.
    side: u32,
    range_only: bool,
    job: Option<Arc<Progress>>,
}

impl App {
    pub(super) fn open_export(&mut self) {
        if self.project.duration() == 0 {
            return self.toast("Add a clip to the timeline first", true);
        }
        self.stop();
        self.dialog = Dialog::Export;
        if self.export.as_ref().is_some_and(|e| e.job.is_some()) {
            return;
        }
        let last = self.cfg.export.clone();
        let format = last.as_ref().map_or(Format::H264, |l| l.format);
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map_or("My video".into(), |n| n.to_string_lossy().into_owned());
        let dir = last
            .as_ref()
            .and_then(|l| l.path.parent().map(Path::to_path_buf))
            .filter(|d| d.is_dir())
            .or_else(|| std::env::var_os("USERPROFILE").map(|h| PathBuf::from(h).join("Videos")).filter(|d| d.is_dir()))
            .unwrap_or_default();
        let p = &self.project;
        self.export = Some(ExportForm {
            set: Settings {
                path: dir.join(name).with_extension(format.ext()),
                format,
                width: p.width,
                height: p.height,
                fps: p.fps,
                quality: last.as_ref().map_or(Quality::High, |l| l.quality),
                hardware: last.as_ref().is_none_or(|l| l.hardware),
                audio_kbps: last.as_ref().map_or(192, |l| l.audio_kbps),
                from: 0,
                to: p.duration(),
            },
            side: p.width.min(p.height),
            range_only: p.range_in.is_some() || p.range_out.is_some(),
            job: None,
        });
    }

    pub(super) fn dialogs(&mut self, ctx: &egui::Context) {
        if !ff::available() {
            return self.need_ffmpeg(ctx);
        }
        match &self.dialog {
            Dialog::None => {}
            Dialog::Welcome => self.welcome(ctx),
            Dialog::Export => self.export_dialog(ctx),
            Dialog::Settings => self.settings(ctx),
            Dialog::Shortcuts => self.shortcut_list(ctx),
            Dialog::Unsaved(then) => {
                let then = then.clone();
                Modal::new(EId::unique("unsaved")).show(ctx, |ui| {
                    ui.set_width(340.0);
                    ui.heading("Save your changes?");
                    ui.label("This project has changes that are not saved yet.");
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        if ui.add(primary("Save")).clicked() && self.save(false) {
                            self.proceed(then.clone());
                        }
                        if ui.button("Don't save").clicked() {
                            self.proceed(then);
                        }
                        if ui.button("Cancel").clicked() {
                            self.dialog = Dialog::None;
                        }
                    });
                });
            }
        }
    }

    fn need_ffmpeg(&mut self, ctx: &egui::Context) {
        Modal::new(EId::unique("ffmpeg")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.heading("One more thing");
            ui.label("FreeCut uses FFmpeg, a free tool, to read and write video. It is downloaded once, about 100 MB.");
            ui.add_space(8.0);
            if self.downloading {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label("Downloading and unpacking. This can take a few minutes");
                });
            } else {
                ui.horizontal(|ui| {
                    if ui.add(primary("Download FFmpeg")).clicked() {
                        self.downloading = true;
                        self.background(|| Loaded::Ffmpeg(ff::download()));
                    }
                    if ui.button("I installed it myself, look again").clicked() && ff::locate() {
                        self.find_encoders();
                    }
                });
            }
        });
    }

    fn welcome(&mut self, ctx: &egui::Context) {
        let r = Modal::new(EId::unique("welcome")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading("What are you making?");
            ui.add_space(4.0);
            egui::Grid::new("sizes").spacing([8.0, 8.0]).show(ui, |ui| {
                for (i, (name, w, h)) in SIZES.into_iter().enumerate() {
                    let (rect, r) = ui.allocate_exact_size(vec2(148.0, 112.0), egui::Sense::click());
                    let p = ui.painter();
                    p.rect_filled(rect, 6.0, if r.hovered() { HOVER } else { RAISED });
                    let k = 52.0 / w.max(h) as f32;
                    let shape = egui::Rect::from_center_size(rect.center() - vec2(0.0, 18.0), vec2(w as f32 * k, h as f32 * k));
                    p.rect_stroke(shape, 3.0, egui::Stroke::new(2.0, ACCENT), egui::StrokeKind::Inside);
                    let (title, ratio) = name.split_once(" (").unwrap_or((name, ""));
                    p.text(
                        rect.center_bottom() - vec2(0.0, 30.0),
                        Align2::CENTER_CENTER,
                        title,
                        egui::FontId::proportional(12.0),
                        TEXT,
                    );
                    let sub = format!("{}  ·  {w} × {h}", ratio.trim_end_matches(')'));
                    p.text(
                        rect.center_bottom() - vec2(0.0, 13.0),
                        Align2::CENTER_CENTER,
                        sub,
                        egui::FontId::proportional(10.5),
                        WEAK,
                    );
                    if r.clicked() {
                        let mut pr = Project { width: w, height: h, ..Default::default() };
                        pr.fps = Fps::new(30, 1);
                        self.adopt(pr, None);
                    }
                    if i % 3 == 2 {
                        ui.end_row();
                    }
                }
            });
            ui.add_space(6.0);
            if store::autosave_path().is_file() {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::ARROW_COUNTER_CLOCKWISE).color(ACCENT));
                    ui.label("FreeCut closed before your last project was saved");
                    if ui.button("Restore it").clicked() {
                        self.restore_autosave();
                    }
                });
            }
            ui.horizontal(|ui| {
                if ui.button(format!("{}  Open project…", icon::FOLDER_OPEN)).clicked() {
                    self.proceed(After::Open(None));
                }
                for f in self.cfg.recent.iter().take(3).cloned().collect::<Vec<_>>() {
                    let n = f.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                    if ui.button(n).on_hover_text(f.display().to_string()).clicked() {
                        self.open(&f);
                    }
                }
            });
        });
        if r.should_close() && self.dialog == Dialog::Welcome {
            self.dialog = Dialog::None;
        }
    }

    fn export_dialog(&mut self, ctx: &egui::Context) {
        let Some(mut form) = self.export.take() else { return };
        let mut open = true;
        let mut keep = true;
        let r = Modal::new(EId::unique("export")).show(ctx, |ui| {
            ui.set_width(440.0);
            ui.heading("Export");
            ui.add_space(4.0);
            if let Some(job) = form.job.clone() {
                (open, keep) = self.export_progress(ui, &mut form, &job);
                return;
            }
            open = self.export_form(ui, &mut form);
        });
        if r.should_close() && form.job.is_none() {
            open = false;
        }
        if keep {
            self.export = Some(form);
        }
        if !open {
            self.dialog = Dialog::None;
        }
    }

    fn export_form(&mut self, ui: &mut egui::Ui, form: &mut ExportForm) -> bool {
        let mut open = true;
        let (pw, ph) = (self.project.width, self.project.height);
        let s = &mut form.set;
        egui::Grid::new("export").num_columns(2).spacing([14.0, 9.0]).min_col_width(84.0).show(ui, |ui| {
            let label = |ui: &mut egui::Ui, t: &str| ui.label(RichText::new(t).color(WEAK));
            label(ui, "File");
            ui.horizontal(|ui| {
                let mut name = s.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                if ui.add(egui::TextEdit::singleline(&mut name).desired_width(210.0)).changed() {
                    let clean: String = name.chars().filter(|c| !r#"\/:*?"<>|"#.contains(*c)).collect();
                    s.path = s.path.with_file_name(format!("{clean}.{}", s.format.ext()));
                }
                if ui.button("Folder…").on_hover_text(s.path.parent().unwrap_or(Path::new("")).display().to_string()).clicked()
                    && let Some(d) = rfd::FileDialog::new().pick_folder()
                {
                    s.path = d.join(s.path.file_name().unwrap_or_default());
                }
            });
            ui.end_row();
            label(ui, "Format");
            egui::ComboBox::from_id_salt("format").width(290.0).selected_text(s.format.label()).show_ui(ui, |ui| {
                for f in Format::ALL {
                    if ui.selectable_label(s.format == f, f.label()).clicked() {
                        s.format = f;
                        // Not `with_extension`: the name itself may contain dots.
                        let stem = s.path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                        s.path = s.path.with_file_name(format!("{stem}.{}", f.ext()));
                        if f == Format::Gif {
                            (form.side, s.fps) = (480, Fps::new(15, 1));
                        }
                    }
                }
            });
            ui.end_row();
            if s.format.has_video() {
                label(ui, "Resolution");
                ui.horizontal(|ui| {
                    let text = |side: u32| {
                        if side == 0 {
                            "Custom".into()
                        } else if side == 2160 {
                            "4K (2160p)".into()
                        } else {
                            format!("{side}p")
                        }
                    };
                    egui::ComboBox::from_id_salt("res").width(110.0).selected_text(text(form.side)).show_ui(ui, |ui| {
                        let own = pw.min(ph);
                        let mut sides = vec![2160, 1440, 1080, 720, 480, 360];
                        if !sides.contains(&own) {
                            sides.push(own);
                            sides.sort_unstable_by(|a, b| b.cmp(a));
                        }
                        for v in sides {
                            ui.selectable_value(&mut form.side, v, text(v));
                        }
                        ui.selectable_value(&mut form.side, 0, "Custom");
                    });
                    if form.side == 0 {
                        ui.add(egui::DragValue::new(&mut s.width).range(16..=7680));
                        ui.label("×");
                        ui.add(egui::DragValue::new(&mut s.height).range(16..=7680));
                    } else {
                        let k = form.side as f64 / pw.min(ph) as f64;
                        (s.width, s.height) = (media::even(pw as f64 * k), media::even(ph as f64 * k));
                        ui.label(RichText::new(format!("{} × {}", s.width, s.height)).color(WEAK));
                    }
                });
                ui.end_row();
                label(ui, "Frame rate");
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt("rate").width(110.0).selected_text(format!("{} fps", s.fps.label())).show_ui(
                        ui,
                        |ui| {
                            for f in FPS_PRESETS {
                                ui.selectable_value(&mut s.fps, f, format!("{} fps", f.label()));
                            }
                        },
                    );
                    let mut v = s.fps.f64();
                    if ui
                        .add(egui::DragValue::new(&mut v).range(1.0..=240.0).max_decimals(3))
                        .on_hover_text("Any frame rate")
                        .changed()
                    {
                        s.fps = Fps::from_f64(v);
                    }
                });
                ui.end_row();
            }
            if s.format.has_quality() {
                label(ui, "Quality");
                ui.horizontal(|ui| {
                    for (q, n) in [
                        (Quality::Low, "Small file"),
                        (Quality::Medium, "Medium"),
                        (Quality::High, "High"),
                        (Quality::Best, "Best"),
                    ] {
                        ui.selectable_value(&mut s.quality, q, n);
                    }
                    let custom = matches!(s.quality, Quality::Bitrate(_));
                    if ui.selectable_label(custom, "Bitrate").clicked() && !custom {
                        s.quality = Quality::Bitrate(12_000);
                    }
                });
                ui.end_row();
                if let Quality::Bitrate(k) = &mut s.quality {
                    label(ui, "Bitrate");
                    ui.add(egui::DragValue::new(k).range(200..=200_000).speed(50).suffix(" kbps"));
                    ui.end_row();
                }
            }
            if !matches!(s.format, Format::Gif | Format::Wav | Format::ProRes) {
                label(ui, "Sound");
                egui::ComboBox::from_id_salt("kbps").width(110.0).selected_text(format!("{} kbps", s.audio_kbps)).show_ui(
                    ui,
                    |ui| {
                        for k in [96, 128, 192, 256, 320] {
                            ui.selectable_value(&mut s.audio_kbps, k, format!("{k} kbps"));
                        }
                    },
                );
                ui.end_row();
            }
            if let Some(e) = s.format.hardware_encoder() {
                label(ui, "Speed");
                let n = match e.rsplit('_').next() {
                    Some("nvenc") => "NVIDIA",
                    Some("qsv") => "Intel",
                    _ => "AMD",
                };
                ui.checkbox(&mut s.hardware, format!("Use the {n} graphics card"))
                    .on_hover_text("Much faster. Turn off for the smallest files");
                ui.end_row();
            }
            if self.project.range_in.is_some() || self.project.range_out.is_some() {
                label(ui, "Range");
                ui.checkbox(&mut form.range_only, "Only the part between in and out");
                ui.end_row();
            }
        });
        (s.from, s.to) = if form.range_only {
            (
                self.project.range_in.unwrap_or(0),
                self.project.range_out.unwrap_or(self.project.duration()).min(self.project.duration()),
            )
        } else {
            (0, self.project.duration())
        };
        ui.add_space(8.0);
        let secs = self.project.secs(s.to - s.from).max(0.0).round() as i64;
        let missing = self.project.media.iter().any(|m| !self.lib.exists(m));
        let taken = s.path.is_file();
        let source = self.project.media.iter().any(|m| m.path == s.path);
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{}:{:02} long", secs / 60, secs % 60)).color(WEAK));
            if missing {
                ui.label(RichText::new("Some files are missing and will be blank").color(DANGER));
            } else if source {
                ui.label(RichText::new("This would replace a file the project uses").color(DANGER));
            } else if taken {
                ui.label(RichText::new("Replaces the existing file").color(ACCENT));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ok = !source && s.path.file_stem().is_some_and(|n| !n.is_empty()) && s.to > s.from;
                if ui.add_enabled(ok, primary("Export")).clicked() {
                    self.cfg.export = Some(s.clone());
                    self.cfg.save();
                    let c = self.ctx.clone();
                    form.job =
                        Some(export::start(self.project.clone(), s.clone(), self.lib.clone(), move || c.request_repaint()));
                }
                if ui.button("Cancel").clicked() {
                    open = false;
                }
            });
        });
        open
    }

    /// Returns whether to stay open, and whether to keep the form.
    fn export_progress(&mut self, ui: &mut egui::Ui, form: &mut ExportForm, job: &Progress) -> (bool, bool) {
        let file = form.set.path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let result = job.result.lock().unwrap().clone();
        match result {
            None => {
                let (d, t) = (job.done.load(Ordering::Relaxed), job.total.load(Ordering::Relaxed).max(1));
                let k = d as f32 / t as f32;
                let el = job.started.elapsed().as_secs_f32();
                ui.label(format!("Exporting {file}"));
                ui.add(egui::ProgressBar::new(k).fill(ACCENT).text(format!("{:.0}%", k * 100.0)));
                let left = if k > 0.02 { format!("about {} left", span(el / k - el)) } else { "Starting".into() };
                ui.label(
                    RichText::new(format!("{left}  ·  {:.0} fps  ·  {}", d as f32 / el.max(0.1), job.encoder.lock().unwrap()))
                        .color(WEAK),
                );
                ui.add_space(6.0);
                if ui.button("Cancel").clicked() {
                    job.cancel.store(true, Ordering::Relaxed);
                }
                ui.ctx().request_repaint_after(Duration::from_millis(200));
                (true, true)
            }
            Some(Ok(())) => {
                let mb = std::fs::metadata(&form.set.path).map_or(0.0, |m| m.len() as f64 / 1e6);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(icon::CHECK).color(OK).size(18.0));
                    ui.label(format!("{file} is ready ({mb:.1} MB)"));
                });
                ui.add_space(6.0);
                let mut open = true;
                ui.horizontal(|ui| {
                    if ui.add(primary("Show in folder")).clicked() {
                        ff::reveal(&form.set.path);
                    }
                    if ui.button("Done").clicked() {
                        open = false;
                    }
                });
                (open, open)
            }
            Some(Err(e)) => {
                if job.cancel.load(Ordering::Relaxed) {
                    form.job = None;
                    return (true, true);
                }
                ui.label(RichText::new("The export did not finish").color(DANGER));
                ui.label(e);
                ui.add_space(6.0);
                if ui.button("Back").clicked() {
                    form.job = None;
                }
                (true, true)
            }
        }
    }

    fn settings(&mut self, ctx: &egui::Context) {
        let r = Modal::new(EId::unique("settings")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.heading("Settings");
            ui.checkbox(&mut self.cfg.proxies, "Edit large videos with small stand-ins (proxies)")
                .on_hover_text("Made in the background for 4K, HEVC and other heavy files. Exports always use the originals");
            ui.checkbox(&mut self.cfg.hwaccel, "Decode video on the graphics card")
                .on_hover_text("Helps with 4K on slow processors. Turn off if the preview shows glitches");
            ui.horizontal(|ui| {
                ui.label("Cache limit");
                ui.add(egui::DragValue::new(&mut self.cfg.cache_gb).range(1..=200).suffix(" GB"));
                if ui.button("Open folder").clicked() {
                    ff::reveal(&ff::cache_dir());
                }
            });
            ui.label(
                RichText::new("The oldest cache files are removed when FreeCut starts. They are rebuilt when needed.")
                    .color(WEAK)
                    .small(),
            );
            ui.add_space(8.0);
            if ui.button("Close").clicked() {
                ui.close();
            }
        });
        if r.should_close() {
            self.dialog = Dialog::None;
            self.cfg.save();
            self.mixed = None;
            self.sent = None;
        }
    }

    fn shortcut_list(&mut self, ctx: &egui::Context) {
        const KEYS: [(&str, &str); 28] = [
            ("Space", "Play or pause"),
            ("J  K  L", "Back a second, stop, play faster"),
            ("Left, Right", "One frame (Shift: ten)"),
            ("Up, Down", "Previous or next cut"),
            ("Home, End", "Start or end"),
            ("S, Ctrl+K", "Split at playhead"),
            ("Q, W", "Trim start or end to playhead"),
            ("Del", "Delete"),
            ("Shift+Del", "Delete and close the gap"),
            ("C, V", "Blade tool, select tool"),
            ("T", "Add text"),
            ("M", "Add or remove marker"),
            ("I, O, X", "Set in, set out, clear"),
            ("N", "Snapping on or off"),
            ("R", "Ripple mode on or off"),
            ("+, -", "Zoom timeline"),
            ("\\", "Fit timeline"),
            ("Ctrl+Z", "Undo"),
            ("Ctrl+Shift+Z", "Redo"),
            ("Ctrl+C, X, V", "Copy, cut, paste"),
            ("Ctrl+D", "Duplicate"),
            ("Ctrl+A", "Select all"),
            ("Ctrl+I", "Import media"),
            ("Ctrl+S", "Save"),
            ("Ctrl+E", "Export"),
            ("Alt+click", "Select only sound or only picture"),
            ("Ctrl while dragging", "Ignore snapping"),
            ("Ctrl+wheel", "Zoom at the mouse"),
        ];
        let r = Modal::new(EId::unique("keys")).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.heading("Keyboard shortcuts");
            egui::Grid::new("keys").num_columns(4).spacing([14.0, 5.0]).show(ui, |ui| {
                let half = KEYS.len() / 2;
                for i in 0..half {
                    for (k, d) in [KEYS[i], KEYS[i + half]] {
                        ui.label(RichText::new(k).color(ACCENT));
                        ui.label(d);
                    }
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            if ui.button("Close").clicked() {
                ui.close();
            }
        });
        if r.should_close() {
            self.dialog = Dialog::None;
        }
    }
}

fn span(s: f32) -> String {
    let s = s.max(0.0).round() as i64;
    if s >= 60 { format!("{} min {} s", s / 60, s % 60) } else { format!("{s} s") }
}
