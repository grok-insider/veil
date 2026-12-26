//! What Veil puts in the clipboard, and whether it is still there.

use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use rune::clipboard::{
    ClipboardOffer, ClipboardSubscription, clipboard_write_formats, on_changed, revision,
};
use veil_core::CaptureFrame;
use veil_platform::clipboard as system;
use veil_platform::programs::Stop;

/// The way of this process to the clipboard. Not for the UI thread.
///
/// On Wayland what is copied is handed out by the program it was copied in, and goes with it. One
/// that stays does so itself, which is quicker than starting `wl-copy` for every copy. Any other
/// leaves it to `wl-copy`, as this one does with what is large, for that to be kept in a file.
#[derive(Clone)]
pub struct Clipboard {
    /// What is handed out from here, until something newer is copied.
    held: Arc<Mutex<Option<Held>>>,
    stays: bool,
    turn: Arc<Mutex<()>>,
    copies: Arc<AtomicU64>,
}

struct Held {
    offer: ClipboardOffer,
    replaced: Arc<Replaced>,
}

/// Whether something newer was copied than what is handed out, and what that is the end of.
#[derive(Default)]
struct Replaced {
    is_so: AtomicBool,
    ends: Mutex<Vec<Stop>>,
}

impl Replaced {
    fn is_so(&self) -> bool {
        self.is_so.load(Ordering::SeqCst)
    }

    fn happens(&self) {
        self.is_so.store(true, Ordering::SeqCst);
        for end in lock(&self.ends).drain(..) {
            end.call_off();
        }
    }

    /// Have `end` called off then. `false` when it is too late for that.
    fn calls_off(&self, end: &Stop) -> bool {
        let mut ends = lock(&self.ends);
        let is_in_time = !self.is_so();
        if is_in_time {
            ends.push(end.clone());
        }
        is_in_time
    }
}

impl Clipboard {
    /// `stays` tells whether this process goes on running after what it copies.
    pub fn new(stays: bool) -> Self {
        Self {
            held: Arc::default(),
            stays: stays && cfg!(not(windows)) && !system::is_mocked(),
            turn: Arc::default(),
            copies: Arc::default(),
        }
    }

