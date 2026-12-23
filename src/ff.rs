//! Finding and running FFmpeg. All decoding and encoding happens in FFmpeg child processes,
//! which keeps the editor itself tiny and means a broken file can never take it down.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Mutex, OnceLock};

const DOWNLOAD_URL: &str = "https://www.gyan.dev/ffmpeg/builds/ffmpeg-release-essentials.zip";

/// `%LOCALAPPDATA%\FreeCut`: cache, settings and the downloaded FFmpeg.
pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("FREECUT_DATA").map(PathBuf::from).unwrap_or_else(|| {
        std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("FreeCut")
    });
    let _ = std::fs::create_dir_all(&base);
    base
}

pub fn cache_dir() -> PathBuf {
    let d = data_dir().join("cache");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// A command that never flashes a console window.
pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000);
    }
    c.stdin(Stdio::null());
    c
}

/// Same, but below normal priority so background work never slows the editor.
pub fn background(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut c = command(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000 | 0x0000_4000);
    }
    c
}

/// Tie every FFmpeg we start to this process, so none is left running if the editor closes
/// or crashes in the middle of a job.
pub fn own_children() {
    #[cfg(windows)]
    // SAFETY: plain Win32 calls on a job handle created here and kept open until exit.
    unsafe {
        use windows_sys::Win32::System::JobObjects::*;
        use windows_sys::Win32::System::Threading::GetCurrentProcess;
        let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
        if job.is_null() {
            return;
        }
        let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_BREAKAWAY_OK;
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const info).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        );
        AssignProcessToJobObject(job, GetCurrentProcess());
    }
}

/// Let the installer see that FreeCut is open, so it asks to close it before replacing files.
pub fn mark_running() {
    #[cfg(windows)]
    // SAFETY: the name is a valid, zero-ended wide string. Windows frees the handle at exit.
    unsafe {
        let name: Vec<u16> = "FreeCutVideoEditor\0".encode_utf16().collect();
        windows_sys::Win32::System::Threading::CreateMutexW(std::ptr::null(), 0, name.as_ptr());
    }
}

/// Show a file in Explorer.
pub fn reveal(path: &Path) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).creation_flags(0x0100_0000).spawn();
    }
    #[cfg(not(windows))]
    if let Some(d) = path.parent() {
        let _ = Command::new("xdg-open").arg(d).spawn();
    }
}

static FOUND: Mutex<Option<PathBuf>> = Mutex::new(None);

fn exe(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

/// Look next to the program, in our data folder, then on PATH.
pub fn locate() -> bool {
    let mut dirs = vec![];
    if let Some(d) = std::env::current_exe().ok().and_then(|p| p.parent().map(Path::to_path_buf)) {
        dirs.push(d.join("ffmpeg"));
        dirs.push(d);
    }
    dirs.push(data_dir().join("ffmpeg"));
    if let Some(p) = std::env::var_os("PATH") {
        dirs.extend(std::env::split_paths(&p));
    }
    let hit = dirs.into_iter().find(|d| d.join(exe("ffmpeg")).is_file() && d.join(exe("ffprobe")).is_file());
    let ok = hit.is_some();
    *FOUND.lock().unwrap() = hit;
    ok
}

pub fn available() -> bool {
    FOUND.lock().unwrap().is_some()
}

fn tool(name: &str) -> PathBuf {
    FOUND.lock().unwrap().as_ref().map_or_else(|| exe(name).into(), |d| d.join(exe(name)))
}
pub fn ffmpeg() -> PathBuf {
    tool("ffmpeg")
}
pub fn ffprobe() -> PathBuf {
    tool("ffprobe")
}

/// Fetch FFmpeg with the `curl` and `tar` that ship with Windows 10 and later.
pub fn download() -> Result<(), String> {
    let system = |n: &str| match std::env::var_os("SystemRoot") {
        Some(r) => PathBuf::from(r).join("System32").join(exe(n)),
        None => n.into(),
    };
    let tmp = data_dir().join("ffmpeg-download");
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| e.to_string())?;
    let zip = tmp.join("ffmpeg.zip");
    let run = |mut c: Command, what: &str| match c.stdout(Stdio::null()).stderr(Stdio::piped()).output() {
        Ok(o) if o.status.success() => Ok(()),
        Ok(o) => Err(format!("{what} failed: {}", String::from_utf8_lossy(&o.stderr).trim())),
        Err(e) => Err(format!("{what} failed: {e}")),
    };
    let mut c = command(system("curl"));
    c.args(["-sSfL", "--retry", "3", "-o"]).arg(&zip).arg(DOWNLOAD_URL);
    run(c, "Download")?;
    let mut c = command(system("tar"));
    c.arg("-xf").arg(&zip).arg("-C").arg(&tmp);
    run(c, "Unpacking")?;
    let bin = std::fs::read_dir(&tmp)
        .map_err(|e| e.to_string())?
        .flatten()
        .map(|e| e.path().join("bin"))
        .find(|p| p.is_dir())
        .ok_or("The download did not contain FFmpeg")?;
    let dest = data_dir().join("ffmpeg");
    std::fs::create_dir_all(&dest).map_err(|e| e.to_string())?;
    for n in ["ffmpeg", "ffprobe"] {
        std::fs::rename(bin.join(exe(n)), dest.join(exe(n))).map_err(|e| e.to_string())?;
    }
    let _ = std::fs::remove_dir_all(&tmp);
    if locate() { Ok(()) } else { Err("FFmpeg was not found after installing".into()) }
}

/// Names of hardware encoders that really work on this machine, found by trying them.
pub fn hardware_encoders() -> &'static [&'static str] {
    static LIST: OnceLock<Vec<&'static str>> = OnceLock::new();
    LIST.get_or_init(|| {
        let all = ["h264_nvenc", "h264_qsv", "h264_amf", "hevc_nvenc", "hevc_qsv", "hevc_amf"];
        std::thread::scope(|s| {
            let tries: Vec<_> = all
                .iter()
                .map(|&e| {
                    s.spawn(move || {
                        background(ffmpeg())
                            .args(["-v", "error", "-f", "lavfi", "-i", "color=black:s=640x360:r=30", "-frames:v", "5"])
                            .args(["-pix_fmt", "yuv420p", "-c:v", e, "-f", "null", "-"])
                            .stdout(Stdio::null())
                            .stderr(Stdio::null())
                            .status()
                            .is_ok_and(|s| s.success())
                            .then_some(e)
                    })
                })
                .collect();
            tries.into_iter().filter_map(|t| t.join().ok().flatten()).collect()
        })
    })
}

/// Ask for decoding on the graphics card, if this computer can. FFmpeg goes back to the processor
/// by itself for files the card does not support.
pub fn decode_on_gpu(c: &mut Command) {
    static WORKS: OnceLock<bool> = OnceLock::new();
    let works = *WORKS.get_or_init(|| {
        let mut t = command(ffmpeg());
        t.args([
            "-v",
            "error",
            "-init_hw_device",
            "d3d11va",
            "-f",
            "lavfi",
            "-i",
            "nullsrc=s=64x64",
            "-frames:v",
            "1",
            "-f",
            "null",
            "-",
        ]);
        t.output().is_ok_and(|o| o.status.success())
    });
    if works {
        c.args(["-hwaccel", "d3d11va"]);
    }
}

/// Last useful line of FFmpeg's error output.
pub fn last_error(stderr: &[u8]) -> String {
    let s = String::from_utf8_lossy(stderr);
    s.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("FFmpeg stopped unexpectedly").trim().to_string()
}
