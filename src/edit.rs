//! Editing operations. Each takes the document and changes it; undo is handled by the caller,
//! which keeps earlier copies.

use crate::model::*;
use std::collections::{HashMap, HashSet};

impl Project {
    pub fn add_track(&mut self, kind: TrackKind) -> usize {
        let id = self.new_id();
        let at = match kind {
            TrackKind::Video => self.tracks_of(TrackKind::Video).len(),
            TrackKind::Audio => self.tracks.len(),
        };
        self.tracks.insert(
            at,
            Track { id, kind, clips: vec![], muted: false, solo: false, locked: false, gain_db: 0.0 },
        );
        at
    }

    /// Everything selected plus whatever is linked to it.
    pub fn with_linked(&self, ids: &HashSet<Id>) -> HashSet<Id> {
        let links: HashSet<Id> = self.clips().filter(|c| ids.contains(&c.id)).filter_map(|c| c.link).collect();
        self.clips()
            .filter(|c| ids.contains(&c.id) || c.link.is_some_and(|l| links.contains(&l)))
            .map(|c| c.id)
            .collect()
    }

    fn editable(&self, ids: &HashSet<Id>) -> HashSet<Id> {
        self.tracks
            .iter()
            .filter(|t| !t.locked)
            .flat_map(|t| &t.clips)
            .filter(|c| ids.contains(&c.id))
            .map(|c| c.id)
            .collect()
    }

    /// Cut away everything on a track between `a` and `b`.
    pub fn clear_range(&mut self, track: usize, a: i64, b: i64) {
        if b <= a {
            return;
        }
        let spf = self.fps.spf();
        let mut out = Vec::with_capacity(self.tracks[track].clips.len() + 1);
        for mut c in std::mem::take(&mut self.tracks[track].clips) {
            if c.end() <= a || c.start >= b {
                out.push(c);
                continue;
            }
            if c.end() > b {
                let mut right = c.clone();
                trim_head(&mut right, b - c.start, spf);
                if c.start < a {
                    right.id = self.next_id;
                    self.next_id += 1;
                    right.link = None;
                }
                if c.start < a {
                    c.dur = a - c.start;
                    out.push(c);
                }
                out.push(right);
            } else if c.start < a {
                c.dur = a - c.start;
                out.push(c);
            }
        }
        self.tracks[track].clips = out;
    }

    /// Place a clip, overwriting whatever was there.
    pub fn put(&mut self, track: usize, clip: Clip) {
        self.clear_range(track, clip.start, clip.end());
        let clips = &mut self.tracks[track].clips;
        let i = clips.partition_point(|c| c.start < clip.start);
        clips.insert(i, clip);
    }

    pub fn is_free(&self, track: usize, a: i64, b: i64) -> bool {
        !self.tracks[track].clips.iter().any(|c| c.start < b && c.end() > a)
    }

    /// First unlocked track of a kind with room in `a..b`, adding one when all are taken.
    pub fn free_track(&mut self, kind: TrackKind, a: i64, b: i64, above: usize) -> usize {
        self.tracks_of(kind)
            .into_iter()
            .skip(above)
            .find(|&i| !self.tracks[i].locked && self.is_free(i, a, b))
            .unwrap_or_else(|| self.add_track(kind))
    }

