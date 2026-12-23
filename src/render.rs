//! Composes one frame of the timeline on the CPU. Preview and export both use this code, so an
//! exported file always matches what was on screen.

use crate::decode::{Buf, Decoder};
use crate::media::Library;
use crate::model::*;
use crate::text::{self, TextEngine};
use rayon::prelude::*;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub struct Renderer {
    pub dec: Decoder,
    text: TextEngine,
    luts: HashMap<PathBuf, Option<Arc<Lut>>>,
    lib: Library,
    pub proxies: bool,
    /// Rate at which frames will be asked for, used to set decoder rates.
    pub out_fps: f64,
}

/// Where and how a layer lands on the canvas.
struct Place {
    cx: f32,
    cy: f32,
    w: f32,
    h: f32,
    rot: f32,
    flip_h: bool,
    flip_v: bool,
    crop: [f32; 4],
    opacity: f32,
    blend: Blend,
}

/// Base size of a clip on a canvas before its scale is applied.
pub fn fitted(fit: Fit, sw: f64, sh: f64, cw: f64, ch: f64) -> (f64, f64) {
    if sw <= 0.0 || sh <= 0.0 {
        return (cw, ch);
    }
    let k = match fit {
        Fit::Fit => (cw / sw).min(ch / sh),
        Fit::Fill => (cw / sw).max(ch / sh),
        Fit::Stretch => return (cw, ch),
    };
    (sw * k, sh * k)
}

/// Decode size steps, so dragging the scale slider does not restart FFmpeg on every pixel.
fn level(scale: f32) -> f64 {
    for l in [0.25, 0.5, 1.0, 1.5, 2.0, 3.0, 4.0] {
        if scale <= l + 0.001 {
            return l as f64;
        }
    }
    6.0
}

impl Renderer {
    pub fn new(lib: Library, dec: Decoder) -> Self {
        Self { dec, text: TextEngine::new(), luts: HashMap::new(), lib, proxies: false, out_fps: 30.0 }
    }

    /// Draw the timeline at `pos` frames (fractions allowed when exporting at another rate).
    pub fn frame(&mut self, p: &Project, pos: f64, w: usize, h: usize) -> Buf {
        self.dec.begin_frame();
        let mut canvas = Buf::raw(w, h);
        let bg = [p.background[0], p.background[1], p.background[2], 255];
        canvas.px.as_chunks_mut::<4>().0.fill(bg);
        let at = (pos + 1e-6).floor() as i64;
        for t in p.tracks.iter().filter(|t| t.kind == TrackKind::Video && !t.muted) {
            let Some(c) = t.clip_at(at) else { continue };
            let local = pos - c.start as f64;
            match c.props.transition {
                Some(tr) if local < tr.dur as f64 => {
                    let k = ((local + 0.5) / tr.dur as f64).clamp(0.0, 1.0) as f32;
                    let mut a = canvas.copy();
                    if let Some(prev) = t.prev_adjacent(c) {
                        self.layer(p, prev, pos - prev.start as f64, &mut a);
                    }
                    self.layer(p, c, local, &mut canvas);
                    canvas = transition(tr.kind, a, canvas, k);
                }
                _ => self.layer(p, c, local, &mut canvas),
            }
        }
        canvas
    }

    /// Open decoders for clips that are about to start.
    pub fn warm(&mut self, p: &Project, pos: i64, w: usize, h: usize) {
        let ahead = pos + p.frames(1.2);
        for t in p.tracks.iter().filter(|t| t.kind == TrackKind::Video && !t.muted) {
            for c in t.clips.iter().filter(|c| c.start > pos && c.start <= ahead) {
                let Some(m) = c.media().and_then(|m| p.media(m)) else { continue };
                // A plain cut in continuous footage carries on with the stream already playing.
                let continuous = c.props.transition.is_none()
                    && t.prev_adjacent(c).is_some_and(|a| {
                        a.media() == c.media()
                            && a.speed == c.speed
                            && (a.src_in + p.secs(a.dur) * a.speed - c.src_in).abs() < 0.01
                            && self.decode_size(p, a, m, w, h) == self.decode_size(p, c, m, w, h)
                    });
                if continuous {
                    continue;
                }
                let (dw, dh) = self.decode_size(p, c, m, w, h);
                let path = self.source(m);
                self.dec.warm(m, &path, c.src_in, c.speed / self.out_fps, dw, dh);
            }
        }
    }

    fn source(&self, m: &Media) -> PathBuf {
        self.proxies.then(|| self.lib.proxy(m.id)).flatten().unwrap_or_else(|| m.path.clone())
    }

    fn decode_size(&self, _p: &Project, c: &Clip, m: &Media, w: usize, h: usize) -> (u32, u32) {
        let (bw, bh) = fitted(c.props.fit, m.width as f64, m.height as f64, w as f64, h as f64);
        let l = level(c.props.scale.max());
        // Never decode larger than the file: the compositor can enlarge just as well.
        let k = l.min((m.width as f64 / bw).max(m.height as f64 / bh).max(0.05));
        let k = if k > 0.97 && k < 1.0 { 1.0 } else { k };
        (((bw * k).round() as u32).clamp(2, 8192), ((bh * k).round() as u32).clamp(2, 8192))
    }

