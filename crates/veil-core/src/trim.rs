//! Cutting a clip: what is kept of it, where the playhead is, and what is to be made of it.
//!
//! Times are in milliseconds from the beginning of the clip. A stretch goes up to its end without
//! including it.

use std::path::PathBuf;
use std::sync::Arc;

use crate::RecordKind;

/// What kind of file a clip is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Container {
    Mp4,
    Mov,
    WebM,
    Matroska,
    Gif,
    /// One that is only ever read.
    Other,
}

/// What is known about a clip.
#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub kind: RecordKind,
    pub container: Container,
    pub codec: String,
    /// What the file calls the time at which the clip begins, in seconds.
    pub begins: f64,
    pub duration_ms: u64,
    /// As it is shown, which may be turned from how it is stored.
    pub width: u32,
    pub height: u32,
    /// Pictures in a second. Where that changes, when something moves.
    pub fps: f64,
    /// Whether some pictures are stored later than others that are shown after them.
    pub is_reordered: bool,
    /// Whether its pictures are RGB, which has to be turned into the colours of a video.
    pub is_rgb: bool,
    /// The codec of every sound track.
    pub audio: Vec<String>,
    /// Subtitles do not survive when everything is encoded again.
    pub has_subtitles: bool,
}

impl MediaInfo {
    /// What to call the kind of file it is.
    pub fn badge(&self) -> String {
        match self.container {
            Container::Mp4 => "MP4".into(),
            Container::Mov => "MOV".into(),
            Container::WebM => "WebM".into(),
            Container::Matroska => "MKV".into(),
            Container::Gif => "GIF".into(),
            Container::Other => {
                let extension = self.path.extension().unwrap_or_default().to_string_lossy();
                if (1..=5).contains(&extension.chars().count()) {
                    extension.to_uppercase()
                } else {
                    "Video".into()
                }
            }
        }
    }

    /// Whether an MP4 can hold it as it is, for everyone to play.
    fn fits_mp4(&self) -> bool {
        ["h264", "hevc", "av1", "vp9", "mpeg4"].contains(&self.codec.as_str())
    }
}

/// One picture of a clip, in microseconds from its beginning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Picture {
    pub at: u64,
    /// 0 when the file does not say.
    pub lasts: u64,
    /// Whether it can be shown without any other one.
    pub is_whole: bool,
}

/// Where the pictures of a clip are. The whole file has to be read to know it.
#[derive(Debug, Clone, PartialEq)]
pub struct Pictures {
    /// When each of them is shown, in that order.
    begin: Vec<u64>,
    /// The same of those that are whole.
    whole: Vec<u64>,
    /// Whether they are stored in the order they are shown.
    in_order: bool,
    end: u64,
}

impl Pictures {
    /// Takes them in the order of the file. `None` when there are none.
    pub fn new(pictures: impl IntoIterator<Item = Picture>) -> Option<Self> {
        /// How long a picture lasts when nothing tells.
        const A_WHILE: u64 = 100_000;
        let (mut begin, mut whole, mut end) = (Vec::new(), Vec::new(), 0);
        for picture in pictures {
            begin.push(picture.at);
            if picture.is_whole {
                whole.push(picture.at);
            }
            end = end.max(picture.at.saturating_add(picture.lasts));
        }
        let in_order = begin.is_sorted();
        begin.sort_unstable();
        begin.dedup();
        whole.sort_unstable();
        let last = *begin.last()?;
        let mut pictures = Self {
            begin,
            whole,
            in_order,
            end,
        };
        if end == last {
            // As long as most of the others.
            let gaps = pictures.gaps();
            pictures.end = last + gaps.get(gaps.len() / 2).unwrap_or(&A_WHILE);
        }
        Some(pictures)
    }

    /// How long each is there until the next one, the shortest first.
    fn gaps(&self) -> Vec<u64> {
        let pairs = self.begin.iter().zip(self.begin.iter().skip(1));
        let mut gaps: Vec<_> = pairs.map(|(one, next)| next - one).collect();
        gaps.sort_unstable();
        gaps
    }

    pub fn duration_ms(&self) -> u64 {
        self.end.div_ceil(1000)
    }

    /// Pictures in a second: as many as there are most of the time, or at the busiest of a GIF,
    /// where each has its own time. `None` when there are too few to tell.
    pub fn fps(&self, kind: RecordKind) -> Option<f64> {
        /// Files that count in milliseconds are never quite right.
        const USUAL: [f64; 12] = [
            23.976, 24.0, 25.0, 29.97, 30.0, 48.0, 50.0, 59.94, 60.0, 90.0, 120.0, 144.0,
        ];
        let gaps = self.gaps();
        let gap = match kind {
            RecordKind::Video => {
                // Those that count in milliseconds only have it right on average.
                let most = *gaps.get(gaps.len() / 2)?;
                let near = |gap: &&u64| gap.abs_diff(most) <= (most / 8).max(1000);
                let (sum, count) = gaps
                    .iter()
                    .filter(near)
                    .fold((0, 0), |(sum, count), gap| (sum + gap, count + 1));
                sum as f64 / f64::from(count)
            }
            RecordKind::Gif => *gaps.first()? as f64,
        };
        let fps = (1e6 / gap).clamp(0.1, 1000.0);
        let off = |usual: &f64| (usual / fps - 1.0).abs();
        Some(match kind {
            RecordKind::Video => USUAL
                .into_iter()
                .filter(|usual| off(usual) < 0.03)
                .min_by(|one, other| off(one).total_cmp(&off(other)))
                .unwrap_or(fps),
            RecordKind::Gif => fps,
        })
    }

    /// Which one is there at `ms`: the first one also before it begins.
    fn at(&self, ms: u64) -> usize {
        let begun = self.begin.partition_point(|begin| *begin <= ms * 1000);
        begun.saturating_sub(1)
    }

    /// Whether the one that is there at `ms` is whole.
    fn is_whole_at(&self, ms: u64) -> bool {
        self.whole.binary_search(&self.begin[self.at(ms)]).is_ok()
    }

    /// The first whole millisecond of a picture.
    fn ms(&self, picture: usize) -> u64 {
        self.begin[picture].div_ceil(1000)
    }

    /// The last whole picture that is there by `ms`, in seconds.
    pub fn whole_by(&self, ms: u64) -> Option<f64> {
        let begun = self.whole.partition_point(|begin| *begin <= ms * 1000);
        let whole = self.whole.get(begun.checked_sub(1)?)?;
        Some(*whole as f64 / 1e6)
    }

    /// The whole picture that begins nearest to `ms`, in seconds.
    pub fn whole_near(&self, ms: u64) -> Option<f64> {
        let at = ms * 1000;
        let begun = self.whole.partition_point(|begin| *begin <= at);
        let around = &self.whole[begun.saturating_sub(1)..(begun + 1).min(self.whole.len())];
        let nearest = around.iter().min_by_key(|begin| begin.abs_diff(at))?;
        Some(*nearest as f64 / 1e6)
    }
}

