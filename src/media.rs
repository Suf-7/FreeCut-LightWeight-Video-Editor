//! Reading file details, and the background work that makes editing quick:
//! thumbnails, waveforms, decoded sound and lightweight proxies.

use crate::ff;
use crate::model::*;
use memmap2::Mmap;
use serde_json::Value;
use std::collections::{HashMap, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

pub const RATE: u32 = 48_000;
pub const PEAKS_PER_SEC: usize = 100;
pub const THUMB_H: u32 = 54;

pub const EXTENSIONS: &[&str] = &[
    "mp4", "mov", "mkv", "webm", "avi", "m4v", "mpg", "mpeg", "ts", "mts", "m2ts", "wmv", "flv", "3gp", "3g2", "ogv", "vob",
    "mxf", "asf", "f4v", "divx", "dv", "rm", "rmvb", "gif", "mp3", "wav", "m4a", "aac", "flac", "ogg", "opus", "wma", "aiff",
    "aif", "ac3", "amr", "png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff", "avif", "heic", "heif", "tga", "jfif",
];
const IMAGE_EXT: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "tif", "tiff", "avif", "heic", "heif", "tga", "jfif"];

pub fn extension(p: &Path) -> String {
    p.extension().map(|e| e.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Read a file's details. The id is left at zero for the caller to set.
pub fn probe(path: &Path) -> Result<Media, String> {
    let out = ff::command(ff::ffprobe())
        .args(["-v", "error", "-show_format", "-show_streams", "-of", "json"])
        .arg(path)
        .output()
        .map_err(|e| format!("Could not run FFprobe: {e}"))?;
    let v: Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let empty = vec![];
    let streams = v["streams"].as_array().unwrap_or(&empty);
    let num = |v: &Value| v.as_str().and_then(|s| s.parse::<f64>().ok()).or(v.as_f64());
    let ratio = |v: &Value| {
        let (a, b) = v.as_str()?.split_once(['/', ':'])?;
        let (a, b): (f64, f64) = (a.parse().ok()?, b.parse().ok()?);
        (a > 0.0 && b > 0.0).then_some(a / b)
    };
    let video = streams
        .iter()
        .find(|s| s["codec_type"] == "video" && s["disposition"]["attached_pic"] != 1 && s["width"].as_u64().unwrap_or(0) > 0);
    let audio = streams.iter().find(|s| s["codec_type"] == "audio");
    if video.is_none() && audio.is_none() {
        let e = ff::last_error(&out.stderr);
        return Err(if out.stderr.is_empty() { "No picture or sound found".into() } else { e });
    }
    let mut m = Media {
        id: 0,
        path: path.to_path_buf(),
        name: path.file_name().map(|n| n.to_string_lossy().into()).unwrap_or_default(),
        kind: MediaKind::Audio,
        duration: num(&v["format"]["duration"])
            .or_else(|| streams.iter().filter_map(|s| num(&s["duration"])).reduce(f64::max))
            .unwrap_or(0.0),
        width: 0,
        height: 0,
        fps: 0.0,
        has_audio: audio.is_some(),
        has_alpha: false,
        hdr: false,
        interlaced: false,
        assume_709: false,
        codec: audio.and_then(|a| a["codec_name"].as_str()).unwrap_or("").into(),
    };
    if let Some(s) = video {
        let (mut w, mut h) = (s["width"].as_f64().unwrap_or(0.0), s["height"].as_f64().unwrap_or(0.0));
        if let Some(sar) = ratio(&s["sample_aspect_ratio"]) {
            w = (w * sar).round();
        }
        let rot = s["side_data_list"].as_array().and_then(|l| l.iter().find_map(|d| num(&d["rotation"]))).unwrap_or(0.0);
        if (rot.abs() / 90.0).round() as i64 % 2 == 1 {
            std::mem::swap(&mut w, &mut h);
        }
        let is = |k: &str, v: &[&str]| s[k].as_str().is_some_and(|x| v.contains(&x));
        let ext = extension(path);
        m.kind = if IMAGE_EXT.contains(&ext.as_str()) { MediaKind::Image } else { MediaKind::Video };
        m.width = w as u32;
        m.height = h as u32;
        m.fps = ratio(&s["avg_frame_rate"]).or_else(|| ratio(&s["r_frame_rate"])).unwrap_or(30.0).clamp(1.0, 240.0);
        m.codec = s["codec_name"].as_str().unwrap_or("").into();
        let pf = s["pix_fmt"].as_str().unwrap_or("");
        m.has_alpha = ["yuva", "rgba", "bgra", "argb", "abgr", "gbrap", "pal8", "ya8", "ya16"].iter().any(|a| pf.starts_with(a))
            || s["tags"]["alpha_mode"] == "1";
        m.hdr = is("color_transfer", &["smpte2084", "arib-std-b67"]);
        m.interlaced = is("field_order", &["tt", "bb", "tb", "bt"]);
        m.assume_709 = h.min(w) >= 720.0 && !pf.starts_with("rgb") && !pf.starts_with("gbr") && {
            let c = s["color_space"].as_str().unwrap_or("unknown");
            c == "unknown" && m.codec != "mjpeg"
        };
        if m.kind == MediaKind::Image {
            m.has_audio = false;
            m.duration = 0.0;
        } else if m.duration <= 0.0 {
            m.duration = measure(path).ok_or("Could not work out how long this file is")?;
        }
    } else if m.duration <= 0.0 {
        m.duration = measure(path).ok_or("Could not work out how long this file is")?;
    }
    Ok(m)
}

/// Some recordings (browser WebM, cut-off files) carry no duration. Read through to find it.
fn measure(path: &Path) -> Option<f64> {
    let out = ff::command(ff::ffmpeg())
        .args(["-v", "error", "-nostats", "-progress", "pipe:1", "-i"])
        .arg(path)
        .args(["-c", "copy", "-f", "null", "-"])
        .output()
        .ok()?;
    let s = String::from_utf8_lossy(&out.stdout);
    let us: f64 = s.lines().rev().find_map(|l| l.strip_prefix("out_time_us=")?.parse().ok())?;
    (us > 0.0).then_some(us / 1e6)
}

/// Cache file name that changes whenever the source file does.
fn cache_path(src: &Path, variant: &str, ext: &str) -> PathBuf {
    let mut h = std::hash::DefaultHasher::new();
    src.hash(&mut h);
    variant.hash(&mut h);
    if let Ok(m) = std::fs::metadata(src) {
        m.len().hash(&mut h);
        m.modified().ok().hash(&mut h);
    }
    ff::cache_dir().join(format!("{:016x}.{ext}", h.finish()))
}

/// Delete the oldest cache files until the folder is under `limit` bytes.
pub fn trim_cache(limit: u64) {
    let mut files: Vec<_> = std::fs::read_dir(ff::cache_dir())
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((m.accessed().or(m.modified()).ok()?, m.len(), e.path()))
        })
        .collect();
    files.sort();
    let mut total: u64 = files.iter().map(|f| f.1).sum();
    for (_, len, path) in files {
        if total <= limit {
            break;
        }
        if std::fs::remove_file(path).is_ok() {
            total -= len;
        }
    }
}