    fn lut(&mut self, path: &Path) -> Option<Arc<Lut>> {
        self.luts.entry(path.to_path_buf()).or_insert_with(|| Lut::load(path).ok().map(Arc::new)).clone()
    }

    fn layer(&mut self, p: &Project, c: &Clip, local: f64, canvas: &mut Buf) {
        let (w, h) = (canvas.w, canvas.h);
        let pr = &c.props;
        let mut opacity = pr.opacity.at(local).clamp(0.0, 1.0);
        if pr.fade_in > 0 {
            opacity *= ((local + 0.5) / pr.fade_in as f64).clamp(0.0, 1.0) as f32;
        }
        if pr.fade_out > 0 {
            opacity *= ((c.dur as f64 - local - 0.5) / pr.fade_out as f64).clamp(0.0, 1.0) as f32;
        }
        let mut place = Place {
            cx: w as f32 * (0.5 + pr.x.at(local)),
            cy: h as f32 * (0.5 + pr.y.at(local)),
            w: 0.0,
            h: 0.0,
            rot: pr.rotation.at(local).to_radians(),
            flip_h: pr.flip_h,
            flip_v: pr.flip_v,
            crop: pr.crop,
            opacity,
            blend: pr.blend,
        };
        let mut scale = pr.scale.at(local).max(0.0);
        let lut = pr.grade.lut.as_ref().and_then(|l| self.lut(l));
        let src: Arc<Buf> = match &c.content {
            Content::Media(id) => {
                let Some(m) = p.media(*id) else { return };
                let (dw, dh) = self.decode_size(p, c, m, w, h);
                let t = c.src_in + local * p.fps.spf() * c.speed;
                let path = self.source(m);
                let Some(b) = self.dec.get(m, &path, t, c.speed / self.out_fps, dw, dh) else { return };
                let (bw, bh) = fitted(pr.fit, m.width as f64, m.height as f64, w as f64, h as f64);
                (place.w, place.h) = (bw as f32, bh as f32);
                b
            }
            Content::Text(s) => {
                let secs = local * p.fps.spf();
                let total = c.dur as f64 * p.fps.spf();
                let anim = (s.anim_dur as f64).max(0.01).min(total / 2.0);
                let (chars, words) = text::counts(s);
                let mut shown = None;
                let mut run = |kind: TextAnim, k: f32| {
                    let out = 1.0 - (1.0 - k).powi(3);
                    match kind {
                        TextAnim::None => {}
                        TextAnim::Fade => place.opacity *= k,
                        TextAnim::Pop => {
                            // Overshoots a little, then settles.
                            let u = k - 1.0;
                            scale *= (1.0 + 2.7 * u * u * u + 1.7 * u * u).max(0.0);
                            place.opacity *= (k * 3.0).min(1.0);
                        }
                        TextAnim::SlideUp => {
                            place.cy += (1.0 - out) * h as f32 * 0.08;
                            place.opacity *= k;
                        }
                        TextAnim::SlideDown => {
                            place.cy -= (1.0 - out) * h as f32 * 0.08;
                            place.opacity *= k;
                        }
                        TextAnim::Typewriter => shown = Some((chars as f32 * k).ceil() as usize),
                        TextAnim::Words => {
                            let n = (words as f32 * k).ceil() as usize;
                            shown = Some(s.text.split_whitespace().take(n).map(|w| w.chars().count()).sum());
                        }
                    }
                };
                // Revealing text needs longer than a fade to be readable.
                let dur = |k: TextAnim| match k {
                    TextAnim::Typewriter | TextAnim::Words => (anim * 3.0).min(total * 0.8),
                    _ => anim,
                };
                let (ki, ko) = ((secs / dur(s.anim_in)) as f32, ((total - secs) / dur(s.anim_out)) as f32);
                if ki < 1.0 {
                    run(s.anim_in, ki.max(0.0));
                } else if ko < 1.0 {
                    run(s.anim_out, ko.max(0.0));
                }
                let active = s.highlight.then(|| ((secs / total * words as f64) as usize).min(words.saturating_sub(1)));
                let l = level(pr.scale.max()).max(1.0) as f32;
                let Some(b) = self.text.draw(s, w as u32, h as u32, l, shown, active) else { return };
                (place.w, place.h) = (b.w as f32 / l, b.h as f32 / l);
                b
            }
            Content::Solid(rgb) => {
                let mut b = Buf::raw(16, 16);
                b.px.as_chunks_mut::<4>().0.fill([rgb[0], rgb[1], rgb[2], 255]);
                (place.w, place.h) = (w as f32, h as f32);
                Arc::new(b)
            }
            Content::Adjustment => {
                let mut b = canvas.copy();
                process(&mut b, &pr.grade, lut.as_deref(), &pr.fx, h as f32);
                if place.opacity >= 0.999 {
                    *canvas = b;
                } else {
                    mix(canvas, &b, place.opacity);
                }
                return;
            }
        };
        if place.opacity <= 0.0 || scale <= 0.0 {
            return;
        }
        let src = if needs_processing(&pr.grade, &pr.fx) {
            let mut b = src.copy();
            // Blur size follows the picture, not the decode size.
            let full = b.h as f32 * h as f32 / place.h.max(1.0);
            process(&mut b, &pr.grade, lut.as_deref(), &pr.fx, full);
            Arc::new(b)
        } else {
            src
        };
        if pr.blur_bg {
            backdrop(&src, canvas, place.opacity);
        }
        place.w *= scale;
        place.h *= scale;
        draw(&src, canvas, &place);
    }
}