    /// Put media on the timeline, with its sound on a linked audio clip. Returns the new ids.
    pub fn place_media(&mut self, media: Id, at: i64, track: Option<usize>) -> Vec<Id> {
        let Some(m) = self.media(media).cloned() else { return vec![] };
        let at = at.max(0);
        let dur = if m.kind == MediaKind::Image { self.frames(4.0) } else { self.frames(m.duration) }.max(1);
        let mut ids = vec![];
        let visual = m.kind != MediaKind::Audio;
        let link = (visual && m.has_audio).then(|| self.new_id());
        let usable = |p: &Self, k: TrackKind| track.filter(|&t| t < p.tracks.len() && p.tracks[t].kind == k && !p.tracks[t].locked);
        let mut audio_slot = 0;
        if visual {
            let id = self.new_id();
            let mut c = Clip::new(id, &m.name, Content::Media(media), at, dur);
            c.link = link;
            let track_id = match usable(self, TrackKind::Video) {
                Some(t) => self.tracks[t].id,
                None => {
                    let t = self.free_track(TrackKind::Video, at, at + dur, 0);
                    self.tracks[t].id
                }
            };
            let t = self.tracks.iter().position(|t| t.id == track_id).unwrap();
            audio_slot = t;
            self.put(t, c);
            ids.push(id);
        }
        if m.has_audio {
            let id = self.new_id();
            let mut c = Clip::new(id, &m.name, Content::Media(media), at, dur);
            c.link = link;
            let t = match usable(self, TrackKind::Audio) {
                Some(t) => t,
                None if visual => {
                    // Prefer the audio track with the same number as the video track.
                    let same = self.tracks_of(TrackKind::Audio).get(audio_slot).copied();
                    match same.filter(|&t| !self.tracks[t].locked && self.is_free(t, at, at + dur)) {
                        Some(t) => t,
                        None => self.free_track(TrackKind::Audio, at, at + dur, 0),
                    }
                }
                None => self.free_track(TrackKind::Audio, at, at + dur, 0),
            };
            self.put(t, c);
            ids.push(id);
        }
        ids
    }

    /// Put a text, colour or adjustment clip on the lowest video track that has room above
    /// the footage.
    pub fn place_generator(&mut self, name: &str, content: Content, at: i64, dur: i64) -> Id {
        let id = self.new_id();
        let above = match content {
            Content::Solid(_) => 0,
            _ => 1,
        };
        let vids = self.tracks_of(TrackKind::Video);
        // Sit above everything already in that time range.
        let top = vids.iter().rposition(|&i| !self.is_free(i, at, at + dur)).map_or(0, |i| i + 1);
        let t = self.free_track(TrackKind::Video, at, at + dur, above.max(top));
        self.put(t, Clip::new(id, name, content, at, dur));
        id
    }

    /// Move clips by a number of frames, and by a number of tracks within their own kind.
    /// Whatever they land on is overwritten.
    pub fn move_clips(&mut self, ids: &HashSet<Id>, by: i64, by_track: i32) {
        let ids = self.editable(ids);
        let mut moving = vec![];
        for (ti, t) in self.tracks.iter_mut().enumerate() {
            let (go, stay): (Vec<_>, Vec<_>) = std::mem::take(&mut t.clips).into_iter().partition(|c| ids.contains(&c.id));
            t.clips = stay;
            moving.extend(go.into_iter().map(|c| (ti, c)));
        }
        let Some(first) = moving.iter().map(|(_, c)| c.start).min() else { return };
        let by = by.max(-first);
        // Only shift tracks when every clip of that kind has somewhere to go.
        let mut shift: HashMap<bool, i32> = HashMap::new();
        for kind in [TrackKind::Video, TrackKind::Audio] {
            let list = self.tracks_of(kind);
            let mut d = if kind == TrackKind::Video { by_track } else { 0 };
            if moving.iter().all(|(t, _)| self.tracks[*t].kind == TrackKind::Audio) {
                d = by_track;
            }
            let ok = moving.iter().filter(|(t, _)| self.tracks[*t].kind == kind).all(|(t, _)| {
                let pos = list.iter().position(|i| i == t).unwrap() as i32 + d;
                pos >= 0 && (pos as usize) < list.len() && !self.tracks[list[pos as usize]].locked
            });
            shift.insert(kind == TrackKind::Video, if ok { d } else { 0 });
        }
        for (t, mut c) in moving {
            let kind = self.tracks[t].kind;
            let list = self.tracks_of(kind);
            let pos = list.iter().position(|&i| i == t).unwrap() as i32 + shift[&(kind == TrackKind::Video)];
            c.start += by;
            self.put(list[pos as usize], c);
        }
    }

