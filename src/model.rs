//! The project document. Plain data: everything here is cheap to clone and saved as JSON.
//!
//! Timeline positions are whole frames at the sequence frame rate. Positions inside a
//! source file are seconds, so a clip keeps its content when the sequence rate changes.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub type Id = u64;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct Fps {
    pub num: u32,
    pub den: u32,
}

impl Fps {
    pub const fn new(num: u32, den: u32) -> Self {
        Self { num, den }
    }
    pub fn f64(self) -> f64 {
        self.num as f64 / self.den as f64
    }
    /// Seconds per frame.
    pub fn spf(self) -> f64 {
        self.den as f64 / self.num as f64
    }
    /// Closest common rate, so 29.97 stays exactly 30000/1001.
    pub fn from_f64(v: f64) -> Self {
        for f in FPS_PRESETS {
            if (f.f64() - v).abs() < 0.006 {
                return f;
            }
        }
        Self::new((v.clamp(1.0, 240.0) * 1000.0).round() as u32, 1000)
    }
    pub fn label(self) -> String {
        let s = format!("{:.3}", self.f64());
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

pub const FPS_PRESETS: [Fps; 10] = [
    Fps::new(12, 1),
    Fps::new(15, 1),
    Fps::new(24000, 1001),
    Fps::new(24, 1),
    Fps::new(25, 1),
    Fps::new(30000, 1001),
    Fps::new(30, 1),
    Fps::new(50, 1),
    Fps::new(60, 1),
    Fps::new(120, 1),
];

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum MediaKind {
    Video,
    Audio,
    Image,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Media {
    pub id: Id,
    pub path: PathBuf,
    pub name: String,
    pub kind: MediaKind,
    /// Seconds. Zero for images.
    pub duration: f64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub has_audio: bool,
    #[serde(default)]
    pub has_alpha: bool,
    #[serde(default)]
    pub hdr: bool,
    /// HDR in the HLG form phones record, rather than PQ.
    #[serde(default)]
    pub hlg: bool,
    #[serde(default)]
    pub interlaced: bool,
    /// Colour matrix is missing from the file and should be read as BT.709.
    #[serde(default)]
    pub assume_709: bool,
    #[serde(default)]
    pub codec: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Ease {
    Linear,
    #[default]
    Smooth,
    Hold,
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Key {
    /// Frames from the clip start. May fall outside the clip after trimming.
    pub t: i64,
    pub v: f32,
    #[serde(default)]
    pub ease: Ease,
}

/// A number that can be keyframed.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Anim {
    pub v: f32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keys: Vec<Key>,
}

impl Anim {
    pub fn new(v: f32) -> Self {
        Self { v, keys: vec![] }
    }
    pub fn at(&self, t: f64) -> f32 {
        let (Some(first), Some(last)) = (self.keys.first(), self.keys.last()) else {
            return self.v;
        };
        if t <= first.t as f64 {
            return first.v;
        }
        if t >= last.t as f64 {
            return last.v;
        }
        let i = self.keys.partition_point(|k| k.t as f64 <= t);
        let (a, b) = (self.keys[i - 1], self.keys[i]);
        let p = ((t - a.t as f64) / (b.t - a.t) as f64) as f32;
        let p = match a.ease {
            Ease::Linear => p,
            Ease::Smooth => p * p * (3.0 - 2.0 * p),
            Ease::Hold => 0.0,
        };
        a.v + (b.v - a.v) * p
    }
    /// Change the value at `t`: moves the key there, or adds one if already animated.
    pub fn set(&mut self, t: i64, v: f32) {
        if self.keys.is_empty() {
            self.v = v;
        } else {
            self.set_key(t, v);
        }
    }
    pub fn set_key(&mut self, t: i64, v: f32) {
        match self.keys.binary_search_by_key(&t, |k| k.t) {
            Ok(i) => self.keys[i].v = v,
            Err(i) => self.keys.insert(i, Key { t, v, ease: Ease::default() }),
        }
    }
    pub fn key_at(&self, t: i64) -> Option<usize> {
        self.keys.binary_search_by_key(&t, |k| k.t).ok()
    }
    pub fn remove_key(&mut self, i: usize) {
        let k = self.keys.remove(i);
        if self.keys.is_empty() {
            self.v = k.v;
        }
    }
    pub fn max(&self) -> f32 {
        self.keys.iter().map(|k| k.v).fold(if self.keys.is_empty() { self.v } else { f32::MIN }, f32::max)
    }
}

#[allow(clippy::enum_variant_names)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Fit {
    #[default]
    Fit,
    Fill,
    Stretch,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Blend {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Add,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Grade {
    /// Stops.
    pub exposure: f32,
    /// The rest are -100..100.
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub temperature: f32,
    pub tint: f32,
    pub saturation: f32,
    pub fade: f32,
    pub lut: Option<PathBuf>,
    pub lut_mix: f32,
}

impl Default for Grade {
    fn default() -> Self {
        Self {
            exposure: 0.0,
            contrast: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            temperature: 0.0,
            tint: 0.0,
            saturation: 0.0,
            fade: 0.0,
            lut: None,
            lut_mix: 100.0,
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Effects {
    /// 0..100
    pub blur: f32,
    pub sharpen: f32,
    pub vignette: f32,
    pub chroma: bool,
    pub chroma_color: [u8; 3],
    pub chroma_tolerance: f32,
    pub chroma_softness: f32,
}

impl Default for Effects {
    fn default() -> Self {
        Self {
            blur: 0.0,
            sharpen: 0.0,
            vignette: 0.0,
            chroma: false,
            chroma_color: [0, 220, 60],
            chroma_tolerance: 35.0,
            chroma_softness: 15.0,
        }
    }
}

macro_rules! named_enum {
    ($name:ident { $first:ident = $fl:literal, $($var:ident = $label:literal),* $(,)? }) => {
        #[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, Serialize, Deserialize)]
        pub enum $name { #[default] $first, $($var),* }
        impl $name {
            pub const ALL: &'static [Self] = &[Self::$first, $(Self::$var),*];
            pub fn label(self) -> &'static str {
                match self { Self::$first => $fl, $(Self::$var => $label),* }
            }
        }
    };
}

named_enum!(TransKind {
    Dissolve = "Cross dissolve",
    DipBlack = "Dip to black",
    DipWhite = "Dip to white",
    WipeLeft = "Wipe left",
    WipeRight = "Wipe right",
    WipeUp = "Wipe up",
    WipeDown = "Wipe down",
    SlideLeft = "Slide left",
    SlideRight = "Slide right",
    SlideUp = "Slide up",
    PushLeft = "Push left",
    PushUp = "Push up",
    Zoom = "Zoom",
    Iris = "Iris",
    Blur = "Blur",
});

named_enum!(TextAnim {
    None = "None",
    Fade = "Fade",
    Pop = "Pop",
    SlideUp = "Slide up",
    SlideDown = "Slide down",
    Typewriter = "Typewriter",
    Words = "Word by word",
});

/// Lives on the incoming clip and covers its first `dur` frames.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Transition {
    pub kind: TransKind,
    pub dur: i64,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, Serialize, Deserialize)]
pub enum TextAlign {
    Left,
    #[default]
    Center,
    Right,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TextStyle {
    pub text: String,
    pub font: String,
    /// Pixels on a canvas whose short side is 1080.
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub uppercase: bool,
    pub color: [u8; 4],
    pub align: TextAlign,
    pub line_height: f32,
    pub letter_spacing: f32,
    /// Wrap width as a fraction of the canvas.
    pub max_width: f32,
    pub stroke: f32,
    pub stroke_color: [u8; 4],
    pub shadow: f32,
    pub shadow_color: [u8; 4],
    pub background: bool,
    pub background_color: [u8; 4],
    pub background_radius: f32,
    pub highlight: bool,
    pub highlight_color: [u8; 4],
    pub anim_in: TextAnim,
    pub anim_out: TextAnim,
    /// Seconds.
    pub anim_dur: f32,
}

impl Default for TextStyle {
    fn default() -> Self {
        Self {
            text: "Your text".into(),
            font: "Segoe UI".into(),
            size: 96.0,
            bold: true,
            italic: false,
            uppercase: false,
            color: [255, 255, 255, 255],
            align: TextAlign::Center,
            line_height: 1.15,
            letter_spacing: 0.0,
            max_width: 0.86,
            stroke: 0.0,
            stroke_color: [0, 0, 0, 255],
            shadow: 0.0,
            shadow_color: [0, 0, 0, 200],
            background: false,
            background_color: [0, 0, 0, 200],
            background_radius: 18.0,
            highlight: false,
            highlight_color: [255, 214, 10, 255],
            anim_in: TextAnim::None,
            anim_out: TextAnim::None,
            anim_dur: 0.35,
        }
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub enum Content {
    Media(Id),
    Text(Box<TextStyle>),
    Solid([u8; 3]),
    /// Grades everything below it.
    Adjustment,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Clip {
    pub id: Id,
    pub name: String,
    pub content: Content,
    pub start: i64,
    pub dur: i64,
    /// Seconds into the source where the clip begins.
    #[serde(default)]
    pub src_in: f64,
    #[serde(default = "one")]
    pub speed: f64,
    /// Clips sharing a link id select, move and trim together.
    #[serde(default)]
    pub link: Option<Id>,
    #[serde(flatten)]
    pub props: Props,
}

fn one() -> f64 {
    1.0
}

/// Everything "paste attributes" copies.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Props {
    /// Offset from the canvas centre, as a fraction of the canvas size.
    pub x: Anim,
    pub y: Anim,
    pub scale: Anim,
    pub rotation: Anim,
    pub opacity: Anim,
    pub fit: Fit,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Left, top, right, bottom fractions.
    pub crop: [f32; 4],
    pub blend: Blend,
    /// Fill empty canvas with a blurred copy of the clip.
    pub blur_bg: bool,
    pub grade: Grade,
    pub fx: Effects,
    pub gain_db: Anim,
    pub denoise: bool,
    pub keep_pitch: bool,
    pub fade_in: i64,
    pub fade_out: i64,
    pub transition: Option<Transition>,
}

impl Default for Props {
    fn default() -> Self {
        Self {
            x: Anim::new(0.0),
            y: Anim::new(0.0),
            scale: Anim::new(1.0),
            rotation: Anim::new(0.0),
            opacity: Anim::new(1.0),
            fit: Fit::Fit,
            flip_h: false,
            flip_v: false,
            crop: [0.0; 4],
            blend: Blend::Normal,
            blur_bg: false,
            grade: Grade::default(),
            fx: Effects::default(),
            gain_db: Anim::new(0.0),
            denoise: false,
            keep_pitch: true,
            fade_in: 0,
            fade_out: 0,
            transition: None,
        }
    }
}

impl Props {
    pub fn anims_mut(&mut self) -> [&mut Anim; 6] {
        [&mut self.x, &mut self.y, &mut self.scale, &mut self.rotation, &mut self.opacity, &mut self.gain_db]
    }
    pub fn anims(&self) -> [&Anim; 6] {
        [&self.x, &self.y, &self.scale, &self.rotation, &self.opacity, &self.gain_db]
    }
    pub fn shift_keys(&mut self, by: i64) {
        for a in self.anims_mut() {
            a.keys.iter_mut().for_each(|k| k.t += by);
        }
    }
}

impl Clip {
    pub fn new(id: Id, name: impl Into<String>, content: Content, start: i64, dur: i64) -> Self {
        Self {
            id,
            name: name.into(),
            content,
            start,
            dur: dur.max(1),
            src_in: 0.0,
            speed: 1.0,
            link: None,
            props: Props::default(),
        }
    }
    pub fn end(&self) -> i64 {
        self.start + self.dur
    }
    pub fn contains(&self, f: i64) -> bool {
        f >= self.start && f < self.end()
    }
    pub fn media(&self) -> Option<Id> {
        match self.content {
            Content::Media(m) => Some(m),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum TrackKind {
    Video,
    Audio,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Track {
    pub id: Id,
    pub kind: TrackKind,
    /// Sorted by start, never overlapping.
    pub clips: Vec<Clip>,
    /// Hidden for video tracks, silent for audio tracks.
    #[serde(default)]
    pub muted: bool,
    #[serde(default)]
    pub solo: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub gain_db: f32,
}

impl Track {
    pub fn clip_at(&self, f: i64) -> Option<&Clip> {
        let i = self.clips.partition_point(|c| c.start <= f);
        self.clips[..i].last().filter(|c| c.contains(f))
    }
    /// The clip that ends exactly where `clip` starts.
    pub fn prev_adjacent(&self, clip: &Clip) -> Option<&Clip> {
        let i = self.clips.partition_point(|c| c.start < clip.start);
        self.clips[..i].last().filter(|c| c.end() == clip.start)
    }
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Marker {
    pub t: i64,
    pub name: String,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Project {
    pub version: u32,
    pub width: u32,
    pub height: u32,
    pub fps: Fps,
    #[serde(default)]
    pub background: [u8; 3],
    pub media: Vec<Media>,
    /// Video tracks bottom to top, then audio tracks top to bottom.
    pub tracks: Vec<Track>,
    #[serde(default)]
    pub markers: Vec<Marker>,
    #[serde(default)]
    pub range_in: Option<i64>,
    #[serde(default)]
    pub range_out: Option<i64>,
    pub next_id: Id,
}

impl Default for Project {
    fn default() -> Self {
        let mut p = Self {
            version: 1,
            width: 1080,
            height: 1920,
            fps: Fps::new(30, 1),
            background: [0, 0, 0],
            media: vec![],
            tracks: vec![],
            markers: vec![],
            range_in: None,
            range_out: None,
            next_id: 1,
        };
        for k in [TrackKind::Video, TrackKind::Video, TrackKind::Audio, TrackKind::Audio] {
            p.add_track(k);
        }
        p
    }
}

impl Project {
    pub fn new_id(&mut self) -> Id {
        self.next_id += 1;
        self.next_id - 1
    }
    pub fn media(&self, id: Id) -> Option<&Media> {
        self.media.iter().find(|m| m.id == id)
    }
    pub fn duration(&self) -> i64 {
        self.tracks.iter().filter_map(|t| t.clips.last()).map(Clip::end).max().unwrap_or(0)
    }
    pub fn clips(&self) -> impl Iterator<Item = &Clip> {
        self.tracks.iter().flat_map(|t| &t.clips)
    }
    pub fn clip(&self, id: Id) -> Option<&Clip> {
        self.clips().find(|c| c.id == id)
    }
    pub fn clip_mut(&mut self, id: Id) -> Option<&mut Clip> {
        self.tracks.iter_mut().flat_map(|t| &mut t.clips).find(|c| c.id == id)
    }
    pub fn track_of(&self, clip: Id) -> Option<usize> {
        self.tracks.iter().position(|t| t.clips.iter().any(|c| c.id == clip))
    }
    pub fn tracks_of(&self, kind: TrackKind) -> Vec<usize> {
        (0..self.tracks.len()).filter(|&i| self.tracks[i].kind == kind).collect()
    }
    pub fn track_name(&self, i: usize) -> String {
        let kind = self.tracks[i].kind;
        let n = self.tracks[..=i].iter().filter(|t| t.kind == kind).count();
        format!("{}{n}", if kind == TrackKind::Video { "V" } else { "A" })
    }
    pub fn secs(&self, frames: i64) -> f64 {
        frames as f64 * self.fps.spf()
    }
    pub fn frames(&self, secs: f64) -> i64 {
        (secs * self.fps.f64()).round() as i64
    }
    /// Longest the clip could be from its current in point, in frames.
    pub fn max_dur(&self, c: &Clip) -> i64 {
        match c.media().and_then(|m| self.media(m)) {
            Some(m) if m.kind != MediaKind::Image => {
                ((m.duration - c.src_in) / c.speed * self.fps.f64() + 0.5).floor().max(1.0) as i64
            }
            _ => i64::MAX / 4,
        }
    }
    /// How far the start could be dragged left, in frames.
    pub fn head_room(&self, c: &Clip) -> i64 {
        match c.media().and_then(|m| self.media(m)) {
            Some(m) if m.kind != MediaKind::Image => (c.src_in / c.speed * self.fps.f64() + 0.01).floor() as i64,
            _ => i64::MAX / 4,
        }
    }
    pub fn timecode(&self, f: i64) -> String {
        let r = self.fps.f64().round().max(1.0) as i64;
        let f = f.max(0);
        let s = f / r;
        format!("{:02}:{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60, f % r)
    }
}