/// A stretch of a clip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TrimRange {
    pub start_ms: u64,
    pub end_ms: u64,
}

impl TrimRange {
    pub fn duration_ms(&self) -> u64 {
        self.end_ms.saturating_sub(self.start_ms)
    }
}

/// A stretch that is cut out from the middle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CutSpan {
    pub id: u64,
    pub start_ms: u64,
    pub end_ms: u64,
}

impl CutSpan {
    pub fn duration_ms(&self) -> u64 {
        self.end_ms.saturating_sub(self.start_ms)
    }
}

/// A stretch that is kept, in seconds. It begins with a picture, and has at least one.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Piece {
    pub start: f64,
    pub length: f64,
}

/// What can be taken hold of on the timeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handle {
    In,
    Out,
    CutStart(u64),
    CutEnd(u64),
    /// A whole cut, this far from its start.
    Cut {
        id: u64,
        held_at: u64,
    },
    Playhead,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimQualityMode {
    /// Quick and without any loss, but it can only begin at a whole picture.
    FastCopy,
    /// Encoded again, to begin and end anywhere.
    Accurate,
}

/// How a file is made of what is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Plan {
    /// Whether it takes the place of the clip, and is a file of the same kind.
    pub replaces: bool,
    pub quality: TrimQualityMode,
    /// Where it really begins, which a copy may do before it should.
    pub starts_ms: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Edit {
    in_ms: u64,
    out_ms: u64,
    cuts: Vec<CutSpan>,
}

/// What is being dragged, and how everything was before.
#[derive(Debug, Clone)]
struct Held {
    handle: Handle,
    before: Edit,
    playhead_ms: u64,
}

const MAX_UNDO: usize = 64;

#[derive(Debug, Clone)]
pub struct TrimSession {
    pub media: MediaInfo,
    pictures: Option<Arc<Pictures>>,
    pub in_ms: u64,
    pub out_ms: u64,
    /// In order. While one is being dragged it may cover others.
    pub cuts: Vec<CutSpan>,
    pub selected_cut: Option<u64>,
    pub playhead_ms: u64,
    pub looping: bool,
    pub mute_audio: bool,
    pub output: RecordKind,
    /// `None` for whatever is best.
    pub quality: Option<TrimQualityMode>,
    /// `None` for as many as the clip has.
    pub gif_fps: Option<u32>,
    pub gif_max_width: Option<u32>,
    held: Option<Held>,
    next_cut_id: u64,
    undo_stack: Vec<Edit>,
    redo_stack: Vec<Edit>,
}

impl TrimSession {
    pub fn new(media: MediaInfo) -> Self {
        Self {
            in_ms: 0,
            out_ms: media.duration_ms,
            cuts: Vec::new(),
            selected_cut: None,
            playhead_ms: 0,
            looping: true,
            mute_audio: false,
            output: media.kind,
            quality: None,
            gif_fps: match media.kind {
                RecordKind::Video => Some(15),
                RecordKind::Gif => None,
            },
            gif_max_width: None,
            held: None,
            next_cut_id: 1,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            pictures: None,
            media,
        }
    }

    /// Take in where the pictures are, which also tells how long the clip is and how fast it goes
    /// better than its header.
    pub fn learn(&mut self, pictures: Arc<Pictures>) {
        let to_the_end = self.out_ms == self.media.duration_ms;
        let duration = pictures.duration_ms();
        if let Some(fps) = pictures.fps(self.media.kind)
            && (fps / self.media.fps - 1.0).abs() > 0.03
        {
            self.media.fps = fps;
        }
        self.media.duration_ms = duration;
        self.pictures = Some(pictures);
        if to_the_end {
            self.out_ms = duration;
        }
        self.apply(self.edit());
    }

    pub fn pictures(&self) -> Option<&Arc<Pictures>> {
        self.pictures.as_ref()
    }

    /// The least that can be kept, or cut out: a picture, and enough to be seen.
    pub fn min_span_ms(&self) -> u64 {
        let picture = (1000.0 / self.media.fps).ceil() as u64;
        picture.max(100).min(self.media.duration_ms)
    }

    fn edit(&self) -> Edit {
        Edit {
            in_ms: self.in_ms,
            out_ms: self.out_ms,
            cuts: self.cuts.clone(),
        }
    }

    fn apply(&mut self, edit: Edit) {
        self.out_ms = edit.out_ms.min(self.media.duration_ms);
        self.in_ms = edit.in_ms.min(self.out_ms);
        self.cuts = merged(edit.cuts, self.in_ms, self.out_ms);
        if self.kept_duration_ms() < self.min_span_ms() {
            // The clip turned out to be shorter than that.
            (self.in_ms, self.out_ms) = (0, self.media.duration_ms);
            self.cuts.clear();
        }
        self.playhead_ms = self.playhead_ms.min(self.media.duration_ms);
        // The one that was selected may be a part of another now.
        self.selected_cut = self.selected_cut.filter(|id| self.cut(*id).is_some());
    }

    fn cut(&self, id: u64) -> Option<&CutSpan> {
        self.cuts.iter().find(|cut| cut.id == id)
    }