    /// Drag the left edge of clips by `by` frames (positive shortens).
    pub fn trim_start(&mut self, ids: &HashSet<Id>, by: i64, ripple: bool) {
        let ids = self.editable(ids);
        let mut by = by;
        for t in &self.tracks {
            for (i, c) in t.clips.iter().enumerate().filter(|(_, c)| ids.contains(&c.id)) {
                let gap = if ripple { i64::MAX / 4 } else { c.start - i.checked_sub(1).map_or(0, |p| t.clips[p].end()) };
                by = by.clamp(-self.head_room(c).min(gap), c.dur - 1);
            }
        }
        let spf = self.fps.spf();
        for t in &mut self.tracks {
            let mut push = 0;
            for c in &mut t.clips {
                c.start += push;
                if ids.contains(&c.id) {
                    trim_head(c, by, spf);
                    if ripple {
                        c.start -= by;
                        push -= by;
                    }
                }
            }
        }
    }

    /// Drag the right edge of clips by `by` frames (positive lengthens).
    pub fn trim_end(&mut self, ids: &HashSet<Id>, by: i64, ripple: bool) {
        let ids = self.editable(ids);
        let mut by = by;
        for t in &self.tracks {
            for (i, c) in t.clips.iter().enumerate().filter(|(_, c)| ids.contains(&c.id)) {
                let gap = if ripple { i64::MAX / 4 } else { t.clips.get(i + 1).map_or(i64::MAX / 4, |n| n.start - c.end()) };
                let room = (self.max_dur(c) - c.dur).max(0);
                by = by.clamp(1 - c.dur, room.min(gap));
            }
        }
        for t in &mut self.tracks {
            let mut push = 0;
            for c in &mut t.clips {
                c.start += push;
                if ids.contains(&c.id) {
                    c.dur += by;
                    if ripple {
                        push += by;
                    }
                }
            }
        }
    }

    /// Cut clips at a frame. `only` limits the cut to those clips (and their links); otherwise
    /// every unlocked track is cut. Returns the ids of the right-hand pieces.
    pub fn split(&mut self, at: i64, only: Option<&HashSet<Id>>) -> Vec<Id> {
        let only = only.map(|s| self.with_linked(s));
        let spf = self.fps.spf();
        let mut relink: HashMap<Id, Id> = HashMap::new();
        let mut made = vec![];
        for ti in 0..self.tracks.len() {
            if self.tracks[ti].locked {
                continue;
            }
            let Some(i) = self.tracks[ti].clips.iter().position(|c| at > c.start && at < c.end()) else { continue };
            if only.as_ref().is_some_and(|s| !s.contains(&self.tracks[ti].clips[i].id)) {
                continue;
            }
            let mut right = self.tracks[ti].clips[i].clone();
            right.id = self.new_id();
            if let Some(l) = right.link {
                let next = &mut self.next_id;
                right.link = Some(*relink.entry(l).or_insert_with(|| {
                    *next += 1;
                    *next - 1
                }));
            }
            let left = &mut self.tracks[ti].clips[i];
            let cut = at - left.start;
            left.dur = cut;
            left.props.fade_out = 0;
            left.props.fade_in = left.props.fade_in.min(cut);
            trim_head(&mut right, cut, spf);
            right.props.transition = None;
            right.props.fade_in = 0;
            right.props.fade_out = right.props.fade_out.min(right.dur);
            made.push(right.id);
            self.tracks[ti].clips.insert(i + 1, right);
        }
        made
    }

    pub fn delete(&mut self, ids: &HashSet<Id>) {
        let ids = self.editable(ids);
        for t in &mut self.tracks {
            t.clips.retain(|c| !ids.contains(&c.id));
        }
    }

