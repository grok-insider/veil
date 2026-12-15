use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimMediaKind {
    Video,
    Gif,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimExportFormat {
    Auto,
    Mp4,
    Gif,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrimQualityMode {
    FastCopy,
    Accurate,
}

#[derive(Debug, Clone, PartialEq)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub kind: TrimMediaKind,
    pub duration_ms: u64,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub frame_count: usize,
    pub has_audio: bool,
    pub codec: String,
    pub file_size_bytes: u64,
}

impl MediaInfo {
    pub fn frame_duration_ms(&self) -> u64 {
        if self.fps.is_finite() && self.fps > 0.0 {
            (1000.0 / self.fps).round().clamp(1.0, 10_000.0) as u64
        } else {
            33
        }
    }

    pub fn extension_for_kind(kind: TrimMediaKind) -> &'static str {
        match kind {
            TrimMediaKind::Video => "mp4",
            TrimMediaKind::Gif => "gif",
        }
    }
}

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

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrimSnapshot {
    in_ms: u64,
    out_ms: u64,
    cuts: Vec<CutSpan>,
}

const MAX_UNDO: usize = 64;

#[derive(Debug, Clone)]
pub struct TrimSession {
    pub media: MediaInfo,
    pub in_ms: u64,
    pub out_ms: u64,
    pub playhead_ms: u64,
    pub cuts: Vec<CutSpan>,
    pub selected_cut: Option<u64>,
    pub playing: bool,
    pub looping: bool,
    pub mute_audio: bool,
    pub export_format: TrimExportFormat,
    pub quality: TrimQualityMode,
    pub gif_fps: u32,
    pub gif_max_width: u32,
    next_cut_id: u64,
    undo_stack: Vec<TrimSnapshot>,
    redo_stack: Vec<TrimSnapshot>,
}

impl TrimSession {
    pub fn new(media: MediaInfo) -> Self {
        let out_ms = media.duration_ms;
        let quality = match media.kind {
            TrimMediaKind::Video => TrimQualityMode::FastCopy,
            TrimMediaKind::Gif => TrimQualityMode::Accurate,
        };
        Self {
            media,
            in_ms: 0,
            out_ms,
            playhead_ms: 0,
            cuts: Vec::new(),
            selected_cut: None,
            playing: false,
            looping: true,
            mute_audio: false,
            export_format: TrimExportFormat::Auto,
            quality,
            gif_fps: 15,
            gif_max_width: 0,
            next_cut_id: 1,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
        }
    }

    pub fn min_span_ms(&self) -> u64 {
        if self.media.duration_ms == 0 {
            0
        } else {
            self.media.duration_ms.clamp(1, 100)
        }
    }

    fn min_cut_ms(&self) -> u64 {
        let active_span = self.out_ms.saturating_sub(self.in_ms).max(1);
        self.min_span_ms()
            .max(self.media.frame_duration_ms())
            .min(active_span)
    }

    fn snapshot(&self) -> TrimSnapshot {
        TrimSnapshot {
            in_ms: self.in_ms,
            out_ms: self.out_ms,
            cuts: self.cuts.clone(),
        }
    }

    fn apply_snapshot(&mut self, snap: TrimSnapshot) {
        self.in_ms = snap.in_ms.min(self.media.duration_ms);
        self.out_ms = snap.out_ms.clamp(self.in_ms, self.media.duration_ms);
        self.cuts = snap.cuts;
        self.normalize_cuts();
        self.playhead_ms = self.playhead_ms.min(self.media.duration_ms);
    }