fn needs_processing(g: &Grade, f: &Effects) -> bool {
    f.blur > 0.0 || f.sharpen > 0.0 || f.vignette != 0.0 || f.chroma || *g != Grade { lut_mix: g.lut_mix, ..Grade::default() }
}

/// Multiply two 0..=255 values.
#[inline]
fn mul(a: u32, b: u32) -> u32 {
    let t = a * b + 128;
    (t + (t >> 8)) >> 8
}

/// Blend whole pixels: `a*(256-f) + b*f`, two channels at a time.
#[inline]
fn lerp_px(a: u32, b: u32, f: u32) -> u32 {
    let rb = (((a & 0x00ff_00ff) * (256 - f) + (b & 0x00ff_00ff) * f) >> 8) & 0x00ff_00ff;
    let ga = (((a >> 8) & 0x00ff_00ff) * (256 - f) + ((b >> 8) & 0x00ff_00ff) * f) & 0xff00_ff00;
    rb | ga
}

fn mix(a: &mut Buf, b: &Buf, k: f32) {
    let f = (k.clamp(0.0, 1.0) * 256.0) as u32;
    let row = a.w * 4;
    a.px.par_chunks_mut(row).zip(b.px.par_chunks(row)).for_each(|(a, b)| {
        for (a, b) in a.as_chunks_mut::<4>().0.iter_mut().zip(b.as_chunks::<4>().0) {
            *a = lerp_px(u32::from_le_bytes(*a), u32::from_le_bytes(*b), f).to_le_bytes();
        }
    });
}

fn blend_px(d: &mut [u8; 4], s: [u8; 4], op: u32, mode: Blend) {
    let a = mul(s[3] as u32, op);
    if a == 0 && op == 0 {
        return;
    }
    if mode == Blend::Normal {
        let inv = 255 - a;
        for i in 0..3 {
            d[i] = (mul(s[i] as u32, op) + mul(d[i] as u32, inv)).min(255) as u8;
        }
        return;
    }
    if a == 0 {
        return;
    }
    for i in 0..3 {
        let dst = d[i] as u32;
        let src = if s[3] == 255 { s[i] as u32 } else { (s[i] as u32 * 255 / s[3] as u32).min(255) };
        let r = match mode {
            Blend::Multiply => mul(dst, src),
            Blend::Screen => 255 - mul(255 - dst, 255 - src),
            Blend::Overlay if dst < 128 => 2 * mul(dst, src),
            Blend::Overlay => 255 - (2 * mul(255 - dst, 255 - src)).min(255),
            Blend::Add => (dst + src).min(255),
            Blend::Normal => src,
        };
        d[i] = (mul(r.min(255), a) + mul(dst, 255 - a)).min(255) as u8;
    }
}