    /// Remember how it was before, unless it is still the same.
    fn changed_from(&mut self, before: Edit) {
        if before == self.edit() {
            return;
        }
        if self.undo_stack.len() == MAX_UNDO {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(before);
        self.redo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        self.let_go();
        let Some(before) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(self.edit());
        self.apply(before);
        true
    }

    pub fn redo(&mut self) -> bool {
        self.let_go();
        let Some(after) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(self.edit());
        self.apply(after);
        true
    }

    /// Take hold of something on the timeline, to drag it.
    pub fn take_hold(&mut self, handle: Handle) {
        self.let_go();
        self.selected_cut = match handle {
            Handle::CutStart(id) | Handle::CutEnd(id) | Handle::Cut { id, .. } => Some(id),
            Handle::In | Handle::Out => self.selected_cut,
            Handle::Playhead => None,
        };
        self.held = Some(Held {
            handle,
            before: self.edit(),
            playhead_ms: self.playhead_ms,
        });
    }

    pub fn held(&self) -> Option<Handle> {
        self.held.as_ref().map(|held| held.handle)
    }

    /// Bring what is held to `ms`, or as near as there is something left to keep. The playhead goes
    /// along.
    pub fn drag_to(&mut self, ms: u64) {
        let Some(held) = self.held.take() else {
            return;
        };
        let (handle, before) = (held.handle, &held.before);
        let ms = ms.min(self.media.duration_ms);
        let least = self.min_span_ms();
        // Everything is taken from how it was, so what a drag passes over is not lost.
        let moved_to = |ms: u64| moved(before, handle, ms, least);
        let is_enough = |edit: &Edit| edit.kept_ms() >= least;
        let mut edit = moved_to(ms);
        if !is_enough(&edit) {
            // The further from where it was, the less is left.
            let (mut good, mut bad) = (before.place(handle), ms);
            while good.abs_diff(bad) > 1 {
                let middle = good.midpoint(bad);
                if is_enough(&moved_to(middle)) {
                    good = middle;
                } else {
                    bad = middle;
                }
            }
            edit = moved_to(good);
        }
        self.playhead_ms = match handle {
            Handle::Playhead => ms,
            _ => edit.place(handle),
        };
        (self.in_ms, self.out_ms, self.cuts) = (edit.in_ms, edit.out_ms, edit.cuts);
        self.held = Some(held);
    }

    /// Put it back where it was.
    pub fn give_up(&mut self) {
        if let Some(held) = self.held.take() {
            self.apply(held.before);
            self.playhead_ms = held.playhead_ms;
        }
    }

    /// Leave it there.
    pub fn let_go(&mut self) {
        let Some(Held { before, .. }) = self.held.take() else {
            return;
        };
        let selected = self.selected_cut.and_then(|id| self.cut(id)).copied();
        self.apply(self.edit());
        if let (Some(cut), None) = (selected, self.selected_cut) {
            self.selected_cut = self.covering(cut.start_ms);
        }
        self.changed_from(before);
    }

    /// The cut that `ms` is in.
    fn covering(&self, ms: u64) -> Option<u64> {
        let mut cuts = self.cuts.iter();
        let cut = cuts.find(|cut| (cut.start_ms..cut.end_ms).contains(&ms))?;
        Some(cut.id)
    }

    fn put(&mut self, handle: Handle, ms: u64) {
        let playhead = self.playhead_ms;
        self.take_hold(handle);
        self.drag_to(ms);
        self.let_go();
        self.playhead_ms = playhead;
    }

    pub fn set_in(&mut self, ms: u64) {
        self.put(Handle::In, ms);
    }

    pub fn set_out(&mut self, ms: u64) {
        self.put(Handle::Out, ms);
    }

    pub fn set_playhead(&mut self, ms: u64) {
        self.playhead_ms = ms.min(self.media.duration_ms);
    }

    /// Go this many pictures on, or back.
    pub fn step_frames(&mut self, by: i32) {
        let by = i64::from(by);
        let ms = match &self.pictures {
            Some(pictures) => {
                let last = pictures.begin.len() - 1;
                let to = pictures.at(self.playhead_ms) as i64 + by;
                pictures.ms(to.clamp(0, last as i64) as usize)
            }
            None => {
                let fps = self.media.fps;
                // The first whole millisecond of a picture is a little after it begins.
                let now = (self.playhead_ms as f64 * fps / 1000.0 + 1e-6).floor() as i64;
                ((now + by).max(0) as f64 * 1000.0 / fps - 1e-6).ceil() as u64
            }
        };
        self.set_playhead(ms);
    }

    /// Cut out the middle around the playhead. The cut it is in now, or `None` when too little
    /// would be left.
    pub fn add_cut_at_playhead(&mut self) -> Option<u64> {
        let (span, least) = (self.out_ms - self.in_ms, self.min_span_ms());
        let width = (span / 5).clamp(250, 2_000).min(span.checked_sub(least)?);
        let start = self
            .playhead_ms
            .saturating_sub(width / 2)
            .clamp(self.in_ms, self.out_ms - width);
        self.add_cut(start, start + width)
    }

    /// Cut out this stretch. The cut it is in now, or `None` when too little would be left or
    /// nothing of it was kept.
    pub fn add_cut(&mut self, start_ms: u64, end_ms: u64) -> Option<u64> {
        self.let_go();
        let before = self.edit();
        let mut edit = before.clone();
        edit.cuts.push(CutSpan {
            id: self.next_cut_id,
            start_ms,
            end_ms,
        });
        edit.cuts = merged(edit.cuts, edit.in_ms, edit.out_ms);
        if edit.kept_ms() < self.min_span_ms() {
            return None;
        }
        self.next_cut_id += 1;
        self.apply(edit);
        self.changed_from(before);
        self.selected_cut = self.covering(start_ms.max(self.in_ms));
        self.selected_cut
    }

    pub fn remove_cut(&mut self, id: u64) {
        self.let_go();
        let before = self.edit();
        self.cuts.retain(|cut| cut.id != id);
        self.selected_cut = self.selected_cut.filter(|selected| *selected != id);
        self.changed_from(before);
    }

    pub fn reset(&mut self) {
        self.let_go();
        let before = self.edit();
        self.apply(Edit {
            in_ms: 0,
            out_ms: self.media.duration_ms,
            cuts: Vec::new(),
        });
        self.playhead_ms = 0;
        self.changed_from(before);
    }

    pub fn has_timeline_edits(&self) -> bool {
        self.in_ms > 0 || self.out_ms < self.media.duration_ms || !self.cuts.is_empty()
    }

    pub fn kept_segments(&self) -> Vec<TrimRange> {
        self.edit().kept()
    }

    pub fn kept_duration_ms(&self) -> u64 {
        self.edit().kept_ms()
    }

    /// When what is seen at `ms` begins, in seconds: with the picture that is there then, unless
    /// that has been standing still for a while.
    pub fn moment(&self, ms: u64) -> f64 {
        let (at, fps) = (ms as f64 / 1000.0, self.media.fps);
        let begins = match &self.pictures {
            Some(pictures) => pictures.begin[pictures.at(ms)] as f64 / 1e6,
            None => (at * fps + 1e-6).floor() / fps,
        };
        // They do not all last equally long.
        if (0.0..1.5 / fps).contains(&(at - begins)) {
            begins
        } else {
            at
        }
    }

    /// What is kept from `ms` on, as `pieces` has it. Nothing when it is all before that.
    pub fn pieces_from(&self, ms: u64) -> Vec<Piece> {
        let (from, picture) = (self.moment(ms), 1.0 / self.media.fps);
        let left = |piece: Piece| {
            let start = piece.start.max(from);
            let length = piece.start + piece.length - start;
            (length > picture / 2.0).then_some(Piece { start, length })
        };
        self.pieces().into_iter().filter_map(left).collect()
    }

    /// Where playing begins: at the playhead, or at the start when that is at the end.
    pub fn plays_from(&self) -> u64 {
        let left = self.pieces_from(self.playhead_ms);
        let left: f64 = left.iter().map(|piece| piece.length).sum();
        if left > 1.5 / self.media.fps {
            self.playhead_ms
        } else {
            self.in_ms
        }
    }

    /// What is kept, from the beginning of a picture to that of another.
    pub fn pieces(&self) -> Vec<Piece> {
        let picture = 1.0 / self.media.fps;
        let piece = |kept: TrimRange| {
            let start = self.moment(kept.start_ms);
            let end = if kept.end_ms == self.media.duration_ms {
                kept.end_ms as f64 / 1000.0
            } else {
                self.moment(kept.end_ms)
            };
            Piece {
                start,
                length: (end - start).max(picture),
            }
        };
        self.kept_segments().into_iter().map(piece).collect()
    }

    /// Pictures in a second of the GIF that would be made.
    pub fn gif_rate(&self) -> f64 {
        self.gif_rate_with(self.gif_fps)
    }

    fn gif_rate_with(&self, gif_fps: Option<u32>) -> f64 {
        /// Few programs show a GIF any faster.
        const FASTEST: f64 = 50.0;
        let own = self.media.fps;
        match gif_fps {
            Some(fps) => own.min(f64::from(fps)),
            None if self.media.kind == RecordKind::Gif => own,
            None => own.min(FASTEST),
        }
    }

    /// What there is to choose from for `gif_fps`, and what each makes of `gif_rate`.
    pub fn gif_rates(&self) -> Vec<(Option<u32>, f64)> {
        let all = self.gif_rate_with(None);
        let fewer = [10, 15, 24].map(|fps| (Some(fps), f64::from(fps)));
        let fewer = fewer.into_iter().filter(|(_, rate)| *rate < all);
        fewer.chain([(None, all)]).collect()
    }

    /// How wide the GIF that would be made is.
    pub fn gif_width(&self) -> u32 {
        let own = self.media.width;
        self.gif_max_width.map_or(own, |most| most.clamp(1, own))
    }

    /// What there is to choose from for `gif_max_width`, and what each makes of `gif_width`.
    pub fn gif_widths(&self) -> Vec<(Option<u32>, u32)> {
        let own = self.media.width;
        let less = [480, 720].into_iter().filter(|width| *width < own);
        let less = less.map(|width| (Some(width), width));
        less.chain([(None, own)]).collect()
    }

    fn is_muted(&self) -> bool {
        self.mute_audio && !self.media.audio.is_empty()
    }

    /// Where a copy of what is kept would begin, in place of the clip or as another file. `Err`
    /// tells why there cannot be one.
    pub fn copy_starts(&self, replace: bool) -> Result<u64, &'static str> {
        if (self.media.kind, self.output) != (RecordKind::Video, RecordKind::Video) {
            return Err("Only a video can be copied as it is");
        }
        if !self.cuts.is_empty() {
            return Err("Without its middle it has to be encoded again");
        }
        if !replace && !self.media.fits_mp4() {
            return Err("An MP4 cannot hold this kind of video as it is");
        }
        if self.in_ms == 0 {
            return Ok(0);
        }
        let pictures = self.pictures.as_ref();
        let pictures = pictures.ok_or("The clip is still being read")?;
        let whole = pictures.whole_by(self.in_ms).unwrap_or(0.0);
        Ok(self.in_ms.min((whole * 1000.0).ceil() as u64))
    }