    /// Delete clips and close the holes they leave.
    pub fn ripple_delete(&mut self, ids: &HashSet<Id>) {
        let ids = self.editable(ids);
        let mut spans: Vec<(i64, i64)> = self.clips().filter(|c| ids.contains(&c.id)).map(|c| (c.start, c.end())).collect();
        self.delete(&ids);
        spans.sort_unstable();
        let mut merged: Vec<(i64, i64)> = vec![];
        for (a, b) in spans {
            match merged.last_mut() {
                Some(l) if a <= l.1 => l.1 = l.1.max(b),
                _ => merged.push((a, b)),
            }
        }
        for (a, b) in merged.into_iter().rev() {
            self.close_gap(a, b);
        }
    }

    /// Pull everything after `b` back to `a`, on each unlocked track that is empty in between.
    pub fn close_gap(&mut self, a: i64, b: i64) {
        for i in 0..self.tracks.len() {
            if self.tracks[i].locked || !self.is_free(i, a, b) {
                continue;
            }
            for c in &mut self.tracks[i].clips {
                if c.start >= b {
                    c.start -= b - a;
                }
            }
        }
    }

    /// Change speed, keeping the same source content, so the length changes.
    pub fn set_speed(&mut self, ids: &HashSet<Id>, speed: f64, ripple: bool) {
        let speed = speed.clamp(0.1, 16.0);
        let ids = self.editable(&self.with_linked(ids));
        for t in &mut self.tracks {
            let mut push = 0;
            for i in 0..t.clips.len() {
                let next = t.clips.get(i + 1).map(|n| n.start);
                let c = &mut t.clips[i];
                let old_end = c.end();
                c.start += push;
                if !ids.contains(&c.id) || c.media().is_none() {
                    continue;
                }
                let new = ((c.dur as f64 * c.speed / speed).round() as i64).max(1);
                let k = new as f64 / c.dur as f64;
                for a in c.props.anims_mut() {
                    a.keys.iter_mut().for_each(|key| key.t = (key.t as f64 * k).round() as i64);
                    a.keys.dedup_by_key(|k| k.t);
                }
                c.speed = speed;
                if ripple {
                    push += new - c.dur;
                    c.dur = new;
                } else {
                    // Without ripple the clip may only grow into empty space.
                    let room = next.map_or(i64::MAX / 4, |n| n - old_end);
                    c.dur = new.min(c.dur + room);
                }
            }
        }
    }

    /// Copies of clips, with positions relative to the earliest and their track indexes.
    pub fn copy(&self, ids: &HashSet<Id>) -> Vec<(usize, Clip)> {
        let mut v: Vec<(usize, Clip)> = self
            .tracks
            .iter()
            .enumerate()
            .flat_map(|(i, t)| t.clips.iter().map(move |c| (i, c)))
            .filter(|(_, c)| ids.contains(&c.id))
            .map(|(i, c)| (i, c.clone()))
            .collect();
        let first = v.iter().map(|(_, c)| c.start).min().unwrap_or(0);
        v.iter_mut().for_each(|(_, c)| c.start -= first);
        v
    }

    pub fn paste(&mut self, clips: &[(usize, Clip)], at: i64) -> Vec<Id> {
        let mut relink: HashMap<Id, Id> = HashMap::new();
        let mut out = vec![];
        for (t, c) in clips {
            if c.media().is_some_and(|m| self.media(m).is_none()) {
                continue;
            }
            let mut c = c.clone();
            c.id = self.new_id();
            c.start += at;
            if let Some(l) = c.link {
                if !relink.contains_key(&l) {
                    let n = self.new_id();
                    relink.insert(l, n);
                }
                c.link = Some(relink[&l]);
            }
            let t = (*t).min(self.tracks.len() - 1);
            if self.tracks[t].locked {
                continue;
            }
            out.push(c.id);
            self.put(t, c);
        }
        out
    }

