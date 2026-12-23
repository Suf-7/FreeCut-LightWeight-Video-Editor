//! Sound: mixing the audio tracks, and playing them through the default output.

use crate::media::{AudioKey, Library, Pcm, RATE};
use crate::model::*;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

struct Voice {
    pcm: Arc<Pcm>,
    /// Timeline samples.
    start: i64,
    end: i64,
    /// Position in the sound file at `start`, and how fast to move through it.
    src: f64,
    rate: f64,
    gain: Anim,
    track_gain: f32,
    fade_in: i64,
    fade_out: i64,
    /// Crossfades: length at the start, and length added past the end.
    cross_in: i64,
    cross_out: i64,
}

/// A project's sound, ready to mix. Rebuilt when the project changes.
#[derive(Default)]
pub struct Mix {
    voices: Vec<Voice>,
    spf: f64,
}

fn db(v: f32) -> f32 {
    if v <= -60.0 { 0.0 } else { 10f32.powf(v / 20.0) }
}

impl Mix {
    pub fn new(p: &Project, lib: &Library) -> Self {
        let sr = RATE as f64;
        let spf = p.fps.spf();
        let samples = |f: i64| (f as f64 * spf * sr).round() as i64;
        let audio = || p.tracks.iter().filter(|t| t.kind == TrackKind::Audio);
        let solo = audio().any(|t| t.solo);
        let mut voices = vec![];
        for t in audio().filter(|t| if solo { t.solo } else { !t.muted }) {
            for (i, c) in t.clips.iter().enumerate() {
                let Some((pcm, exact)) = AudioKey::of(c).and_then(|k| lib.pcm_or_plain(k)) else { continue };
                let stretched = exact && c.props.keep_pitch;
                let cross_out = t
                    .clips
                    .get(i + 1)
                    .filter(|n| n.start == c.end())
                    .and_then(|n| n.props.transition)
                    .map_or(0, |t| samples(t.dur));
                voices.push(Voice {
                    pcm,
                    start: samples(c.start),
                    end: samples(c.end()),
                    src: if stretched { c.src_in / c.speed * sr } else { c.src_in * sr },
                    rate: if stretched { 1.0 } else { c.speed },
                    gain: c.props.gain_db.clone(),
                    track_gain: db(t.gain_db),
                    fade_in: samples(c.props.fade_in),
                    fade_out: samples(c.props.fade_out),
                    cross_in: c.props.transition.map_or(0, |t| samples(t.dur)),
                    cross_out,
                });
            }
        }
        Self { voices, spf }
    }

    /// Fill `out` with stereo sound starting at timeline sample `pos`.
    pub fn render(&self, pos: i64, out: &mut [[f32; 2]]) {
        const BLOCK: usize = 64;
        out.fill([0.0; 2]);
        for v in &self.voices {
            let stop = v.end + v.cross_out;
            if stop <= pos || v.start >= pos + out.len() as i64 {
                continue;
            }
            for (b, block) in out.chunks_mut(BLOCK).enumerate() {
                let p0 = pos + (b * BLOCK) as i64;
                if stop <= p0 || v.start >= p0 + block.len() as i64 {
                    continue;
                }
                let g = |s: i64| {
                    let l = s - v.start;
                    let mut g = db(v.gain.at(l as f64 / RATE as f64 / self.spf)) * v.track_gain;
                    if v.fade_in > 0 {
                        g *= (l as f32 / v.fade_in as f32).clamp(0.0, 1.0);
                    }
                    if v.fade_out > 0 {
                        g *= ((v.end - s) as f32 / v.fade_out as f32).clamp(0.0, 1.0);
                    }
                    if v.cross_in > 0 {
                        g *= ((l as f32 / v.cross_in as f32).clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).sin();
                    }
                    if v.cross_out > 0 && s > v.end {
                        g *= (((s - v.end) as f32 / v.cross_out as f32).clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).cos();
                    }
                    g
                };
                let (g0, g1) = (g(p0), g(p0 + block.len() as i64));
                let dg = (g1 - g0) / block.len() as f32;
                for (i, o) in block.iter_mut().enumerate() {
                    let s = p0 + i as i64;
                    if s < v.start || s >= stop {
                        continue;
                    }
                    let gain = g0 + dg * i as f32;
                    let x = if v.rate == 1.0 {
                        v.pcm.get(v.src.round() as i64 + s - v.start)
                    } else {
                        let at = v.src + (s - v.start) as f64 * v.rate;
                        let (i, f) = (at.floor() as i64, at.fract() as f32);
                        let (a, b) = (v.pcm.get(i), v.pcm.get(i + 1));
                        [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f]
                    };
                    o[0] += x[0] * gain;
                    o[1] += x[1] * gain;
                }
            }
        }
        out.iter_mut().flatten().for_each(|s| *s = limit(*s));
    }
}

/// Round off peaks instead of clipping them hard.
fn limit(x: f32) -> f32 {
    let a = x.abs();
    if a <= 0.9 { x } else { (0.9 + 0.1 * ((a - 0.9) / 0.1).tanh()).copysign(x) }
}

struct Ring {
    buf: VecDeque<[f32; 2]>,
    write: i64,
    mix: Arc<Mix>,
}