/// Stereo 16-bit sound at 48 kHz, mapped from disk so long files cost no memory.
pub struct Pcm {
    map: Option<Mmap>,
}

impl Pcm {
    fn open(p: &Path) -> std::io::Result<Self> {
        let f = std::fs::File::open(p)?;
        if f.metadata()?.len() == 0 {
            return Ok(Self { map: None });
        }
        // SAFETY: cache files are written once, renamed into place, and never changed after.
        Ok(Self { map: Some(unsafe { Mmap::map(&f)? }) })
    }
    pub fn len(&self) -> usize {
        self.map.as_ref().map_or(0, |m| m.len() / 4)
    }
    #[inline]
    pub fn get(&self, i: i64) -> [f32; 2] {
        let Some(m) = &self.map else { return [0.0; 2] };
        if i < 0 || i as usize >= m.len() / 4 {
            return [0.0; 2];
        }
        let b = &m[i as usize * 4..i as usize * 4 + 4];
        [i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0, i16::from_le_bytes([b[2], b[3]]) as f32 / 32768.0]
    }
    fn peaks(&self) -> Vec<u8> {
        let step = RATE as usize / PEAKS_PER_SEC;
        let Some(m) = &self.map else { return vec![] };
        m.chunks(step * 4)
            .map(|c| {
                let p = c.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b).unsigned_abs()).max().unwrap_or(0);
                (p >> 7).min(255) as u8
            })
            .collect()
    }
}