    /// Change the frame rate without changing when anything happens.
    pub fn set_fps(&mut self, fps: Fps) {
        let k = fps.f64() / self.fps.f64();
        let conv = |f: i64| (f as f64 * k).round() as i64;
        for t in &mut self.tracks {
            for c in &mut t.clips {
                let end = conv(c.end());
                c.start = conv(c.start);
                c.dur = (end - c.start).max(1);
                c.props.fade_in = conv(c.props.fade_in);
                c.props.fade_out = conv(c.props.fade_out);
                if let Some(tr) = &mut c.props.transition {
                    tr.dur = conv(tr.dur).max(1);
                }
                for a in c.props.anims_mut() {
                    a.keys.iter_mut().for_each(|k| k.t = conv(k.t));
                    a.keys.dedup_by_key(|k| k.t);
                }
            }
            // Rounding a one-frame clip up can touch its neighbour.
            for i in 1..t.clips.len() {
                let e = t.clips[i - 1].end();
                if t.clips[i].start < e {
                    t.clips[i].start = e;
                }
            }
        }
        self.markers.iter_mut().for_each(|m| m.t = conv(m.t));
        self.range_in = self.range_in.map(conv);
        self.range_out = self.range_out.map(conv);
        self.fps = fps;
    }

    /// Every cut, marker and edge the playhead or a dragged clip can stick to.
    pub fn snap_points(&self, skip: &HashSet<Id>) -> Vec<i64> {
        let mut v: Vec<i64> = self
            .clips()
            .filter(|c| !skip.contains(&c.id))
            .flat_map(|c| [c.start, c.end()])
            .chain(self.markers.iter().map(|m| m.t))
            .chain([0])
            .collect();
        v.sort_unstable();
        v.dedup();
        v
    }

    pub fn remove_media(&mut self, id: Id) {
        self.media.retain(|m| m.id != id);
        for t in &mut self.tracks {
            t.clips.retain(|c| c.media() != Some(id));
        }
    }
}

/// Take `by` frames off the front of a clip (or give them back when negative).
fn trim_head(c: &mut Clip, by: i64, spf: f64) {
    c.start += by;
    c.dur -= by;
    c.src_in = (c.src_in + by as f64 * spf * c.speed).max(0.0);
    c.props.shift_keys(-by);
}

