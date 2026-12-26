//! A file being made of what is kept of a clip.

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use rune::Waker;
use veil_core::trim::{Plan, TrimSession};
use veil_export::{claim_name, give_back_name};
use veil_platform::programs::Stop;
use veil_platform::trim::export;

use super::channel;

/// It goes on whatever becomes of the clip in the window, until it is over or given up.
pub struct Export {
    news: Receiver<News>,
    stop: Stop,
    /// How much of it is done, from 0 to 1.
    pub part: f32,
    /// The clip whose place it is going to take.
    pub replaced: Option<PathBuf>,
}

enum News {
    Part(f32),
    Ended(Ended),
}

/// What came of it.
pub enum Ended {
    Saved(PathBuf),
    Replaced(PathBuf),
    Cancelled,
    Failed(String),
}

impl Export {
    pub fn start(session: TrimSession, plan: Plan, wake: &Waker) -> Self {
        let (tell, news) = channel(wake);
        let stop = Stop::default();
        let replaced = plan.replaces.then(|| session.media.path.clone());
        thread::spawn({
            let stop = stop.clone();
            move || {
                let mut progress = |part| tell.tell(News::Part(part));
                let ended = match make(&session, plan, &stop, &mut progress) {
                    Ok(ended) => ended,
                    Err(_) if stop.is_called_off() => Ended::Cancelled,
                    Err(reason) => Ended::Failed(reason),
                };
                tell.tell(News::Ended(ended));
            }
        });
        Self {
            news,
            stop,
            part: 0.0,
            replaced,
        }
    }

    /// Standing still at `part`.
    pub fn staged(part: f32) -> Self {
        Self {
            news: mpsc::channel().1,
            stop: Stop::default(),
            part,
            replaced: None,
        }
    }

    /// Whether the clip at `path` is about to go.
    pub fn is_about_to_replace(&self, path: &Path) -> bool {
        self.part == 1.0 && self.replaced.as_deref() == Some(path)
    }

    /// Take in how far it is, and what came of it once it is over.
    pub fn hear(&mut self) -> Option<Ended> {
        self.news.try_iter().find_map(|news| match news {
            News::Part(part) => {
                self.part = part;
                None
            }
            News::Ended(ended) => Some(ended),
        })
    }

    pub fn cancel(&self) {
        self.stop.call_off();
    }

    /// Cancel it, and see that nothing is left of it.
    pub fn give_up(self) {
        /// It takes a moment. More than this would be somebody waiting for a window to go away.
        const LIMIT: Duration = Duration::from_secs(2);
        self.cancel();
        let end = Instant::now() + LIMIT;
        let left = || end.saturating_duration_since(Instant::now());
        while let Ok(News::Part(_)) = self.news.recv_timeout(left()) {}
    }
}

fn make(
    session: &TrimSession,
    plan: Plan,
    stop: &Stop,
    progress: &mut dyn FnMut(f32),
) -> Result<Ended, String> {
    let mut make_at =
        |path: &Path| export(session, plan, path, stop, progress).map_err(|err| err.to_string());
    if plan.replaces {
        let path = session.media.path.clone();
        make_at(&path)?;
        return Ok(Ended::Replaced(path));
    }
    let path = claim_name(&session.default_output_path()).map_err(|err| err.to_string())?;
    make_at(&path).inspect_err(|_| give_back_name(&path))?;
    Ok(Ended::Saved(path))
}
