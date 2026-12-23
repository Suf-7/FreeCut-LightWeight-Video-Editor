//! Frame-accurate decoding through FFmpeg pipes.
//!
//! Each stream is one FFmpeg process that writes raw frames at an exact size and rate. A reader
//! thread keeps a couple of frames ready; when nobody reads, the pipe fills and FFmpeg sleeps.

use crate::ff;
use crate::media::{self, source_filter};
use crate::model::*;
use std::collections::HashMap;
use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Stdio};
use std::sync::mpsc::{Receiver, sync_channel};
use std::sync::{Arc, Mutex};

/// Premultiplied RGBA pixels. Buffers go back to a pool when dropped.
pub struct Buf {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
    pub opaque: bool,
}

static POOL: Mutex<Vec<Vec<u8>>> = Mutex::new(vec![]);

impl Buf {
    /// Contents are whatever was there before.
    pub fn raw(w: usize, h: usize) -> Self {
        let n = w * h * 4;
        let reuse = {
            let mut pool = POOL.lock().unwrap();
            pool.iter().position(|v| v.len() == n).map(|i| pool.swap_remove(i))
        };
        Self { w, h, px: reuse.unwrap_or_else(|| vec![0; n]), opaque: true }
    }
    pub fn copy(&self) -> Self {
        let mut b = Self::raw(self.w, self.h);
        b.px.copy_from_slice(&self.px);
        b.opaque = self.opaque;
        b
    }
}

impl Drop for Buf {
    fn drop(&mut self) {
        let mut pool = POOL.lock().unwrap();
        let held: usize = pool.iter().map(Vec::len).sum();
        if held + self.px.len() > 96 << 20 {
            pool.clear();
        }
        pool.push(std::mem::take(&mut self.px));
    }
}

#[derive(Clone, PartialEq)]
struct Key {
    media: Id,
    path: PathBuf,
    w: u32,
    h: u32,
    /// Microseconds of source per output frame.
    step_us: i64,
}

struct Stream {
    key: Key,
    step: f64,
    /// Source time of the next frame to arrive.
    next: f64,
    rx: Receiver<Buf>,
    child: Child,
    last: Option<(f64, Arc<Buf>)>,
    ended: bool,
    used: u64,
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

type CacheKey = (Id, u32, u32, i64);

pub struct Decoder {
    streams: Vec<Stream>,
    cache: HashMap<CacheKey, (Arc<Buf>, u64)>,
    cache_bytes: usize,
    cache_limit: usize,
    /// Last picture of files whose video ends before their sound.
    tails: HashMap<(Id, u32, u32), (f64, Arc<Buf>)>,
    tick: u64,
    max_streams: usize,
    pub flags: &'static str,
    pub hwaccel: bool,
    /// Accept a picture already decoded at up to three times or half the size, so resizing a clip is instant.
    pub any_size: bool,
}

fn stamp(t: f64) -> i64 {
    (t * 2000.0).round() as i64
}

impl Decoder {
    pub fn new(cache_limit: usize, max_streams: usize, flags: &'static str) -> Self {
        Self {
            streams: vec![],
            cache: HashMap::new(),
            cache_bytes: 0,
            cache_limit,
            tails: HashMap::new(),
            tick: 0,
            max_streams,
            flags,
            hwaccel: false,
            any_size: false,
        }
    }

    pub fn clear(&mut self) {
        self.streams.clear();
        self.cache.clear();
        self.tails.clear();
        self.cache_bytes = 0;
    }

    /// Call once per composed frame, so two layers never fight over one stream.
    pub fn begin_frame(&mut self) {
        self.tick += 1;
        while self.streams.len() > self.max_streams {
            let Some((i, s)) = self.streams.iter().enumerate().min_by_key(|(_, s)| s.used) else { break };
            if s.used + 1 >= self.tick {
                break;
            }
            self.streams.swap_remove(i);
        }
    }