    pub fn begin_edit(&mut self) {
        let snap = self.snapshot();
        if self.undo_stack.last() == Some(&snap) {
            return;
        }
        if self.undo_stack.len() >= MAX_UNDO {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(snap);
        self.redo_stack.clear();
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        let cur = self.snapshot();
        self.redo_stack.push(cur);
        self.apply_snapshot(prev);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let cur = self.snapshot();
        self.undo_stack.push(cur);
        self.apply_snapshot(next);
        true
    }

    pub fn set_in(&mut self, ms: u64) {
        let target = self.clamp_in(ms);
        if target != self.in_ms {
            self.begin_edit();
            self.in_ms = target;
            self.normalize_cuts();
        }
    }

    pub fn set_in_live(&mut self, ms: u64) {
        let target = self.clamp_in(ms);
        if target != self.in_ms {
            self.in_ms = target;
            self.normalize_cuts();
        }
    }

    pub fn set_out(&mut self, ms: u64) {
        let target = self.clamp_out(ms);
        if target != self.out_ms {
            self.begin_edit();
            self.out_ms = target;
            self.normalize_cuts();
        }
    }

    pub fn set_out_live(&mut self, ms: u64) {
        let target = self.clamp_out(ms);
        if target != self.out_ms {
            self.out_ms = target;
            self.normalize_cuts();
        }
    }

    fn clamp_in(&self, ms: u64) -> u64 {
        let max_in = self.out_ms.saturating_sub(self.min_span_ms());
        ms.min(max_in)
    }

    fn clamp_out(&self, ms: u64) -> u64 {
        let min_out = (self.in_ms + self.min_span_ms()).min(self.media.duration_ms);
        ms.clamp(min_out, self.media.duration_ms)
    }

    pub fn set_playhead(&mut self, ms: u64) {
        self.playhead_ms = ms.min(self.media.duration_ms);
    }

    pub fn step_frames(&mut self, delta_frames: i32) {
        let delta_ms = i64::from(delta_frames) * self.media.frame_duration_ms() as i64;
        self.step_ms(delta_ms);
    }

    pub fn step_ms(&mut self, delta_ms: i64) {
        let cur = self.playhead_ms as i128;
        let next = (cur + i128::from(delta_ms))
            .clamp(0, i128::from(self.media.duration_ms)) as u64;
        self.playhead_ms = next;
    }

    pub fn advance_playback(&mut self, delta_ms: u64) -> u64 {
        if !self.playing || self.out_ms <= self.in_ms {
            return self.playhead_ms;
        }
        let mut next = if self.playhead_ms < self.in_ms || self.playhead_ms >= self.out_ms {
            self.in_ms.saturating_add(delta_ms)
        } else {
            self.playhead_ms.saturating_add(delta_ms)
        };
        next = self.skip_cuts_forward(next);
        if next >= self.out_ms {
            if self.looping {
                next = self.skip_cuts_forward(self.in_ms);
                if next >= self.out_ms {
                    next = self.in_ms;
                }
            } else {
                next = self.out_ms;
                self.playing = false;
            }
        }
        self.playhead_ms = next;
        next
    }

    fn skip_cuts_forward(&self, mut ms: u64) -> u64 {
        for cut in &self.cuts {
            if ms >= cut.start_ms && ms < cut.end_ms {
                ms = cut.end_ms;
            }
        }
        ms
    }

    pub fn add_cut_at_playhead(&mut self, width_ms: Option<u64>) -> Option<u64> {
        let span = self.out_ms.saturating_sub(self.in_ms);
        let min_span = self.min_span_ms();
        if span <= min_span {
            return None;
        }
        let width = width_ms
            .unwrap_or_else(|| (span / 5).clamp(250, 2_000))
            .max(1)
            .min(span.saturating_sub(min_span));
        if width == 0 {
            return None;
        }
        let half = width / 2;
        let anchor = self.playhead_ms.clamp(self.in_ms, self.out_ms);
        let mut start = anchor.saturating_sub(half).max(self.in_ms);
        let mut end = start.saturating_add(width);
        if end > self.out_ms {
            end = self.out_ms;
            start = end.saturating_sub(width).max(self.in_ms);
        }
        self.add_cut(start, end)
    }

    pub fn add_cut(&mut self, start_ms: u64, end_ms: u64) -> Option<u64> {
        let min_span = self.min_span_ms();
        let s = start_ms.clamp(self.in_ms, self.out_ms);
        let e = end_ms.clamp(self.in_ms, self.out_ms);
        if e <= s {
            return None;
        }
        let mut candidate = self.cuts.clone();
        let id = self.next_cut_id;
        candidate.push(CutSpan {
            id,
            start_ms: s,
            end_ms: e,
        });
        let merged = merge_cuts(candidate, self.in_ms, self.out_ms);
        let kept = compute_kept_segments(self.in_ms, self.out_ms, &merged);
        let kept_total: u64 = kept.iter().map(TrimRange::duration_ms).sum();
        if kept_total < min_span {
            return None;
        }
        self.begin_edit();
        self.next_cut_id += 1;
        self.cuts = merged;
        if self.cuts.iter().any(|c| c.id == id) {
            self.selected_cut = Some(id);
        } else {
            self.selected_cut = self
                .cuts
                .iter()
                .find(|c| c.start_ms <= s && c.end_ms >= e)
                .map(|c| c.id);
        }
        Some(id)
    }

    pub fn remove_cut(&mut self, id: u64) -> bool {
        let Some(pos) = self.cuts.iter().position(|c| c.id == id) else {
            return false;
        };
        self.begin_edit();
        self.cuts.remove(pos);
        if self.selected_cut == Some(id) {
            self.selected_cut = None;
        }
        true
    }

    pub fn clear_cuts(&mut self) {
        if self.cuts.is_empty() {
            return;
        }
        self.begin_edit();
        self.cuts.clear();
        self.selected_cut = None;
    }

    pub fn reset(&mut self) {
        if self.in_ms == 0
            && self.out_ms == self.media.duration_ms
            && self.cuts.is_empty()
        {
            return;
        }
        self.begin_edit();
        self.in_ms = 0;
        self.out_ms = self.media.duration_ms;
        self.cuts.clear();
        self.selected_cut = None;
        self.playhead_ms = 0;
    }

    pub fn has_timeline_edits(&self) -> bool {
        self.in_ms > 0 || self.out_ms < self.media.duration_ms || !self.cuts.is_empty()
    }

    pub fn is_modified(&self) -> bool {
        self.has_timeline_edits()
            || self.mute_audio
            || self.resolved_output_format() != self.media.kind
            || self.gif_max_width != 0
    }

    pub fn kept_segments(&self) -> Vec<TrimRange> {
        compute_kept_segments(self.in_ms, self.out_ms, &self.cuts)
    }

    pub fn kept_duration_ms(&self) -> u64 {
        self.kept_segments().iter().map(TrimRange::duration_ms).sum()
    }

    pub fn removed_duration_ms(&self) -> u64 {
        self.media
            .duration_ms
            .saturating_sub(self.kept_duration_ms())
    }

    pub fn resolved_output_format(&self) -> TrimMediaKind {
        match self.export_format {
            TrimExportFormat::Auto => self.media.kind,
            TrimExportFormat::Mp4 => TrimMediaKind::Video,
            TrimExportFormat::Gif => TrimMediaKind::Gif,
        }
    }

    pub fn set_export_format(&mut self, fmt: TrimExportFormat) {
        self.export_format = fmt;
        if self.resolved_output_format() == TrimMediaKind::Gif {
            self.quality = TrimQualityMode::Accurate;
        }
    }

    pub fn set_gif_fps(&mut self, fps: u32) {
        self.gif_fps = fps.clamp(1, 60);
    }

    pub fn set_gif_max_width(&mut self, width: u32) {
        self.gif_max_width = if width == 0 { 0 } else { width.clamp(160, 3840) };
    }

    pub fn set_cut_start_live(&mut self, id: u64, start_ms: u64) -> Option<u64> {
        let min_cut = self.min_cut_ms();
        let min_kept = self.min_span_ms();
        let in_ms = self.in_ms;
        let out_ms = self.out_ms;
        let idx = self.cuts.iter().position(|c| c.id == id)?;
        let cur_end = self.cuts[idx].end_ms;
        let max_start = cur_end.saturating_sub(min_cut).max(in_ms);
        let new_start = start_ms.clamp(in_ms, max_start);
        if self.cuts[idx].start_ms != new_start {
            let mut trial = self.cuts.clone();
            trial[idx].start_ms = new_start;
            let merged = merge_cuts(trial, in_ms, out_ms);
            let kept: u64 = compute_kept_segments(in_ms, out_ms, &merged)
                .iter()
                .map(TrimRange::duration_ms)
                .sum();
            if kept < min_kept {
                return None;
            }
            self.cuts[idx].start_ms = new_start;
        }
        Some(self.cuts[idx].start_ms)
    }

    pub fn set_cut_end_live(&mut self, id: u64, end_ms: u64) -> Option<u64> {
        let min_cut = self.min_cut_ms();
        let min_kept = self.min_span_ms();
        let in_ms = self.in_ms;
        let out_ms = self.out_ms;
        let idx = self.cuts.iter().position(|c| c.id == id)?;
        let cur_start = self.cuts[idx].start_ms;
        let min_end = cur_start.saturating_add(min_cut).min(out_ms);
        let new_end = end_ms.clamp(min_end, out_ms);
        if self.cuts[idx].end_ms != new_end {
            let mut trial = self.cuts.clone();
            trial[idx].end_ms = new_end;
            let merged = merge_cuts(trial, in_ms, out_ms);
            let kept: u64 = compute_kept_segments(in_ms, out_ms, &merged)
                .iter()
                .map(TrimRange::duration_ms)
                .sum();
            if kept < min_kept {
                return None;
            }
            self.cuts[idx].end_ms = new_end;
        }
        Some(self.cuts[idx].end_ms)
    }

    pub fn move_cut_live(&mut self, id: u64, new_start_ms: u64) -> Option<(u64, u64)> {
        let in_ms = self.in_ms;
        let out_ms = self.out_ms;
        let cut = self.cuts.iter_mut().find(|c| c.id == id)?;
        let width = cut.duration_ms();
        let max_start = out_ms.saturating_sub(width).max(in_ms);
        let start = new_start_ms.clamp(in_ms, max_start);
        let end = (start + width).min(out_ms);
        cut.start_ms = start;
        cut.end_ms = end;
        Some((start, end))
    }

    pub fn finish_cut_edit(&mut self) {
        self.normalize_cuts();
        if let Some(sel) = self.selected_cut
            && !self.cuts.iter().any(|c| c.id == sel)
        {
            self.selected_cut = None;
        }
    }

    fn normalize_cuts(&mut self) {
        self.cuts = merge_cuts(std::mem::take(&mut self.cuts), self.in_ms, self.out_ms);
        if let Some(sel) = self.selected_cut
            && !self.cuts.iter().any(|c| c.id == sel)
        {
            self.selected_cut = None;
        }
    }

    pub fn default_output_path(&self) -> PathBuf {
        let ext = MediaInfo::extension_for_kind(self.resolved_output_format());
        let parent = self
            .media
            .path
            .parent()
            .filter(|p| !p.as_os_str().is_empty());
        let stem = self
            .media
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("recording");
        let base = stem.strip_suffix("-trimmed").unwrap_or(stem);
        let file_name = format!("{base}-trimmed.{ext}");
        match parent {
            Some(dir) => dir.join(file_name),
            None => PathBuf::from(file_name),
        }
    }

    pub fn px_to_ms(x_px: f32, track_x: f32, track_w: f32, duration_ms: u64) -> u64 {
        if track_w <= 0.0 || duration_ms == 0 {
            return 0;
        }
        let t = ((x_px - track_x) / track_w).clamp(0.0, 1.0);
        (f64::from(t) * duration_ms as f64).round() as u64
    }

    pub fn ms_to_frac(ms: u64, duration_ms: u64) -> f32 {
        if duration_ms == 0 {
            return 0.0;
        }
        (ms as f64 / duration_ms as f64).clamp(0.0, 1.0) as f32
    }

    pub fn format_timecode(ms: u64) -> String {
        let total_centis = ms / 10;
        let centis = total_centis % 100;
        let total_secs = total_centis / 100;
        let secs = total_secs % 60;
        let total_mins = total_secs / 60;
        let mins = total_mins % 60;
        let hours = total_mins / 60;
        if hours > 0 {
            format!("{hours}:{mins:02}:{secs:02}.{centis:02}")
        } else {
            format!("{mins:02}:{secs:02}.{centis:02}")
        }
    }
}

fn merge_cuts(mut cuts: Vec<CutSpan>, in_ms: u64, out_ms: u64) -> Vec<CutSpan> {
    cuts.retain_mut(|c| {
        c.start_ms = c.start_ms.clamp(in_ms, out_ms);
        c.end_ms = c.end_ms.clamp(in_ms, out_ms);
        c.end_ms > c.start_ms
    });
    cuts.sort_by_key(|c| (c.start_ms, c.end_ms));
    let mut merged: Vec<CutSpan> = Vec::with_capacity(cuts.len());
    for cut in cuts {
        if let Some(last) = merged.last_mut()
            && cut.start_ms <= last.end_ms
        {
            last.end_ms = last.end_ms.max(cut.end_ms);
            continue;
        }
        merged.push(cut);
    }
    merged
}

fn compute_kept_segments(in_ms: u64, out_ms: u64, cuts: &[CutSpan]) -> Vec<TrimRange> {
    if out_ms <= in_ms {
        return Vec::new();
    }
    let mut segments = Vec::new();
    let mut cursor = in_ms;
    for cut in cuts {
        if cut.end_ms <= cursor || cut.start_ms >= out_ms {
            continue;
        }
        if cut.start_ms > cursor {
            segments.push(TrimRange {
                start_ms: cursor,
                end_ms: cut.start_ms.min(out_ms),
            });
        }
        cursor = cursor.max(cut.end_ms);
    }
    if cursor < out_ms {
        segments.push(TrimRange {
            start_ms: cursor,
            end_ms: out_ms,
        });
    }
    segments
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_video(duration_ms: u64) -> MediaInfo {
        MediaInfo {
            path: PathBuf::from("/tmp/demo-capture.mp4"),
            kind: TrimMediaKind::Video,
            duration_ms,
            width: 1920,
            height: 1080,
            fps: 60.0,
            frame_count: ((duration_ms as f64 / 1000.0) * 60.0).round() as usize,
            has_audio: true,
            codec: "h264".into(),
            file_size_bytes: 2_400_000,
        }
    }

    fn sample_gif(duration_ms: u64) -> MediaInfo {
        MediaInfo {
            path: PathBuf::from("/tmp/clip.gif"),
            kind: TrimMediaKind::Gif,
            duration_ms,
            width: 800,
            height: 600,
            fps: 15.0,
            frame_count: ((duration_ms as f64 / 1000.0) * 15.0).round() as usize,
            has_audio: false,
            codec: "gif".into(),
            file_size_bytes: 512_000,
        }
    }

    #[test]
    fn in_out_bounds_and_undo_redo() {
        let mut s = TrimSession::new(sample_video(10_000));
        s.set_in(2_000);
        s.set_out(8_000);
        assert_eq!(s.kept_duration_ms(), 6_000);
        assert_eq!(s.removed_duration_ms(), 4_000);

        s.set_in(9_000);
        assert_eq!(s.in_ms, 8_000 - s.min_span_ms());
        assert_eq!(s.kept_duration_ms(), s.min_span_ms());

        assert!(s.undo());
        assert_eq!(s.in_ms, 2_000);
        assert!(s.redo());
        assert_eq!(s.in_ms, 8_000 - s.min_span_ms());

        s.reset();
        assert_eq!(s.in_ms, 0);
        assert_eq!(s.out_ms, 10_000);
        assert!(!s.has_timeline_edits());
    }

    #[test]
    fn middle_cuts_merge_split_segments_and_skip_playback() {
        let mut s = TrimSession::new(sample_video(10_000));
        s.set_in(1_000);
        s.set_out(9_000);
        let c1 = s.add_cut(3_000, 4_000).unwrap();
        let _c2 = s.add_cut(3_500, 5_000).unwrap();
        assert_eq!(s.cuts.len(), 1);
        assert_eq!(s.cuts[0].start_ms, 3_000);
        assert_eq!(s.cuts[0].end_ms, 5_000);

        let _c3 = s.add_cut(6_500, 7_500).unwrap();
        let segs = s.kept_segments();
        assert_eq!(
            segs,
            vec![
                TrimRange { start_ms: 1_000, end_ms: 3_000 },
                TrimRange { start_ms: 5_000, end_ms: 6_500 },
                TrimRange { start_ms: 7_500, end_ms: 9_000 },
            ]
        );
        assert_eq!(s.kept_duration_ms(), 5_000);

        s.playing = true;
        s.set_playhead(2_980);
        let next = s.advance_playback(40);
        assert_eq!(next, 5_000);

        assert!(s.remove_cut(c1));
        assert_eq!(s.cuts.len(), 1);
    }

    #[test]
    fn format_timecode_and_output_paths() {
        assert_eq!(TrimSession::format_timecode(0), "00:00.00");
        assert_eq!(TrimSession::format_timecode(4_250), "00:04.25");
        assert_eq!(TrimSession::format_timecode(65_010), "01:05.01");
        assert_eq!(TrimSession::format_timecode(3_661_090), "1:01:01.09");

        let mut vid = TrimSession::new(sample_video(5_000));
        assert_eq!(vid.resolved_output_format(), TrimMediaKind::Video);
        assert_eq!(
            vid.default_output_path(),
            PathBuf::from("/tmp/demo-capture-trimmed.mp4")
        );
        vid.set_export_format(TrimExportFormat::Gif);
        assert_eq!(vid.resolved_output_format(), TrimMediaKind::Gif);
        assert_eq!(
            vid.default_output_path(),
            PathBuf::from("/tmp/demo-capture-trimmed.gif")
        );

        let gif = TrimSession::new(sample_gif(3_000));
        assert_eq!(gif.resolved_output_format(), TrimMediaKind::Gif);
        assert_eq!(gif.default_output_path(), PathBuf::from("/tmp/clip-trimmed.gif"));
    }

    #[test]
    fn px_ms_mapping_and_frame_step() {
        assert_eq!(TrimSession::px_to_ms(150.0, 100.0, 200.0, 10_000), 2_500);
        assert!((TrimSession::ms_to_frac(2_500, 10_000) - 0.25).abs() < 1e-6);

        let mut s = TrimSession::new(sample_gif(2_000));
        assert_eq!(s.media.frame_duration_ms(), 67);
        s.step_frames(2);
        assert_eq!(s.playhead_ms, 134);
        s.step_frames(-5);
        assert_eq!(s.playhead_ms, 0);
    }

    #[test]
    fn cut_resize_move_merge_and_undo_work() {
        let mut s = TrimSession::new(sample_video(10_000));
        s.set_in(1_000);
        s.set_out(9_000);
        let c1 = s.add_cut(2_000, 3_500).unwrap();
        let c2 = s.add_cut(6_000, 7_000).unwrap();
        assert_eq!(s.selected_cut, Some(c2));

        // Resize left & right edges of c1.
        s.begin_edit();
        assert_eq!(s.set_cut_start_live(c1, 500), Some(1_000)); // clamped to in_ms
        assert_eq!(s.set_cut_end_live(c1, 4_000), Some(4_000));
        s.finish_cut_edit();
        assert_eq!(s.cuts[0].start_ms, 1_000);
        assert_eq!(s.cuts[0].end_ms, 4_000);

        // Move c1 preserving exact 3000ms width and clamping inside [1_000, 9_000].
        s.begin_edit();
        assert_eq!(s.move_cut_live(c1, 8_000), Some((6_000, 9_000)));
        s.finish_cut_edit(); // Overlaps c2 (6_000..7_000), merges cleanly into 6_000..9_000.
        assert_eq!(s.cuts.len(), 1);
        assert_eq!(s.cuts[0].start_ms, 6_000);
        assert_eq!(s.cuts[0].end_ms, 9_000);

        // Undo restores separate cuts prior to move.
        assert!(s.undo());
        assert_eq!(s.cuts.len(), 2);
        assert_eq!(s.cuts[0].start_ms, 1_000);
        assert_eq!(s.cuts[0].end_ms, 4_000);
    }
}
