//! How far a Matroska file goes, also while it is still being written.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Duration;

/// Elements that hold others. The rest are passed over, but for the ones read.
const HOLDERS: [u64; 3] = [SEGMENT, CLUSTER, BLOCK_GROUP];
const SEGMENT: u64 = 0x1853_8067;
const CLUSTER: u64 = 0x1F43_B675;
const BLOCK_GROUP: u64 = 0xA0;
/// The moment of a cluster, in milliseconds.
const CLUSTER_TIME: u64 = 0xE7;
/// A picture, or a piece of sound.
const BLOCKS: [u64; 2] = [0xA3, 0xA1];

/// What has been read of it until now.
#[derive(Debug, Default)]
pub(super) struct Written {
    at: u64,
    cluster: u64,
    pub newest: Option<Duration>,
    /// From here on only the first picture counts.
    until: Option<Duration>,
}

/// The moment of the last picture that belongs to a recording that was stopped at `length`: the
/// first one after that, as the one before it lasts until then. `None` when there is none.
pub(super) fn last_picture(path: &Path, length: Duration) -> Option<Duration> {
    let mut written = Written {
        // It is not known when Veil was gone by then.
        until: Some(length).filter(|length| !length.is_zero()),
        ..Written::default()
    };
    written.read_on(path).ok()?;
    written.newest
}

impl Written {
    /// Go on from where it got the last time.
    pub fn read_on(&mut self, path: &Path) -> io::Result<()> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        // The longest start of an element, and what is needed of the ones that are read.
        let mut start = [0; 12 + 8];
        while self.at < length {
            file.seek(SeekFrom::Start(self.at))?;
            let mut read = 0;
            while read < start.len() {
                match file.read(&mut start[read..])? {
                    0 => break,
                    more => read += more,
                }
            }
            let Some(element) = Element::of(&start[..read]) else {
                break;
            };
            let next = if HOLDERS.contains(&element.id) {
                self.at.checked_add(element.start)
            } else {
                let start = self.at.checked_add(element.start);
                start.and_then(|start| start.checked_add(element.size?))
            };
            // The rest of it is still to come.
            let Some(next) = next.filter(|next| *next <= length) else {
                break;
            };
            let content = start.get(element.start as usize..read).unwrap_or_default();
            if element.id == CLUSTER_TIME {
                let size = element.size.unwrap_or(0).min(8) as usize;
                let time = content.iter().take(size);
                self.cluster = time.fold(0, |time, byte| time << 8 | u64::from(*byte));
            } else if BLOCKS.contains(&element.id)
                && let Some((_, track)) = number(content, false)
                && let Some(&[high, low]) = content.get(track..track + 2)
            {
                let since = i64::from(i16::from_be_bytes([high, low]));
                let time = Duration::from_millis(self.cluster.saturating_add_signed(since));
                let is_after = |time: Duration| self.until.is_some_and(|until| time >= until);
                // They are not in the order in which they are shown.
                self.newest = match self.newest {
                    Some(first) if is_after(first) => Some(if is_after(time) {
                        first.min(time)
                    } else {
                        first
                    }),
                    newest => newest.max(Some(time)),
                };
            }
            self.at = next;
        }
        Ok(())
    }
}

/// How an element begins: what it is, how much of it that takes, and the size of what follows.
/// Without a size it ends with what holds it.
struct Element {
    id: u64,
    start: u64,
    size: Option<u64>,
}

impl Element {
    fn of(bytes: &[u8]) -> Option<Self> {
        let (id, id_length) = number(bytes, true)?;
        let (size, size_length) = number(bytes.get(id_length..)?, false)?;
        let unknown = (1 << (7 * size_length)) - 1;
        Some(Self {
            id,
            start: (id_length + size_length) as u64,
            size: (size != unknown).then_some(size),
        })
    }
}