    /// The turn to copy something that takes a while to be ready, until this is dropped. One at a
    /// time, so that the clipboard ends up with the last capture and not with the smallest.
    pub fn turn(&self) -> MutexGuard<'_, ()> {
        lock(&self.turn)
    }

    /// Find out about the next copy, whoever makes it. `leaving` ends what that is for as well.
    /// Without it only the copies made here count, which is all that something short needs.
    pub fn watch(&self, leaving: Option<&Stop>) -> Watch {
        let before = self.copies.load(Ordering::SeqCst);
        let newer = leaving.map(Stop::part).unwrap_or_default();
        let held = lock(&self.held);
        // What is handed out from here comes to know by itself when it is replaced.
        let is_told = |held: &Held| held.replaced.calls_off(&newer);
        let asks = leaving.is_some() && !held.as_ref().is_some_and(is_told);
        drop(held);
        let number = asks.then(revision).flatten();
        let subscription = asks.then(|| {
            let newer = newer.clone();
            let subscription = on_changed(move || {
                if number.is_none() || number != revision() {
                    newer.call_off();
                }
            });
            Arc::new(Mutex::new(subscription))
        });
        Watch {
            newer,
            copies: Arc::clone(&self.copies),
            before,
            number: number.or_else(|| asks.then(revision).flatten()),
            _subscription: subscription,
        }
    }

    pub fn copy_link(&self, since: &Watch, link: &str) -> bool {
        let _turn = self.turn();
        since.is_newest() && self.copy_text(link).is_ok()
    }

    /// As if something had been copied.
    #[cfg(all(test, unix))]
    pub fn pretend_to_copy(&self) {
        self.copies.fetch_add(1, Ordering::SeqCst);
    }

    pub fn copy_image(&self, image: &CaptureFrame, png: &[u8]) -> Result<(), String> {
        self.copies.fetch_add(1, Ordering::SeqCst);
        if self.hold(png.len(), || ClipboardOffer::new().mime("image/png", png)) {
            return Ok(());
        }
        system::copy_png_with_rgba(png, image.width, image.height, &image.rgba)
            .map_err(|err| err.to_string())
    }

    pub fn copy_text(&self, text: &str) -> Result<(), String> {
        self.copies.fetch_add(1, Ordering::SeqCst);
        if self.hold(text.len(), || ClipboardOffer::new().text(text)) {
            return Ok(());
        }
        system::copy_text(text).map_err(|err| err.to_string())
    }

    pub fn copy_file(&self, path: &Path) -> Result<(), String> {
        self.copies.fetch_add(1, Ordering::SeqCst);
        system::copy_file(path).map_err(|err| err.to_string())
    }

    /// Hand out what `offer` makes from here on. `false` when it is not for this process to do, or
    /// cannot be done.
    fn hold(&self, len: usize, offer: impl FnOnce() -> ClipboardOffer) -> bool {
        const MOST: usize = 8 << 20;
        if !self.stays || len > MOST {
            return false;
        }
        let replaced = Arc::new(Replaced::default());
        let offer = offer().on_lost({
            let (held, replaced) = (Arc::clone(&self.held), Arc::clone(&replaced));
            move || {
                replaced.happens();
                lock(&held).take_if(|held| Arc::ptr_eq(&held.replaced, &replaced));
            }
        });
        if let Err(err) = clipboard_write_formats(offer.clone()) {
            veil_platform::complain!("wl-copy has to do the copying: {err}");
            return false;
        }
        let mut held = lock(&self.held);
        // Something else may have been copied before this got here.
        if !replaced.is_so() {
            *held = Some(Held { offer, replaced });
        }
        true
    }

    /// Give what is handed out from here to a program that stays, before this one ends.
    pub fn hand_over(&self) {
        let Some(Held { offer, .. }) = lock(&self.held).take() else {
            return;
        };
        let formats = offer.formats();
        let Some(mime) = formats.first() else { return };
        let bytes = offer.resolve(mime).unwrap_or_default();
        if let Err(err) = system::hand_over(mime, &bytes) {
            veil_platform::complain!("what was copied leaves the clipboard with Veil: {err}");
        }
    }
}

/// Finds out about the next copy, whoever makes it. For as long as something is being done that
/// would be useless, or wrong, once there is one.
#[derive(Clone)]
pub struct Watch {
    newer: Stop,
    copies: Arc<AtomicU64>,
    before: u64,
    number: Option<u64>,
    /// Kept for as long as this is. Several threads may look at the rest of it.
    _subscription: Option<Arc<Mutex<ClipboardSubscription>>>,
}

impl Watch {
    /// Called off by the next copy, and when Veil leaves.
    pub fn newer(&self) -> &Stop {
        &self.newer
    }

    /// Whether nothing has been copied since, whatever Veil does. Not every compositor tells of the
    /// copies that Veil makes itself.
    pub fn is_newest(&self) -> bool {
        !self.newer.is_itself_called_off()
            && self.copies.load(Ordering::SeqCst) == self.before
            && (self.number.is_none() || self.number == revision())
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn late_links_do_not_get_another_turn() {
        let clipboard = Clipboard::new(false);
        let since = clipboard.watch(None);
        let other = since.clone();
        assert!(other.is_newest());
        clipboard.pretend_to_copy();
        assert!(!since.is_newest());
        assert!(!clipboard.copy_link(&other, "https://example.com/older"));
    }

    #[test]
    fn what_a_newer_copy_ends_is_called_off_by_it_and_by_no_other() {
        let (first, second) = (Replaced::default(), Replaced::default());
        let (one, other) = (Stop::default(), Stop::default());
        assert!(first.calls_off(&one));
        assert!(second.calls_off(&other));
        first.happens();
        assert!(one.is_called_off() && !other.is_called_off());
        assert!(!first.calls_off(&other), "it is over");
        second.happens();
        assert!(other.is_called_off());
    }
}