fn draw(src: &Buf, dst: &mut Buf, p: &Place) {
    let (w, h) = (dst.w as f32, dst.h as f32);
    if p.w < 0.5 || p.h < 0.5 {
        return;
    }
    let op = (p.opacity * 255.0).round() as u32;
    let plain = p.rot == 0.0 && !p.flip_h && !p.flip_v && p.crop == [0.0; 4];
    let (x0, y0) = (p.cx - p.w / 2.0, p.cy - p.h / 2.0);

    // The usual case, footage at its natural place: copy rows.
    if plain && (p.w - src.w as f32).abs() < 1.0 && (p.h - src.h as f32).abs() < 1.0 {
        let (ox, oy) = (x0.round() as i64, y0.round() as i64);
        let (dx0, dx1) = (ox.max(0), (ox + src.w as i64).min(dst.w as i64));
        if dx1 <= dx0 {
            return;
        }
        let copy = src.opaque && op == 255 && p.blend == Blend::Normal;
        let row = dst.w * 4;
        dst.px.par_chunks_mut(row).enumerate().with_min_len(16).for_each(|(y, d)| {
            let sy = y as i64 - oy;
            if sy < 0 || sy >= src.h as i64 {
                return;
            }
            let so = (sy as usize * src.w + (dx0 - ox) as usize) * 4;
            let n = (dx1 - dx0) as usize * 4;
            let (d, s) = (&mut d[dx0 as usize * 4..dx0 as usize * 4 + n], &src.px[so..so + n]);
            if copy {
                d.copy_from_slice(s);
            } else {
                for (d, s) in d.as_chunks_mut::<4>().0.iter_mut().zip(s.as_chunks::<4>().0) {
                    blend_px(d, *s, op, p.blend);
                }
            }
        });
        return;
    }

    let (sin, cos) = p.rot.sin_cos();
    let (hx, hy) = ((p.w * cos.abs() + p.h * sin.abs()) / 2.0 + 1.0, (p.w * sin.abs() + p.h * cos.abs()) / 2.0 + 1.0);
    let (bx0, bx1) = ((p.cx - hx).max(0.0) as usize, (p.cx + hx).clamp(0.0, w) as usize);
    let (by0, by1) = ((p.cy - hy).max(0.0) as usize, (p.cy + hy).clamp(0.0, h) as usize);
    if bx1 <= bx0 || by1 <= by0 {
        return;
    }
    // Crop edges in layer pixels, measured from the layer's top left.
    let (cl, ct) = (p.crop[0] * p.w, p.crop[1] * p.h);
    let (cr, cb) = (p.w - p.crop[2] * p.w, p.h - p.crop[3] * p.h);
    if cr <= cl || cb <= ct {
        return;
    }
    let (kx, ky) = (src.w as f32 / p.w, src.h as f32 / p.h);
    let (sw, sh) = (src.w as i32, src.h as i32);
    let pixels = src.px.as_chunks::<4>().0;
    let row = dst.w * 4;
    dst.px[by0 * row..by1 * row].par_chunks_mut(row).enumerate().with_min_len(8).for_each(|(i, d)| {
        let dy = (by0 + i) as f32 + 0.5 - p.cy;
        let d = d.as_chunks_mut::<4>().0;
        for (x, d) in d.iter_mut().enumerate().take(bx1).skip(bx0) {
            let dx = x as f32 + 0.5 - p.cx;
            let lx = dx * cos + dy * sin + p.w / 2.0;
            let ly = -dx * sin + dy * cos + p.h / 2.0;
            // How much of this pixel the layer covers, for smooth edges.
            let cover = ((lx - cl).min(cr - lx) + 0.5).min((ly - ct).min(cb - ly) + 0.5);
            if cover <= 0.0 {
                continue;
            }
            let lx = if p.flip_h { p.w - lx } else { lx };
            let ly = if p.flip_v { p.h - ly } else { ly };
            let (u, v) = (lx * kx - 0.5, ly * ky - 0.5);
            let (fu, fv) = (u.floor(), v.floor());
            let (xi, yi) = (fu as i32, fv as i32);
            let (wx, wy) = (((u - fu) * 256.0) as u32, ((v - fv) * 256.0) as u32);
            let (xa, xb) = (xi.clamp(0, sw - 1), (xi + 1).clamp(0, sw - 1));
            let (ya, yb) = (yi.clamp(0, sh - 1) * sw, (yi + 1).clamp(0, sh - 1) * sw);
            let px = |i: i32| u32::from_le_bytes(pixels[i as usize]);
            let top = lerp_px(px(ya + xa), px(ya + xb), wx);
            let bot = lerp_px(px(yb + xa), px(yb + xb), wx);
            let mut s = lerp_px(top, bot, wy).to_le_bytes();
            if src.opaque {
                s[3] = 255;
            }
            let o = if cover < 1.0 { (op as f32 * cover) as u32 } else { op };
            blend_px(d, s, o, p.blend);
        }
    });
}

/// Fill the canvas with an enlarged, blurred, slightly darker copy of a picture.
fn backdrop(src: &Buf, dst: &mut Buf, opacity: f32) {
    let k = 48.0 / src.w.min(src.h) as f32;
    let (sw, sh) = (((src.w as f32 * k) as usize).max(8), ((src.h as f32 * k) as usize).max(8));
    let mut small = Buf::raw(sw, sh);
    for y in 0..sh {
        for x in 0..sw {
            // Average a few samples: enough for something about to be blurred.
            let mut sum = [0u32; 3];
            for (oy, ox) in [(1, 1), (1, 3), (3, 1), (3, 3)] {
                let sx = (x * 4 + ox) * src.w / (sw * 4);
                let sy = (y * 4 + oy) * src.h / (sh * 4);
                let i = (sy * src.w + sx) * 4;
                (0..3).for_each(|c| sum[c] += src.px[i + c] as u32);
            }
            let i = (y * sw + x) * 4;
            (0..3).for_each(|c| small.px[i + c] = (sum[c] * 7 / 40) as u8);
            small.px[i + 3] = 255;
        }
    }
    box_blur(&mut small, 3, 3);
    let (w, h) = (dst.w as f32, dst.h as f32);
    let k = (w / sw as f32).max(h / sh as f32) * 1.08;
    let place = Place {
        cx: w / 2.0,
        cy: h / 2.0,
        w: sw as f32 * k,
        h: sh as f32 * k,
        rot: 0.0,
        flip_h: false,
        flip_v: false,
        crop: [0.0; 4],
        opacity,
        blend: Blend::Normal,
    };
    draw(&small, dst, &place);
}

