//! Results that took long, kept for as long as they stay true.

use std::sync::Arc;

use veil_core::{Annotation, CaptureFrame, Document, ImageTransform, PhysicalRect};

use crate::area::{Area, Stamp};
use crate::blend::Marker;
use crate::redact::Cover;

/// What decides how a result looks. The same key stands for the same pixels.
#[derive(PartialEq)]
pub(crate) enum Key {
    /// A text or a badge: how it would be drawn at the origin, with `unit` pixels to a point, and
    /// which part of it when not all of it was drawn.
    Writing {
        annotation: Annotation,
        unit: f32,
        part: Option<Area>,
    },
    /// A picture in another size, and which part of it.
    Scaled {
        frame: Arc<CaptureFrame>,
        width: u32,
        height: u32,
        part: Area,
    },
    /// Some pixels, or what a step makes of those below it.
    Below {
        capture: Capture,
        /// Which pixels.
        reads: Vec<Area>,
        /// Those that change these pixels, and the step itself.
        steps: Vec<Look>,
    },
}

/// What there is before any step is taken.
#[derive(Clone, PartialEq)]
pub(crate) struct Capture {
    source: Arc<CaptureFrame>,
    /// How it is turned and cut. With a single region that is not turned, every pixel is at its
    /// own place, wherever the region ends.
    cut: Option<(ImageTransform, Vec<PhysicalRect>)>,
    unit: f32,
}

impl Capture {
    pub fn of(doc: &Document) -> Self {
        let crops = doc.all_crops();
        let plain = crops.len() == 1 && doc.transform.is_identity();
        Self {
            source: Arc::clone(&doc.source),
            cut: (!plain).then_some((doc.transform, crops)),
            unit: doc.px_per_pt,
        }
    }
}

/// A step as far as it shows.
#[derive(PartialEq)]
pub(crate) struct Look {
    pub layers: Vec<(Annotation, f32)>,
    pub changes: Vec<Area>,
    pub reads: Vec<Area>,
}

#[derive(Clone)]
pub(crate) enum Found {
    Stamp(Arc<Stamp>),
    Cover(Cover),
    Marker(Marker),
}

impl Found {
    fn bytes(&self) -> usize {
        match self {
            Self::Stamp(stamp) => stamp.pixels.len() * 4,
            Self::Cover(_) | Self::Marker(_) => 0,
        }
    }
}

struct Entry {
    key: Key,
    result: Found,
    /// When it was last asked for.
    asked: u64,
}

impl Entry {
    /// With something for the key, which also keeps them few enough to look through.
    fn bytes(&self) -> usize {
        self.result.bytes() + 64 * 1024
    }
}

#[derive(Default)]
pub(crate) struct Kept {
    entries: Vec<Entry>,
    clock: u64,
    /// When the drawing began that is going on.
    began: u64,
}

impl Kept {
    /// Two layers as large as a 4K screen.
    const ROOM: usize = 72 * 1024 * 1024;

    /// A drawing begins. What it asks for is kept until it is over, however large it is: a picture
    /// is drawn in many pieces, and each of them may need it.
    pub fn begin(&mut self) {
        self.began = self.clock + 1;
    }

    /// The drawing is over. For the next one there is room for as much as the capture takes, which
    /// has `source` bytes, or for a few layers when that is small.
    pub fn end(&mut self, source: usize) {
        self.began = self.clock + 1;
        self.make_room(Self::ROOM.max(source));
    }

    pub fn get(&mut self, key: &Key) -> Option<Found> {
        self.clock += 1;
        let entry = self.entries.iter_mut().find(|entry| entry.key == *key)?;
        entry.asked = self.clock;
        Some(entry.result.clone())
    }

    /// Whether `bytes` more fit in beside all that the drawing has asked for that is going on.
    pub fn has_room(&self, bytes: usize) -> bool {
        let needed = self.entries.iter().filter(|kept| kept.asked >= self.began);
        needed.map(Entry::bytes).sum::<usize>() + bytes <= Self::ROOM
    }

    /// Keeps `result`, and lets go of others when there is no room for all.
    pub fn put(&mut self, key: Key, result: Found) {
        self.clock += 1;
        self.entries.push(Entry {
            key,
            result,
            asked: self.clock,
        });
        self.make_room(Self::ROOM);
    }

    /// Lets go of what was not asked for the longest until the rest fits in `room`, but of nothing
    /// that the drawing has asked for that is going on.
    fn make_room(&mut self, room: usize) {
        let mut bytes: usize = self.entries.iter().map(Entry::bytes).sum();
        while bytes > room {
            let earlier = (0..self.entries.len()).filter(|at| self.entries[*at].asked < self.began);
            let Some(oldest) = earlier.min_by_key(|at| self.entries[*at].asked) else {
                break;
            };
            bytes -= self.entries.swap_remove(oldest).bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Stands for something that takes this many megabytes.
    fn key(megabytes: u32) -> Key {
        Key::Scaled {
            frame: Arc::new(CaptureFrame::blank(1, 1)),
            width: megabytes,
            height: 1,
            part: Area::default(),
        }
    }

    fn put(kept: &mut Kept, megabytes: u32) {
        let stamp = Stamp {
            area: Area::default(),
            pixels: vec![[0; 4]; (megabytes as usize) << 18],
        };
        kept.put(key(megabytes), Found::Stamp(Arc::new(stamp)));
    }

    fn has(kept: &mut Kept, megabytes: u32) -> bool {
        kept.get(&key(megabytes)).is_some()
    }

    #[test]
    fn nothing_is_let_go_while_it_is_needed() {
        let mut kept = Kept::default();
        kept.begin();
        put(&mut kept, 30);
        assert!(kept.has_room(40 << 20) && !kept.has_room(50 << 20));
        kept.end(0);
        assert!(has(&mut kept, 30));

        // Together they are far too large, and every piece of the picture needs them all.
        kept.begin();
        assert!(kept.has_room(50 << 20));
        put(&mut kept, 50);
        put(&mut kept, 80);
        for _ in 0..3 {
            assert!(has(&mut kept, 50) && has(&mut kept, 80));
        }
        assert!(!has(&mut kept, 30));

        // For the next one there is as much room as the capture takes.
        kept.end(90 << 20);
        assert!(!has(&mut kept, 50) && has(&mut kept, 80));
        kept.end(0);
        assert!(!has(&mut kept, 80));
    }
}