    fn remember(&mut self, k: CacheKey, b: &Arc<Buf>) {
        if self.cache_limit == 0 {
            return;
        }
        self.cache_bytes += b.px.len();
        if let Some((old, _)) = self.cache.insert(k, (b.clone(), self.tick)) {
            self.cache_bytes -= old.px.len();
        }
        if self.cache_bytes > self.cache_limit {
            let mut ages: Vec<u64> = self.cache.values().map(|v| v.1).collect();
            ages.sort_unstable();
            let cut = ages[ages.len() / 4];
            self.cache.retain(|_, v| v.1 > cut);
            self.cache_bytes = self.cache.values().map(|v| v.0.px.len()).sum();
        }
    }

    fn find(&self, key: &Key, t: f64) -> Option<usize> {
        let reach = (key.step_us as f64 * 1e-6 * 45.0).max(0.7);
        (0..self.streams.len())
            .filter(|&i| {
                let s = &self.streams[i];
                s.key == *key && s.used != self.tick && t > s.next - s.step * 0.5 && t - s.next < reach
            })
            .min_by(|&a, &b| (t - self.streams[a].next).total_cmp(&(t - self.streams[b].next)))
    }

    fn open(&mut self, m: &Media, key: Key, t: f64, step: f64) -> Option<usize> {
        let (w, h) = (key.w, key.h);
        let mut c = ff::command(ff::ffmpeg());
        c.args(["-v", "error", "-nostdin"]);
        // Copying pictures back from the graphics card costs more than it saves on light files.
        if self.hwaccel && media::wants_proxy(m) {
            ff::decode_on_gpu(&mut c);
        }
        if m.has_alpha && matches!(m.codec.as_str(), "vp8" | "vp9") {
            c.args(["-c:v", if m.codec == "vp8" { "libvpx" } else { "libvpx-vp9" }]);
        }
        // Seek a little early. The picture showing at `t` may have started before it, and screen
        // recordings can hold one frame for a long time. The fps filter drops the extra ones.
        let ss = (t - (2.0 / m.fps.max(0.1)).clamp(0.1, 1.0)).max(0.0);
        if ss > 0.0 {
            c.args(["-ss", &format!("{ss:.6}")]);
        }
        let out_fps = 1.0 / step;
        // A proxy is already deinterlaced and in ordinary colour.
        let plain;
        let src = if key.path == m.path {
            m
        } else {
            plain = Media { hdr: false, interlaced: false, assume_709: false, ..m.clone() };
            &plain
        };
        // The extra millisecond keeps a frame that starts exactly at `t` from rounding down.
        let mut vf = format!("setpts=PTS+({:.6})/TB,fps={out_fps:.8}:start_time=0:round=near,", ss + 0.001 - t);
        vf += &source_filter(src, w, h, self.flags, false);
        vf += ",format=rgba";
        c.arg("-i").arg(&key.path).args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf", &vf, "-f", "rawvideo", "pipe:1"]);
        media::prepare(&mut c, src);
        let mut child = c.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
        let mut out = child.stdout.take()?;
        let (tx, rx) = sync_channel(2);
        let alpha = m.has_alpha;
        std::thread::spawn(move || {
            loop {
                let mut b = Buf::raw(w as usize, h as usize);
                if out.read_exact(&mut b.px).is_err() {
                    break;
                }
                if alpha {
                    premultiply(&mut b);
                }
                if tx.send(b).is_err() {
                    break;
                }
            }
        });
        self.streams.push(Stream { key, step, next: t, rx, child, last: None, ended: false, used: 0 });
        Some(self.streams.len() - 1)
    }