/// Repeated box blur, close to a Gaussian and equally fast at any radius.
pub fn box_blur(b: &mut Buf, radius: usize, passes: usize) {
    if radius == 0 {
        return;
    }
    let (w, h) = (b.w, b.h);
    let mut tmp = Buf::raw(h, w);
    for _ in 0..passes {
        blur_transpose(&b.px, &mut tmp.px, w, h, radius);
        blur_transpose(&tmp.px, &mut b.px, h, w, radius);
    }
}

/// Blur rows and write them as columns, so the second call blurs the other way.
fn blur_transpose(src: &[u8], dst: &mut [u8], w: usize, h: usize, r: usize) {
    struct Out(*mut u8);
    // SAFETY: each task writes only its own group of columns.
    unsafe impl Sync for Out {}
    let out = Out(dst.as_mut_ptr());
    let out = &out;
    assert!(src.len() >= w * h * 4 && dst.len() >= w * h * 4);
    let n = (2 * r + 1) as u32;
    let m = (1u32 << 16).div_ceil(n);
    (0..h).into_par_iter().with_min_len(8).for_each(|y| {
        let row = src[y * w * 4..(y + 1) * w * 4].as_chunks::<4>().0;
        let mut sum = [0u32; 4];
        let at = |i: i64| row[i.clamp(0, w as i64 - 1) as usize];
        for i in -(r as i64)..=r as i64 {
            let p = at(i);
            (0..4).for_each(|c| sum[c] += p[c] as u32);
        }
        for x in 0..w {
            let px = sum.map(|s| ((s * m) >> 16).min(255) as u8);
            // SAFETY: x < w and y < h, and the row index y is unique to this task.
            unsafe { std::ptr::copy_nonoverlapping(px.as_ptr(), out.0.add((x * h + y) * 4), 4) };
            let (add, sub) = (at(x as i64 + r as i64 + 1), at(x as i64 - r as i64));
            (0..4).for_each(|c| sum[c] = sum[c] + add[c] as u32 - sub[c] as u32);
        }
    });
}

/// A `.cube` colour table.
pub struct Lut {
    n: usize,
    data: Vec<[f32; 3]>,
}

impl Lut {
    pub fn load(p: &std::path::Path) -> Result<Self, String> {
        Self::parse(&std::fs::read_to_string(p).map_err(|e| e.to_string())?)
    }
    pub fn parse(s: &str) -> Result<Self, String> {
        let mut n = 0;
        let mut data = vec![];
        for l in s.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
            if let Some(v) = l.strip_prefix("LUT_3D_SIZE") {
                n = v.trim().parse().map_err(|_| "Bad LUT size")?;
            } else if l.starts_with(|c: char| c.is_ascii_digit() || c == '-' || c == '.') {
                let v: Vec<f32> = l.split_whitespace().filter_map(|x| x.parse().ok()).collect();
                if let [r, g, b] = v[..] {
                    data.push([r, g, b]);
                }
            }
        }
        if !(2..=128).contains(&n) || data.len() != n * n * n {
            return Err("This is not a 3D .cube LUT".into());
        }
        Ok(Self { n, data })
    }
    fn at(&self, c: [f32; 3]) -> [f32; 3] {
        let m = (self.n - 1) as f32;
        let p = c.map(|v| v.clamp(0.0, 1.0) * m);
        let i = p.map(|v| (v as usize).min(self.n - 2));
        let f = [p[0] - i[0] as f32, p[1] - i[1] as f32, p[2] - i[2] as f32];
        let mut out = [0.0; 3];
        for k in 0..8 {
            let b = [k & 1, k >> 1 & 1, k >> 2];
            let w: f32 = (0..3).map(|a| if b[a] == 1 { f[a] } else { 1.0 - f[a] }).product();
            let e = self.data[(i[0] + b[0]) + (i[1] + b[1]) * self.n + (i[2] + b[2]) * self.n * self.n];
            (0..3).for_each(|c| out[c] += e[c] * w);
        }
        out
    }
}