/// A number and the bytes it takes, which is told by the first bit that is set. Names keep it.
fn number(bytes: &[u8], keep_mark: bool) -> Option<(u64, usize)> {
    let first = *bytes.first()?;
    let length = first.leading_zeros() as usize + 1;
    if length > 8 {
        return None;
    }
    let first = if keep_mark {
        u64::from(first)
    } else {
        u64::from(first) & ((1 << (8 - length)) - 1)
    };
    let rest = bytes.get(1..length)?.iter();
    let number = rest.fold(first, |number, byte| number << 8 | u64::from(*byte));
    Some((number, length))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An element with everything in it.
    fn element(id: u32, content: &[u8]) -> Vec<u8> {
        let id = id.to_be_bytes();
        let id = &id[id.iter().position(|byte| *byte != 0).unwrap()..];
        let size = (content.len() as u32 | 0x1000_0000).to_be_bytes();
        [id, &size, content].concat()
    }

    fn block(since: i16) -> Vec<u8> {
        let since = since.to_be_bytes();
        element(
            0xA3,
            &[&[0x81], &since[..], &[0x80, 1, 2, 3, 4, 5]].concat(),
        )
    }

    fn cluster(time: u16, blocks: &[i16]) -> Vec<u8> {
        let blocks = blocks.iter().flat_map(|since| block(*since));
        let time = element(0xE7, &time.to_be_bytes()).into_iter();
        element(CLUSTER as u32, &time.chain(blocks).collect::<Vec<_>>())
    }

    #[test]
    fn a_file_is_followed_as_it_grows() {
        let folder = std::env::temp_dir().join(format!("veil-written-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("growing.mkv");
        let mut written = Written::default();
        assert!(written.read_on(&path).is_err());

        // The size of the segment is not known until the end.
        let segment = [&[0x18, 0x53, 0x80, 0x67][..], &[0x01], &[0xFF; 7]].concat();
        let start = [
            element(0x1A45_DFA3, &[0; 31]),
            segment,
            element(0x1549_A966, &[7; 90]),
        ];
        let mut file = start.concat();
        std::fs::write(&path, &file).unwrap();
        written.read_on(&path).unwrap();
        assert_eq!(written.newest, None);

        file.extend(cluster(0, &[0, 17, 33]));
        std::fs::write(&path, &file).unwrap();
        written.read_on(&path).unwrap();
        assert_eq!(written.newest, Some(Duration::from_millis(33)));

        // Only a part of the next one has come.
        let whole = cluster(5000, &[0, 40, -20, 60]);
        file.extend(&whole[..whole.len() - 5]);
        std::fs::write(&path, &file).unwrap();
        written.read_on(&path).unwrap();
        assert_eq!(written.newest, Some(Duration::from_millis(5040)));
        file.extend(&whole[whole.len() - 5..]);
        std::fs::write(&path, &file).unwrap();
        written.read_on(&path).unwrap();
        assert_eq!(written.newest, Some(Duration::from_millis(5060)));
        assert_eq!(written.at, file.len() as u64);

        // Pictures come in the order in which they are encoded.
        let last = |length| last_picture(&path, Duration::from_millis(length));
        assert_eq!(last(0), Some(Duration::from_millis(5060)));
        assert_eq!(last(17), Some(Duration::from_millis(17)));
        assert_eq!(last(20), Some(Duration::from_millis(33)));
        assert_eq!(last(100), Some(Duration::from_millis(4980)));
        assert_eq!(last(5010), Some(Duration::from_millis(5040)));
        assert_eq!(last(9000), Some(Duration::from_millis(5060)));
        std::fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn nonsense_ends_it() {
        for bytes in [
            &[0][..],
            &[0xFF],
            &[0xA3, 0x01],
            &[0xA3, 0x81, 0x81],
            &[0xE7, 0x80],
        ] {
            if let Some(element) = Element::of(bytes) {
                assert!(element.start <= bytes.len() as u64, "{bytes:?}");
            }
        }
        assert_eq!(number(&[0x40, 0x02], false), Some((2, 2)));
        assert_eq!(number(&[0x1F, 0x43, 0xB6, 0x75], true), Some((CLUSTER, 4)));
        assert_eq!(number(&[0x40], false), None);
    }
}
