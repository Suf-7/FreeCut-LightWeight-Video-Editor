//! Titles and captions: shaping with cosmic-text (any script, with font fallback), drawing with
//! tiny-skia so outlines, shadows and boxes stay crisp at any size.

use crate::decode::Buf;
use crate::model::*;
use cosmic_text::{Attrs, Buffer, Command, Family, FontSystem, Metrics, Shaping, Style, SwashCache, SwashContent, Weight, Wrap};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use tiny_skia::{FillRule, LineJoin, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Rect, Stroke, Transform};

fn fonts() -> &'static Mutex<FontSystem> {
    static F: OnceLock<Mutex<FontSystem>> = OnceLock::new();
    F.get_or_init(|| Mutex::new(FontSystem::new()))
}

/// Weights other than regular and bold are listed as fonts of their own, like "Arial Black".
const WEIGHTS: [(&str, u16); 7] =
    [("Thin", 100), ("Extralight", 200), ("Light", 300), ("Medium", 500), ("Semibold", 600), ("Extrabold", 800), ("Black", 900)];

/// Font names on this computer. Slow the first time, so call it from a thread.
pub fn families() -> Vec<String> {
    let f = fonts().lock().unwrap();
    let mut v: Vec<String> = f
        .db()
        .faces()
        .filter_map(|f| {
            let family = &f.families.first()?.0;
            Some(match WEIGHTS.iter().find(|w| w.1 == f.weight.0) {
                Some((name, _)) if !family.ends_with(name) => format!("{family} {name}"),
                _ => family.clone(),
            })
        })
        .collect();
    v.sort_by_key(|s| s.to_lowercase());
    v.dedup();
    v
}

/// Turn a listed name back into a family and a weight that family really has.
fn resolve(fs: &FontSystem, name: &str, bold: bool) -> (String, u16) {
    let want = if bold { 700 } else { 400 };
    let closest = |family: &str, want: u16| {
        let ours = |f: &&cosmic_text::fontdb::FaceInfo| f.families.iter().any(|n| n.0 == family);
        fs.db().faces().filter(ours).map(|f| f.weight.0).min_by_key(|w| w.abs_diff(want))
    };
    if let Some(w) = closest(name, want) {
        return (name.into(), w);
    }
    for (suffix, weight) in WEIGHTS {
        if let Some(family) = name.strip_suffix(suffix).map(str::trim_end)
            && let Some(w) = closest(family, weight)
        {
            return (family.into(), w);
        }
    }
    (name.into(), want)
}

#[derive(PartialEq, Eq, Hash, Clone)]
struct Key {
    style: String,
    w: u32,
    h: u32,
    level: u32,
    shown: Option<usize>,
    active: Option<usize>,
}

pub struct TextEngine {
    swash: SwashCache,
    cache: HashMap<Key, (Arc<Buf>, u64)>,
    tick: u64,
}

/// Number of characters and words, for reveal effects.
pub fn counts(s: &TextStyle) -> (usize, usize) {
    (s.text.chars().filter(|c| !c.is_whitespace()).count(), s.text.split_whitespace().count())
}

fn layout(fs: &mut FontSystem, s: &TextStyle, width: f32, size: f32) -> (String, Buffer) {
    let text = if s.uppercase { s.text.to_uppercase() } else { s.text.clone() };
    let mut buf = Buffer::new(fs, Metrics::new(size, size * s.line_height.max(0.5)));
    buf.set_wrap(Wrap::WordOrGlyph);
    buf.set_size(Some((width * s.max_width).max(size)), None);
    // Asking for a weight the family lacks would fall back to a different font.
    let (family, weight) = resolve(fs, &s.font, s.bold);
    let slant = if s.italic { Style::Italic } else { Style::Normal };
    let mut attrs = Attrs::new().family(Family::Name(&family)).weight(Weight(weight)).style(slant);
    if s.letter_spacing != 0.0 {
        attrs = attrs.letter_spacing(s.letter_spacing / 100.0);
    }
    buf.set_text(&text, &attrs, Shaping::Advanced, None);
    buf.shape_until_scroll(fs, false);
    (text, buf)
}

/// Size of a text block in canvas pixels, for the handles on the preview.
pub fn measure(s: &TextStyle, w: u32, h: u32) -> (f32, f32) {
    type Last = Option<(TextStyle, u32, u32, (f32, f32))>;
    static LAST: Mutex<Last> = Mutex::new(None);
    let mut last = LAST.lock().unwrap();
    if let Some((ls, lw, lh, size)) = &*last
        && ls == s
        && (*lw, *lh) == (w, h)
    {
        return *size;
    }
    let size = (s.size * w.min(h) as f32 / 1080.0).max(1.0);
    let (_, buf) = layout(&mut fonts().lock().unwrap(), s, w as f32, size);
    let bw = buf.layout_runs().map(|r| r.line_w).fold(0.0f32, f32::max);
    let bh = buf.layout_runs().map(|r| r.line_top + r.line_height).fold(0.0f32, f32::max);
    let out = (bw + size * 0.64, bh + size * 0.28);
    *last = Some((s.clone(), w, h, out));
    out
}