/// Apply colour and effects in place. `full` is the canvas height in this picture's pixels.
fn process(b: &mut Buf, g: &Grade, lut: Option<&Lut>, fx: &Effects, full: f32) {
    if fx.chroma {
        chroma_key(b, fx);
    }
    if fx.blur > 0.0 {
        box_blur(b, ((fx.blur / 100.0).powi(2) * full * 0.06 + fx.blur / 100.0 * full * 0.01).ceil() as usize, 3);
    }
    if fx.sharpen > 0.0 {
        let mut soft = b.copy();
        box_blur(&mut soft, 1, 1);
        let k = (fx.sharpen / 100.0 * 2.5 * 256.0) as i32;
        b.px.par_chunks_mut(8192).zip(soft.px.par_chunks(8192)).for_each(|(a, s)| {
            for (a, s) in a.as_chunks_mut::<4>().0.iter_mut().zip(s.as_chunks::<4>().0) {
                for c in 0..3 {
                    let v = a[c] as i32;
                    a[c] = (v + (((v - s[c] as i32) * k) >> 8)).clamp(0, a[3] as i32) as u8;
                }
            }
        });
    }

    let curves = curves(g);
    let identity = (0..3).all(|c| (0..256).all(|i| curves[c][i] == i as u8));
    let sat = (1.0 + g.saturation / 100.0).max(0.0);
    let sat = if sat > 1.0 { 1.0 + (sat - 1.0) * 1.2 } else { sat };
    let sat_i = (sat * 256.0) as i32;
    let vig = fx.vignette / 100.0;
    if identity && sat_i == 256 && lut.is_none() && vig == 0.0 {
        return;
    }
    let mix = g.lut_mix.clamp(0.0, 100.0) / 100.0;
    let (w, h, opaque) = (b.w, b.h, b.opaque);
    b.px.par_chunks_mut(w * 4).enumerate().with_min_len(8).for_each(|(y, row)| {
        let ny = (y as f32 + 0.5) / h as f32 * 2.0 - 1.0;
        for (x, px) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let a = px[3];
            if a == 0 && !opaque {
                continue;
            }
            // Colour maths wants the true colour, not one already multiplied by alpha.
            if a != 255 {
                (0..3).for_each(|c| px[c] = (px[c] as u32 * 255 / a.max(1) as u32).min(255) as u8);
            }
            let mut c = [curves[0][px[0] as usize] as i32, curves[1][px[1] as usize] as i32, curves[2][px[2] as usize] as i32];
            if sat_i != 256 {
                let l = (c[0] * 54 + c[1] * 183 + c[2] * 19) >> 8;
                c = c.map(|v| (l + (((v - l) * sat_i) >> 8)).clamp(0, 255));
            }
            if let Some(t) = lut {
                let f = c.map(|v| v as f32 / 255.0);
                let o = t.at(f);
                (0..3).for_each(|i| c[i] = ((f[i] + (o[i] - f[i]) * mix) * 255.0 + 0.5).clamp(0.0, 255.0) as i32);
            }
            if vig != 0.0 {
                let nx = (x as f32 + 0.5) / w as f32 * 2.0 - 1.0;
                let d = ((nx * nx + ny * ny) * 0.5).clamp(0.0, 1.0);
                let k = ((1.0 - vig * d * d * 1.6 - vig * d * 0.25).clamp(0.0, 1.5) * 256.0) as i32;
                c = c.map(|v| ((v * k) >> 8).clamp(0, 255));
            }
            if a != 255 {
                c = c.map(|v| mul(v as u32, a as u32) as i32);
            }
            (0..3).for_each(|i| px[i] = c[i] as u8);
        }
    });
}

/// One colour through a grade, for the swatches in the looks panel.
pub fn grade_color(g: &Grade, rgb: [u8; 3]) -> [u8; 3] {
    let mut b = Buf::raw(1, 1);
    b.px.copy_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    process(&mut b, g, None, &Effects::default(), 1.0);
    [b.px[0], b.px[1], b.px[2]]
}