    /// Whether a copy would be what is kept and not a picture more: what was cut off may be
    /// something that nobody should see.
    fn copies_exactly(&self) -> bool {
        let pictures = self.pictures.as_ref();
        let begins = pictures.is_some_and(|pictures| pictures.is_whole_at(self.in_ms));
        // The next one that is stored may be one to be shown much later.
        let ends = pictures.is_some_and(|pictures| pictures.in_order);
        (self.in_ms == 0 || begins) && (self.out_ms == self.media.duration_ms || ends)
    }

    /// How it would be made, in place of the clip or as another file. `Err` tells why it cannot.
    pub fn plan(&self, replace: bool) -> Result<Plan, &'static str> {
        let accurate = Plan {
            replaces: replace,
            quality: TrimQualityMode::Accurate,
            starts_ms: self.in_ms,
        };
        let copy = self.copy_starts(replace).map(|starts_ms| Plan {
            replaces: replace,
            quality: TrimQualityMode::FastCopy,
            starts_ms,
        });
        let is_wanted = match self.quality {
            Some(quality) => quality == TrimQualityMode::FastCopy,
            None => self.copies_exactly(),
        };
        let best = copy.ok().filter(|_| is_wanted).unwrap_or(accurate);
        if !replace {
            return Ok(best);
        }
        if self.output != self.media.kind {
            return Err("Only Export can make another kind of file");
        }
        let gif_changes = self.media.kind == RecordKind::Gif
            && (self.gif_fps.is_some() || self.gif_max_width.is_some());
        if !self.has_timeline_edits() && !self.is_muted() && !gif_changes {
            return Err("Nothing has been cut yet");
        }
        match self.media.container {
            Container::Gif => Ok(accurate),
            Container::Mp4 | Container::Mov => {
                if best == accurate && self.media.has_subtitles {
                    return Err("Its subtitles would be lost. Export leaves it as it is");
                }
                Ok(best)
            }
            Container::WebM | Container::Matroska => {
                if self.quality == Some(TrimQualityMode::Accurate) {
                    return Err(
                        "Only Fast Copy can replace this kind of file. Export makes an MP4",
                    );
                }
                copy
            }
            Container::Other => Err("Veil cannot write this kind of file. Export makes an MP4"),
        }
    }

    /// Where an export goes. There may be a file of that name already, the clip itself included.
    pub fn default_output_path(&self) -> PathBuf {
        /// File systems stop at 255 bytes. The rest is for what is added to it.
        const LONGEST: usize = 200;
        let stem = self.media.path.file_stem().unwrap_or_default();
        let mut name = match stem.to_str() {
            Some(stem) => {
                let stem = without_marks(stem);
                stem[..stem.floor_char_boundary(LONGEST)].into()
            }
            None => stem.to_os_string(),
        };
        name.push("-trimmed.");
        name.push(self.output.extension());
        self.media.path.with_file_name(name)
    }

    pub fn px_to_ms(x_px: f32, track_w: f32, duration_ms: u64) -> u64 {
        if track_w <= 0.0 {
            return 0;
        }
        let part = f64::from((x_px / track_w).clamp(0.0, 1.0));
        (part * duration_ms as f64).round() as u64
    }

    pub fn ms_to_frac(ms: u64, duration_ms: u64) -> f32 {
        if duration_ms == 0 {
            return 0.0;
        }
        (ms as f64 / duration_ms as f64).clamp(0.0, 1.0) as f32
    }

    pub fn format_timecode(ms: u64) -> String {
        let centis = ms / 10 % 100;
        let (secs, mins, hours) = (ms / 1000 % 60, ms / 60_000 % 60, ms / 3_600_000);
        if hours > 0 {
            format!("{hours}:{mins:02}:{secs:02}.{centis:02}")
        } else {
            format!("{mins:02}:{secs:02}.{centis:02}")
        }
    }
}