struct Glyph {
    path: Option<Path>,
    image: Option<(Pixmap, i32, i32)>,
    word: usize,
}

impl TextEngine {
    pub fn new() -> Self {
        Self { swash: SwashCache::new(), cache: HashMap::new(), tick: 0 }
    }

    /// Draw text for a `w`x`h` canvas, `level` times larger than needed. The picture is centred
    /// on the middle of the text block. `shown` limits how many characters are visible and
    /// `active` is the highlighted word.
    pub fn draw(
        &mut self,
        s: &TextStyle,
        w: u32,
        h: u32,
        level: f32,
        shown: Option<usize>,
        active: Option<usize>,
    ) -> Option<Arc<Buf>> {
        self.tick += 1;
        let active = active.filter(|_| s.highlight);
        let key = Key { style: serde_json::to_string(s).ok()?, w, h, level: (level * 100.0) as u32, shown, active };
        if let Some(e) = self.cache.get_mut(&key) {
            e.1 = self.tick;
            return Some(e.0.clone());
        }
        let b = Arc::new(self.raster(s, w, h, level, shown, active)?);
        if self.cache.len() >= 24 {
            let old = self.cache.iter().min_by_key(|e| e.1.1).map(|e| e.0.clone())?;
            self.cache.remove(&old);
        }
        self.cache.insert(key, (b.clone(), self.tick));
        Some(b)
    }

