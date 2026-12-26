//! What the trimmer has ffmpeg do: find out what is in a clip, show its pictures one by one or as
//! they are played, and make a new file of what is kept of it.
//!
//! All of it gets to the pictures in the same way (`cut`), so what is seen is what comes out.

mod cut;
mod export;
mod pictures;
mod player;
mod probe;
#[cfg(test)]
mod samples;

use std::io;

use thiserror::Error;

use crate::programs::RunError;

pub use self::export::export;
pub use self::pictures::{filmstrip, picture_at};
pub use self::player::{Played, Player, Playing};
pub use self::probe::{index, probe};

#[derive(Debug, Error)]
pub enum TrimError {
    #[error("install ffmpeg to trim videos and GIFs")]
    NoFfmpeg,
    #[error("there is no picture in it")]
    NoPicture,
    #[error(transparent)]
    Program(RunError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

impl From<RunError> for TrimError {
    fn from(err: RunError) -> Self {
        match err {
            RunError::Missing(_) => Self::NoFfmpeg,
            err => Self::Program(err),
        }
    }
}
