<p align="center"><img src="assets/icon.png" width="96" alt=""></p>
<h1 align="center">FreeCut</h1>
<p align="center">A lightweight video editor for Windows, written in Rust.<br>Made for Reels, Shorts, TikToks and quick YouTube edits.</p>

![FreeCut editing a vertical video](docs/editor.png)

FreeCut has the everyday tools of Premiere Pro and DaVinci Resolve in a program of about 10 MB. There is no account and no watermark.

## Get it

1. Download `FreeCut-Setup.exe` from [Releases](../../releases) and run it. It does not need administrator rights.
2. Open FreeCut from the Start menu. The first time, it offers to download [FFmpeg](https://ffmpeg.org), which it uses to read and write video.

Prefer not to install? `FreeCut-windows-x64.zip` holds the same program, ready to run.

To remove FreeCut, use **Settings > Apps** in Windows. That also deletes its cache and downloaded FFmpeg. Your videos, projects, settings and freeze-frame pictures stay.

Windows may warn that the program is unsigned. Choose **More info**, then **Run anyway**.

You need 64-bit Windows 10 or 11 and a graphics driver with OpenGL. A dedicated graphics card is not required.

## What it does

**Editing**
- Several video and audio tracks, with linked sound and picture
- Trim, split, blade, ripple, snapping, markers, copy and paste, undo
- Speed changes that keep the voice's pitch
- Freeze frames, crop, flip, and moving, scaling and turning clips right on the preview
- Keyframes for position, size, rotation, opacity and volume

**Looks**
- 15 transitions, one-click looks, and colour grading with `.cube` LUTs
- Green screen, blur, sharpen, vignette and adjustment layers
- Blurred background fill, for putting wide video in a vertical frame

**Text**
- Outlines, shadows, glows and boxes, in any font on your computer
- Animations, including typewriter and captions that highlight each word
- `.srt` caption import

**Sound**
- Waveforms, volume, fades, crossfades, noise reduction, mute and solo

**Files**
- Opens what FFmpeg opens: MP4, MOV, MKV, WebM, AVI, WMV, MP3, WAV, PNG, JPG, GIF and many more, including HDR and variable frame rate phone video
- Exports MP4 (H.264, H.265, AV1), MOV (H.264, ProRes), WebM, GIF, MP3 and WAV, at the resolution and frame rate you choose
- Uses NVIDIA, Intel or AMD hardware encoding when it works on your computer, and falls back to software when it does not

## Why it runs on slower computers

- **Proxies.** 4K, HEVC and other heavy files get a small stand-in for editing, made in the background at low priority. Exports use the originals.
- **It only works when something changes.** An idle window uses almost no processor time.
- **It drops preview frames, not sound.** If your computer cannot keep up, playback skips ahead and stays in time.
- **Preview quality** can be set lower without affecting the export.

Measured on a laptop with an Intel i5-11400H, using Intel graphics:

| | |
|---|---|
| Time to open the window | half a second |
| Processor use with a project open but idle | 0% |
| Memory with an 11 second, 1080p project open | about 180 MB |
| Exporting that project (captions, grading, transitions) at 1080 × 1920, 24 fps | 9 seconds |
| Exporting 6 seconds of 4K 60 fps HDR phone video at 1080 × 1920, 30 fps | 15 seconds |

## Shortcuts

| Key | Action | Key | Action |
|---|---|---|---|
| `Space` | Play or pause | `S` | Split at playhead |
| `←` `→` | One frame | `Q` `W` | Trim start or end to playhead |
| `↑` `↓` | Previous or next cut | `Shift+Del` | Delete and close the gap |
| `C` `V` | Blade, select | `T` | Add text |
| `I` `O` | Set in and out | `Ctrl+E` | Export |

Press `F1` in the app for all of them.

## Command line

```
FreeCut --render project.fcut out.mp4 --size 1080x1920 --fps 60 --quality high
FreeCut --help
```

## Build it yourself

Install [Rust](https://rustup.rs), then:

```
cargo run --release
```

Tests need FFmpeg, which FreeCut can fetch:

```
cargo run -- --get-ffmpeg
cargo test
```

They check real decoding and exporting, using footage where every frame carries its own number as a bar code.

## How it works

| File | Job |
|---|---|
| `model.rs`, `edit.rs` | The project and every editing operation |
| `decode.rs` | Frame-accurate decoding through FFmpeg pipes |
| `render.rs`, `text.rs` | Multithreaded compositor, shared by preview and export so they match |
| `engine.rs`, `audio.rs` | Preview thread and sound mixer |
| `media.rs` | Thumbnails, waveforms and proxies in the background |
| `export.rs` | Encoding |
| `ui/` | The window, built with [egui](https://github.com/emilk/egui) |

## Not there yet

No multicam, motion tracking, plug-ins, nested sequences or voice recording. A `.fcut` project points to your media rather than containing it, so keep the media where it is, or beside the project file.

## Licence

[MIT](LICENSE). FFmpeg is a separate program under its own licence. The footage in the screenshot is from [Sintel](https://durian.blender.org) and [Big Buck Bunny](https://peach.blender.org), © Blender Foundation, CC BY 3.0.
