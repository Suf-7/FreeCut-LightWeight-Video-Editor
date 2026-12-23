//! Command line use: rendering without opening the window.

use crate::export::{self, Format, Quality, Settings};
use crate::media::{self, Library};
use crate::model::Fps;
use crate::store;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::Ordering;

const HELP: &str = "FreeCut

  FreeCut [project.fcut]                    open the editor
  FreeCut --render project.fcut out.mp4     export without a window
      --size 1080x1920   --fps 30   --quality low|medium|high|best   --kbps 8000
      --format h264|h265|av1|prores|webm|gif|mp3|wav   --software
  FreeCut --still project.fcut 90 out.png   save frame 90 as a picture
  FreeCut --get-ffmpeg                      download FFmpeg if it is missing
  FreeCut --probe file...                   show what FreeCut reads from media files";

/// Returns an exit code when the arguments asked for a command line job.
pub fn run(args: &[String]) -> Option<i32> {
    if !args.first()?.starts_with("--") {
        return None;
    }
    attach_console();
    Some(match job(args) {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("Error: {e}");
            1
        }
    })
}

fn job(args: &[String]) -> Result<(), String> {
    let lib = Library::new(|| {});
    match args[0].as_str() {
        "--render" => {
            let [_, project, out, rest @ ..] = args else { return Err("--render needs a project and an output file".into()) };
            let p = store::load(Path::new(project))?;
            let mut s = Settings {
                path: out.into(),
                format: Format::from_ext(&media::extension(Path::new(out))),
                width: p.width,
                height: p.height,
                fps: p.fps,
                quality: Quality::High,
                hardware: true,
                audio_kbps: 192,
                from: p.range_in.unwrap_or(0),
                to: p.range_out.unwrap_or(p.duration()),
            };
            let mut it = rest.iter();
            while let Some(a) = it.next() {
                if a == "--software" {
                    s.hardware = false;
                    continue;
                }
                let v = it.next().ok_or(format!("{a} needs a value"))?;
                let bad = || format!("Bad value for {a}: {v}");
                match a.as_str() {
                    "--size" => {
                        let (w, h) = v.split_once('x').ok_or_else(bad)?;
                        (s.width, s.height) = (w.parse().map_err(|_| bad())?, h.parse().map_err(|_| bad())?);
                    }
                    "--fps" => s.fps = Fps::from_f64(v.parse().map_err(|_| bad())?),
                    "--kbps" => s.quality = Quality::Bitrate(v.parse().map_err(|_| bad())?),
                    "--quality" => {
                        s.quality = match v.as_str() {
                            "low" => Quality::Low,
                            "medium" => Quality::Medium,
                            "high" => Quality::High,
                            "best" => Quality::Best,
                            _ => return Err(bad()),
                        }
                    }
                    "--format" => {
                        s.format = match v.as_str() {
                            "h264" => Format::H264,
                            "h265" => Format::H265,
                            "av1" => Format::Av1,
                            "prores" => Format::ProRes,
                            "webm" => Format::WebM,
                            "gif" => Format::Gif,
                            "mp3" => Format::Mp3,
                            "wav" => Format::Wav,
                            _ => return Err(bad()),
                        }
                    }
                    _ => return Err(format!("Unknown option {a}")),
                }
            }
            let pr = export::start(Arc::new(p), s, lib, || {});
            let mut shown = -1;
            loop {
                if let Some(r) = pr.result.lock().unwrap().take() {
                    r?;
                    break;
                }
                let pct = pr.done.load(Ordering::Relaxed) * 100 / pr.total.load(Ordering::Relaxed).max(1);
                if pct / 10 != shown {
                    shown = pct / 10;
                    println!("{pct}%");
                }
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
            let t = pr.started.elapsed().as_secs_f64();
            let n = pr.done.load(Ordering::Relaxed);
            println!("Done in {t:.1}s ({:.0} frames per second, {})", n as f64 / t, pr.encoder.lock().unwrap());
            Ok(())
        }
        "--still" => {
            let [_, project, frame, out] = args else {
                return Err("--still needs a project, a frame number and an output file".into());
            };
            let p = store::load(Path::new(project))?;
            export::save_still(&p, frame.parse().map_err(|_| "Bad frame number")?, Path::new(out), &lib)
        }
        "--probe" => {
            for f in &args[1..] {
                match media::probe(Path::new(f)) {
                    Ok(m) => println!("{m:#?}"),
                    Err(e) => println!("{f}: {e}"),
                }
            }
            Ok(())
        }
        "--get-ffmpeg" => {
            if !crate::ff::available() {
                crate::ff::download()?;
            }
            println!("FFmpeg is ready");
            Ok(())
        }
        "--help" => {
            println!("{HELP}");
            Ok(())
        }
        a => Err(format!("Unknown option {a}\n\n{HELP}")),
    }
}

/// Release builds have no console of their own: borrow the one we were started from.
fn attach_console() {
    #[cfg(windows)]
    // SAFETY: no pointers involved. Fails harmlessly when there is no parent console.
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(u32::MAX);
    }
}
