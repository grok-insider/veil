//! A clip being played: what is kept of it, one piece after the other, at its own speed. It has no
//! sound.

use std::collections::VecDeque;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use veil_core::CaptureFrame;
use veil_core::trim::{Piece, TrimSession};

use super::TrimError;
use super::pictures::{decode, piece_args, size_within};
use crate::ffmpeg::LIMIT;
use crate::programs::{Run, Stop};

/// Plays until it is over or dropped, which never waits for anything.
pub struct Player {
    shared: Arc<Shared>,
    stop: Stop,
    /// When the first picture was shown. It is put off whenever a picture comes too late, so that
    /// none is left out and it does not hurry afterwards.
    began: Option<Instant>,
    is_late: bool,
}

pub struct Played {
    pub picture: CaptureFrame,
    /// Where it is in the clip.
    pub ms: u64,
    /// When to show it.
    at: Duration,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Playing {
    /// There is something new to show after this.
    For(Duration),
    /// Whoever waits is told when the next picture is there.
    Waiting,
    Over,
    /// It could not go on, for this reason.
    Failed(String),
}

#[derive(Default)]
struct Shared {
    ahead: Mutex<Ahead>,
    taken: Condvar,
}

/// What has been decoded and not shown yet.
#[derive(Default)]
struct Ahead {
    pictures: VecDeque<Played>,
    /// How it ended, and how long it was.
    end: Option<(Result<(), String>, Duration)>,
}

impl Player {
    /// Begin at the playhead, with pictures no bigger than `most`. `on_news` is called when there
    /// is something to be taken again.
    pub fn start(
        session: &TrimSession,
        most: (u32, u32),
        on_news: impl Fn() + Send + 'static,
    ) -> Self {
        let player = Self {
            shared: Arc::default(),
            stop: Stop::default(),
            began: None,
            is_late: true,
        };
        let decoder = Decoder {
            session: session.clone(),
            size: size_within(&session.media, most),
            rate: rate(session.media.fps),
            played: 0,
            shared: Arc::clone(&player.shared),
            stop: player.stop.clone(),
            on_news,
        };
        thread::spawn(move || decoder.run());
        player
    }

    /// The picture to show at `now`, unless it is still the last one.
    pub fn take_due(&mut self, now: Instant) -> Option<Played> {
        let mut ahead = lock(&self.shared.ahead);
        let mut due = None;
        while let Some(next) = ahead.pictures.front() {
            let is_early = self.began.is_some_and(|began| now < began + next.at);
            if self.is_late && !is_early {
                self.began = now.checked_sub(next.at);
            }
            self.is_late = false;
            if is_early {
                break;
            }
            due = ahead.pictures.pop_front();
        }
        if ahead.pictures.is_empty() {
            self.is_late = true;
        }
        drop(ahead);
        self.shared.taken.notify_all();
        due
    }

    /// What there is to wait for, after `take_due`.
    pub fn state(&self, now: Instant) -> Playing {
        let ahead = lock(&self.shared.ahead);
        let until = |at| (self.began.unwrap_or(now) + at).saturating_duration_since(now);
        match (ahead.pictures.front(), &ahead.end) {
            (Some(next), _) => Playing::For(until(next.at)),
            (None, None) => Playing::Waiting,
            (None, Some((Err(reason), _))) => Playing::Failed(reason.clone()),
            (None, Some((Ok(()), length))) => match until(*length) {
                Duration::ZERO => Playing::Over,
                left => Playing::For(left),
            },
        }
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.stop.call_off();
        // Nobody can be between looking whether it has been called off and waiting.
        drop(lock(&self.shared.ahead));
        self.shared.taken.notify_all();
    }
}

/// As many pictures a second as the clip has, or an even part of them. No more are needed to see
/// where to cut.
fn rate(fps: f64) -> f64 {
    const ENOUGH: f64 = 30.0;
    fps / (fps / ENOUGH).ceil().max(1.0)
}

struct Decoder<N> {
    session: TrimSession,
    size: (u32, u32),
    rate: f64,
    /// How many pictures there have been.
    played: u32,
    shared: Arc<Shared>,
    stop: Stop,
    on_news: N,
}

impl<N: Fn()> Decoder<N> {
    fn run(mut self) {
        let mut pieces = self.session.pieces_from(self.session.playhead_ms);
        let end = loop {
            let before = self.played;
            let all = pieces.into_iter().try_for_each(|piece| self.play(piece));
            match all {
                Ok(()) if !self.session.looping => break Ok(()),
                Ok(()) if self.played > before => {}
                Ok(()) => break Err(TrimError::NoPicture.to_string()),
                Err(err) => break Err(err.to_string()),
            }
            pieces = self.session.pieces();
        };
        if !self.stop.is_called_off() {
            let length = self.at(self.played);
            lock(&self.shared.ahead).end = Some((end, length));
            (self.on_news)();
        }
    }

