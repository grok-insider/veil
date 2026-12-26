//! A clip that is open: what is seen of it, and the threads that find that out.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::mpsc::Receiver;
use std::thread;
use std::time::Instant;

use rune::{Pixels, Waker};
use veil_core::CaptureFrame;
use veil_core::trim::{MediaInfo, Pictures, TrimSession};
use veil_platform::programs::Stop;
use veil_platform::trim::{Player, Playing, filmstrip, index, picture_at, probe};

use super::{Tell, channel};
use crate::picture::pixels_of;

/// How many pictures of the clip are along the timeline.
const SLOTS: usize = 12;
/// Twice as big as each is there, for screens with small pixels.
const SLOT_SIZE: (u32, u32) = (142, 108);

/// Something that has been found out about a clip.
pub enum News {
    /// Where its pictures are.
    Learned(Result<Arc<Pictures>, String>),
    /// One of those along the timeline.
    Slot(usize, CaptureFrame),
    /// What is there at the playhead, or was a moment ago.
    Picture(Result<CaptureFrame, String>),
}

/// Where news about a clip come from. Whatever is still being found out is called off with it.
struct Source {
    news: Receiver<News>,
    tell: Tell<News>,
    stop: Stop,
}

impl Drop for Source {
    fn drop(&mut self) {
        self.stop.call_off();
    }
}

/// A file that may turn out to be a clip.
pub struct Opening {
    pub path: PathBuf,
    opened: Receiver<Result<MediaInfo, String>>,
    source: Source,
}

impl Opening {
    pub fn start(path: PathBuf, wake: &Waker) -> Self {
        let (tell_opened, opened) = channel(wake);
        let (tell, news) = channel(wake);
        let stop = Stop::default();
        thread::spawn({
            let (path, tell, stop) = (path.clone(), tell.clone(), stop.clone());
            move || match probe(&path, &stop) {
                Ok(media) => {
                    tell_opened.tell(Ok(media.clone()));
                    look_all_over(media, &tell, &stop);
                }
                Err(err) => tell_opened.tell(Err(err.to_string())),
            }
        });
        Self {
            path,
            opened,
            source: Source { news, tell, stop },
        }
    }

    /// What it is, or why it cannot be opened, once that is known.
    pub fn opened(&self) -> Option<Result<MediaInfo, String>> {
        self.opened.try_recv().ok()
    }

    pub fn clip(self, media: MediaInfo, room: (u32, u32)) -> Clip {
        let mut clip = Clip {
            session: TrimSession::new(media),
            stage: Pixels::new(),
            strip: vec![None; SLOTS],
            player: None,
            is_looking: false,
            seen: None,
            room,
            source: self.source,
        };
        clip.look();
        clip
    }
}

/// Find out where the pictures are, and then what is all along the timeline.
fn look_all_over(media: MediaInfo, tell: &Tell<News>, stop: &Stop) {
    let pictures = index(&media, stop).map(Arc::new);
    let mut session = TrimSession::new(media);
    if let Ok(pictures) = &pictures {
        session.learn(Arc::clone(pictures));
    }
    tell.tell(News::Learned(pictures.map_err(|err| err.to_string())));
    // They are only there to find the way, and it can be found without them.
    let _ = filmstrip(&session, SLOTS, SLOT_SIZE, stop, |slot, picture| {
        tell.tell(News::Slot(slot, picture));
    });
}

pub struct Clip {
    pub session: TrimSession,
    /// What is there at the playhead.
    pub stage: Pixels,
    /// What is all along the timeline, as far as it is known.
    pub strip: Vec<Option<Pixels>>,
    player: Option<Player>,
    /// Whether a picture is being looked for.
    is_looking: bool,
    /// Which moment was looked for last, and how big.
    seen: Option<(u64, (u32, u32))>,
    /// How big the place for the picture is.
    room: (u32, u32),
    source: Source,
}