    /// The picture at source time `t`. `step` is how far `t` moves per output frame.
    pub fn get(&mut self, m: &Media, path: &std::path::Path, t: f64, step: f64, w: u32, h: u32) -> Option<Arc<Buf>> {
        let still = m.kind == MediaKind::Image;
        let t = if still { 0.0 } else { t.max(0.0) };
        let ck = (m.id, w, h, stamp(t));
        if let Some(e) = self.cache.get_mut(&ck) {
            e.1 = self.tick;
            return Some(e.0.clone());
        }
        if self.any_size
            && let Some(b) = self
                .cache
                .iter()
                .find(|(k, _)| k.0 == m.id && k.3 == ck.3 && k.1 * 2 >= w && k.1 <= w * 3 && k.2 * 2 >= h && k.2 <= h * 3)
                .map(|(_, v)| v.0.clone())
        {
            return Some(b);
        }
        if let Some((from, b)) = self.tails.get(&(m.id, w, h))
            && t >= *from
        {
            return Some(b.clone());
        }
        let key = Key { media: m.id, path: path.into(), w, h, step_us: (step * 1e6).round() as i64 };
        if still {
            let i = self.open(m, key, 0.0, 1.0)?;
            let b = Arc::new(self.streams[i].rx.recv().ok()?);
            self.streams.swap_remove(i);
            self.tails.insert((m.id, w, h), (0.0, b.clone()));
            return Some(b);
        }
        let i = match self.find(&key, t) {
            Some(i) => i,
            None => self.open(m, key.clone(), t, step)?,
        };
        if let Some(b) = self.advance(i, t) {
            self.remember(ck, &b);
            return Some(b);
        }
        // Past the last picture. Step back until something decodes, then hold that.
        self.streams.swap_remove(i);
        for back in [0.5, 2.0, 10.0] {
            let from = (t.min(m.duration) - back).max(0.0);
            let i = self.open(m, key.clone(), from, step)?;
            let b = self.advance(i, f64::MAX);
            self.streams.swap_remove(i);
            if let Some(b) = b {
                self.tails.insert((m.id, w, h), (t, b.clone()));
                return Some(b);
            }
            if from == 0.0 {
                break;
            }
        }
        None
    }

    /// Read forward to `t`, holding the last picture if the file ends first.
    fn advance(&mut self, i: usize, t: f64) -> Option<Arc<Buf>> {
        let s = &mut self.streams[i];
        s.used = self.tick;
        while !s.ended && s.next < t + s.step * 0.5 {
            match s.rx.recv() {
                Ok(b) => {
                    s.last = Some((s.next, Arc::new(b)));
                    s.next += s.step;
                }
                Err(_) => s.ended = true,
            }
        }
        if s.ended {
            // Keep the end within reach of `find` for as long as the clip holds it.
            s.next = s.next.max(if t < 1e9 { t + s.step } else { s.next });
        }
        s.last.as_ref().map(|l| l.1.clone())
    }

    /// Start a stream early so a cut plays without a hitch.
    pub fn warm(&mut self, m: &Media, path: &std::path::Path, t: f64, step: f64, w: u32, h: u32) {
        if m.kind == MediaKind::Image {
            if !self.tails.contains_key(&(m.id, w, h)) {
                self.get(m, path, t, step, w, h);
            }
            return;
        }
        let key = Key { media: m.id, path: path.into(), w, h, step_us: (step * 1e6).round() as i64 };
        if self.cache.contains_key(&(m.id, w, h, stamp(t))) || self.streams.len() > self.max_streams + 2 {
            return;
        }
        // Only a stream parked right here will do: one still playing will be elsewhere by then.
        let parked = self.streams.iter().any(|s| s.key == key && (t - s.next).abs() < s.step * 0.5);
        if !parked && let Some(i) = self.open(m, key, t, step) {
            self.streams[i].used = self.tick;
        } else if let Some(s) = self.streams.iter_mut().find(|s| s.key.media == m.id && (t - s.next).abs() < s.step * 0.5) {
            s.used = s.used.max(self.tick.saturating_sub(1));
        }
    }
}

fn premultiply(b: &mut Buf) {
    let mut opaque = true;
    for p in b.px.as_chunks_mut::<4>().0 {
        let a = p[3] as u32;
        if a != 255 {
            opaque = false;
            for c in &mut p[..3] {
                *c = ((*c as u32 * a + 127) / 255) as u8;
            }
        }
    }
    b.opaque = opaque;
}