fn curves(g: &Grade) -> [[u8; 256]; 3] {
    let gain = 2f32.powf(g.exposure);
    let (ct, hi, sh) = (g.contrast / 100.0, g.highlights / 100.0, g.shadows / 100.0);
    let (temp, tint) = (g.temperature / 100.0, g.tint / 100.0);
    let white = [1.0 + temp * 0.18 + tint * 0.05, 1.0 - tint * 0.12, 1.0 - temp * 0.22 + tint * 0.05];
    let fade = g.fade / 100.0 * 0.22;
    let mut out = [[0u8; 256]; 3];
    for (c, curve) in out.iter_mut().enumerate() {
        for (i, o) in curve.iter_mut().enumerate() {
            let mut v = i as f32 / 255.0;
            if g.exposure != 0.0 || white[c] != 1.0 {
                // Work close to linear light so exposure looks like a camera's.
                v = (v.powf(2.2) * gain * white[c]).powf(1.0 / 2.2);
                if v > 0.85 {
                    v = 0.85 + (1.0 - (-(v - 0.85) / 0.15).exp()) * 0.15;
                }
            }
            v += sh * 0.45 * v * (1.0 - v).max(0.0).powi(2) * 1.6;
            v += hi * 0.45 * (1.0 - v).max(0.0) * v * v * 1.6;
            if ct != 0.0 {
                let s = v.clamp(0.0, 1.0);
                let curve = s * s * (3.0 - 2.0 * s);
                v = if ct > 0.0 { v + (curve - v) * ct * 1.4 } else { v + (0.5 - v) * -ct * 0.6 };
            }
            if fade != 0.0 {
                v = fade + v * (1.0 - fade * 1.3);
            }
            *o = (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        }
    }
    // Rounding must not disturb a neutral grade.
    if gain == 1.0 && ct == 0.0 && hi == 0.0 && sh == 0.0 && temp == 0.0 && tint == 0.0 && fade == 0.0 {
        out = std::array::from_fn(|_| std::array::from_fn(|i| i as u8));
    }
    out
}

fn chroma_key(b: &mut Buf, fx: &Effects) {
    let chroma = |r: f32, g: f32, b: f32| (-0.1146 * r - 0.3854 * g + 0.5 * b, 0.5 * r - 0.4542 * g - 0.0458 * b);
    let k = fx.chroma_color.map(|c| c as f32);
    let (kb, kr) = chroma(k[0], k[1], k[2]);
    let lo = fx.chroma_tolerance / 100.0 * 140.0;
    let hi = lo + (fx.chroma_softness / 100.0 * 120.0).max(1.0);
    let main = if k[1] >= k[2] { 1 } else { 2 };
    b.px.par_chunks_mut(8192).for_each(|row| {
        for p in row.as_chunks_mut::<4>().0 {
            let c = [p[0] as f32, p[1] as f32, p[2] as f32];
            let (cb, cr) = chroma(c[0], c[1], c[2]);
            let d = ((cb - kb).powi(2) + (cr - kr).powi(2)).sqrt();
            if d >= hi + 60.0 {
                continue;
            }
            let a = ((d - lo) / (hi - lo)).clamp(0.0, 1.0);
            // Pull the screen colour out of edges and hair.
            let other = p[0].max(p[3 - main]);
            p[main] = p[main].min(other.saturating_add(8));
            if a < 1.0 {
                p.iter_mut().for_each(|v| *v = (*v as f32 * a) as u8);
            }
        }
    });
    b.opaque = false;
}

/// Join the outgoing picture `a` and the incoming picture `b`.
fn transition(kind: TransKind, mut a: Buf, mut b: Buf, k: f32) -> Buf {
    use TransKind::*;
    let (w, h) = (a.w, a.h);
    let ease = k * k * (3.0 - 2.0 * k);
    let place = |dx: f32, dy: f32, scale: f32, opacity: f32| Place {
        cx: w as f32 * (0.5 + dx),
        cy: h as f32 * (0.5 + dy),
        w: w as f32 * scale,
        h: h as f32 * scale,
        rot: 0.0,
        flip_h: false,
        flip_v: false,
        crop: [0.0; 4],
        opacity,
        blend: Blend::Normal,
    };
    match kind {
        Dissolve => mix(&mut a, &b, k),
        DipBlack | DipWhite => {
            let mut flat = Buf::raw(w, h);
            let v = if kind == DipBlack { 0 } else { 255 };
            flat.px.as_chunks_mut::<4>().0.fill([v, v, v, 255]);
            if k < 0.5 {
                mix(&mut a, &flat, k * 2.0);
            } else {
                mix(&mut b, &flat, 2.0 - k * 2.0);
                return b;
            }
        }
        WipeLeft | WipeRight => {
            let edge = (ease * w as f32) as usize * 4;
            let split = if kind == WipeLeft { w * 4 - edge } else { edge };
            a.px.par_chunks_mut(w * 4).zip(b.px.par_chunks(w * 4)).for_each(|(a, b)| {
                let r = if kind == WipeLeft { split..w * 4 } else { 0..split };
                a[r.clone()].copy_from_slice(&b[r]);
            });
        }
        WipeUp | WipeDown => {
            let edge = (ease * h as f32) as usize;
            let r = if kind == WipeUp { (h - edge) * w * 4..h * w * 4 } else { 0..edge * w * 4 };
            a.px[r.clone()].copy_from_slice(&b.px[r]);
        }
        SlideLeft => draw(&b, &mut a, &place(1.0 - ease, 0.0, 1.0, 1.0)),
        SlideRight => draw(&b, &mut a, &place(ease - 1.0, 0.0, 1.0, 1.0)),
        SlideUp => draw(&b, &mut a, &place(0.0, 1.0 - ease, 1.0, 1.0)),
        PushLeft | PushUp => {
            let old = a.copy();
            let (x, y) = if kind == PushLeft { (1.0, 0.0) } else { (0.0, 1.0) };
            draw(&old, &mut a, &place(-ease * x, -ease * y, 1.0, 1.0));
            draw(&b, &mut a, &place((1.0 - ease) * x, (1.0 - ease) * y, 1.0, 1.0));
        }
        Zoom => {
            let old = a.copy();
            draw(&old, &mut a, &place(0.0, 0.0, 1.0 + ease * 0.6, 1.0));
            draw(&b, &mut a, &place(0.0, 0.0, 1.35 - 0.35 * ease, ((k - 0.25) * 2.0).clamp(0.0, 1.0)));
        }
        Iris => {
            let r = ease * ((w * w + h * h) as f32).sqrt() / 2.0;
            a.px.par_chunks_mut(w * 4).zip(b.px.par_chunks(w * 4)).enumerate().for_each(|(y, (a, b))| {
                let dy = y as f32 + 0.5 - h as f32 / 2.0;
                for (x, (a, b)) in a.as_chunks_mut::<4>().0.iter_mut().zip(b.as_chunks::<4>().0).enumerate() {
                    let dx = x as f32 + 0.5 - w as f32 / 2.0;
                    let c = (r - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0);
                    if c > 0.0 {
                        *a = lerp_px(u32::from_le_bytes(*a), u32::from_le_bytes(*b), (c * 256.0) as u32).to_le_bytes();
                    }
                }
            });
        }
        Blur => {
            let r = ((1.0 - (k * 2.0 - 1.0).abs()) * h as f32 * 0.03) as usize;
            mix(&mut a, &b, ((k - 0.3) / 0.4).clamp(0.0, 1.0));
            box_blur(&mut a, r, 2);
        }
    }
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flat(w: usize, h: usize, c: [u8; 4]) -> Buf {
        let mut b = Buf::raw(w, h);
        b.px.as_chunks_mut::<4>().0.fill(c);
        b.opaque = c[3] == 255;
        b
    }

    #[test]
    fn transitions_start_on_a_and_end_on_b() {
        for &k in TransKind::ALL {
            let (a, b) = (flat(64, 48, [200, 10, 10, 255]), flat(64, 48, [10, 200, 10, 255]));
            let s = transition(k, a.copy(), b.copy(), 0.0);
            let e = transition(k, a, b, 1.0);
            let mid = (24 * 64 + 32) * 4;
            assert!(s.px[mid] > 190 && s.px[mid + 1] < 20, "{k:?} start {:?}", &s.px[mid..mid + 4]);
            assert!(e.px[mid] < 20 && e.px[mid + 1] > 190, "{k:?} end {:?}", &e.px[mid..mid + 4]);
        }
    }

    #[test]
    fn blur_keeps_flat_colour() {
        let mut b = flat(50, 30, [100, 150, 200, 255]);
        box_blur(&mut b, 7, 3);
        for p in b.px.as_chunks::<4>().0 {
            assert!((p[0] as i32 - 100).abs() <= 2 && (p[2] as i32 - 200).abs() <= 2 && p[3] >= 253, "{p:?}");
        }
    }

    #[test]
    fn neutral_grade_changes_nothing() {
        assert!(!needs_processing(&Grade::default(), &Effects::default()));
        let mut b = flat(8, 8, [12, 99, 250, 255]);
        process(&mut b, &Grade::default(), None, &Effects { vignette: 0.0, ..Default::default() }, 8.0);
        assert_eq!(b.px[..4], [12, 99, 250, 255]);
    }

    #[test]
    fn chroma_key_removes_only_the_screen() {
        let fx = Effects { chroma: true, ..Default::default() };
        let mut g = flat(4, 4, [10, 215, 60, 255]);
        chroma_key(&mut g, &fx);
        assert_eq!(g.px[3], 0);
        let mut skin = flat(4, 4, [220, 170, 140, 255]);
        chroma_key(&mut skin, &fx);
        assert_eq!(skin.px[3], 255);
    }

    #[test]
    fn identity_lut() {
        let mut s = String::from("LUT_3D_SIZE 2\n");
        for b in 0..2 {
            for g in 0..2 {
                for r in 0..2 {
                    s += &format!("{r}.0 {g}.0 {b}.0\n");
                }
            }
        }
        let l = Lut::parse(&s).unwrap();
        let o = l.at([0.2, 0.5, 0.9]);
        assert!((o[0] - 0.2).abs() < 1e-5 && (o[1] - 0.5).abs() < 1e-5 && (o[2] - 0.9).abs() < 1e-5);
    }

    #[test]
    fn rotated_and_scaled_layers_stay_in_bounds() {
        let s = flat(33, 17, [255, 0, 0, 255]);
        for i in 0..40 {
            let mut d = flat(64, 64, [0, 0, 0, 255]);
            let p = Place {
                cx: i as f32 * 3.0 - 20.0,
                cy: 70.0 - i as f32 * 3.0,
                w: 5.0 + i as f32 * 9.0,
                h: 300.0 - i as f32 * 7.0,
                rot: i as f32 * 0.3,
                flip_h: i % 2 == 0,
                flip_v: i % 3 == 0,
                crop: [0.1, 0.0, 0.2, 0.3],
                opacity: 0.7,
                blend: Blend::Overlay,
            };
            draw(&s, &mut d, &p);
        }
    }
}
