//! The window: application state, playback, menus and shortcuts.

#[cfg(feature = "automation")]
mod automation;
mod dialogs;
mod inspector;
mod panels;
mod preview;
mod theme;
mod timeline;

use crate::audio::{Mix, Player};
use crate::engine::{Engine, Request};
use crate::export;
use crate::ff;
use crate::media::{self, Library};
use crate::model::*;
use crate::store::{self, Config};
use eframe::egui::{self, Event, Key as K, Modifiers, vec2};
use egui_phosphor::regular as icon;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::{Duration, Instant};
use theme::*;

#[derive(Clone, Copy, PartialEq)]
enum Play {
    Stopped,
    /// Waiting for the first frames, so sound and picture start together.
    Starting(Instant),
    Sound,
    /// Timed by the system clock: no sound device, or fast playback.
    Clock {
        since: Instant,
        from: f64,
        rate: i64,
    },
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Media,
    Text,
    Transitions,
    Looks,
}

/// Things dragged from the left panel onto the timeline.
#[derive(Clone)]
enum DragItem {
    Media(Id),
    Transition(TransKind),
    Generator(String, Content),
}

#[derive(PartialEq)]
enum Dialog {
    None,
    Welcome,
    Export,
    Settings,
    Shortcuts,
    /// Unsaved changes, and what to do afterwards.
    Unsaved(After),
}

#[derive(Clone, PartialEq)]
enum After {
    Close,
    New,
    Open(Option<PathBuf>),
}

enum Loaded {
    Media(Result<Media, String>, Option<(i64, usize)>),
    Relink(Id, Result<Media, String>),
    Ffmpeg(Result<(), String>),
    Fonts(Vec<String>),
    Encoders,
    Note(Result<String, String>),
}

pub struct App {
    ctx: egui::Context,
    project: Arc<Project>,
    /// The document as of the last undo step.
    committed: Arc<Project>,
    saved: Arc<Project>,
    undo: Vec<Arc<Project>>,
    redo: Vec<Arc<Project>>,
    path: Option<PathBuf>,
    cfg: Config,

    lib: Library,
    lib_events: Arc<AtomicU64>,
    lib_seen: u64,
    engine: Engine,
    player: Player,
    play: Play,
    repeat: bool,
    playhead: i64,
    /// What the engine and mixer were last told.
    sent: Option<(Arc<Project>, i64, bool, usize, usize, bool)>,
    mixed: Option<(Arc<Project>, u64)>,

    sel: HashSet<Id>,
    clipboard: Vec<(usize, Clip)>,
    attributes: Option<Props>,
    tl: timeline::View,
    pv: preview::View,
    tab: Tab,
    dialog: Dialog,
    export: Option<dialogs::ExportForm>,
    strips: HashMap<Id, egui::TextureHandle>,
    presets: Vec<egui::TextureHandle>,
    fonts: Vec<String>,
    font_filter: String,
    focus_text: bool,

    tx: Sender<Loaded>,
    rx: Receiver<Loaded>,
    importing: usize,
    drop_at: i64,
    downloading: bool,
    toasts: Vec<(String, bool, Instant)>,
    autosaved: Option<(Arc<Project>, Instant)>,
    allow_close: bool,
    title: String,
    #[cfg(feature = "automation")]
    robot: automation::Robot,
}

pub fn run(open: Option<PathBuf>) -> Result<(), String> {
    let icon = app_icon();
    let opts = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("FreeCut")
            .with_inner_size([1360.0, 820.0])
            .with_min_inner_size([900.0, 560.0])
            .with_maximized(cfg!(not(feature = "automation")))
            .with_drag_and_drop(true)
            .with_icon(icon),
        // Everything is drawn with textures and smooth-edged shapes, so skip what costs memory.
        multisampling: 0,
        depth_buffer: 0,
        stencil_buffer: 0,
        ..Default::default()
    };
    eframe::run_native("FreeCut", opts, Box::new(|cc| Ok(Box::new(App::new(cc, open))))).map_err(|e| e.to_string())
}

/// A clip with a cut through it, drawn in code so there is no image to ship.
fn app_icon() -> egui::IconData {
    let n = 64i32;
    let mut rgba = vec![0u8; (n * n * 4) as usize];
    for y in 0..n {
        for x in 0..n {
            let c = icon_pixel((x as f32 + 0.5) / n as f32, (y as f32 + 0.5) / n as f32);
            rgba[((y * n + x) * 4) as usize..][..4].copy_from_slice(&c);
        }
    }
    egui::IconData { rgba, width: n as u32, height: n as u32 }
}

