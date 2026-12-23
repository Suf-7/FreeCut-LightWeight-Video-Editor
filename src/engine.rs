//! The preview thread. Renders the newest requested frame when paused, and stays a few frames
//! ahead of the clock when playing, skipping frames if the computer cannot keep up.

use crate::decode::{Buf, Decoder};
use crate::media::Library;
use crate::model::Project;
use crate::render::Renderer;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

const AHEAD: usize = 5;

#[derive(Clone)]
pub struct Request {
    pub project: Arc<Project>,
    pub pos: i64,
    pub playing: bool,
    /// Timeline frames to move per shown frame while playing.
    pub stride: i64,
    pub w: usize,
    pub h: usize,
    pub proxies: bool,
    pub hwaccel: bool,
}

struct State {
    req: Option<Request>,
    rev: u64,
    ready: VecDeque<(i64, Buf)>,
    flush: bool,
}

struct Shared {
    st: Mutex<State>,
    wake: Condvar,
    clock: AtomicI64,
    dropped: AtomicI64,
}

pub struct Engine(Arc<Shared>);

impl Engine {
    pub fn new(lib: Library, notify: impl Fn() + Send + 'static) -> Self {
        let s = Arc::new(Shared {
            st: Mutex::new(State { req: None, rev: 0, ready: VecDeque::new(), flush: false }),
            wake: Condvar::new(),
            clock: AtomicI64::new(0),
            dropped: AtomicI64::new(0),
        });
        let t = s.clone();
        std::thread::spawn(move || run(t, lib, notify));
        Self(s)
    }

    pub fn request(&self, r: Request) {
        let mut g = self.0.st.lock().unwrap();
        self.0.clock.store(r.pos, Ordering::Relaxed);
        if r.playing {
            self.0.dropped.store(0, Ordering::Relaxed);
        }
        g.req = Some(r);
        g.rev += 1;
        g.ready.clear();
        self.0.wake.notify_all();
    }

    /// Forget open files, for example after media was relinked.
    pub fn flush(&self) {
        self.0.st.lock().unwrap().flush = true;
    }

    pub fn buffered(&self) -> usize {
        self.0.st.lock().unwrap().ready.len()
    }
    pub fn dropped(&self) -> i64 {
        self.0.dropped.load(Ordering::Relaxed)
    }

    /// Newest finished frame that is due at `now`.
    pub fn take(&self, now: i64) -> Option<(i64, Buf)> {
        self.0.clock.store(now, Ordering::Relaxed);
        let mut g = self.0.st.lock().unwrap();
        let mut hit = None;
        while g.ready.front().is_some_and(|f| f.0 <= now) {
            hit = g.ready.pop_front();
        }
        if hit.is_some() {
            self.0.wake.notify_all();
        }
        hit
    }
}

fn run(s: Arc<Shared>, lib: Library, notify: impl Fn()) {
    let mut r = Renderer::new(lib, Decoder::new(160 << 20, 4, "fast_bilinear"));
    let mut done = 0;
    let mut next = 0;
    let mut cost = 0.0f64;
    loop {
        let (req, rev, pos) = {
            let mut g = s.st.lock().unwrap();
            loop {
                if g.flush {
                    g.flush = false;
                    r.dec.clear();
                }
                if let Some(q) = &g.req {
                    if g.rev != done {
                        // While playing, the frame at the playhead is already on screen.
                        next = q.pos;
                        break (q.clone(), g.rev, next);
                    }
                    if q.playing && g.ready.len() < AHEAD {
                        next += q.stride;
                        let now = s.clock.load(Ordering::Relaxed);
                        if next <= now {
                            // Behind: jump to a frame that can still be finished in time.
                            let lead = (cost * q.project.fps.f64()).ceil() as i64;
                            let to = now + lead.clamp(1, 30) * q.stride;
                            s.dropped.fetch_add((to - next) / q.stride, Ordering::Relaxed);
                            next = to;
                        }
                        break (q.clone(), g.rev, next);
                    }
                }
                g = s.wake.wait(g).unwrap();
            }
        };
        r.proxies = req.proxies;
        r.dec.hwaccel = req.hwaccel;
        r.dec.any_size = !req.playing;
        r.out_fps = req.project.fps.f64() / req.stride as f64;
        let t = Instant::now();
        let buf = r.frame(&req.project, pos as f64, req.w, req.h);
        if req.playing {
            cost = cost * 0.8 + t.elapsed().as_secs_f64() * 0.2;
            r.warm(&req.project, pos, req.w, req.h);
        }
        let mut g = s.st.lock().unwrap();
        done = rev;
        if g.rev == rev {
            g.ready.push_back((pos, buf));
        } else if g.req.as_ref().is_some_and(|q| !q.playing) && g.ready.is_empty() {
            // Out of date but close: showing it keeps scrubbing lively.
            let now = g.req.as_ref().map_or(pos, |q| q.pos);
            g.ready.push_back((now.min(pos), buf));
        }
        drop(g);
        notify();
    }
}