impl Edit {
    fn kept(&self) -> Vec<TrimRange> {
        let mut kept = Vec::new();
        let mut from = self.in_ms;
        for cut in &self.cuts {
            if cut.start_ms > from {
                kept.push(TrimRange {
                    start_ms: from,
                    end_ms: cut.start_ms,
                });
            }
            from = from.max(cut.end_ms);
        }
        if from < self.out_ms {
            kept.push(TrimRange {
                start_ms: from,
                end_ms: self.out_ms,
            });
        }
        kept
    }

    fn kept_ms(&self) -> u64 {
        self.kept().iter().map(TrimRange::duration_ms).sum()
    }

    /// Where `handle` is.
    fn place(&self, handle: Handle) -> u64 {
        let cut = |id| self.cuts.iter().find(|cut| cut.id == id);
        match handle {
            Handle::In => self.in_ms,
            Handle::Out => self.out_ms,
            Handle::CutStart(id) | Handle::Cut { id, .. } => cut(id).map_or(0, |cut| cut.start_ms),
            Handle::CutEnd(id) => cut(id).map_or(0, |cut| cut.end_ms),
            Handle::Playhead => 0,
        }
    }
}

/// What becomes of `before` when `handle` is brought to `ms`. Nothing gets shorter than `least`.
fn moved(before: &Edit, handle: Handle, ms: u64, least: u64) -> Edit {
    let mut edit = before.clone();
    let (first, last) = (edit.in_ms, edit.out_ms);
    match handle {
        Handle::In => edit.in_ms = ms.min(last.saturating_sub(least)),
        Handle::Out => edit.out_ms = ms.max(first + least),
        Handle::Playhead => {}
        Handle::CutStart(id) | Handle::CutEnd(id) | Handle::Cut { id, .. } => {
            if let Some(cut) = edit.cuts.iter_mut().find(|cut| cut.id == id) {
                let width = cut.duration_ms();
                let least = least.min(width);
                match handle {
                    Handle::CutEnd(_) => cut.end_ms = ms.clamp(cut.start_ms + least, last),
                    Handle::Cut { held_at, .. } => {
                        cut.start_ms = ms.saturating_sub(held_at).clamp(first, last - width);
                        cut.end_ms = cut.start_ms + width;
                    }
                    _ => cut.start_ms = ms.clamp(first, cut.end_ms - least),
                }
            }
            // It may cover others for now, and they have to be there when it goes on.
            edit.cuts.sort_by_key(|cut| cut.start_ms);
            return edit;
        }
    }
    edit.cuts = merged(edit.cuts, edit.in_ms, edit.out_ms);
    edit
}

/// The cuts within what is not cut off anyway, in order and with those that touch made one.
fn merged(mut cuts: Vec<CutSpan>, in_ms: u64, out_ms: u64) -> Vec<CutSpan> {
    cuts.retain_mut(|cut| {
        cut.start_ms = cut.start_ms.max(in_ms);
        cut.end_ms = cut.end_ms.min(out_ms);
        cut.start_ms < cut.end_ms
    });
    cuts.sort_by_key(|cut| (cut.start_ms, cut.end_ms));
    let mut merged: Vec<CutSpan> = Vec::with_capacity(cuts.len());
    for cut in cuts {
        match merged.last_mut() {
            Some(last) if cut.start_ms <= last.end_ms => last.end_ms = last.end_ms.max(cut.end_ms),
            _ => merged.push(cut),
        }
    }
    merged
}

