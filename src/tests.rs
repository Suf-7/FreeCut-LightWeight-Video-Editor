//! End-to-end checks through real FFmpeg. Every frame of the test footage carries its own number
//! as a bar code, so these can tell exactly which source frame ended up where.

use crate::decode::{Buf, Decoder};
use crate::export::{self, Format, Quality, Settings};
use crate::ff;
use crate::media::{self, Library};
use crate::model::*;
use crate::render::Renderer;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

const W: u32 = 320;
const H: u32 = 180;

fn dir() -> PathBuf {
    let d = std::env::temp_dir().join("freecut-tests");
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn make(name: &str, args: &[&str]) -> PathBuf {
    let out = dir().join(name);
    if !out.is_file() {
        let tmp = dir().join(format!("tmp-{}-{name}", std::process::id()));
        let o = ff::command(ff::ffmpeg())
            .args(["-v", "error", "-y"])
            .args(args)
            .arg(&tmp)
            .output()
            .expect("FFmpeg is needed for tests");
        assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
        std::fs::rename(tmp, &out).unwrap();
    }
    out
}

const BARS: &str =
    "nullsrc=s=320x180:r=30:d=6,format=gray,geq=lum='if(bitand(floor(N/pow(2\\,floor(X/40)))\\,1)\\,235\\,16)',format=yuv420p";
/// A short beep at the start of every second.
const BEEPS: &str = "aevalsrc='if(lt(mod(t\\,1)\\,0.1)\\,0.5*sin(2*PI*1000*t)\\,0)':s=44100:d=6";

fn footage() -> PathBuf {
    static P: OnceLock<PathBuf> = OnceLock::new();
    P.get_or_init(|| {
        ff::locate();
        make(
            "bars.mp4",
            &["-f", "lavfi", "-i", BARS, "-f", "lavfi", "-i", BEEPS, "-c:v", "libx264", "-g", "75", "-crf", "12", "-c:a", "aac"],
        )
    })
    .clone()
}

/// Read the frame number back from a picture of the bars.
fn number(b: &Buf) -> u32 {
    (0..8).fold(0, |n, bit| {
        let x = (bit * 40 + 20) * b.w / W as usize;
        let i = (b.h / 2 * b.w + x) * 4;
        n | ((b.px[i + 1] > 128) as u32) << bit
    })
}

fn project(path: &Path) -> (Project, Id) {
    let mut p = Project { width: W, height: H, ..Default::default() };
    let mut m = media::probe(path).unwrap();
    m.id = p.new_id();
    let id = m.id;
    p.media.push(m);
    (p, id)
}

fn renderer() -> Renderer {
    Renderer::new(Library::new(|| {}), Decoder::new(32 << 20, 4, "bilinear"))
}

#[test]
fn seeks_are_frame_accurate() {
    let (mut p, m) = project(&footage());
    p.place_media(m, 0, None);
    let mut r = renderer();
    for f in [0, 1, 2, 3, 100, 101, 30, 29, 179, 74, 75, 76, 150, 0] {
        assert_eq!(number(&r.frame(&p, f as f64, W as usize, H as usize)), f, "frame {f}");
    }
}

#[test]
fn cuts_speed_and_trims_show_the_right_frames() {
    let (mut p, m) = project(&footage());
    let ids = p.place_media(m, 0, None);
    p.split(60, None);
    p.split(90, None);
    let mid = p.clips().filter(|c| c.start == 60).map(|c| c.id).collect();
    p.ripple_delete(&mid);
    let mut r = renderer();
    for f in 55..66 {
        let want = if f < 60 { f } else { f + 30 };
        assert_eq!(number(&r.frame(&p, f as f64, W as usize, H as usize)), want, "frame {f}");
    }
    p.set_speed(&[ids[0]].into(), 2.0, true);
    for f in [0, 1, 2, 10, 29] {
        assert_eq!(number(&r.frame(&p, f as f64, W as usize, H as usize)), f * 2, "fast frame {f}");
    }
    p.set_speed(&[ids[0]].into(), 0.5, true);
    for f in [0, 2, 4, 20, 100] {
        assert_eq!(number(&r.frame(&p, f as f64, W as usize, H as usize)), f / 2, "slow frame {f}");
    }
}

#[test]
fn picture_holds_past_the_end() {
    let (mut p, m) = project(&footage());
    let ids = p.place_media(m, 0, None);
    p.clip_mut(ids[0]).unwrap().dur = 200;
    let mut r = renderer();
    for f in [199, 185, 190, 178] {
        assert_eq!(number(&r.frame(&p, f as f64, W as usize, H as usize)), (f as u32).min(179));
    }
}

fn settings(p: &Project, name: &str, format: Format) -> Settings {
    Settings {
        path: dir().join(name),
        format,
        width: p.width,
        height: p.height,
        fps: p.fps,
        quality: Quality::High,
        hardware: false,
        audio_kbps: 128,
        from: 0,
        to: p.duration(),
    }
}

fn export(p: &Project, s: &Settings) -> Media {
    let pr = export::start(Arc::new(p.clone()), s.clone(), Library::new(|| {}), || {});
    let r = loop {
        if let Some(r) = pr.result.lock().unwrap().take() {
            break r;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    r.unwrap();
    media::probe(&s.path).unwrap()
}

#[test]
fn exported_file_matches_the_timeline() {
    let (mut p, m) = project(&footage());
    p.place_media(m, 0, None);
    p.split(45, None);
    let first = p.clips().filter(|c| c.start == 0).map(|c| c.id).collect();
    p.ripple_delete(&first);
    let s = settings(&p, "match.mp4", Format::H264);
    let out = export(&p, &s);
    assert!((out.duration - 4.5).abs() < 0.05, "{}", out.duration);
    assert!(out.has_audio);
    let (mut q, m) = project(&s.path);
    q.place_media(m, 0, None);
    let mut r = renderer();
    for f in [0, 1, 50, 134] {
        assert_eq!(number(&r.frame(&q, f as f64, W as usize, H as usize)), f + 45, "frame {f}");
    }
    // Beeps sat on whole seconds. After cutting 1.5 s they land on the half seconds.
    let lib = Library::new(|| {});
    lib.finish_audio(&q).unwrap();
    let pcm = lib.pcm(media::AudioKey { media: m, tempo: 1000, denoise: false }).unwrap();
    let loud = |t: f64| (0..480).map(|i| pcm.get((t * 48000.0) as i64 + i)[0].abs()).fold(0f32, f32::max);
    for (t, on) in [(0.45, false), (0.52, true), (0.58, true), (0.65, false), (2.45, false), (2.52, true)] {
        assert_eq!(loud(t) > 0.2, on, "sound at {t}: {}", loud(t));
    }
}

#[test]
fn exports_at_other_rates_and_sizes() {
    let (mut p, m) = project(&footage());
    p.place_media(m, 0, None);
    p.trim_end(&p.clips().map(|c| c.id).collect(), -150, false);
    for (fps, size) in [(Fps::new(60, 1), (640, 360)), (Fps::new(24000, 1001), (180, 320)), (Fps::new(15, 1), (320, 180))] {
        let mut s = settings(&p, &format!("rate{}.mp4", fps.num), Format::H264);
        (s.fps, s.width, s.height) = (fps, size.0, size.1);
        let o = export(&p, &s);
        assert!((o.fps - fps.f64()).abs() < 0.01 && (o.width, o.height) == size, "{o:?}");
        assert!((o.duration - 1.0).abs() < 0.08, "{}", o.duration);
    }
}

#[test]
fn every_format_exports() {
    let (mut p, m) = project(&footage());
    p.place_media(m, 0, None);
    p.trim_end(&p.clips().map(|c| c.id).collect(), -165, false);
    std::thread::scope(|sc| {
        for f in Format::ALL {
            let p = &p;
            sc.spawn(move || {
                let o = export(p, &settings(p, &format!("format-{f:?}.{}", f.ext()), f));
                assert_eq!(o.kind != MediaKind::Audio, f.has_video(), "{f:?}");
                assert_eq!(o.has_audio, f != Format::Gif, "{f:?}");
                assert!((o.duration - 0.5).abs() < 0.12, "{f:?} {}", o.duration);
            });
        }
    });
}

#[test]
fn many_input_formats_open() {
    footage();
    let v = &["-f", "lavfi", "-i", "testsrc2=s=160x90:r=25:d=1", "-f", "lavfi", "-i", "sine=d=1"];
    let cases: &[(&str, &[&str])] = &[
        ("a.mkv", &["-c:v", "libx265", "-x265-params", "log-level=error"]),
        ("a.webm", &["-c:v", "libvpx-vp9", "-deadline", "realtime"]),
        ("a.avi", &["-c:v", "mpeg4", "-c:a", "libmp3lame"]),
        ("a.mov", &["-c:v", "prores_ks", "-c:a", "pcm_s16le"]),
        ("a.wmv", &["-c:v", "wmv2", "-c:a", "wmav2"]),
        ("a.flv", &["-c:v", "flv1", "-c:a", "libmp3lame", "-ar", "44100"]),
        ("a.ts", &["-c:v", "mpeg2video", "-c:a", "mp2"]),
        ("a.gif", &["-an"]),
        ("a.flac", &["-vn"]),
        ("a.ogg", &["-vn", "-c:a", "libopus"]),
        ("a.png", &["-an", "-frames:v", "1"]),
        ("a.jpg", &["-an", "-frames:v", "1"]),
        ("a.webp", &["-an", "-frames:v", "1"]),
    ];
    std::thread::scope(|sc| {
        for (name, args) in cases {
            sc.spawn(move || {
                let (mut p, m) = project(&make(name, &[&v[..], args].concat()));
                assert!(!p.place_media(m, 0, None).is_empty(), "{name}");
                if p.media[0].kind != MediaKind::Audio {
                    let b = renderer().frame(&p, 10.0, 160, 90);
                    let bright = b.px.as_chunks::<4>().0.iter().filter(|p| p[0].max(p[1]).max(p[2]) > 100).count();
                    assert!(bright > 1000, "{name} came out blank");
                }
                if p.media[0].has_audio {
                    Library::new(|| {}).finish_audio(&p).unwrap_or_else(|e| panic!("{name}: {e}"));
                }
            });
        }
    });
}

#[test]
fn text_and_effects_draw() {
    footage();
    let mut p = Project::default();
    let style =
        TextStyle { text: "Hello سلام 👋 world".into(), stroke: 6.0, shadow: 8.0, background: true, ..Default::default() };
    p.place_generator("t", Content::Text(Box::new(style)), 0, 60);
    let b = renderer().frame(&p, 30.0, 540, 960);
    let lit = |y: usize| (0..540).filter(|x| b.px[(y * 540 + x) * 4] > 200).count();
    assert!((460..500).map(lit).sum::<usize>() > 300, "text is missing from the middle");
    assert_eq!((0..200).map(lit).sum::<usize>(), 0, "text spilled out");
}

/// Phone HDR must come out as normal, neutral video at a sensible brightness.
#[test]
fn hdr_becomes_ordinary_colour() {
    for (name, trc, level) in [("hlg.mp4", "arib-std-b67", 0.75), ("pq.mp4", "smpte2084", 0.58)] {
        // A page-white grey, 203 nits, written straight as 10-bit luma.
        let y = (64.0 + 876.0 * level) as u32;
        let f = make(
            name,
            &[
                "-f",
                "lavfi",
                "-i",
                "color=black:s=320x240:r=30:d=1",
                "-vf",
                &format!(
                    "format=yuv420p10le,geq=lum={y}:cb=512:cr=512,setparams=range=tv:color_primaries=bt2020:color_trc={trc}:colorspace=bt2020nc"
                ),
                "-c:v",
                "libx264",
                "-crf",
                "10",
            ],
        );
        let (mut p, id) = project(&f);
        let m = p.media(id).unwrap().clone();
        assert!(m.hdr, "{name} not seen as HDR");
        p.place_media(id, 0, None);
        let b = renderer().frame(&p, 5.0, 320, 240);
        let c = &b.px[(120 * 320 + 160) * 4..][..3];
        assert!(c.iter().all(|&v| (205..245).contains(&v)), "{name}: {c:?}");
        assert!(c.iter().max().unwrap() - c.iter().min().unwrap() <= 4, "{name} tinted: {c:?}");
    }
}
