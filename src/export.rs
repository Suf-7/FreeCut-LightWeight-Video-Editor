//! Turning the timeline into a file.

use crate::audio::Mix;
use crate::decode::{Buf, Decoder};
use crate::ff;
use crate::media::{Library, RATE};
use crate::model::*;
use crate::render::Renderer;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Format {
    #[default]
    H264,
    H265,
    MovH264,
    ProRes,
    WebM,
    Av1,
    Gif,
    Mp3,
    Wav,
}

impl Format {
    pub const ALL: [Self; 9] =
        [Self::H264, Self::H265, Self::Av1, Self::MovH264, Self::ProRes, Self::WebM, Self::Gif, Self::Mp3, Self::Wav];
    pub fn label(self) -> &'static str {
        match self {
            Self::H264 => "MP4 (H.264), works everywhere",
            Self::H265 => "MP4 (H.265), smaller files",
            Self::Av1 => "MP4 (AV1), smallest, slow",
            Self::MovH264 => "MOV (H.264)",
            Self::ProRes => "MOV (ProRes 422), for more editing",
            Self::WebM => "WebM (VP9)",
            Self::Gif => "GIF, no sound",
            Self::Mp3 => "MP3, sound only",
            Self::Wav => "WAV, sound only",
        }
    }
    pub fn ext(self) -> &'static str {
        match self {
            Self::H264 | Self::H265 | Self::Av1 => "mp4",
            Self::MovH264 | Self::ProRes => "mov",
            Self::WebM => "webm",
            Self::Gif => "gif",
            Self::Mp3 => "mp3",
            Self::Wav => "wav",
        }
    }
    pub fn has_video(self) -> bool {
        !matches!(self, Self::Mp3 | Self::Wav)
    }
    pub fn has_quality(self) -> bool {
        !matches!(self, Self::Mp3 | Self::Wav | Self::Gif | Self::ProRes)
    }
    pub fn from_ext(e: &str) -> Self {
        match e {
            "mov" => Self::MovH264,
            "webm" => Self::WebM,
            "gif" => Self::Gif,
            "mp3" => Self::Mp3,
            "wav" => Self::Wav,
            _ => Self::H264,
        }
    }
    fn hardware(self) -> &'static [&'static str] {
        match self {
            Self::H264 | Self::MovH264 => &["h264_nvenc", "h264_qsv", "h264_amf"],
            Self::H265 => &["hevc_nvenc", "hevc_qsv", "hevc_amf"],
            _ => &[],
        }
    }
    /// The graphics-card encoder this format would use here.
    pub fn hardware_encoder(self) -> Option<&'static str> {
        if self.hardware().is_empty() {
            return None;
        }
        let have = ff::hardware_encoders();
        self.hardware().iter().copied().find(|e| have.contains(e))
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Quality {
    Low,
    Medium,
    #[default]
    High,
    Best,
    /// Kilobits per second.
    Bitrate(u32),
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Settings {
    pub path: PathBuf,
    pub format: Format,
    pub width: u32,
    pub height: u32,
    pub fps: Fps,
    pub quality: Quality,
    pub hardware: bool,
    pub audio_kbps: u32,
    /// Timeline frames.
    pub from: i64,
    pub to: i64,
}

pub struct Progress {
    pub done: AtomicI64,
    pub total: AtomicI64,
    pub cancel: AtomicBool,
    pub result: Mutex<Option<Result<(), String>>>,
    pub started: Instant,
    pub encoder: Mutex<String>,
}

pub fn start(p: Arc<Project>, s: Settings, lib: Library, notify: impl Fn() + Send + 'static) -> Arc<Progress> {
    let pr = Arc::new(Progress {
        done: AtomicI64::new(0),
        total: AtomicI64::new(1),
        cancel: AtomicBool::new(false),
        result: Mutex::new(None),
        started: Instant::now(),
        encoder: Mutex::default(),
    });
    let out = pr.clone();
    std::thread::spawn(move || {
        // Encode beside the target and rename at the end, so an existing file survives a failure.
        let tmp = s.path.with_extension(format!("freecut-part.{}", s.format.ext()));
        let mut r = run(&p, &s, &tmp, &lib, &pr);
        if r.is_ok() {
            r = std::fs::rename(&tmp, &s.path).map_err(|e| format!("Could not save the file: {e}"));
        }
        if r.is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
        *pr.result.lock().unwrap() = Some(r);
        notify();
    });
    out
}

fn run(p: &Project, s: &Settings, tmp: &Path, lib: &Library, pr: &Progress) -> Result<(), String> {
    let secs = p.secs(s.to - s.from);
    if secs <= 0.0 {
        return Err("There is nothing to export".into());
    }
    if let Some(m) = p.media.iter().find(|m| !m.path.is_file() && p.clips().any(|c| c.media() == Some(m.id))) {
        return Err(format!("{} is missing. Relink it in the media panel first", m.name));
    }
    let has_audio = s.format != Format::Gif
        && p.tracks
            .iter()
            .any(|t| t.kind == TrackKind::Audio && !t.muted && t.clips.iter().any(|c| c.start < s.to && c.end() > s.from));
    if !s.format.has_video() && !has_audio {
        return Err("There is no sound in this range".into());
    }
    static N: AtomicI64 = AtomicI64::new(0);
    let wav = TempFile(ff::cache_dir().join(format!("export-{}-{}.wav", std::process::id(), N.fetch_add(1, Ordering::Relaxed))));
    if has_audio {
        lib.finish_audio(p)?;
        write_wav(p, s, lib, &wav.0, secs, pr)?;
    }
    if !s.format.has_video() {
        let mut c = ff::command(ff::ffmpeg());
        c.args(["-v", "error", "-y", "-i"]).arg(&wav.0);
        match s.format {
            Format::Mp3 => c.args(["-c:a", "libmp3lame", "-b:a", &format!("{}k", s.audio_kbps)]),
            _ => c.args(["-c:a", "pcm_s16le"]),
        };
        let o = c.arg(tmp).output().map_err(|e| e.to_string())?;
        return if o.status.success() { Ok(()) } else { Err(ff::last_error(&o.stderr)) };
    }
    let hw = if s.hardware { s.format.hardware_encoder() } else { None };
    match encode(p, s, tmp, lib, pr, has_audio.then_some(wav.0.as_path()), hw) {
        // Graphics drivers can refuse a size or run out of sessions: software always works.
        Err(e) if hw.is_some() && !pr.cancel.load(Ordering::Relaxed) => {
            eprintln!("{} failed ({e}), using software", hw.unwrap_or_default());
            encode(p, s, tmp, lib, pr, has_audio.then_some(wav.0.as_path()), None)
        }
        r => r,
    }
}

struct TempFile(PathBuf);
impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn write_wav(p: &Project, s: &Settings, lib: &Library, path: &Path, secs: f64, pr: &Progress) -> Result<(), String> {
    let err = |e: std::io::Error| format!("Could not write sound: {e}");
    let mix = Mix::new(p, lib);
    let from = (p.secs(s.from) * RATE as f64).round() as i64;
    let total = (secs * RATE as f64).round() as i64;
    let mut f = std::io::BufWriter::new(std::fs::File::create(path).map_err(err)?);
    let bytes = (total * 8).min(u32::MAX as i64 - 64) as u32;
    let mut head = vec![];
    head.extend(b"RIFF");
    head.extend((bytes + 36).to_le_bytes());
    head.extend(b"WAVEfmt ");
    head.extend(16u32.to_le_bytes());
    head.extend(3u16.to_le_bytes()); // 32-bit float
    head.extend(2u16.to_le_bytes());
    head.extend(RATE.to_le_bytes());
    head.extend((RATE * 8).to_le_bytes());
    head.extend(8u16.to_le_bytes());
    head.extend(32u16.to_le_bytes());
    head.extend(b"data");
    head.extend(bytes.to_le_bytes());
    f.write_all(&head).map_err(err)?;
    let mut buf = vec![[0f32; 2]; 48_000];
    let mut at = 0;
    while at < total {
        if pr.cancel.load(Ordering::Relaxed) {
            return Err("Cancelled".into());
        }
        let n = (total - at).min(buf.len() as i64) as usize;
        mix.render(from + at, &mut buf[..n]);
        for s in buf[..n].iter().flatten() {
            f.write_all(&s.to_le_bytes()).map_err(err)?;
        }
        at += n as i64;
    }
    f.flush().map_err(err)
}

fn encode(
    p: &Project,
    s: &Settings,
    tmp: &Path,
    lib: &Library,
    pr: &Progress,
    wav: Option<&Path>,
    hw: Option<&str>,
) -> Result<(), String> {
    let (w, h) = (s.width.clamp(16, 8192) & !1, s.height.clamp(16, 8192) & !1);
    // 4:2:0 frames are under half the size of RGBA, which matters when piping 4K.
    let rgba = matches!(s.format, Format::ProRes | Format::Gif);
    let mut c = ff::command(ff::ffmpeg());
    c.args(["-v", "error", "-nostats", "-y", "-f", "rawvideo", "-pix_fmt", if rgba { "rgba" } else { "yuv420p" }]);
    if !rgba {
        c.args(["-color_range", "tv", "-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709"]);
    }
    c.args(["-s", &format!("{w}x{h}"), "-r", &format!("{}/{}", s.fps.num, s.fps.den), "-i", "pipe:0"]);
    if let Some(wav) = wav {
        c.arg("-i").arg(wav).args(["-map", "0:v", "-map", "1:a"]);
    }
    codec_args(&mut c, s, hw, w, h);
    if wav.is_some() {
        match s.format {
            Format::WebM => c.args(["-c:a", "libopus"]),
            Format::ProRes => c.args(["-c:a", "pcm_s16le"]),
            _ => c.args(["-c:a", "aac"]),
        };
        if s.format != Format::ProRes {
            c.args(["-b:a", &format!("{}k", s.audio_kbps)]);
        }
    }
    if s.format != Format::Gif {
        c.args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"]);
    }
    if matches!(s.format.ext(), "mp4" | "mov") {
        c.args(["-movflags", "+faststart"]);
    }
    *pr.encoder.lock().unwrap() = hw.unwrap_or("software").into();

    let mut child =
        c.arg(tmp).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    let mut stdin = child.stdin.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let log = std::thread::spawn(move || {
        let mut v = vec![];
        let _ = stderr.read_to_end(&mut v);
        v
    });

    let ratio = p.fps.f64() / s.fps.f64();
    let total = (((s.to - s.from) as f64) / ratio).round().max(1.0) as i64;
    pr.done.store(0, Ordering::Relaxed);
    pr.total.store(total, Ordering::Relaxed);
    let mut r = Renderer::new(lib.clone(), Decoder::new(0, 8, "bicubic"));
    r.out_fps = s.fps.f64();
    r.dec.hwaccel = s.hardware;
    let (tx, rx) = sync_channel::<Buf>(3);
    let ok = std::thread::scope(|sc| {
        let writer = sc.spawn(move || {
            let mut yuv = vec![];
            for b in rx {
                let bytes = if rgba {
                    &b.px
                } else {
                    to_yuv420(&b, &mut yuv);
                    &yuv
                };
                if stdin.write_all(bytes).is_err() {
                    return false;
                }
                pr.done.fetch_add(1, Ordering::Relaxed);
            }
            true
        });
        for n in 0..total {
            if pr.cancel.load(Ordering::Relaxed) {
                break;
            }
            let pos = s.from as f64 + n as f64 * ratio;
            let f = r.frame(p, pos, w as usize, h as usize);
            r.warm(p, pos as i64, w as usize, h as usize);
            if tx.send(f).is_err() {
                break;
            }
        }
        drop(tx);
        writer.join().unwrap_or(false)
    });
    if pr.cancel.load(Ordering::Relaxed) {
        let _ = child.kill();
        let _ = child.wait();
        return Err("Cancelled".into());
    }
    let status = child.wait().map_err(|e| e.to_string())?;
    let log = log.join().unwrap_or_default();
    if status.success() && ok { Ok(()) } else { Err(ff::last_error(&log)) }
}

fn codec_args(c: &mut std::process::Command, s: &Settings, hw: Option<&str>, w: u32, h: u32) {
    let q = |low: &'static str, med: &'static str, high: &'static str, best: &'static str| match s.quality {
        Quality::Low => low,
        Quality::Medium => med,
        Quality::High | Quality::Bitrate(_) => high,
        Quality::Best => best,
    };
    let rate = match s.quality {
        Quality::Bitrate(k) => Some(k.max(100)),
        _ => None,
    };
    let kbps = |c: &mut std::process::Command, k: u32| {
        c.args(["-b:v", &format!("{k}k"), "-maxrate", &format!("{}k", k * 3 / 2), "-bufsize", &format!("{}k", k * 2)]);
    };
    let gop = ((s.fps.f64() * 2.0).round() as u32).max(1).to_string();
    if let Some(e) = hw {
        let v = q("30", "26", "22", "18");
        c.args(["-c:v", e, "-g", &gop]);
        match (e.rsplit('_').next().unwrap_or(""), rate) {
            ("nvenc", None) => c.args(["-preset", "p4", "-rc", "vbr", "-cq", v, "-b:v", "0"]),
            ("qsv", None) => c.args(["-preset", "medium", "-global_quality", v]),
            ("amf", None) => c.args(["-quality", "balanced", "-rc", "cqp", "-qp_i", v, "-qp_p", v]),
            _ => c,
        };
        if let Some(k) = rate {
            kbps(c, k);
        }
        if s.format == Format::H265 {
            c.args(["-tag:v", "hvc1"]);
        }
        return;
    }
    match s.format {
        Format::H264 | Format::MovH264 => {
            c.args([
                "-c:v",
                "libx264",
                "-preset",
                q("veryfast", "veryfast", "faster", "medium"),
                "-pix_fmt",
                "yuv420p",
                "-g",
                &gop,
            ]);
            match rate {
                Some(k) => kbps(c, k),
                None => {
                    c.args(["-crf", q("27", "23", "19", "16")]);
                }
            }
        }
        Format::H265 => {
            c.args(["-c:v", "libx265", "-preset", q("ultrafast", "superfast", "veryfast", "fast"), "-tag:v", "hvc1"]);
            c.args(["-x265-params", "log-level=error", "-g", &gop]);
            match rate {
                Some(k) => kbps(c, k),
                None => {
                    c.args(["-crf", q("30", "26", "22", "18")]);
                }
            }
        }
        Format::Av1 => {
            c.args(["-c:v", "libaom-av1", "-cpu-used", "8", "-row-mt", "1", "-tiles", "2x2", "-g", &gop]);
            match rate {
                Some(k) => kbps(c, k),
                None => {
                    c.args(["-crf", q("40", "34", "28", "22"), "-b:v", "0"]);
                }
            }
        }
        Format::WebM => {
            c.args([
                "-c:v",
                "libvpx-vp9",
                "-deadline",
                "realtime",
                "-cpu-used",
                "5",
                "-row-mt",
                "1",
                "-tile-columns",
                "2",
                "-g",
                &gop,
            ]);
            match rate {
                Some(k) => kbps(c, k),
                None => {
                    c.args(["-crf", q("40", "34", "28", "22"), "-b:v", "0"]);
                }
            }
        }
        Format::ProRes => {
            c.args(["-vf", "scale=out_color_matrix=bt709:out_range=tv", "-c:v", "prores_ks", "-profile:v", "2"]);
            c.args(["-vendor", "apl0", "-pix_fmt", "yuv422p10le"]);
        }
        Format::Gif => {
            let _ = (w, h);
            c.args(["-vf", "split[a][b];[a]palettegen=stats_mode=diff[p];[b][p]paletteuse=dither=bayer:bayer_scale=4"]);
        }
        Format::Mp3 | Format::Wav => {}
    }
}

/// RGBA to planar BT.709 limited range, using every core.
fn to_yuv420(b: &Buf, out: &mut Vec<u8>) {
    let (w, h) = (b.w, b.h);
    out.resize(w * h * 3 / 2, 0);
    let (y, uv) = out.split_at_mut(w * h);
    let (u, v) = uv.split_at_mut(w * h / 4);
    y.par_chunks_mut(w * 2)
        .zip(u.par_chunks_mut(w / 2))
        .zip(v.par_chunks_mut(w / 2))
        .zip(b.px.par_chunks(w * 8))
        .with_min_len(8)
        .for_each(|(((y, u), v), px)| {
            let (r0, r1) = px.split_at(w * 4);
            let (y0, y1) = y.split_at_mut(w);
            for (r, y) in [(r0, y0), (r1, y1)] {
                for (p, y) in r.as_chunks::<4>().0.iter().zip(y) {
                    *y = ((p[0] as u32 * 11966 + p[1] as u32 * 40254 + p[2] as u32 * 4064 + (16 << 16) + 32768) >> 16) as u8;
                }
            }
            for x in 0..w / 2 {
                let i = x * 8;
                let s = |c: usize| r0[i + c] as i32 + r0[i + 4 + c] as i32 + r1[i + c] as i32 + r1[i + 4 + c] as i32;
                let (r, g, b) = (s(0), s(1), s(2));
                let round = (128 << 18) + (1 << 17);
                u[x] = ((-6596 * r - 22189 * g + 28785 * b + round) >> 18).clamp(0, 255) as u8;
                v[x] = ((28785 * r - 26145 * g - 2640 * b + round) >> 18).clamp(0, 255) as u8;
            }
        });
}

/// Save one frame of the timeline as a PNG or JPEG.
pub fn save_still(p: &Project, at: i64, path: &Path, lib: &Library) -> Result<(), String> {
    let (w, h) = (p.width & !1, p.height & !1);
    let mut r = Renderer::new(lib.clone(), Decoder::new(0, 8, "bicubic"));
    r.out_fps = p.fps.f64();
    write_image(&r.frame(p, at as f64, w as usize, h as usize), path)
}

pub fn write_image(b: &Buf, path: &Path) -> Result<(), String> {
    let mut c = ff::command(ff::ffmpeg());
    c.args(["-v", "error", "-y", "-f", "rawvideo", "-pix_fmt", "rgba", "-s", &format!("{}x{}", b.w, b.h), "-i", "pipe:0"]);
    let mut child = c
        .args(["-frames:v", "1", "-update", "1", "-q:v", "2"])
        .arg(path)
        .stdin(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| e.to_string())?;
    let _ = child.stdin.take().unwrap().write_all(&b.px);
    let o = child.wait_with_output().map_err(|e| e.to_string())?;
    if o.status.success() { Ok(()) } else { Err(ff::last_error(&o.stderr)) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yuv_matches_bt709() {
        for (rgb, want) in [([255, 255, 255], [235, 128, 128]), ([0, 0, 0], [16, 128, 128]), ([255, 0, 0], [63, 102, 240])] {
            let mut b = Buf::raw(4, 4);
            b.px.as_chunks_mut::<4>().0.fill([rgb[0], rgb[1], rgb[2], 255]);
            let mut o = vec![];
            to_yuv420(&b, &mut o);
            for (got, want) in [(o[0], want[0]), (o[16], want[1]), (o[20], want[2])] {
                assert!((got as i32 - want).abs() <= 1, "{rgb:?}: {got} vs {want}");
            }
        }
    }
}