/// Which version of a file's sound a clip plays.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct AudioKey {
    pub media: Id,
    /// Speed baked into the file, in thousandths. 1000 when pitch should follow speed.
    pub tempo: u32,
    pub denoise: bool,
}

impl AudioKey {
    pub fn of(c: &Clip) -> Option<Self> {
        let tempo = if c.props.keep_pitch { (c.speed * 1000.0).round() as u32 } else { 1000 };
        Some(Self { media: c.media()?, tempo, denoise: c.props.denoise })
    }
}

/// A row of small frames, one every `every` seconds.
pub struct Strip {
    pub w: u32,
    pub h: u32,
    pub every: f64,
    pub count: u32,
    pub rgba: Vec<u8>,
}

#[derive(Default)]
struct Store {
    pcm: HashMap<AudioKey, Arc<Pcm>>,
    peaks: HashMap<Id, Arc<Vec<u8>>>,
    strips: HashMap<Id, Arc<Strip>>,
    proxies: HashMap<Id, PathBuf>,
    asked: std::collections::HashSet<(Id, String)>,
    exists: HashMap<PathBuf, (bool, std::time::Instant)>,
}

enum Job {
    Strip(Media),
    Audio(Media, AudioKey),
    Proxy(Media),
}

struct Shared {
    store: Mutex<Store>,
    queue: Mutex<VecDeque<Job>>,
    wake: Condvar,
    busy: AtomicUsize,
    label: Mutex<String>,
    errors: Mutex<Vec<String>>,
    notify: Box<dyn Fn() + Send + Sync>,
}

/// Background worker pool and the results it has produced.
#[derive(Clone)]
pub struct Library(Arc<Shared>);

impl Library {
    pub fn new(notify: impl Fn() + Send + Sync + 'static) -> Self {
        let s = Arc::new(Shared {
            store: Mutex::default(),
            queue: Mutex::default(),
            wake: Condvar::new(),
            busy: AtomicUsize::new(0),
            label: Mutex::default(),
            errors: Mutex::default(),
            notify: Box::new(notify),
        });
        let workers = if std::thread::available_parallelism().map_or(2, |n| n.get()) >= 8 { 2 } else { 1 };
        for _ in 0..workers {
            let s = s.clone();
            std::thread::spawn(move || worker(s));
        }
        Self(s)
    }