struct Shared {
    ring: Mutex<Ring>,
    wake: Condvar,
    playing: AtomicBool,
    dead: AtomicBool,
    /// Samples at 48 kHz heard since playback started.
    heard: AtomicU64,
    peak: [AtomicU32; 2],
}

pub struct Player {
    shared: Arc<Shared>,
    stream: Option<cpal::Stream>,
    base: i64,
}

impl Player {
    pub fn new() -> Self {
        let shared = Arc::new(Shared {
            ring: Mutex::new(Ring { buf: VecDeque::new(), write: 0, mix: Arc::default() }),
            wake: Condvar::new(),
            playing: AtomicBool::new(false),
            dead: AtomicBool::new(false),
            heard: AtomicU64::new(0),
            peak: Default::default(),
        });
        let s = shared.clone();
        std::thread::spawn(move || {
            let mut chunk = [[0f32; 2]; 512];
            let mut g = s.ring.lock().unwrap();
            loop {
                if !s.playing.load(Ordering::Relaxed) {
                    g = s.wake.wait(g).unwrap();
                } else if g.buf.len() < 5000 {
                    let (pos, mix) = (g.write, g.mix.clone());
                    drop(g);
                    mix.render(pos, &mut chunk);
                    g = s.ring.lock().unwrap();
                    // A seek may have happened while mixing.
                    if g.write == pos {
                        g.buf.extend(chunk);
                        g.write += chunk.len() as i64;
                    }
                } else {
                    g = s.wake.wait_timeout(g, Duration::from_millis(8)).unwrap().0;
                }
            }
        });
        Self { shared, stream: None, base: 0 }
    }

    fn open(shared: &Arc<Shared>) -> Option<cpal::Stream> {
        let dev = cpal::default_host().default_output_device()?;
        let cfg: cpal::StreamConfig = dev.default_output_config().ok()?.into();
        let ch = cfg.channels as usize;
        let step = RATE as f64 / cfg.sample_rate as f64;
        let (s, e) = (shared.clone(), shared.clone());
        let mut phase = 0.0f64;
        let stream = dev
            .build_output_stream::<f32, _, _>(
                cfg,
                move |out: &mut [f32], _| {
                    out.fill(0.0);
                    if !s.playing.load(Ordering::Relaxed) {
                        return;
                    }
                    let mut g = s.ring.lock().unwrap();
                    let mut peak = [0f32; 2];
                    let mut used = 0;
                    for frame in out.chunks_mut(ch) {
                        let (Some(&a), Some(&b)) = (g.buf.front(), g.buf.get(1)) else { break };
                        let f = phase as f32;
                        let v = [a[0] + (b[0] - a[0]) * f, a[1] + (b[1] - a[1]) * f];
                        if ch == 1 {
                            frame[0] = (v[0] + v[1]) * 0.5;
                        } else {
                            frame[..2].copy_from_slice(&v);
                        }
                        peak = [peak[0].max(v[0].abs()), peak[1].max(v[1].abs())];
                        phase += step;
                        while phase >= 1.0 {
                            phase -= 1.0;
                            g.buf.pop_front();
                            used += 1;
                        }
                    }
                    s.heard.fetch_add(used, Ordering::Relaxed);
                    for c in 0..2 {
                        s.peak[c].store(peak[c].to_bits(), Ordering::Relaxed);
                    }
                },
                move |_| e.dead.store(true, Ordering::Relaxed),
                None,
            )
            .ok()?;
        Some(stream)
    }

    pub fn set_mix(&self, m: Mix) {
        self.shared.ring.lock().unwrap().mix = Arc::new(m);
    }

    /// Start at a timeline position in seconds. False when there is no sound device.
    pub fn play(&mut self, at: f64) -> bool {
        // Reopen each time, so plugging in headphones between plays just works.
        self.stop();
        self.shared.dead.store(false, Ordering::Relaxed);
        self.stream = Self::open(&self.shared);
        let Some(st) = &self.stream else { return false };
        self.base = (at * RATE as f64).round() as i64;
        {
            let mut g = self.shared.ring.lock().unwrap();
            g.buf.clear();
            g.write = self.base;
        }
        self.shared.heard.store(0, Ordering::Relaxed);
        self.shared.playing.store(true, Ordering::Relaxed);
        self.shared.wake.notify_all();
        if st.play().is_err() {
            self.stop();
            return false;
        }
        true
    }

    pub fn stop(&mut self) {
        self.shared.playing.store(false, Ordering::Relaxed);
        self.stream = None;
        self.shared.peak.iter().for_each(|p| p.store(0, Ordering::Relaxed));
    }

    /// Current position in seconds, or `None` if the device went away.
    pub fn position(&self) -> Option<f64> {
        if self.shared.dead.load(Ordering::Relaxed) {
            return None;
        }
        Some((self.base as f64 + self.shared.heard.load(Ordering::Relaxed) as f64) / RATE as f64)
    }

    pub fn levels(&self) -> [f32; 2] {
        std::array::from_fn(|i| f32::from_bits(self.shared.peak[i].load(Ordering::Relaxed)))
    }
}