/// `name` without what was added to it when it was trimmed, and numbered, before.
fn without_marks(name: &str) -> &str {
    let numbered = name.strip_suffix(')').and_then(|name| {
        let (name, number) = name.rsplit_once(" (")?;
        number
            .bytes()
            .all(|byte| byte.is_ascii_digit())
            .then_some(name)
    });
    numbered
        .unwrap_or(name)
        .strip_suffix("-trimmed")
        .unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SECOND: u64 = 1_000_000;

    fn clip(name: &str, duration_ms: u64) -> MediaInfo {
        let is_gif = name.ends_with(".gif");
        MediaInfo {
            path: name.into(),
            kind: if is_gif {
                RecordKind::Gif
            } else {
                RecordKind::Video
            },
            container: if is_gif {
                Container::Gif
            } else {
                Container::Mp4
            },
            codec: if is_gif { "gif" } else { "h264" }.into(),
            begins: 0.0,
            duration_ms,
            width: 1920,
            height: 1080,
            fps: if is_gif { 15.0 } else { 60.0 },
            is_reordered: false,
            is_rgb: is_gif,
            audio: if is_gif { vec![] } else { vec!["aac".into()] },
            has_subtitles: false,
        }
    }

    fn video(duration_ms: u64) -> TrimSession {
        TrimSession::new(clip("/v/clip.mp4", duration_ms))
    }

    /// This many pictures a second, every `whole`th of them whole.
    fn steady(count: u32, fps: f64, whole: u32) -> Pictures {
        let at = |n: u32| (f64::from(n) * 1e6 / fps).round() as u64;
        let picture = |n| Picture {
            at: at(n),
            lasts: at(1),
            is_whole: n % whole == 0,
        };
        Pictures::new((0..count).map(picture)).unwrap()
    }

    fn spans(session: &TrimSession) -> Vec<(u64, u64)> {
        let cuts = session.cuts.iter();
        cuts.map(|cut| (cut.start_ms, cut.end_ms)).collect()
    }

    fn kept(session: &TrimSession) -> Vec<(u64, u64)> {
        let kept = session.kept_segments();
        kept.iter()
            .map(|kept| (kept.start_ms, kept.end_ms))
            .collect()
    }

    #[test]
    fn both_ends_can_be_moved_and_taken_back() {
        let mut session = video(10_000);
        session.set_in(2_000);
        session.set_out(8_000);
        assert_eq!(kept(&session), [(2_000, 8_000)]);
        session.set_in(9_000);
        assert_eq!(kept(&session), [(7_900, 8_000)]);
        assert!(session.undo());
        assert_eq!(kept(&session), [(2_000, 8_000)]);
        assert!(session.redo());
        assert_eq!(kept(&session), [(7_900, 8_000)]);
        session.reset();
        assert!(!session.has_timeline_edits());
        assert!(session.undo());
        assert_eq!(kept(&session), [(7_900, 8_000)]);
    }

    #[test]
    fn cuts_that_touch_become_one() {
        let mut session = video(10_000);
        session.set_in(1_000);
        session.set_out(9_000);
        let first = session.add_cut(3_000, 4_000).unwrap();
        assert_eq!(session.add_cut(3_500, 5_000), Some(first));
        assert_eq!(spans(&session), [(3_000, 5_000)]);
        assert_eq!(session.selected_cut, Some(first));
        session.add_cut(6_500, 7_500).unwrap();
        assert_eq!(
            kept(&session),
            [(1_000, 3_000), (5_000, 6_500), (7_500, 9_000)]
        );
        assert_eq!(session.kept_duration_ms(), 5_000);
        // There is nothing in them that is still kept.
        assert_eq!(session.add_cut(3_200, 3_300), Some(first));
        assert_eq!(session.add_cut(0, 500), None);
        assert_eq!(spans(&session), [(3_000, 5_000), (6_500, 7_500)]);
        session.remove_cut(first);
        assert_eq!(spans(&session), [(6_500, 7_500)]);
        assert!(session.undo());
        assert_eq!(spans(&session), [(3_000, 5_000), (6_500, 7_500)]);
    }

    #[test]
    fn a_cut_goes_around_the_playhead() {
        let mut session = video(10_000);
        session.set_playhead(5_000);
        session.add_cut_at_playhead().unwrap();
        assert_eq!(spans(&session), [(4_000, 6_000)]);
        session.set_playhead(10_000);
        session.add_cut_at_playhead().unwrap();
        assert_eq!(spans(&session), [(4_000, 6_000), (8_000, 10_000)]);
        let mut short = video(100);
        assert_eq!(short.add_cut_at_playhead(), None);
        assert!(!short.can_undo());
    }

    #[test]
    fn what_a_drag_passes_over_comes_back() {
        let mut session = video(10_000);
        let one = session.add_cut(2_000, 3_000).unwrap();
        let other = session.add_cut(6_000, 7_000).unwrap();
        session.take_hold(Handle::In);
        session.drag_to(4_000);
        assert_eq!(spans(&session), [(6_000, 7_000)]);
        session.drag_to(1_000);
        assert_eq!(spans(&session), [(2_000, 3_000), (6_000, 7_000)]);
        assert_eq!(session.playhead_ms, 1_000);
        session.let_go();
        assert_eq!(session.in_ms, 1_000);

        // One cut dragged onto another is only a part of it once it is let go.
        session.take_hold(Handle::Cut {
            id: one,
            held_at: 400,
        });
        session.drag_to(6_900);
        assert_eq!(spans(&session), [(6_000, 7_000), (6_500, 7_500)]);
        assert_eq!(kept(&session), [(1_000, 6_000), (7_500, 10_000)]);
        session.drag_to(20_000);
        assert_eq!(spans(&session), [(6_000, 7_000), (9_000, 10_000)]);
        session.drag_to(6_900);
        session.let_go();
        assert_eq!(spans(&session), [(6_000, 7_500)]);
        assert_eq!(session.selected_cut, Some(other));
        assert!(session.undo());
        assert_eq!(spans(&session), [(2_000, 3_000), (6_000, 7_000)]);
    }

    #[test]
    fn a_drag_can_be_given_up() {
        let mut session = video(10_000);
        let one = session.add_cut(2_000, 3_000).unwrap();
        session.set_playhead(5_000);
        session.take_hold(Handle::In);
        session.drag_to(4_000);
        session.give_up();
        assert_eq!((session.in_ms, session.playhead_ms), (0, 5_000));
        assert_eq!(spans(&session), [(2_000, 3_000)]);
        session.take_hold(Handle::CutEnd(one));
        session.drag_to(8_000);
        session.give_up();
        assert_eq!(spans(&session), [(2_000, 3_000)]);
        assert_eq!((session.held(), session.selected_cut), (None, Some(one)));
        assert!(session.undo() && !session.can_undo());
    }

    #[test]
    fn the_ends_of_a_cut_stay_apart() {
        let mut session = video(10_000);
        let id = session.add_cut(2_000, 3_000).unwrap();
        session.take_hold(Handle::CutStart(id));
        session.drag_to(5_000);
        assert_eq!(spans(&session), [(2_900, 3_000)]);
        session.let_go();
        session.take_hold(Handle::CutEnd(id));
        session.drag_to(0);
        assert_eq!(spans(&session), [(2_900, 3_000)]);
        session.drag_to(9_000);
        session.let_go();
        assert_eq!(spans(&session), [(2_900, 9_000)]);
    }

    #[test]
    fn something_is_always_kept() {
        let mut session = video(1_000);
        let id = session.add_cut(500, 1_000).unwrap();
        session.set_in(480);
        assert_eq!(kept(&session), [(400, 500)]);
        session.undo();
        session.take_hold(Handle::CutStart(id));
        session.drag_to(0);
        assert_eq!(kept(&session), [(0, 100)]);
        assert_eq!(session.playhead_ms, 100);
    }

    #[test]
    fn touching_something_is_not_a_change() {
        let mut session = video(10_000);
        for handle in [Handle::In, Handle::Out, Handle::Playhead] {
            session.take_hold(handle);
            session.let_go();
        }
        session.take_hold(Handle::Out);
        session.drag_to(4_000);
        session.drag_to(10_000);
        session.let_go();
        session.set_in(0);
        session.reset();
        assert!(!session.can_undo());
    }

    #[test]
    fn whatever_is_done_to_it_there_is_something_left_and_a_way_back() {
        let mut seed = 0x2545_F491_4F6C_DD1D_u64;
        let mut any = |below: u64| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            seed % below
        };
        for round in 0..300 {
            let duration = [1, 40, 100, 101, 750, 9_000][round % 6];
            let mut session = video(duration);
            for _ in 0..80 {
                let before = session.edit();
                let could_undo = session.undo_stack.len();
                let ms = any(duration * 5 / 4 + 2);
                let some_cut = session.cuts.get(any(4) as usize).map(|cut| cut.id);
                match any(9) {
                    0 => session.set_in(ms),
                    1 => session.set_out(ms),
                    2 => drop(session.add_cut(ms, ms + any(duration + 1))),
                    3 => {
                        session.set_playhead(ms);
                        session.add_cut_at_playhead();
                    }
                    4 => some_cut.into_iter().for_each(|id| session.remove_cut(id)),
                    5 => drop(session.undo()),
                    6 => drop(session.redo()),
                    _ => {
                        let held_at = any(50);
                        let handle = match (any(5), some_cut) {
                            (0, Some(id)) => Handle::CutStart(id),
                            (1, Some(id)) => Handle::CutEnd(id),
                            (2, Some(id)) => Handle::Cut { id, held_at },
                            (3, _) => Handle::Out,
                            _ => Handle::In,
                        };
                        session.take_hold(handle);
                        for _ in 0..any(6) {
                            session.drag_to(any(duration * 5 / 4 + 2));
                            assert!(session.kept_duration_ms() >= session.min_span_ms());
                        }
                        session.let_go();
                    }
                }
                assert!(session.kept_duration_ms() >= session.min_span_ms());
                assert!(session.in_ms < session.out_ms && session.out_ms <= duration);
                assert!(session.playhead_ms <= duration);
                let cuts = &session.cuts;
                assert!(cuts.iter().all(|cut| cut.start_ms < cut.end_ms));
                assert!(cuts.windows(2).all(|two| two[0].end_ms < two[1].start_ms));
                assert!(
                    cuts.iter().all(|cut| {
                        cut.start_ms >= session.in_ms && cut.end_ms <= session.out_ms
                    })
                );
                assert!(
                    session
                        .selected_cut
                        .is_none_or(|id| session.cut(id).is_some())
                );
                if session.undo_stack.len() > could_undo {
                    let after = session.edit();
                    assert_ne!(before, after);
                    let mut back = session.clone();
                    assert!(back.undo());
                    assert_eq!(back.edit(), before);
                    assert!(back.redo());
                    assert_eq!(back.edit(), after);
                }
            }
        }
    }

    #[test]
    fn every_picture_is_stepped_on_once() {
        for fps in [23.976, 25.0, 30.0, 59.94, 60.0, 240.0] {
            let mut session = video(10_000);
            session.media.fps = fps;
            for n in 1..=300_u32 {
                session.step_frames(1);
                // Not beyond the end.
                let begins = (f64::from(n) * 1000.0 / fps).min(10_000.0);
                let off = session.playhead_ms as f64 - begins;
                assert!(
                    (-0.001..1.0).contains(&off),
                    "{fps} fps, picture {n}: {off}"
                );
            }
            session.set_playhead(5_000);
            for _ in 0..7 {
                session.step_frames(-1);
            }
            for _ in 0..7 {
                session.step_frames(1);
            }
            assert!(session.playhead_ms.abs_diff(5_000) <= 1000 / fps as u64 + 1);
            session.step_frames(-100_000);
            assert_eq!(session.playhead_ms, 0);
        }
    }

    #[test]
    fn steps_follow_the_pictures_there_are() {
        let mut session = video(5_000);
        let at = |at| Picture {
            at,
            lasts: 0,
            is_whole: at == 0,
        };
        let pictures = Pictures::new([0, 33_333, 2_000_000, 2_033_333].map(at)).unwrap();
        session.learn(Arc::new(pictures));
        assert_eq!(session.media.duration_ms, 2_067);
        let mut steps = Vec::new();
        for by in [1, 1, 1, 1, -1, -1, -10] {
            session.step_frames(by);
            steps.push(session.playhead_ms);
        }
        assert_eq!(steps, [34, 2_000, 2_034, 2_034, 2_000, 34, 0]);
        session.set_playhead(1_500);
        session.step_frames(-1);
        assert_eq!(session.playhead_ms, 0);
    }

    #[test]
    fn pictures_tell_how_long_and_how_fast_it_is() {
        // As a file that counts in milliseconds has them, out of order.
        let at = |ms: u64, is_whole| Picture {
            at: ms * 1000,
            lasts: 0,
            is_whole,
        };
        let pictures = [at(0, true), at(50, false), at(17, false), at(33, false)];
        let pictures = Pictures::new(pictures).unwrap();
        assert_eq!(pictures.begin, [0, 17_000, 33_000, 50_000]);
        assert_eq!(pictures.duration_ms(), 67);
        assert_eq!(pictures.fps(RecordKind::Video), Some(60.0));
        assert_eq!(steady(100, 29.97, 100).fps(RecordKind::Video), Some(29.97));
        // Most of them stand still for longer.
        let gif = Pictures::new([at(0, true), at(500, true), at(570, true), at(2_000, true)]);
        assert_eq!(gif.unwrap().fps(RecordKind::Gif).unwrap().round(), 14.0);
        assert_eq!(steady(1, 1.0, 1).fps(RecordKind::Video), None);
        assert_eq!(Pictures::new([at(0, true)]).unwrap().duration_ms(), 100);
        assert_eq!(Pictures::new([]), None);

        let pictures = steady(100, 25.0, 50);
        let whole = |ms| (pictures.whole_by(ms), pictures.whole_near(ms));
        assert_eq!(whole(900), (Some(0.0), Some(0.0)));
        assert_eq!(whole(1_900), (Some(0.0), Some(2.0)));
        assert_eq!(whole(3_900), (Some(2.0), Some(2.0)));

        let mut session = video(8_000);
        session.set_in(7_000);
        session.learn(Arc::new(steady(50, 25.0, 50)));
        assert_eq!(session.media.duration_ms, 2_000);
        assert_eq!(session.media.fps, 25.0);
        assert_eq!(kept(&session), [(0, 2_000)]);
    }

    #[test]
    fn pieces_begin_with_a_picture() {
        let near = |piece: Piece, start: f64, length: f64| {
            (piece.start - start).abs() < 1e-5 && (piece.length - length).abs() < 1e-5
        };
        let mut session = video(10_000);
        session.set_in(1_010);
        session.set_out(5_000);
        session.add_cut(2_000, 3_000).unwrap();
        for _ in 0..2 {
            let pieces = session.pieces();
            assert_eq!(pieces.len(), 2);
            assert!(near(pieces[0], 1.0, 1.0), "{pieces:?}");
            assert!(near(pieces[1], 3.0, 2.0), "{pieces:?}");
            session.learn(Arc::new(steady(600, 60.0, 120)));
        }
        // Where a picture stands still there is nothing to wait for.
        let still = |at, lasts| Picture {
            at,
            lasts,
            is_whole: true,
        };
        let pictures = [still(0, 0), still(2 * SECOND, 0), still(5 * SECOND, SECOND)];
        let mut session = video(6_000);
        session.pictures = Pictures::new(pictures).map(Arc::new);
        session.set_in(3_000);
        session.set_out(5_500);
        assert!(
            near(session.pieces()[0], 3.0, 2.5),
            "{:?}",
            session.pieces()
        );
    }

    #[test]
    fn playing_goes_on_from_the_playhead() {
        let mut session = video(10_000);
        session.set_in(1_000);
        session.set_out(9_000);
        session.add_cut(4_000, 6_000).unwrap();
        let from = |ms| {
            let pieces = session.pieces_from(ms);
            let ms = |seconds: f64| (seconds * 1000.0).round() as u64;
            let pieces = pieces.iter().map(|at| (ms(at.start), ms(at.length)));
            pieces.collect::<Vec<_>>()
        };
        assert_eq!(from(0), [(1_000, 3_000), (6_000, 3_000)]);
        assert_eq!(from(3_500), [(3_500, 500), (6_000, 3_000)]);
        for within_the_cut in [4_000, 5_000, 6_000] {
            assert_eq!(from(within_the_cut), [(6_000, 3_000)]);
        }
        assert_eq!(from(8_990), [(8_983, 17)]);
        assert_eq!(from(9_000), []);
        assert_eq!(from(10_000), []);

        for (playhead, begins) in [(0, 0), (3_500, 3_500), (8_900, 8_900), (8_990, 1_000)] {
            session.set_playhead(playhead);
            assert_eq!(session.plays_from(), begins);
        }
    }

    #[test]
    fn a_copy_is_only_made_where_it_can_begin() {
        let (copy, accurate) = (TrimQualityMode::FastCopy, TrimQualityMode::Accurate);
        let mut session = video(10_000);
        let plan = |session: &TrimSession| {
            let plan = session.plan(false).unwrap();
            (plan.quality, plan.starts_ms)
        };
        assert_eq!(plan(&session), (copy, 0));
        // Nobody knows yet where it could begin.
        session.set_in(3_000);
        session.quality = Some(copy);
        assert_eq!(plan(&session), (accurate, 3_000));
        session.learn(Arc::new(steady(250, 25.0, 50)));
        assert_eq!(plan(&session), (copy, 2_000));
        session.add_cut(6_000, 7_000).unwrap();
        assert_eq!(plan(&session), (accurate, 3_000));
        session.undo();
        session.media.codec = "vp8".into();
        assert_eq!(plan(&session), (accurate, 3_000));
        session.media.codec = "vp9".into();
        session.output = RecordKind::Gif;
        assert_eq!(plan(&session), (accurate, 3_000));
    }

    #[test]
    fn without_being_asked_for_a_copy_has_to_be_exact() {
        let quality = |session: &TrimSession| session.plan(false).unwrap().quality;
        let (copy, accurate) = (TrimQualityMode::FastCopy, TrimQualityMode::Accurate);
        let mut session = video(10_000);
        session.learn(Arc::new(steady(250, 25.0, 50)));
        for (first, last, expected) in [
            (0, 10_000, copy),
            (4_000, 9_000, copy),
            (4_039, 9_000, copy),
            (3_999, 9_000, accurate),
            (4_040, 9_000, accurate),
        ] {
            session.reset();
            session.set_in(first);
            session.set_out(last);
            assert_eq!(quality(&session), expected, "{first} to {last}");
        }
        session.set_in(4_000);
        session.quality = Some(accurate);
        assert_eq!(quality(&session), accurate);
        session.quality = None;
        // Now some are stored before others that are shown sooner, which would come along.
        let mut pictures = steady(250, 25.0, 50);
        pictures.in_order = false;
        session.learn(Arc::new(pictures));
        assert_eq!(quality(&session), accurate);
        session.set_out(10_000);
        assert_eq!(quality(&session), copy);
        let at = |at| Picture {
            at,
            lasts: 0,
            is_whole: at == 0,
        };
        let in_order = |times: [u64; 3]| Pictures::new(times.map(at)).unwrap().in_order;
        assert!(in_order([0, 40, 80]) && !in_order([0, 80, 40]));
    }

    #[test]
    fn a_clip_is_only_replaced_by_the_same_kind_of_file() {
        let (copy, accurate) = (TrimQualityMode::FastCopy, TrimQualityMode::Accurate);
        let quality = |session: &TrimSession| session.plan(true).map(|plan| plan.quality);
        let mut session = video(10_000);
        assert!(quality(&session).is_err());
        session.mute_audio = true;
        assert_eq!(quality(&session), Ok(copy));
        session.set_in(3_000);
        assert_eq!(quality(&session), Ok(accurate));
        session.media.has_subtitles = true;
        assert!(quality(&session).unwrap_err().contains("subtitles"));
        session.media.container = Container::Matroska;
        session.media.codec = "vp8".into();
        assert!(quality(&session).unwrap_err().contains("still"));
        session.learn(Arc::new(steady(250, 25.0, 50)));
        assert_eq!(quality(&session), Ok(copy));
        session.quality = Some(accurate);
        assert!(quality(&session).is_err());
        session.quality = None;
        session.add_cut(6_000, 7_000).unwrap();
        assert!(quality(&session).is_err());
        session.undo();
        session.media.container = Container::Other;
        assert!(quality(&session).is_err());

        let mut gif = TrimSession::new(clip("/v/clip.gif", 3_000));
        assert!(quality(&gif).is_err());
        gif.gif_max_width = Some(480);
        assert_eq!(quality(&gif), Ok(accurate));
        gif.output = RecordKind::Video;
        assert!(quality(&gif).is_err());
    }

    #[test]
    fn a_gif_goes_no_faster_than_its_clip() {
        let mut session = video(5_000);
        assert_eq!(session.gif_rate(), 15.0);
        session.gif_fps = None;
        assert_eq!(session.gif_rate(), 50.0);
        session.media.fps = 10.0;
        assert_eq!(session.gif_rate(), 10.0);
        session.gif_fps = Some(24);
        assert_eq!(session.gif_rate(), 10.0);
        let mut gif = TrimSession::new(clip("/v/clip.gif", 3_000));
        assert_eq!(gif.gif_rate(), 15.0);
        gif.media.fps = 100.0;
        assert_eq!(gif.gif_rate(), 100.0);
    }

    #[test]
    fn an_export_is_named_after_the_clip() {
        let name = |name: &str| {
            let mut session = TrimSession::new(clip(&format!("/v/{name}"), 1_000));
            session.output = RecordKind::Gif;
            let path = session.default_output_path();
            assert_eq!(path.parent(), Some(std::path::Path::new("/v")));
            path.file_name().unwrap().to_string_lossy().into_owned()
        };
        assert_eq!(name("clip.mp4"), "clip-trimmed.gif");
        assert_eq!(name("clip-trimmed.mp4"), "clip-trimmed.gif");
        assert_eq!(name("clip-trimmed (12).mp4"), "clip-trimmed.gif");
        assert_eq!(name("clip (2).mp4"), "clip (2)-trimmed.gif");
        assert_eq!(name("clip (the end).mp4"), "clip (the end)-trimmed.gif");
        assert_eq!(name(".mp4"), ".mp4-trimmed.gif");
        assert!(name(&"é".repeat(124)).len() <= 255 - " (999)".len());
    }

    #[test]
    fn times_are_told_as_on_a_clock() {
        assert_eq!(TrimSession::format_timecode(0), "00:00.00");
        assert_eq!(TrimSession::format_timecode(65_010), "01:05.01");
        assert_eq!(TrimSession::format_timecode(3_661_090), "1:01:01.09");
        assert_eq!(TrimSession::px_to_ms(50.0, 200.0, 10_000), 2_500);
        assert_eq!(TrimSession::px_to_ms(500.0, 200.0, 10_000), 10_000);
        assert_eq!(TrimSession::px_to_ms(50.0, 0.0, 10_000), 0);
        assert!((TrimSession::ms_to_frac(2_500, 10_000) - 0.25).abs() < 1e-6);
    }
}