    pub fn pcm(&self, k: AudioKey) -> Option<Arc<Pcm>> {
        self.0.store.lock().unwrap().pcm.get(&k).cloned()
    }
    /// The exact version when ready, otherwise the plain one with a flag to say so.
    pub fn pcm_or_plain(&self, k: AudioKey) -> Option<(Arc<Pcm>, bool)> {
        let s = self.0.store.lock().unwrap();
        if let Some(p) = s.pcm.get(&k) {
            return Some((p.clone(), true));
        }
        s.pcm.get(&AudioKey { tempo: 1000, denoise: false, ..k }).map(|p| (p.clone(), false))
    }
    pub fn peaks(&self, m: Id) -> Option<Arc<Vec<u8>>> {
        self.0.store.lock().unwrap().peaks.get(&m).cloned()
    }
    pub fn strip(&self, m: Id) -> Option<Arc<Strip>> {
        self.0.store.lock().unwrap().strips.get(&m).cloned()
    }
    pub fn proxy(&self, m: Id) -> Option<PathBuf> {
        self.0.store.lock().unwrap().proxies.get(&m).cloned()
    }
    /// Whether a file is still there. Checked every few seconds rather than on every redraw.
    pub fn exists(&self, m: &Media) -> bool {
        let mut s = self.0.store.lock().unwrap();
        match s.exists.get(&m.path) {
            Some((ok, t)) if t.elapsed().as_secs() < 3 => *ok,
            _ => {
                let ok = m.path.is_file();
                s.exists.insert(m.path.clone(), (ok, std::time::Instant::now()));
                ok
            }
        }
    }
    pub fn take_errors(&self) -> Vec<String> {
        std::mem::take(&mut self.0.errors.lock().unwrap())
    }
    /// Number of unfinished jobs and what is running now.
    pub fn status(&self) -> (usize, String) {
        let n = self.0.queue.lock().unwrap().len() + self.0.busy.load(Ordering::Relaxed);
        (n, self.0.label.lock().unwrap().clone())
    }
    /// Forget everything about a project's files, when another project opens.
    pub fn reset(&self) {
        self.0.queue.lock().unwrap().clear();
        *self.0.store.lock().unwrap() = Store::default();
    }
    pub fn forget(&self, m: Id) {
        let mut s = self.0.store.lock().unwrap();
        s.pcm.retain(|k, _| k.media != m);
        s.asked.retain(|k| k.0 != m);
        s.peaks.remove(&m);
        s.strips.remove(&m);
        s.proxies.remove(&m);
    }

    /// Queue whatever the project needs that has not been asked for yet.
    pub fn prepare(&self, p: &Project, proxies: bool) {
        let mut jobs = vec![];
        {
            let mut s = self.0.store.lock().unwrap();
            for m in &p.media {
                if m.kind != MediaKind::Audio && s.asked.insert((m.id, "strip".into())) {
                    jobs.push(Job::Strip(m.clone()));
                }
                let plain = AudioKey { media: m.id, tempo: 1000, denoise: false };
                if m.has_audio && s.asked.insert((m.id, format!("{plain:?}"))) {
                    jobs.push(Job::Audio(m.clone(), plain));
                }
                if proxies && wants_proxy(m) && s.asked.insert((m.id, "proxy".into())) {
                    jobs.push(Job::Proxy(m.clone()));
                }
            }
            for t in p.tracks.iter().filter(|t| t.kind == TrackKind::Audio) {
                for k in t.clips.iter().filter_map(AudioKey::of) {
                    if let Some(m) = p.media(k.media).filter(|m| m.has_audio)
                        && s.asked.insert((m.id, format!("{k:?}")))
                    {
                        jobs.push(Job::Audio(m.clone(), k));
                    }
                }
            }
        }
        if !jobs.is_empty() {
            let mut q = self.0.queue.lock().unwrap();
            // Sound first, proxies last: they take the longest.
            let rank = |j: &Job| match j {
                Job::Audio(..) => 0,
                Job::Strip(_) => 1,
                Job::Proxy(_) => 2,
            };
            q.extend(jobs);
            q.make_contiguous().sort_by_key(rank);
            self.0.wake.notify_all();
        }
    }

    /// Build every sound variant right now. Used before exporting.
    pub fn finish_audio(&self, p: &Project) -> Result<(), String> {
        for t in p.tracks.iter().filter(|t| t.kind == TrackKind::Audio) {
            for k in t.clips.iter().filter_map(AudioKey::of) {
                if self.pcm(k).is_none()
                    && let Some(m) = p.media(k.media).filter(|m| m.has_audio)
                {
                    let pcm = conform(m, k)?;
                    self.0.store.lock().unwrap().pcm.insert(k, Arc::new(pcm));
                }
            }
        }
        Ok(())
    }
}