impl Clip {
    /// Standing still, with everything already there.
    pub fn staged(
        session: TrimSession,
        stage: &CaptureFrame,
        strip: impl IntoIterator<Item = CaptureFrame>,
    ) -> Self {
        let wake: Waker = Arc::new(|| {});
        let (tell, news) = channel(&wake);
        Self {
            session,
            stage: pixels_of(stage),
            strip: strip
                .into_iter()
                .map(|picture| Some(pixels_of(&picture)))
                .collect(),
            player: None,
            // So that nothing else is ever looked for.
            is_looking: true,
            seen: None,
            room: (0, 0),
            source: Source {
                news,
                tell,
                stop: Stop::default(),
            },
        }
    }

    pub fn news(&self) -> Option<News> {
        self.source.news.try_recv().ok()
    }

    pub fn is_playing(&self) -> bool {
        self.player.is_some()
    }

    /// Whether everything there is to know of it is known, and what is at the playhead is seen.
    #[cfg(test)]
    pub fn is_complete(&self) -> bool {
        let is_known = self.session.pictures().is_some() && self.strip.iter().all(Option::is_some);
        is_known && !self.is_looking && self.seen == Some((self.session.playhead_ms, self.room))
    }

    /// Take in where the pictures are.
    pub fn learn(&mut self, pictures: Arc<Pictures>) {
        self.session.learn(pictures);
        if self.session.playhead_ms > 0 {
            // Until now that was a guess.
            self.seen = None;
        }
        self.look();
    }

    pub fn fill(&mut self, slot: usize, picture: &CaptureFrame) {
        if let Some(slot) = self.strip.get_mut(slot) {
            *slot = Some(pixels_of(picture));
        }
    }

    /// Show the picture that was looked for, and go on to the one that is wanted by now.
    pub fn found(&mut self, found: Result<CaptureFrame, String>) -> Result<(), String> {
        self.is_looking = false;
        let shown = found.map(|picture| {
            // Playing is further on already.
            if self.player.is_none() {
                self.show(&picture);
            }
        });
        self.look();
        shown
    }

    fn show(&mut self, picture: &CaptureFrame) {
        let bytes = picture.rgba.share();
        self.stage.set_shared(picture.width, picture.height, bytes);
    }

    pub fn make_room(&mut self, room: (u32, u32)) {
        self.room = room;
        self.look();
    }

    /// Have the picture at the playhead shown. Only one is looked for at a time: in the meantime
    /// the playhead may go anywhere, and then it is the last place that counts.
    fn look(&mut self) {
        let wanted = (self.session.playhead_ms, self.room);
        let has_room = self.room.0 > 0 && self.room.1 > 0;
        if self.is_looking || self.is_playing() || !has_room || self.seen == Some(wanted) {
            return;
        }
        self.is_looking = true;
        self.seen = Some(wanted);
        let (session, tell) = (self.session.clone(), self.source.tell.clone());
        let stop = self.source.stop.clone();
        let (ms, room) = wanted;
        thread::spawn(move || {
            let picture = picture_at(&session, ms, room, &stop);
            tell.tell(News::Picture(picture.map_err(|err| err.to_string())));
        });
    }

    pub fn go(&mut self, go: impl FnOnce(&mut TrimSession)) {
        self.player = None;
        go(&mut self.session);
        self.look();
    }

    pub fn edit(&mut self, edit: impl FnOnce(&mut TrimSession)) {
        edit(&mut self.session);
        if self.is_playing() {
            self.play();
        } else {
            self.look();
        }
    }

    pub fn play_or_pause(&mut self) {
        if self.is_playing() {
            self.pause();
        } else {
            self.play();
        }
    }

    fn play(&mut self) {
        self.session.set_playhead(self.session.plays_from());
        let tell = self.source.tell.clone();
        let wake = move || (tell.wake)();
        self.player = Some(Player::start(&self.session, self.room, wake));
    }

    pub fn pause(&mut self) {
        self.player = None;
        self.look();
    }

    /// Show what is due at `now`. Tells whether there was anything, and how it goes on. `None` when
    /// it is not being played.
    pub fn play_on(&mut self, now: Instant) -> Option<(bool, Playing)> {
        let player = self.player.as_mut()?;
        let played = player.take_due(now);
        let playing = player.state(now);
        let is_new = played.is_some();
        if let Some(played) = played {
            self.show(&played.picture);
            self.session.set_playhead(played.ms);
        }
        if matches!(playing, Playing::Over | Playing::Failed(_)) {
            self.pause();
        }
        Some((is_new, playing))
    }
}