    /// When the picture with this number is shown.
    fn at(&self, number: u32) -> Duration {
        Duration::from_secs_f64(f64::from(number) / self.rate)
    }

    fn play(&mut self, piece: Piece) -> Result<(), TrimError> {
        let run = Run::new("ffmpeg")
            .args(piece_args(&self.session, piece, self.rate))
            .limit(LIMIT)
            .unless(&self.stop);
        let mut number = 0;
        decode(run, self.size, |picture| {
            let at = piece.start + f64::from(number) / self.rate;
            self.push(Played {
                picture,
                // The first whole one of the picture that is there.
                ms: (at * 1000.0 - 1e-6).ceil() as u64,
                at: self.at(self.played),
            });
            number += 1;
            self.played += 1;
        })?;
        Ok(())
    }

    /// Pass it on as soon as there is room for it.
    fn push(&self, played: Played) {
        /// How much of them there is at a time, in bytes and in pictures.
        const ROOM: usize = 32 << 20;
        const PICTURES: std::ops::RangeInclusive<usize> = 8..=24;
        let bytes = self.size.0 as usize * self.size.1 as usize * 4;
        let most = (ROOM / bytes.max(1)).clamp(*PICTURES.start(), *PICTURES.end());
        let has_room = |ahead: &mut Ahead| ahead.pictures.len() < most || self.stop.is_called_off();
        let ahead = lock(&self.shared.ahead);
        let mut ahead = self
            .shared
            .taken
            .wait_while(ahead, |ahead| !has_room(ahead))
            .unwrap_or_else(PoisonError::into_inner);
        let is_awaited = ahead.pictures.is_empty();
        ahead.pictures.push_back(played);
        drop(ahead);
        if is_awaited {
            (self.on_news)();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::super::samples::{GRAY, PICTURES, opened, shown};
    use super::*;
    use crate::ffmpeg::samples::Folder;

    const ALL: (u32, u32) = (1_000, 1_000);
    const LONG: Duration = Duration::from_secs(20);

    fn started(session: &TrimSession) -> (Player, mpsc::Receiver<()>) {
        let (tell, news) = mpsc::channel();
        let on_news = move || {
            let _ = tell.send(());
        };
        (Player::start(session, ALL, on_news), news)
    }

    /// Every picture until it is over, with its number, where it is in the clip and when it was
    /// due. Time goes on as `state` has it, and stands still while there is nothing to show.
    fn watched(session: &TrimSession, until: usize) -> (Vec<(u32, u64, Duration)>, Playing) {
        let (mut player, news) = started(session);
        let begin = Instant::now();
        let (mut now, mut watched) = (begin, Vec::new());
        loop {
            if let Some(Played { picture, ms, .. }) = player.take_due(now) {
                watched.push((shown(&picture), ms, now - begin));
            }
            match player.state(now) {
                _ if watched.len() == until => return (watched, Playing::Over),
                Playing::For(time) => now += time,
                Playing::Waiting => news.recv_timeout(LONG).unwrap(),
                ended => return (watched, ended),
            }
        }
    }

    #[test]
    fn it_plays_what_is_kept_at_its_own_speed() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let mut session = opened(&folder.clip("a.mp4"));
        session.looping = false;
        session.set_in(1_000);
        session.set_out(3_000);
        session.add_cut(1_400, 2_600).unwrap();
        session.set_playhead(1_200);
        let (watched, end) = watched(&session, usize::MAX);
        assert_eq!(end, Playing::Over);
        let numbers: Vec<_> = (30..35).chain(65..75).collect();
        assert_eq!(watched.iter().map(|one| one.0).collect::<Vec<_>>(), numbers);
        for (n, (number, ms, at)) in watched.iter().enumerate() {
            assert_eq!(*ms, u64::from(*number) * 40);
            let due = Duration::from_millis(40) * n as u32;
            assert!(at.abs_diff(due) < Duration::from_millis(1), "{n}: {at:?}");
        }
    }

    #[test]
    fn it_begins_again_when_it_is_over() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let mut session = opened(&folder.made("a.gif", &format!("{PICTURES} {GRAY}")));
        session.set_in(400);
        session.set_out(600);
        session.set_playhead(520);
        let (watched, _) = watched(&session, 9);
        let numbers: Vec<_> = watched.iter().map(|one| one.0).collect();
        assert_eq!(numbers, [13, 14, 10, 11, 12, 13, 14, 10, 11]);
    }