/// Large or hard-to-decode footage gets a small stand-in for editing.
pub fn wants_proxy(m: &Media) -> bool {
    m.kind == MediaKind::Video
        && !m.has_alpha
        && (m.width.min(m.height) > 1080
            || m.fps > 61.0
            || matches!(m.codec.as_str(), "hevc" | "av1" | "vp9" | "prores" | "dnxhd"))
}

fn worker(s: Arc<Shared>) {
    loop {
        let job = {
            let mut q = s.queue.lock().unwrap();
            loop {
                if let Some(j) = q.pop_front() {
                    s.busy.fetch_add(1, Ordering::Relaxed);
                    break j;
                }
                q = s.wake.wait(q).unwrap();
            }
        };
        let (what, m) = match &job {
            Job::Strip(m) => ("Making thumbnails for", m),
            Job::Audio(m, _) => ("Reading sound from", m),
            Job::Proxy(m) => ("Making a proxy for", m),
        };
        let name = m.name.clone();
        *s.label.lock().unwrap() = format!("{what} {name}");
        let result = match job {
            Job::Strip(m) => strip(&m).map(|v| {
                s.store.lock().unwrap().strips.insert(m.id, Arc::new(v));
            }),
            Job::Audio(m, k) => conform(&m, k).map(|v| {
                let peaks = (k.tempo == 1000 && !k.denoise).then(|| v.peaks());
                let mut st = s.store.lock().unwrap();
                st.pcm.insert(k, Arc::new(v));
                if let Some(p) = peaks {
                    st.peaks.insert(m.id, Arc::new(p));
                }
            }),
            Job::Proxy(m) => proxy(&m).map(|v| {
                s.store.lock().unwrap().proxies.insert(m.id, v);
            }),
        };
        if let Err(e) = result {
            s.errors.lock().unwrap().push(format!("{name}: {e}"));
        }
        s.busy.fetch_sub(1, Ordering::Relaxed);
        (s.notify)();
    }
}

