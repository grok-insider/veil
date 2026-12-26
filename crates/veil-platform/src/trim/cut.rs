//! How ffmpeg gets to exactly the pictures and the sound of a piece of a clip.
//!
//! It is told where to begin to read, which is at a whole picture before the piece, and filters
//! throw away what comes before it. Clips do not always have their pictures at regular times, so
//! each piece is turned into a steady stream first: whatever is there at each moment, for as long
//! as the piece lasts.

use std::ffi::OsString;

use veil_core::trim::{Container, MediaInfo, Piece, TrimSession};

/// Leaves the times as they are in the file. Where they begin would otherwise depend on what is
/// taken from it.
pub(super) const ITS_OWN_TIMES: &str = "-copyts";

/// Has ffmpeg read the clip from where nothing is missing of what begins at `start`.
pub(super) fn input(session: &TrimSession, start: f64) -> Vec<OsString> {
    // Enough to play a big clip. Left to itself it has one for every processor, and each of them
    // holds on to a few pictures.
    let mut args = ["-threads", "4"].map(OsString::from).to_vec();
    if let Some(from) = read_from(session, start) {
        // It would throw away a picture that is there at that moment, but began before.
        let from = format!("{from:.6}");
        args.extend(["-noaccurate_seek", "-ss", &from].map(OsString::from));
    }
    args.extend(["-i".into(), session.media.path.clone().into()]);
    args
}

fn read_from(session: &TrimSession, start: f64) -> Option<f64> {
    /// Without knowing where the whole pictures are, there is one in this many seconds.
    const FAR_ENOUGH: f64 = 10.0;
    match session.media.container {
        // Every picture may have been made out of all before it.
        Container::Gif => None,
        Container::Mp4 | Container::Mov | Container::WebM | Container::Matroska => Some(start),
        // Others only get somewhere near.
        Container::Other => {
            let pictures = session.pictures();
            let whole = pictures.and_then(|pictures| pictures.whole_by((start * 1000.0) as u64));
            Some(
                whole
                    .map_or(start - FAR_ENOUGH, |whole| whole - 1.0)
                    .max(0.0),
            )
        }
    }
}

/// Where to have ffmpeg begin to read for it to begin with the whole picture at `whole`.
pub(super) fn aim_at(media: &MediaInfo, whole: f64) -> f64 {
    /// It goes this much further back, to be sure not to miss any, in files that are searched by
    /// when a picture is needed rather than by when it is shown.
    const FURTHER_BACK: f64 = 3.0 / 23.0;
    match media.container {
        Container::WebM | Container::Matroska if media.is_reordered => whole + FURTHER_BACK,
        _ => whole,
    }
}

/// The filters that make `rate` pictures a second of `piece`, out of the input with this number.
pub(super) fn pictures(media: &MediaInfo, input: usize, piece: Piece, rate: f64) -> String {
    let (start, length) = (media.begins + piece.start, piece.length);
    // The last picture is held when the clip ends before the piece.
    format!(
        "[{input}:V:0]fps={rate:.6}:start_time={start:.6},setpts=PTS-STARTPTS,\
         tpad=stop=-1:stop_mode=clone,trim=duration={length:.6}"
    )
}

/// The same for one of its sound tracks, in step with the pictures even when it begins later.
fn sound(media: &MediaInfo, input: usize, track: usize, piece: Piece) -> String {
    let (start, length) = (media.begins + piece.start, piece.length);
    format!(
        "[{input}:a:{track}]atrim=start={start:.6}:duration={length:.6},\
         asetpts=PTS-({start:.6})/TB,aresample=async=1:first_pts=0"
    )
}

/// All that is kept of a clip, one piece after the other.
pub(super) struct Kept {
    /// What goes before the filters.
    pub inputs: Vec<OsString>,
    /// How many times the clip is read.
    pub count: usize,
    /// The filters, whose pictures come out of `[kept]` and the sound of `[sound0]` and so on.
    pub graph: String,
}

impl Kept {
    /// With this many pictures a second and sound tracks.
    pub fn of(session: &TrimSession, rate: f64, tracks: usize) -> Self {
        let (media, pieces) = (&session.media, session.pieces());
        let (mut graph, mut every) = (String::new(), String::new());
        for (n, &piece) in pieces.iter().enumerate() {
            graph += &format!("{}[p{n}];", pictures(media, n, piece, rate));
            every += &format!("[p{n}]");
            for track in 0..tracks {
                graph += &format!("{}[s{n}t{track}];", sound(media, n, track, piece));
                every += &format!("[s{n}t{track}]");
            }
        }
        let count = pieces.len();
        graph += &format!("{every}concat=n={count}:v=1:a={tracks}[kept]");
        for track in 0..tracks {
            graph += &format!("[sound{track}]");
        }
        let inputs = pieces.iter().flat_map(|piece| input(session, piece.start));
        Self {
            inputs: inputs.collect(),
            count,
            graph,
        }
    }
}