/// Parse SubRip captions into (start seconds, end seconds, text).
pub fn parse_srt(s: &str) -> Vec<(f64, f64, String)> {
    fn time(s: &str) -> Option<f64> {
        let s = s.trim().replace(',', ".");
        let mut total = 0.0;
        for part in s.split_whitespace().next()?.split(':') {
            total = total * 60.0 + part.parse::<f64>().ok()?;
        }
        Some(total)
    }
    let text = s.trim_start_matches('\u{feff}').replace("\r\n", "\n");
    let mut out = vec![];
    let mut lines = text.lines().peekable();
    while let Some(l) = lines.next() {
        let Some((a, b)) = l.split_once("-->") else { continue };
        let (Some(a), Some(b)) = (time(a), time(b)) else { continue };
        let mut body = vec![];
        while let Some(l) = lines.next_if(|l| !l.trim().is_empty()) {
            body.push(strip_tags(l));
        }
        if b > a && !body.is_empty() {
            out.push((a, b, body.join("\n")));
        }
    }
    out
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for ch in s.trim().chars() {
        match ch {
            '<' => inside = true,
            '>' if inside => inside = false,
            c if !inside => out.push(c),
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn project() -> (Project, Id) {
        let mut p = Project::default();
        let id = p.new_id();
        p.media.push(Media {
            id,
            path: "a.mp4".into(),
            name: "a".into(),
            kind: MediaKind::Video,
            duration: 10.0,
            width: 1920,
            height: 1080,
            fps: 30.0,
            has_audio: true,
            has_alpha: false,
            hdr: false,
            interlaced: false,
            assume_709: false,
            codec: String::new(),
        });
        (p, id)
    }
    fn set(ids: &[Id]) -> HashSet<Id> {
        ids.iter().copied().collect()
    }
    fn check(p: &Project) {
        for t in &p.tracks {
            for w in t.clips.windows(2) {
                assert!(w[0].end() <= w[1].start, "overlap {:?}", t.clips.iter().map(|c| (c.start, c.dur)).collect::<Vec<_>>());
            }
            assert!(t.clips.iter().all(|c| c.dur > 0 && c.start >= 0 && c.src_in >= 0.0));
        }
        let ids: Vec<Id> = p.clips().map(|c| c.id).collect();
        assert_eq!(ids.len(), set(&ids).len(), "duplicate clip ids");
    }

    #[test]
    fn place_links_audio() {
        let (mut p, m) = project();
        let ids = p.place_media(m, 0, None);
        assert_eq!(ids.len(), 2);
        assert_eq!(p.clip(ids[0]).unwrap().dur, 300);
        assert_eq!(p.with_linked(&set(&ids[..1])).len(), 2);
        assert_eq!(p.track_name(p.track_of(ids[1]).unwrap()), "A1");
    }

    #[test]
    fn split_keeps_content_and_links() {
        let (mut p, m) = project();
        let ids = p.place_media(m, 30, None);
        let right = p.split(130, None);
        assert_eq!(right.len(), 2);
        let (l, r) = (p.clip(ids[0]).unwrap(), p.clip(right[0]).unwrap());
        assert_eq!((l.start, l.dur, r.start, r.dur), (30, 100, 130, 200));
        assert!((r.src_in - 100.0 / 30.0).abs() < 1e-9);
        assert_eq!(p.with_linked(&set(&right[..1])), set(&right));
        check(&p);
    }

    #[test]
    fn trims_stop_at_source_and_neighbours() {
        let (mut p, m) = project();
        let ids = set(&p.place_media(m, 0, None));
        p.trim_end(&ids, 50, false);
        assert_eq!(p.duration(), 300);
        p.trim_start(&ids, 60, false);
        assert!(p.clips().all(|c| c.start == 60 && (c.src_in - 2.0).abs() < 1e-9));
        p.trim_start(&ids, -500, false);
        assert!(p.clips().all(|c| c.start == 0 && c.dur == 300));
        p.split(100, None);
        let right: HashSet<Id> = p.clips().filter(|c| c.start == 100).map(|c| c.id).collect();
        p.trim_start(&right, -20, false);
        check(&p);
        assert!(right.iter().all(|&i| p.clip(i).unwrap().start == 100));
    }

    #[test]
    fn ripple_trim_and_delete_close_gaps() {
        let (mut p, m) = project();
        p.place_media(m, 0, None);
        p.split(100, None);
        p.split(200, None);
        let at = |p: &Project, s: i64| -> HashSet<Id> { p.clips().filter(|c| c.start == s).map(|c| c.id).collect() };
        p.trim_start(&at(&p, 100), 10, true);
        assert_eq!(p.duration(), 290);
        check(&p);
        p.ripple_delete(&at(&p, 100));
        assert_eq!(p.duration(), 200);
        check(&p);
    }

    #[test]
    fn move_overwrites_and_never_overlaps() {
        let (mut p, m) = project();
        let a = p.place_media(m, 0, None);
        let b = p.place_media(m, 300, None);
        p.move_clips(&set(&b), -200, 0);
        check(&p);
        assert_eq!(p.clip(a[0]).unwrap().dur, 100);
        // Dropping a short clip in the middle of a long one leaves both sides.
        p.trim_end(&set(&a), -90, false);
        p.move_clips(&set(&a), 200, 0);
        check(&p);
        assert_eq!(p.tracks[0].clips.len(), 3);
        // Moving up a track takes the picture only; past the top stays put.
        p.move_clips(&set(&a), 0, 1);
        assert_eq!(p.track_of(a[0]), Some(1));
        p.move_clips(&set(&a), 0, 5);
        assert_eq!(p.track_of(a[0]), Some(1));
        p.move_clips(&set(&a), -10_000, 0);
        assert_eq!(p.clip(a[0]).unwrap().start, 0);
    }

    #[test]
    fn locked_tracks_do_not_change() {
        let (mut p, m) = project();
        let ids = set(&p.place_media(m, 0, None));
        p.tracks[0].locked = true;
        p.move_clips(&ids, 10, 0);
        p.split(50, None);
        p.ripple_delete(&ids);
        assert_eq!(p.tracks[0].clips.len(), 1);
        assert_eq!(p.tracks[0].clips[0].start, 0);
        check(&p);
    }

    #[test]
    fn speed_changes_length() {
        let (mut p, m) = project();
        let a = p.place_media(m, 0, None);
        p.place_media(m, 300, Some(0));
        p.set_speed(&set(&a), 2.0, true);
        assert_eq!(p.clip(a[0]).unwrap().dur, 150);
        assert_eq!(p.duration(), 450);
        p.set_speed(&set(&a), 0.5, false);
        check(&p);
        assert_eq!(p.clip(a[0]).unwrap().dur, 150, "no room to grow");
    }

    #[test]
    fn fps_change_keeps_time() {
        let (mut p, m) = project();
        p.place_media(m, 0, None);
        p.split(101, None);
        p.split(102, None);
        p.set_fps(Fps::new(12, 1));
        check(&p);
        assert!((p.duration() - 120).abs() <= 1);
        p.set_fps(Fps::new(60, 1));
        check(&p);
    }

    #[test]
    fn copy_paste_makes_fresh_links() {
        let (mut p, m) = project();
        let a = p.place_media(m, 0, None);
        let clip = p.copy(&set(&a));
        let n = p.paste(&clip, 400);
        assert_eq!(p.with_linked(&set(&n[..1])), set(&n));
        check(&p);
    }

    #[test]
    fn keyframes_interpolate_and_follow_trims() {
        let mut a = Anim::new(1.0);
        a.set_key(0, 0.0);
        a.set_key(10, 10.0);
        assert_eq!(a.at(5.0), 5.0);
        assert_eq!((a.at(-5.0), a.at(50.0)), (0.0, 10.0));
        let (mut p, m) = project();
        let ids = p.place_media(m, 0, None);
        p.clip_mut(ids[0]).unwrap().props.x = a;
        let r = p.split(4, None);
        let (l, r) = (p.clip(ids[0]).unwrap(), p.clip(r[0]).unwrap());
        assert_eq!(l.props.x.at(4.0), r.props.x.at(0.0));
    }

    #[test]
    fn text_goes_above_footage() {
        let (mut p, m) = project();
        p.place_media(m, 0, None);
        let a = p.place_generator("t", Content::Text(Box::default()), 0, 90);
        let b = p.place_generator("t", Content::Text(Box::default()), 30, 90);
        assert_eq!(p.track_of(a), Some(1));
        assert_eq!(p.track_of(b), Some(2));
    }

    #[test]
    fn srt() {
        let v = parse_srt("\u{feff}1\r\n00:00:01,500 --> 00:00:03,000\r\n<i>Hello</i>\r\nthere\r\n\r\n2\n00:01:00,000 --> 00:01:01,000\nBye\n");
        assert_eq!(v, vec![(1.5, 3.0, "Hello\nthere".into()), (60.0, 61.0, "Bye".into())]);
    }

    #[test]
    fn project_round_trips() {
        let (mut p, m) = project();
        p.place_media(m, 0, None);
        p.place_generator("t", Content::Text(Box::default()), 0, 90);
        let s = serde_json::to_string(&p).unwrap();
        assert_eq!(serde_json::from_str::<Project>(&s).unwrap(), p);
    }
}