    fn raster(&mut self, s: &TextStyle, w: u32, h: u32, level: f32, shown: Option<usize>, active: Option<usize>) -> Option<Buf> {
        let mut fs = fonts().lock().unwrap();
        let unit = w.min(h) as f32 / 1080.0 * level;
        let size = (s.size * unit).max(1.0);
        let (text, buf) = layout(&mut fs, s, w as f32 * level, size);

        // Character and word numbers by (line, byte offset), so right-to-left text reveals properly.
        let mut order: HashMap<(usize, usize), (usize, usize)> = HashMap::new();
        let (mut chars, mut words) = (0, 0);
        for (li, line) in text.lines().enumerate() {
            let mut in_word = false;
            for (bi, c) in line.char_indices() {
                if c.is_whitespace() {
                    in_word = false;
                } else {
                    if !in_word {
                        words += 1;
                    }
                    in_word = true;
                    order.insert((li, bi), (chars, words - 1));
                    chars += 1;
                }
            }
        }

        let block = buf.layout_runs().map(|r| r.line_w).fold(0.0f32, f32::max);
        let mut glyphs = vec![];
        let mut lines = vec![];
        let mut height = 0.0f32;
        for run in buf.layout_runs() {
            let x0 = match s.align {
                TextAlign::Left => 0.0,
                TextAlign::Center => (block - run.line_w) / 2.0,
                TextAlign::Right => block - run.line_w,
            };
            // Undo the engine's own alignment, which right-aligns right-to-left lines.
            let left = run.glyphs.iter().map(|g| g.x).fold(f32::MAX, f32::min);
            let dx = if left == f32::MAX { 0.0 } else { x0 - left };
            height = height.max(run.line_top + run.line_height);
            if run.line_w > 0.0 {
                lines.push((x0, run.line_top, run.line_w, run.line_height));
            }
            for g in run.glyphs {
                let Some(&(ci, word)) = order.get(&(run.line_i, g.start)) else { continue };
                if shown.is_some_and(|n| ci >= n) {
                    continue;
                }
                let p = g.physical((dx, run.line_y), 1.0);
                let emoji = self.swash.get_image_uncached(&mut fs, p.cache_key).filter(|i| i.content == SwashContent::Color);
                if let Some(img) = emoji {
                    let (iw, ih) = (img.placement.width, img.placement.height);
                    let mut px = Pixmap::new(iw.max(1), ih.max(1))?;
                    for (d, s) in px.data_mut().as_chunks_mut::<4>().0.iter_mut().zip(img.data.as_chunks::<4>().0) {
                        for i in 0..3 {
                            d[i] = (s[i] as u32 * s[3] as u32 / 255) as u8;
                        }
                        d[3] = s[3];
                    }
                    glyphs.push(Glyph { path: None, image: Some((px, p.x + img.placement.left, p.y - img.placement.top)), word });
                } else if let Some(cmds) = self.swash.get_outline_commands_uncached(&mut fs, p.cache_key) {
                    let ox = p.x as f32 + p.cache_key.x_bin.as_float();
                    let oy = p.y as f32 + p.cache_key.y_bin.as_float();
                    if let Some(path) = outline(&cmds, ox, oy) {
                        glyphs.push(Glyph { path: Some(path), image: None, word });
                    }
                }
            }
        }

        let stroke = s.stroke * unit * 2.0;
        let shadow = s.shadow * unit;
        let (pad_x, pad_y) = (size * 0.32, size * 0.14);
        let margin = (stroke + shadow * 3.0 + pad_x + size * 0.35).ceil();
        let (pw, ph) = (((block + margin * 2.0) as u32).clamp(1, 8192), ((height + margin * 2.0) as u32).clamp(1, 8192));
        let mut pm = Pixmap::new(pw, ph)?;
        let at = Transform::from_translate(margin, margin);
        let paint = |c: [u8; 4]| {
            let mut p = Paint { anti_alias: true, ..Default::default() };
            p.set_color_rgba8(c[0], c[1], c[2], c[3]);
            p
        };

        if s.background && !(shown == Some(0)) {
            let bg = paint(s.background_color);
            let mut pb = PathBuilder::new();
            for &(x, y, lw, lh) in &lines {
                // Lines overlap slightly so a multi-line box has no seams.
                rounded(&mut pb, x - pad_x, y - pad_y, lw + pad_x * 2.0, lh + pad_y * 2.0, s.background_radius * unit);
            }
            if let Some(p) = pb.finish() {
                pm.fill_path(&p, &bg, FillRule::Winding, at, None);
            }
        }
        let line = Stroke { width: stroke, line_join: LineJoin::Round, ..Default::default() };
        if shadow > 0.0 {
            let mut sh = Pixmap::new(pw, ph)?;
            let off = at.post_translate(shadow * 0.35, shadow * 0.6);
            let ink = paint(s.shadow_color);
            for p in glyphs.iter().filter_map(|g| g.path.as_ref()) {
                sh.fill_path(p, &ink, FillRule::Winding, off, None);
                if stroke > 0.0 {
                    sh.stroke_path(p, &ink, &line, off, None);
                }
            }
            let mut b = Buf { w: pw as usize, h: ph as usize, px: sh.data().to_vec(), opaque: false };
            crate::render::box_blur(&mut b, (shadow * 0.5).ceil() as usize, 2);
            sh.data_mut().copy_from_slice(&b.px);
            pm.draw_pixmap(0, 0, sh.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        }
        if stroke > 0.0 {
            let ink = paint(s.stroke_color);
            for p in glyphs.iter().filter_map(|g| g.path.as_ref()) {
                pm.stroke_path(p, &ink, &line, at, None);
            }
        }
        let (normal, lit) = (paint(s.color), paint(s.highlight_color));
        for g in &glyphs {
            if let Some(p) = &g.path {
                pm.fill_path(p, if active == Some(g.word) { &lit } else { &normal }, FillRule::Winding, at, None);
            }
            if let Some((img, x, y)) = &g.image {
                pm.draw_pixmap(*x, *y, img.as_ref(), &PixmapPaint::default(), at, None);
            }
        }
        Some(Buf { w: pw as usize, h: ph as usize, px: pm.take(), opaque: false })
    }
}

fn outline(cmds: &[Command], ox: f32, oy: f32) -> Option<Path> {
    let mut b = PathBuilder::new();
    // Font outlines point up, pixels go down.
    let (x, y) = (|v: f32| ox + v, |v: f32| oy - v);
    for c in cmds {
        match c {
            Command::MoveTo(p) => b.move_to(x(p.x), y(p.y)),
            Command::LineTo(p) => b.line_to(x(p.x), y(p.y)),
            Command::QuadTo(a, p) => b.quad_to(x(a.x), y(a.y), x(p.x), y(p.y)),
            Command::CurveTo(a, c, p) => b.cubic_to(x(a.x), y(a.y), x(c.x), y(c.y), x(p.x), y(p.y)),
            Command::Close => b.close(),
        }
    }
    b.finish()
}

fn rounded(b: &mut PathBuilder, x: f32, y: f32, w: f32, h: f32, r: f32) {
    let r = r.min(w / 2.0).min(h / 2.0);
    if r < 0.5 {
        if let Some(rc) = Rect::from_xywh(x, y, w, h) {
            b.push_rect(rc);
        }
        return;
    }
    let k = r * 0.5523;
    let (x1, y1) = (x + w, y + h);
    b.move_to(x + r, y);
    b.line_to(x1 - r, y);
    b.cubic_to(x1 - r + k, y, x1, y + r - k, x1, y + r);
    b.line_to(x1, y1 - r);
    b.cubic_to(x1, y1 - r + k, x1 - r + k, y1, x1 - r, y1);
    b.line_to(x + r, y1);
    b.cubic_to(x + r - k, y1, x, y1 - r + k, x, y1 - r);
    b.line_to(x, y + r);
    b.cubic_to(x, y + r - k, x + r - k, y, x + r, y);
    b.close();
}