pub fn icon_pixel(x: f32, y: f32) -> [u8; 4] {
    let round = |x: f32, y: f32, x0: f32, y0: f32, x1: f32, y1: f32, r: f32| {
        let dx = (x0 + r - x).max(x - (x1 - r)).max(0.0);
        let dy = (y0 + r - y).max(y - (y1 - r)).max(0.0);
        x >= x0 && x <= x1 && y >= y0 && y <= y1 && dx * dx + dy * dy <= r * r
    };
    if !round(x, y, 0.02, 0.02, 0.98, 0.98, 0.22) {
        return [0; 4];
    }
    // The slanted cut.
    let cut = x + (y - 0.5) * 0.35;
    if (cut - 0.5).abs() < 0.035 && y > 0.14 && y < 0.86 {
        return [255, 255, 255, 255];
    }
    if round(x, y, 0.16, 0.3, 0.84, 0.7, 0.08) && (cut - 0.5).abs() > 0.075 {
        return if cut < 0.5 { [242, 163, 58, 255] } else { [84, 148, 214, 255] };
    }
    [30, 32, 37, 255]
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> Self {
        let ctx = cc.egui_ctx.clone();
        theme::apply(&ctx);
        let cfg = Config::load();
        let events = Arc::new(AtomicU64::new(0));
        let (c, e) = (ctx.clone(), events.clone());
        let lib = Library::new(move || {
            e.fetch_add(1, Ordering::Relaxed);
            c.request_repaint();
        });
        let c = ctx.clone();
        let engine = Engine::new(lib.clone(), move || c.request_repaint());
        let (tx, rx) = channel();
        let project = Arc::new(Project::default());
        let mut app = Self {
            ctx: ctx.clone(),
            committed: project.clone(),
            saved: project.clone(),
            project,
            undo: vec![],
            redo: vec![],
            path: None,
            cfg,
            lib,
            lib_events: events,
            lib_seen: 0,
            engine,
            player: Player::new(),
            play: Play::Stopped,
            repeat: false,
            playhead: 0,
            sent: None,
            mixed: None,
            sel: HashSet::new(),
            clipboard: vec![],
            attributes: None,
            tl: Default::default(),
            pv: Default::default(),
            tab: Tab::Media,
            dialog: Dialog::Welcome,
            export: None,
            strips: HashMap::new(),
            presets: vec![],
            fonts: vec![],
            font_filter: String::new(),
            focus_text: false,
            tx,
            rx,
            importing: 0,
            drop_at: 0,
            downloading: false,
            toasts: vec![],
            autosaved: None,
            allow_close: false,
            title: String::new(),
            #[cfg(feature = "automation")]
            robot: automation::Robot::new(),
        };
        app.background(|| Loaded::Fonts(crate::text::families()));
        app.find_encoders();
        let limit = (app.cfg.cache_gb as u64) << 30;
        std::thread::spawn(move || media::trim_cache(limit));
        if let Some(p) = open {
            if media::extension(&p) == store::EXT {
                app.open(&p);
            } else {
                app.dialog = Dialog::None;
                app.import(vec![p], Some((0, usize::MAX)));
            }
        }
        app
    }

    fn background(&self, f: impl FnOnce() -> Loaded + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(f());
            ctx.request_repaint();
        });
    }

    fn find_encoders(&self) {
        if ff::available() {
            self.background(|| {
                ff::hardware_encoders();
                Loaded::Encoders
            });
        }
    }

    fn toast(&mut self, s: impl Into<String>, bad: bool) {
        self.toasts.push((s.into(), bad, Instant::now()));
        if self.toasts.len() > 4 {
            self.toasts.remove(0);
        }
    }

    fn edit<R>(&mut self, f: impl FnOnce(&mut Project) -> R) -> R {
        f(Arc::make_mut(&mut self.project))
    }

    // ---- Files ----

    fn dirty(&self) -> bool {
        !Arc::ptr_eq(&self.project, &self.saved) && *self.project != *self.saved
    }

    fn adopt(&mut self, p: Project, path: Option<PathBuf>) {
        self.stop();
        self.lib.reset();
        self.engine.flush();
        self.project = Arc::new(p);
        self.committed = self.project.clone();
        self.saved = self.project.clone();
        self.undo.clear();
        self.redo.clear();
        self.sel.clear();
        self.strips.clear();
        self.playhead = 0;
        self.path = path;
        self.tl.fit = true;
        self.dialog = Dialog::None;
        self.sent = None;
    }

    fn open(&mut self, path: &Path) {
        match store::load(path) {
            Ok(p) => {
                let missing = p.media.iter().filter(|m| !m.path.is_file()).count();
                self.adopt(p, Some(path.to_path_buf()));
                self.cfg.used(path);
                if missing > 0 {
                    let what = if missing == 1 { "1 file is".into() } else { format!("{missing} files are") };
                    self.toast(format!("{what} missing. Right-click in Media to relink"), true);
                }
            }
            Err(e) => {
                self.cfg.recent.retain(|r| r != path);
                self.toast(e, true);
            }
        }
    }

    fn restore_autosave(&mut self) {
        match store::load(&store::autosave_path()) {
            Ok(p) => {
                self.adopt(p, None);
                // Not saved anywhere the user chose yet.
                self.saved = Arc::new(Project::default());
            }
            Err(e) => self.toast(e, true),
        }
    }

    fn save(&mut self, choose: bool) -> bool {
        let path = match (&self.path, choose) {
            (Some(p), false) => p.clone(),
            _ => {
                let name = self
                    .path
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map_or("My project.fcut".into(), |n| n.to_string_lossy().into_owned());
                let Some(p) = rfd::FileDialog::new().add_filter("FreeCut project", &[store::EXT]).set_file_name(name).save_file()
                else {
                    return false;
                };
                p.with_extension(store::EXT)
            }
        };
        match store::save(&self.project, &path) {
            Ok(()) => {
                self.saved = self.project.clone();
                self.cfg.used(&path);
                self.path = Some(path);
                let _ = std::fs::remove_file(store::autosave_path());
                self.toast("Project saved", false);
                true
            }
            Err(e) => {
                self.toast(e, true);
                false
            }
        }
    }

    /// Do something that loses the current project, asking first if it has unsaved changes.
    fn leave(&mut self, then: After) {
        if self.dirty() {
            self.dialog = Dialog::Unsaved(then);
        } else {
            self.proceed(then);
        }
    }

    fn proceed(&mut self, then: After) {
        match then {
            After::Close => {
                self.allow_close = true;
                let _ = std::fs::remove_file(store::autosave_path());
                self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            After::New => {
                self.adopt(Project::default(), None);
                self.dialog = Dialog::Welcome;
            }
            After::Open(p) => {
                let p = p.or_else(|| rfd::FileDialog::new().add_filter("FreeCut project", &[store::EXT]).pick_file());
                self.dialog = Dialog::None;
                if let Some(p) = p {
                    self.open(&p);
                }
            }
        }
    }

    fn pick_media(&mut self) {
        let f = rfd::FileDialog::new().add_filter("Video, sound and pictures", media::EXTENSIONS).add_filter("All files", &["*"]);
        if let Some(files) = f.pick_files() {
            self.import(files, None);
        }
    }

    /// Read files in the background, then add them to the project. With `place` they also go
    /// on the timeline, one after another.
    fn import(&mut self, files: Vec<PathBuf>, place: Option<(i64, usize)>) {
        self.drop_at = place.filter(|_| self.project.duration() > 0).map_or(0, |p| p.0);
        for f in files {
            if media::extension(&f) == store::EXT {
                self.leave(After::Open(Some(f)));
                return;
            }
            if media::extension(&f) == "srt" {
                self.import_srt(&f);
                continue;
            }
            if let Some(id) = self.project.media.iter().find(|m| m.path == f).map(|m| m.id) {
                if let Some((_, track)) = place {
                    self.place_next(id, track);
                }
                continue;
            }
            self.importing += 1;
            self.background(move || Loaded::Media(media::probe(&f), place));
        }
    }

    fn place_next(&mut self, id: Id, track: usize) {
        let at = self.drop_at;
        self.match_first_clip(id);
        let ids = self.edit(|p| p.place_media(id, at, Some(track)));
        if let Some(c) = ids.first().and_then(|&i| self.project.clip(i)) {
            self.drop_at = c.end();
        }
        self.sel = ids.into_iter().collect();
    }

    /// An empty timeline takes on the frame rate of the first video put on it.
    fn match_first_clip(&mut self, id: Id) {
        if self.project.duration() > 0 {
            return;
        }
        self.tl.fit = true;
        let Some(m) = self.project.media(id).filter(|m| m.kind == MediaKind::Video && m.fps >= 20.0) else { return };
        let fps = Fps::from_f64(m.fps.min(60.0));
        if FPS_PRESETS.contains(&fps) && fps != self.project.fps {
            self.edit(|p| p.set_fps(fps));
            self.toast(format!("Project set to {} fps to match your video", fps.label()), false);
        }
    }

    fn import_srt(&mut self, f: &Path) {
        let subs = std::fs::read(f).map(|b| crate::edit::parse_srt(&String::from_utf8_lossy(&b))).unwrap_or_default();
        if subs.is_empty() {
            self.toast("No captions found in that file", true);
            return;
        }
        let style = panels::caption_style();
        let n = subs.len();
        self.edit(|p| {
            let end = p.frames(subs.iter().map(|s| s.1).fold(0.0, f64::max));
            let t = p.free_track(TrackKind::Video, 0, end, 1);
            for (a, b, text) in subs {
                let (a, b) = (p.frames(a), p.frames(b));
                let id = p.new_id();
                let name = text.lines().next().unwrap_or("Caption").to_string();
                let mut c = Clip::new(id, name, Content::Text(Box::new(TextStyle { text, ..style.clone() })), a, b - a);
                c.props.y = Anim::new(0.24);
                p.put(t, c);
            }
        });
        self.toast(format!("Added {n} captions"), false);
    }

    fn relink(&mut self, id: Id) {
        if let Some(f) = rfd::FileDialog::new().pick_file() {
            self.background(move || Loaded::Relink(id, media::probe(&f)));
        }
    }

    fn receive(&mut self) {
        while let Ok(l) = self.rx.try_recv() {
            match l {
                Loaded::Media(r, place) => {
                    self.importing -= 1;
                    match r {
                        Ok(mut m) => {
                            let id = self.edit(|p| {
                                m.id = p.new_id();
                                let id = m.id;
                                p.media.push(m);
                                id
                            });
                            if let Some((_, track)) = place {
                                self.place_next(id, track);
                            }
                        }
                        Err(e) => self.toast(format!("Could not open that file. {e}"), true),
                    }
                }
                Loaded::Relink(id, Ok(new)) => {
                    self.edit(|p| {
                        if let Some(m) = p.media.iter_mut().find(|m| m.id == id) {
                            *m = Media { id, ..new };
                        }
                    });
                    self.lib.forget(id);
                    self.strips.remove(&id);
                    self.engine.flush();
                    self.sent = None;
                }
                Loaded::Relink(_, Err(e)) => self.toast(e, true),
                Loaded::Ffmpeg(r) => {
                    self.downloading = false;
                    match r {
                        Ok(()) => self.toast("FFmpeg is ready", false),
                        Err(e) => self.toast(e, true),
                    }
                    self.find_encoders();
                }
                Loaded::Fonts(f) => self.fonts = f,
                Loaded::Encoders => {}
                Loaded::Note(Ok(s)) => self.toast(s, false),
                Loaded::Note(Err(s)) => self.toast(s, true),
            }
        }
        for e in self.lib.take_errors() {
            self.toast(e, true);
        }
    }

    // ---- Playback ----

    fn playing(&self) -> bool {
        self.play != Play::Stopped
    }

    fn stop(&mut self) {
        self.player.stop();
        self.play = Play::Stopped;
    }

    fn toggle_play(&mut self) {
        if self.playing() {
            self.stop();
            return;
        }
        let end = self.project.duration();
        if end == 0 {
            return;
        }
        if self.playhead >= end - 1 {
            self.playhead = 0;
        }
        self.play = Play::Starting(Instant::now());
    }

    fn faster(&mut self) {
        match self.play {
            Play::Clock { rate, .. } if rate < 8 => {
                let from = self.project.secs(self.playhead);
                self.play = Play::Clock { since: Instant::now(), from, rate: rate * 2 };
                self.sent = None;
            }
            Play::Clock { .. } => {}
            Play::Stopped => self.toggle_play(),
            _ => {
                self.player.stop();
                self.play = Play::Clock { since: Instant::now(), from: self.project.secs(self.playhead), rate: 2 };
                self.sent = None;
            }
        }
    }

    /// Move the playhead. While playing, playback carries on from the new place.
    fn seek(&mut self, f: i64) {
        self.playhead = f.max(0);
        if self.playing() {
            self.player.stop();
            self.play = Play::Starting(Instant::now());
            self.sent = None;
        }
    }

    fn tick(&mut self) {
        let fps = self.project.fps.f64();
        let secs = match self.play {
            Play::Stopped => return,
            Play::Starting(t) => {
                if self.engine.buffered() >= 2 || t.elapsed() > Duration::from_millis(900) {
                    let from = self.project.secs(self.playhead);
                    self.play =
                        if self.player.play(from) { Play::Sound } else { Play::Clock { since: Instant::now(), from, rate: 1 } };
                }
                self.ctx.request_repaint_after(Duration::from_millis(5));
                return;
            }
            Play::Sound => match self.player.position() {
                Some(s) => s,
                None => {
                    let from = self.project.secs(self.playhead);
                    self.player.stop();
                    self.play = Play::Clock { since: Instant::now(), from, rate: 1 };
                    from
                }
            },
            Play::Clock { since, from, rate } => from + since.elapsed().as_secs_f64() * rate as f64,
        };
        self.playhead = self.playhead.max((secs * fps + 1e-6) as i64);
        let (start, end) = if self.repeat {
            (self.project.range_in.unwrap_or(0), self.project.range_out.unwrap_or(self.project.duration()))
        } else {
            (0, self.project.duration())
        };
        if self.playhead >= end {
            if self.repeat && end > start {
                self.seek(start);
            } else {
                self.stop();
                self.playhead = (end - 1).max(0);
            }
        }
        // Wake for the next frame rather than spinning.
        self.ctx.request_repaint_after(Duration::from_secs_f64((0.5 / fps).min(0.012)));
    }

    /// Tell the preview and mixer about anything that changed.
    fn sync(&mut self) {
        let seen = self.lib_events.load(Ordering::Relaxed);
        if self.mixed.as_ref().is_none_or(|(p, n)| *n != seen || !Arc::ptr_eq(p, &self.project)) {
            self.lib.prepare(&self.project, self.cfg.proxies);
            self.player.set_mix(Mix::new(&self.project, &self.lib));
            self.mixed = Some((self.project.clone(), seen));
        }
        let (w, h) = self.preview_size();
        let playing = self.playing();
        let same = self.sent.as_ref().is_some_and(|s| {
            Arc::ptr_eq(&s.0, &self.project)
                && (playing || s.1 == self.playhead)
                && s.2 == playing
                && (s.3, s.4) == (w, h)
                && s.5 == self.cfg.proxies
        });
        if !same {
            self.engine.request(Request {
                project: self.project.clone(),
                pos: self.playhead,
                playing,
                stride: if let Play::Clock { rate, .. } = self.play { rate } else { 1 },
                w,
                h,
                proxies: self.cfg.proxies,
                hwaccel: self.cfg.hwaccel,
            });
            self.sent = Some((self.project.clone(), self.playhead, playing, w, h, self.cfg.proxies));
        }
        self.lib_seen = seen;
    }

    // ---- Undo ----

    /// Turn finished edits into undo steps. A whole drag, or a burst of typing, is one step.
    fn commit(&mut self) {
        if Arc::ptr_eq(&self.project, &self.committed) {
            return;
        }
        if self.ctx.input(|i| i.pointer.any_down()) || self.ctx.egui_wants_keyboard_input() {
            return;
        }
        if *self.project == *self.committed {
            self.project = self.committed.clone();
            return;
        }
        self.undo.push(std::mem::replace(&mut self.committed, self.project.clone()));
        self.redo.clear();
        if self.undo.len() > 200 {
            self.undo.remove(0);
        }
    }

    fn step(&mut self, back: bool) {
        let (from, to) = if back { (&mut self.undo, &mut self.redo) } else { (&mut self.redo, &mut self.undo) };
        if let Some(p) = from.pop() {
            to.push(self.committed.clone());
            self.committed = p.clone();
            self.project = p;
            let alive: HashSet<Id> = self.project.clips().map(|c| c.id).collect();
            self.sel.retain(|i| alive.contains(i));
        }
    }

    fn autosave(&mut self) {
        let due = match &self.autosaved {
            Some((p, t)) => !Arc::ptr_eq(p, &self.project) && t.elapsed() > Duration::from_secs(20),
            None => self.dirty(),
        };
        if due && self.dirty() && !self.playing() {
            let p = self.project.clone();
            self.autosaved = Some((p.clone(), Instant::now()));
            std::thread::spawn(move || store::save(&p, &store::autosave_path()));
        }
    }

    // ---- Commands ----

    fn split(&mut self) {
        let at = self.playhead;
        let under: HashSet<Id> =
            self.sel.iter().copied().filter(|&i| self.project.clip(i).is_some_and(|c| at > c.start && at < c.end())).collect();
        let new = self.edit(|p| p.split(at, (!under.is_empty()).then_some(&under)));
        if !under.is_empty() {
            self.sel = new.into_iter().collect();
        }
    }

    fn delete(&mut self, ripple: bool) {
        let ids = std::mem::take(&mut self.sel);
        if ripple {
            self.edit(|p| p.ripple_delete(&ids));
        } else {
            self.edit(|p| p.delete(&ids));
        }
    }

    /// Cut away the part of clips before or after the playhead.
    fn trim_to_playhead(&mut self, head: bool) {
        let at = self.playhead;
        let hit = |c: &Clip| at > c.start && at < c.end();
        let mut ids: HashSet<Id> = self.sel.iter().copied().filter(|&i| self.project.clip(i).is_some_and(hit)).collect();
        if ids.is_empty() {
            ids = self.project.clips().filter(|c| hit(c)).map(|c| c.id).collect();
        }
        let Some(c) = ids.iter().next().and_then(|&i| self.project.clip(i)) else { return };
        let (start, by) = (c.start, if head { at - c.start } else { at - c.end() });
        let ripple = self.cfg.ripple;
        self.edit(|p| if head { p.trim_start(&ids, by, ripple) } else { p.trim_end(&ids, by, ripple) });
        if head && ripple {
            self.seek(start);
        }
    }

    fn copy(&mut self) {
        let ids = self.project.with_linked(&self.sel);
        if ids.is_empty() {
            return;
        }
        self.clipboard = self.project.copy(&ids);
        self.attributes = self.primary().map(|c| c.props.clone());
        // Something must be on the system clipboard for Ctrl+V to reach us.
        self.ctx.copy_text("FreeCut clips".into());
    }

    fn paste(&mut self) {
        let (clips, at) = (self.clipboard.clone(), self.playhead);
        if !clips.is_empty() {
            let new = self.edit(|p| p.paste(&clips, at));
            self.sel = new.into_iter().collect();
            if let Some(end) = self.sel.iter().filter_map(|&i| self.project.clip(i)).map(Clip::end).max() {
                self.seek(end);
            }
        }
    }

    fn paste_attributes(&mut self) {
        if let Some(a) = self.attributes.clone() {
            let sel = self.sel.clone();
            self.edit(|p| {
                for id in sel {
                    if let Some(c) = p.clip_mut(id) {
                        let t = c.props.transition;
                        c.props = Props { transition: t, ..a.clone() };
                    }
                }
            });
        }
    }

    fn duplicate(&mut self) {
        let ids = self.project.with_linked(&self.sel);
        let Some(end) = ids.iter().filter_map(|&i| self.project.clip(i)).map(Clip::end).max() else { return };
        let clips = self.project.copy(&ids);
        let new = self.edit(|p| p.paste(&clips, end));
        self.sel = new.into_iter().collect();
    }

    /// Clip whose details the inspector shows: prefer the picture half of a linked pair.
    fn primary(&self) -> Option<&Clip> {
        self.project.clips().find(|c| self.sel.contains(&c.id))
    }

    fn jump_cut(&mut self, forward: bool) {
        let pts = self.project.snap_points(&HashSet::new());
        let to = if forward { pts.iter().find(|&&p| p > self.playhead) } else { pts.iter().rev().find(|&&p| p < self.playhead) };
        if let Some(&t) = to {
            self.seek(t);
        }
    }

    fn add_generator(&mut self, name: &str, content: Content, at: Option<i64>) {
        let at = at.unwrap_or(self.playhead);
        let dur = self.project.frames(if matches!(content, Content::Text(_)) { 3.0 } else { 5.0 });
        // Text that animates in is invisible on its first frame, so show it once it has arrived.
        let arrived = match &content {
            Content::Text(s) => match s.anim_in {
                TextAnim::None => 0,
                TextAnim::Typewriter | TextAnim::Words => self.project.frames(s.anim_dur as f64 * 3.0) + 1,
                _ => self.project.frames(s.anim_dur as f64) + 1,
            },
            _ => 0,
        };
        let id = self.edit(|p| p.place_generator(name, content, at, dur));
        self.sel = [id].into();
        if !self.playing() && at == self.playhead {
            self.playhead += arrived;
        }
    }

    /// Put a transition on the cut nearest the playhead, or on the start of selected clips.
    fn add_transition(&mut self, kind: TransKind) {
        let ids: Vec<Id> = if self.sel.is_empty() {
            let at = self.playhead;
            self.project
                .tracks
                .iter()
                .filter(|t| t.kind == TrackKind::Video && !t.locked)
                .flat_map(|t| t.clips.iter().filter(|c| t.prev_adjacent(c).is_some()))
                .min_by_key(|c| (c.start - at).abs())
                .map(|c| c.id)
                .into_iter()
                .collect()
        } else {
            self.sel.iter().copied().collect()
        };
        if ids.is_empty() {
            self.toast("Select a clip first, or put two clips next to each other", true);
        }
        self.set_transition(&ids, kind);
    }

    fn set_transition(&mut self, ids: &[Id], kind: TransKind) {
        let dur = self.project.frames(0.6).max(2);
        // The sound of a linked clip crossfades along with the picture.
        let ids = self.project.with_linked(&ids.iter().copied().collect());
        self.edit(|p| {
            for id in ids {
                if let Some(c) = p.clip_mut(id) {
                    let dur = c.props.transition.map_or(dur, |t| t.dur).min(c.dur);
                    c.props.transition = Some(Transition { kind, dur });
                }
            }
        });
    }

    /// Hold the current picture for two seconds.
    fn freeze(&mut self) {
        let at = self.playhead;
        let Some((t, c)) = self
            .project
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| t.kind == TrackKind::Video && !t.locked)
            .filter_map(|(i, t)| t.clip_at(at).filter(|c| c.media().is_some()).map(|c| (i, c.clone())))
            .find(|(_, c)| self.sel.is_empty() || self.sel.contains(&c.id))
        else {
            self.toast("Put the playhead on a video clip first", true);
            return;
        };
        let Some(m) = c.media().and_then(|m| self.project.media(m)).cloned() else { return };
        let secs = c.src_in + self.project.secs(at - c.start) * c.speed;
        let file = ff::data_dir().join("stills");
        let _ = std::fs::create_dir_all(&file);
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis());
        let file = file.join(format!("freeze-{stamp}.png"));
        let out = ff::command(ff::ffmpeg())
            .args(["-v", "error", "-y", "-ss", &format!("{:.6}", (secs - 0.001).max(0.0)), "-i"])
            .arg(&m.path)
            .args([
                "-frames:v",
                "1",
                "-update",
                "1",
                "-vf",
                &format!("{},format=rgb24", media::source_filter(&m, m.width, m.height, "bicubic", false)),
            ])
            .arg(&file)
            .output();
        let still = out.map_err(|e| e.to_string()).and_then(|_| media::probe(&file));
        let mut still = match still {
            Ok(s) => s,
            Err(e) => return self.toast(e, true),
        };
        still.name = format!("Freeze of {}", m.name);
        let dur = self.project.frames(2.0);
        let id = self.edit(|p| {
            still.id = p.new_id();
            let mid = still.id;
            let name = still.name.clone();
            p.media.push(still);
            p.split(at, None);
            for tr in p.tracks.iter_mut().filter(|t| !t.locked) {
                tr.clips.iter_mut().filter(|c| c.start >= at).for_each(|c| c.start += dur);
            }
            let id = p.new_id();
            let mut f = Clip::new(id, name, Content::Media(mid), at, dur);
            f.props = Props { transition: None, fade_in: 0, fade_out: 0, ..c.props.clone() };
            p.put(t, f);
            id
        });
        self.sel = [id].into();
    }

    fn save_frame(&mut self) {
        let Some(path) = rfd::FileDialog::new().add_filter("Picture", &["png", "jpg"]).set_file_name("frame.png").save_file()
        else {
            return;
        };
        let (p, at, lib) = (self.project.clone(), self.playhead, self.lib.clone());
        self.background(move || Loaded::Note(export::save_still(&p, at, &path, &lib).map(|()| "Frame saved".into())));
    }

    fn unlink(&mut self) {
        let ids = self.project.with_linked(&self.sel);
        self.edit(|p| {
            for id in &ids {
                if let Some(c) = p.clip_mut(*id) {
                    c.link = None;
                }
            }
        });
    }

    fn link(&mut self) {
        let sel = self.sel.clone();
        self.edit(|p| {
            let l = p.new_id();
            for id in &sel {
                if let Some(c) = p.clip_mut(*id) {
                    c.link = Some(l);
                }
            }
        });
    }

    fn shortcuts(&mut self) {
        if self.dialog != Dialog::None {
            return;
        }
        if self.ctx.egui_wants_keyboard_input() {
            // Typing: leave every key to the text box, except saving.
            if self.ctx.input_mut(|i| i.consume_key(Modifiers::COMMAND, K::S)) {
                self.save(false);
            }
            return;
        }
        let events = self.ctx.input(|i| i.events.clone());
        for e in events {
            match e {
                Event::Copy => self.copy(),
                Event::Cut => {
                    self.copy();
                    self.delete(false);
                }
                Event::Paste(_) => self.paste(),
                Event::Key { key, pressed: true, modifiers, repeat, .. } => self.key(key, modifiers, repeat),
                _ => {}
            }
        }
    }

    fn key(&mut self, key: K, m: Modifiers, repeat: bool) {
        let second = self.project.fps.f64().round() as i64;
        match (key, m.command, m.shift) {
            (K::Space, false, _) if !repeat => self.toggle_play(),
            (K::K, false, _) => self.stop(),
            (K::L, false, _) if !repeat => self.faster(),
            (K::J, false, _) => self.seek(self.playhead - second),
            (K::ArrowLeft, _, false) => self.nudge(-1),
            (K::ArrowRight, _, false) => self.nudge(1),
            (K::ArrowLeft, _, true) => self.nudge(-10),
            (K::ArrowRight, _, true) => self.nudge(10),
            (K::ArrowUp, ..) => self.jump_cut(false),
            (K::ArrowDown, ..) => self.jump_cut(true),
            (K::Home, ..) => self.seek(0),
            (K::End, ..) => self.seek((self.project.duration() - 1).max(0)),
            (K::S, false, false) if !repeat => self.split(),
            (K::K | K::B, true, _) if !repeat => self.split(),
            (K::Q, false, _) if !repeat => self.trim_to_playhead(true),
            (K::W, false, _) if !repeat => self.trim_to_playhead(false),
            (K::Delete | K::Backspace, _, shift) => self.delete(shift || self.cfg.ripple),
            (K::Z, true, false) => self.step(true),
            (K::Z, true, true) | (K::Y, true, _) => self.step(false),
            (K::D, true, _) if !repeat => self.duplicate(),
            (K::A, true, false) => self.sel = self.project.clips().map(|c| c.id).collect(),
            (K::A, true, true) | (K::Escape, ..) => {
                self.sel.clear();
                self.tl.blade = false;
            }
            (K::S, true, shift) if !repeat => {
                self.save(shift);
            }
            (K::O, true, _) => self.leave(After::Open(None)),
            (K::N, true, _) => self.leave(After::New),
            (K::I, true, _) => self.pick_media(),
            (K::E | K::M, true, _) => self.open_export(),
            (K::V, false, _) => self.tl.blade = false,
            (K::C, false, _) => self.tl.blade = true,
            (K::N, false, _) => self.cfg.snap = !self.cfg.snap,
            (K::R, false, _) => self.cfg.ripple = !self.cfg.ripple,
            (K::T, false, _) if !repeat => {
                let s = panels::text_presets().swap_remove(0);
                self.add_generator("Text", Content::Text(Box::new(s.1)), None);
                self.focus_text = true;
            }
            (K::M, false, _) if !repeat => {
                let at = self.playhead;
                self.edit(|p| match p.markers.iter().position(|m| m.t == at) {
                    Some(i) => drop(p.markers.remove(i)),
                    None => p.markers.push(Marker { t: at, name: String::new() }),
                });
            }
            (K::I, false, _) => {
                let at = self.playhead;
                self.edit(|p| {
                    p.range_in = Some(at);
                    p.range_out = p.range_out.filter(|&o| o > at);
                });
            }
            (K::O, false, _) => {
                let at = self.playhead + 1;
                self.edit(|p| {
                    p.range_out = Some(at);
                    p.range_in = p.range_in.filter(|&i| i < at);
                });
            }
            (K::X, false, _) => self.edit(|p| (p.range_in, p.range_out) = (None, None)),
            (K::Plus | K::Equals, ..) => self.tl.zoom_by(1.4, self.playhead),
            (K::Minus, ..) => self.tl.zoom_by(1.0 / 1.4, self.playhead),
            (K::Z, false, true) | (K::Backslash, ..) => self.tl.fit = true,
            (K::F1, ..) => self.dialog = Dialog::Shortcuts,
            _ => {}
        }
    }

    fn nudge(&mut self, by: i64) {
        if self.playing() {
            self.stop();
        }
        self.seek(self.playhead + by);
    }

    // ---- Layout ----

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.scope(|ui| {
                egui::containers::menu::menu_style(ui.style_mut());
                self.menus(ui);
            });
            ui.separator();
            if ui
                .add_enabled_ui(!self.undo.is_empty(), |ui| icon_button(ui, icon::ARROW_U_UP_LEFT, "Undo (Ctrl+Z)", false))
                .inner
                .clicked()
            {
                self.step(true);
            }
            if ui
                .add_enabled_ui(!self.redo.is_empty(), |ui| icon_button(ui, icon::ARROW_U_UP_RIGHT, "Redo (Ctrl+Shift+Z)", false))
                .inner
                .clicked()
            {
                self.step(false);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(4.0);
                let ready = self.project.duration() > 0;
                let b = ui.add_enabled(ready, primary(format!("{}  Export", icon::EXPORT)));
                if b.on_hover_text("Save as a video (Ctrl+E)")
                    .on_disabled_hover_text("Add a clip to the timeline first")
                    .clicked()
                {
                    self.open_export();
                }
                ui.add_space(8.0);
                let p = &self.project;
                ui.label(egui::RichText::new(format!("{} × {}  ·  {} fps", p.width, p.height, p.fps.label())).color(WEAK));
                let (n, what) = self.lib.status();
                if self.importing > 0 || n > 0 {
                    ui.add_space(8.0);
                    let text = if self.importing > 0 { "Reading files".to_string() } else { what };
                    ui.add(egui::Label::new(egui::RichText::new(text).color(WEAK).small()).truncate());
                    // Not egui's spinner: that redraws the window at full speed, which would slow the work down.
                    let (r, _) = ui.allocate_exact_size(egui::vec2(18.0, 6.0), egui::Sense::hover());
                    let on = (ui.input(|i| i.time) * 3.0) as usize % 3;
                    for i in 0..3 {
                        let c = if i == on { ACCENT } else { WEAK };
                        ui.painter().circle_filled(r.left_center() + egui::vec2(3.0 + 6.0 * i as f32, 0.0), 2.0, c);
                    }
                    ui.ctx().request_repaint_after(Duration::from_millis(333));
                }
                ui.with_layout(egui::Layout::centered_and_justified(egui::Direction::LeftToRight), |ui| {
                    let name = self
                        .path
                        .as_ref()
                        .and_then(|p| p.file_stem())
                        .map_or("Untitled".into(), |n| n.to_string_lossy().into_owned());
                    ui.add(egui::Label::new(format!("{name}{}", if self.dirty() { " •" } else { "" })).truncate());
                });
            });
        });
    }

    fn menus(&mut self, ui: &mut egui::Ui) {
        let item = |ui: &mut egui::Ui, on: bool, text: &str, key: &str| {
            ui.add_enabled(on, egui::Button::new(text).shortcut_text(key).min_size(vec2(210.0, 0.0))).clicked()
        };
        ui.menu_button("File", |ui| {
            if item(ui, true, "New project", "Ctrl+N") {
                self.leave(After::New);
            }
            if item(ui, true, "Open project…", "Ctrl+O") {
                self.leave(After::Open(None));
            }
            if !self.cfg.recent.is_empty() {
                ui.menu_button("Open recent", |ui| {
                    for r in self.cfg.recent.clone() {
                        if ui
                            .button(r.file_stem().unwrap_or_default().to_string_lossy())
                            .on_hover_text(r.display().to_string())
                            .clicked()
                        {
                            self.leave(After::Open(Some(r)));
                        }
                    }
                });
            }
            if item(ui, true, "Save", "Ctrl+S") {
                self.save(false);
            }
            if item(ui, true, "Save as…", "Ctrl+Shift+S") {
                self.save(true);
            }
            ui.separator();
            if item(ui, true, "Import media…", "Ctrl+I") {
                self.pick_media();
            }
            if item(ui, true, "Import captions (.srt)…", "")
                && let Some(f) = rfd::FileDialog::new().add_filter("Captions", &["srt"]).pick_file()
            {
                self.import_srt(&f);
            }
            let has = self.project.duration() > 0;
            if item(ui, has, "Save frame as picture…", "") {
                self.save_frame();
            }
            if item(ui, has, "Export…", "Ctrl+E") {
                self.open_export();
            }
            ui.separator();
            if item(ui, true, "Settings…", "") {
                self.dialog = Dialog::Settings;
            }
            if item(ui, true, "Exit", "Alt+F4") {
                self.leave(After::Close);
            }
        });
        ui.menu_button("Edit", |ui| {
            let sel = !self.sel.is_empty();
            if item(ui, !self.undo.is_empty(), "Undo", "Ctrl+Z") {
                self.step(true);
            }
            if item(ui, !self.redo.is_empty(), "Redo", "Ctrl+Shift+Z") {
                self.step(false);
            }
            ui.separator();
            if item(ui, sel, "Cut", "Ctrl+X") {
                self.copy();
                self.delete(false);
            }
            if item(ui, sel, "Copy", "Ctrl+C") {
                self.copy();
            }
            if item(ui, !self.clipboard.is_empty(), "Paste", "Ctrl+V") {
                self.paste();
            }
            if item(ui, sel && self.attributes.is_some(), "Paste attributes", "") {
                self.paste_attributes();
            }
            if item(ui, sel, "Duplicate", "Ctrl+D") {
                self.duplicate();
            }
            if item(ui, sel, "Delete", "Del") {
                self.delete(false);
            }
            if item(ui, sel, "Delete and close gap", "Shift+Del") {
                self.delete(true);
            }
            if item(ui, true, "Select all", "Ctrl+A") {
                self.sel = self.project.clips().map(|c| c.id).collect();
            }
        });
        ui.menu_button("Clip", |ui| {
            let has = self.project.duration() > 0;
            if item(ui, has, "Split at playhead", "S") {
                self.split();
            }
            if item(ui, has, "Trim start to playhead", "Q") {
                self.trim_to_playhead(true);
            }
            if item(ui, has, "Trim end to playhead", "W") {
                self.trim_to_playhead(false);
            }
            if item(ui, has, "Freeze frame", "") {
                self.freeze();
            }
            ui.separator();
            if item(ui, !self.sel.is_empty(), "Unlink sound and picture", "") {
                self.unlink();
            }
            if item(ui, self.sel.len() > 1, "Link clips", "") {
                self.link();
            }
            ui.separator();
            if item(ui, true, "Add text", "T") {
                self.key(K::T, Modifiers::NONE, false);
            }
            if item(ui, true, "Add colour background", "") {
                self.add_generator("Colour", Content::Solid([32, 34, 40]), None);
            }
            if item(ui, true, "Add adjustment layer", "") {
                self.add_generator("Adjustment", Content::Adjustment, None);
            }
            if item(ui, true, "Add marker", "M") {
                self.key(K::M, Modifiers::NONE, false);
            }
        });
        ui.menu_button("View", |ui| {
            ui.checkbox(&mut self.pv.safe_zones, "Reels and Shorts safe zones");
            ui.checkbox(&mut self.pv.grid, "Rule of thirds grid");
            ui.separator();
            if item(ui, true, "Fit timeline", "\\") {
                self.tl.fit = true;
            }
            if item(ui, true, "Zoom in", "+") {
                self.tl.zoom_by(1.4, self.playhead);
            }
            if item(ui, true, "Zoom out", "-") {
                self.tl.zoom_by(1.0 / 1.4, self.playhead);
            }
        });
        ui.menu_button("Help", |ui| {
            if item(ui, true, "Keyboard shortcuts", "F1") {
                self.dialog = Dialog::Shortcuts;
            }
            ui.separator();
            ui.label(egui::RichText::new(concat!("FreeCut ", env!("CARGO_PKG_VERSION"))).color(WEAK));
        });
    }

    fn draw_toasts(&mut self, ctx: &egui::Context) {
        self.toasts.retain(|t| t.2.elapsed() < Duration::from_secs(if t.1 { 7 } else { 3 }));
        if self.toasts.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("toasts"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .anchor(egui::Align2::CENTER_TOP, [0.0, 52.0])
            .show(ctx, |ui| {
                for (s, bad, _) in &self.toasts {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        ui.set_max_width(520.0);
                        ui.horizontal(|ui| {
                            let (i, c) = if *bad { (icon::WARNING, DANGER) } else { (icon::CHECK, OK) };
                            ui.label(egui::RichText::new(i).color(c).size(16.0));
                            ui.add(egui::Label::new(s).wrap());
                        });
                    });
                }
            });
        ctx.request_repaint_after(Duration::from_millis(500));
    }
}