    #[test]
    fn where_nothing_moves_it_stands_still_for_as_long() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let mut session = opened(&folder.still_clip("still.mp4"));
        session.looping = false;
        session.set_in(1_960);
        session.set_out(5_080);
        let (watched, _) = watched(&session, usize::MAX);
        let numbers: Vec<_> = watched.iter().map(|one| one.0).collect();
        assert_eq!(numbers.len(), 78);
        assert_eq!((numbers[0], &numbers[76..]), (49, &[125, 126][..]));
        assert!(numbers[1..76].iter().all(|number| *number == 50));
    }

    #[test]
    fn it_does_not_hurry_after_a_wait() {
        let mut player = Player {
            shared: Arc::default(),
            stop: Stop::default(),
            began: None,
            is_late: true,
        };
        let shared = Arc::clone(&player.shared);
        let decoded = |numbers: std::ops::Range<u32>| {
            for number in numbers {
                lock(&shared.ahead).pictures.push_back(Played {
                    picture: CaptureFrame::blank(1, 1),
                    ms: number.into(),
                    at: Duration::from_millis(40) * number,
                });
            }
        };
        let begin = Instant::now();
        let mut at = |ms| {
            let now = begin + Duration::from_millis(ms);
            (player.take_due(now).map(|due| due.ms), player.state(now))
        };
        let soon = |ms| Playing::For(Duration::from_millis(ms));
        assert_eq!(at(0), (None, Playing::Waiting));
        decoded(0..4);
        assert_eq!(at(100), (Some(0), soon(40)));
        assert_eq!(at(110), (None, soon(30)));
        // Whoever shows them was held up, and catches up.
        assert_eq!(at(200), (Some(2), soon(20)));
        assert_eq!(at(220), (Some(3), Playing::Waiting));
        // This time it is the decoder, so everything after it is as much later.
        decoded(4..6);
        assert_eq!(at(1_000), (Some(4), soon(40)));
        lock(&shared.ahead).end = Some((Ok(()), Duration::from_millis(240)));
        assert_eq!(at(1_040), (Some(5), soon(40)));
        assert_eq!(at(1_080), (None, Playing::Over));
    }

    #[test]
    fn it_can_be_left_at_any_moment() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let session = opened(&folder.clip("a.mp4"));
        for wait in [0, 5, 60, 300] {
            let (player, _news) = started(&session);
            // By now it may be starting, decoding, or waiting for somebody to take a picture.
            thread::sleep(Duration::from_millis(wait));
            let shared = Arc::clone(&player.shared);
            let begin = Instant::now();
            drop(player);
            let took = begin.elapsed();
            assert!(took < Duration::from_millis(100), "{wait}: {took:?}");
            // The thread that decodes is over, and ffmpeg with it.
            while Arc::strong_count(&shared) > 1 {
                assert!(begin.elapsed() < LONG, "{wait}: it goes on");
                thread::sleep(Duration::from_millis(1));
            }
        }
    }

    #[test]
    fn what_cannot_be_played_says_why() {
        let Some(folder) = Folder::for_clips() else {
            return;
        };
        let path = folder.clip("a.mp4");
        let session = opened(&path);
        std::fs::remove_file(path).unwrap();
        let (watched, end) = watched(&session, usize::MAX);
        assert!(watched.is_empty());
        assert!(
            matches!(&end, Playing::Failed(reason) if reason.contains("No such file")),
            "{end:?}"
        );
    }

    #[test]
    fn no_more_pictures_are_played_than_can_be_seen() {
        assert_eq!(rate(25.0), 25.0);
        assert_eq!(rate(30.0), 30.0);
        assert_eq!(rate(60.0), 30.0);
        assert_eq!(rate(50.0), 25.0);
        assert_eq!(rate(144.0), 28.8);
        assert_eq!(rate(0.5), 0.5);
    }
}
