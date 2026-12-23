//! Drives the window from a script, for end-to-end checks and README screenshots.
//! Only built with `--features automation`. `FREECUT_SCRIPT` names a file with one step per line:
//!
//!   wait 500            move 100 200      down / up / rdown / rup      click 100 200
//!   drag x0 y0 x1 y1    key ctrl+s        type some text               wheel 0 -40 [ctrl]
//!   drop C:\a.mp4       shot out.png      log words                    quit
//!   dump state.fcut

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, pos2, vec2};
use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Robot {
    steps: VecDeque<String>,
    until: Instant,
    at: Pos2,
    /// Where to save the project as it stands, for checking results.
    pub dump: Option<PathBuf>,
}

#[derive(Debug)]
struct File(PathBuf);
impl egui::DroppedFile for File {
    fn path(&self) -> &Path {
        &self.0
    }
    fn bytes(&self) -> Result<Vec<u8>, String> {
        std::fs::read(&self.0).map_err(|e| e.to_string())
    }
}

impl Robot {
    pub fn new() -> Self {
        let s = std::env::var("FREECUT_SCRIPT").ok().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
        let steps = s.lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty() && !l.starts_with('#')).collect();
        Self { steps, until: Instant::now(), at: Pos2::ZERO, dump: None }
    }

    pub fn busy(&self) -> bool {
        !self.steps.is_empty()
    }

    pub fn drive(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.steps.is_empty() {
            return;
        }
        // The real mouse must not interfere.
        raw.events.retain(|e| {
            !matches!(
                e,
                Event::PointerMoved(_)
                    | Event::PointerGone
                    | Event::PointerButton { .. }
                    | Event::MouseWheel { .. }
                    | Event::MouseMoved(_)
            )
        });
        raw.focused = true;
        if Instant::now() < self.until {
            return;
        }
        let Some(line) = self.steps.pop_front() else { return };
        let (cmd, rest) = line.split_once(' ').unwrap_or((&line, ""));
        let n: Vec<f32> = rest.split_whitespace().filter_map(|v| v.parse().ok()).collect();
        let push = |s: &mut Self, l: &[String]| l.iter().rev().for_each(|x| s.steps.push_front(x.clone()));
        let button = |at, button, pressed| Event::PointerButton { pos: at, button, pressed, modifiers: Modifiers::NONE };
        self.until = Instant::now() + Duration::from_millis(16);
        match cmd {
            "wait" => self.until = Instant::now() + Duration::from_millis(n[0] as u64),
            "move" => {
                self.at = pos2(n[0], n[1]);
                raw.events.push(Event::PointerMoved(self.at));
            }
            "down" => raw.events.push(button(self.at, PointerButton::Primary, true)),
            "up" => raw.events.push(button(self.at, PointerButton::Primary, false)),
            "rdown" => raw.events.push(button(self.at, PointerButton::Secondary, true)),
            "rup" => raw.events.push(button(self.at, PointerButton::Secondary, false)),
            "click" => push(self, &[format!("move {rest}"), "down".into(), "up".into(), "wait 60".into()]),
            "drag" => {
                let mut l = vec![format!("move {} {}", n[0], n[1]), "down".into()];
                for i in 1..=8 {
                    let k = i as f32 / 8.0;
                    l.push(format!("move {} {}", n[0] + (n[2] - n[0]) * k, n[1] + (n[3] - n[1]) * k));
                }
                l.extend(["up".into(), "wait 60".into()]);
                push(self, &l);
            }
            "key" => {
                let mut m = Modifiers::NONE;
                for part in rest.split('+') {
                    match part {
                        "ctrl" => (m.ctrl, m.command) = (true, true),
                        "shift" => m.shift = true,
                        "alt" => m.alt = true,
                        "copy" => raw.events.push(Event::Copy),
                        "paste" => raw.events.push(Event::Paste("x".into())),
                        k => {
                            let key = Key::from_name(k).unwrap_or_else(|| panic!("no key {k}"));
                            for pressed in [true, false] {
                                raw.events.push(Event::Key { key, physical_key: None, pressed, repeat: false, modifiers: m });
                            }
                        }
                    }
                }
            }
            "type" => raw.events.push(Event::Text(rest.into())),
            "wheel" => raw.events.push(Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: vec2(n[0], n[1]),
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Wheel,
                modifiers: if rest.ends_with("ctrl") { Modifiers::CTRL | Modifiers::COMMAND } else { Modifiers::NONE },
            }),
            "drop" => raw.dropped_files.push(Arc::new(File(rest.into()))),
            "shot" => {
                let path = PathBuf::from(rest);
                ctx.request_screenshot(move |img| {
                    let mut b = crate::decode::Buf::raw(img.width(), img.height());
                    for (d, s) in b.px.as_chunks_mut::<4>().0.iter_mut().zip(img.pixels()) {
                        *d = [s.r(), s.g(), s.b(), 255];
                    }
                    crate::export::write_image(&b, &path).unwrap();
                });
                self.until = Instant::now() + Duration::from_millis(400);
            }
            "dump" => self.dump = Some(rest.into()),
            "log" => println!("{rest}"),
            "quit" => std::process::exit(0),
            c => panic!("unknown step {c}"),
        }
    }
}