/// Run FFmpeg into a temporary file, then move it into place so half-written files never count.
fn produce(dest: &Path, build: impl FnOnce(&mut std::process::Command)) -> Result<(), String> {
    if dest.is_file() {
        return Ok(());
    }
    static N: AtomicUsize = AtomicUsize::new(0);
    let tmp = dest.with_extension(format!("{}-{}.tmp", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let mut c = ff::background(ff::ffmpeg());
    c.args(["-v", "error", "-nostdin", "-y"]);
    build(&mut c);
    let out = c.arg(&tmp).stdout(Stdio::null()).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        let _ = std::fs::remove_file(&tmp);
        return Err(ff::last_error(&out.stderr));
    }
    std::fs::rename(&tmp, dest).map_err(|e| e.to_string())
}

fn conform(m: &Media, k: AudioKey) -> Result<Pcm, String> {
    let dest = cache_path(&m.path, &format!("pcm{}{}", k.tempo, k.denoise), "pcm");
    produce(&dest, |c| {
        let mut f = vec![];
        if k.denoise {
            f.push("highpass=f=70,afftdn=nr=18:nf=-38:tn=1".to_string());
        }
        // Keep sound lined up with the picture when the audio stream starts late or has holes.
        f.push(format!("aresample={RATE}:async=1:first_pts=0"));
        let mut t = k.tempo as f64 / 1000.0;
        while (t - 1.0).abs() > 1e-6 {
            let step = t.clamp(0.5, 2.0);
            f.push(format!("atempo={step:.6}"));
            t /= step;
        }
        c.arg("-i").arg(&m.path).args(["-map", "0:a:0", "-vn", "-af", &f.join(","), "-ac", "2"]);
        c.args(["-ar", "48000", "-c:a", "pcm_s16le", "-f", "s16le"]);
    })?;
    Pcm::open(&dest).map_err(|e| e.to_string())
}

fn proxy(m: &Media) -> Result<PathBuf, String> {
    let dest = cache_path(&m.path, "proxy2", "mp4");
    let (w, h) = (m.width as f64, m.height as f64);
    let k = (720.0 / w.min(h)).min(1.0);
    let (w, h) = (even(w * k), even(h * k));
    produce(&dest, |c| {
        let fps = if m.fps > 61.0 { ",fps=60" } else { "" };
        let vf = format!("{}{fps},format=yuv420p", source_filter(m, w, h, "bilinear", true));
        c.args(["-hwaccel", "auto", "-i"]).arg(&m.path).args(["-map", "0:v:0", "-an", "-sn", "-dn", "-vf", &vf]);
        c.args(["-c:v", "libx264", "-preset", "ultrafast", "-tune", "fastdecode", "-crf", "24", "-g", "15", "-bf", "0"]);
        c.args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-f", "mp4"]);
    })?;
    Ok(dest)
}

pub fn even(v: f64) -> u32 {
    ((v / 2.0).round() as u32 * 2).max(2)
}

/// Deinterlace, resize and bring HDR or untagged colour to ordinary BT.709.
pub fn source_filter(m: &Media, w: u32, h: u32, flags: &str, to_yuv: bool) -> String {
    let mut f = String::new();
    if m.interlaced {
        f += "yadif=deint=interlaced,";
    }
    if m.hdr {
        f += &format!(
            "scale={w}:{h}:flags={flags},zscale=t=linear:npl=203,format=gbrpf32le,zscale=p=bt709,tonemap=tonemap=mobius:param=0.4:desat=0,zscale=t=bt709:m=bt709:r=limited,format=yuv420p"
        );
    } else {
        f += &format!("scale={w}:{h}:flags={flags}+accurate_rnd+full_chroma_int");
        if m.assume_709 {
            f += ":in_color_matrix=bt709";
        }
        if to_yuv {
            f += ":out_color_matrix=bt709:out_range=limited";
        }
    }
    f
}

fn strip(m: &Media) -> Result<Strip, String> {
    let h = THUMB_H;
    let w = ((h as f64 * m.width as f64 / m.height.max(1) as f64).round() as u32).clamp(8, 240);
    let image = m.kind == MediaKind::Image;
    // At most 60 thumbnails for a whole file keeps memory small.
    let count = if image { 1 } else { (m.duration.ceil() as u32).clamp(1, 60) };
    let every = if image { 1.0 } else { m.duration / count as f64 };
    let filter = if image { String::new() } else { format!("fps={:.6}:start_time=0:round=up,", 1.0 / every) };
    let read = |keys_only: bool| -> Result<Vec<u8>, String> {
        let mut c = ff::background(ff::ffmpeg());
        c.args(["-v", "error", "-nostdin"]);
        if keys_only {
            c.args(["-skip_frame", "nokey"]);
        }
        let vf = format!("{filter}{},format=rgba", source_filter(m, w, h, "bilinear", false));
        c.arg("-i").arg(&m.path).args(["-map", "0:v:0", "-frames:v", &count.to_string(), "-vf", &vf]);
        let mut child = c
            .args(["-f", "rawvideo", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| e.to_string())?;
        let mut buf = vec![];
        let _ = child.stdout.take().unwrap().read_to_end(&mut buf);
        let _ = child.wait();
        Ok(buf)
    };
    let size = (w * h * 4) as usize;
    // Key frames alone are quick but can be many seconds apart, so read everything when it is cheap.
    let work = m.width as f64 * m.height as f64 * m.fps * m.duration;
    let cheap = work < 1920.0 * 1080.0 * 30.0 * 240.0;
    let mut rgba = read(!image && !cheap)?;
    if rgba.len() < size {
        rgba = read(false)?;
    }
    let got = rgba.len() / size;
    if got == 0 {
        return Err("Could not read any pictures".into());
    }
    rgba.truncate(got * size);
    Ok(Strip { w, h, every, count: got as u32, rgba })
}