impl eframe::App for App {
    #[cfg(feature = "automation")]
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        self.robot.drive(ctx, raw);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(feature = "automation")]
        if self.robot.busy() {
            ctx.request_repaint_after(Duration::from_millis(10));
        }
        self.receive();
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close && self.dirty() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.dialog = Dialog::Unsaved(After::Close);
        }
        self.shortcuts();
        self.tick();

        let bar = egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::symmetric(8, 5));
        egui::Panel::top("bar").frame(bar).show_separator_line(false).show(ui, |ui| self.top_bar(ui));
        let height = ui.available_height();
        egui::Panel::bottom("timeline")
            .frame(egui::Frame::new().fill(BG))
            .resizable(true)
            .default_size((height * 0.4).clamp(220.0, 420.0))
            .size_range(150.0..=height * 0.75)
            .show(ui, |ui| self.timeline(ui));
        let side = egui::Frame::new().fill(PANEL).inner_margin(egui::Margin::same(8));
        egui::Panel::left("library")
            .frame(side)
            .resizable(true)
            .default_size(290.0)
            .size_range(210.0..=460.0)
            .show(ui, |ui| self.library(ui));
        egui::Panel::right("inspector")
            .frame(side)
            .resizable(true)
            .default_size(300.0)
            .size_range(260.0..=420.0)
            .show(ui, |ui| self.inspector(ui));
        egui::CentralPanel::default().frame(egui::Frame::new().fill(BG)).show(ui, |ui| self.preview(ui));

        self.dropped_files(&ctx);
        self.dialogs(&ctx);
        self.draw_toasts(&ctx);
        self.commit();
        #[cfg(feature = "automation")]
        if let Some(p) = self.robot.dump.take() {
            store::save(&self.project, &p).unwrap();
            println!("playhead {} selected {} undo {}", self.playhead, self.sel.len(), self.undo.len());
        }
        self.sync();
        self.autosave();
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map_or("Untitled".into(), |n| n.to_string_lossy().into_owned());
        let title = format!("{}{name} - FreeCut", if self.dirty() { "• " } else { "" });
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        self.cfg.save();
    }
}

impl App {
    fn dropped_files(&mut self, ctx: &egui::Context) {
        let files: Vec<PathBuf> =
            ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| p.is_file()).collect());
        if files.is_empty() {
            return;
        }
        if self.dialog == Dialog::Welcome {
            self.dialog = Dialog::None;
        }
        let place = ctx.pointer_latest_pos().and_then(|p| self.tl.locate(p, &self.project));
        self.import(files, place);
    }
}
