//! The corner of the screen that Veil tells things in: what is there now, and what is still to be
//! told. There is room for one notice, and whatever is new takes it at once. A mistake, and a link
//! that is nowhere else, come back after that for the time they had left.

use std::time::{Duration, Instant};

use super::notices::Notice;

/// The notices of the corner. No picture of the screens may have one in it.
#[derive(Default)]
pub struct Corner {
    /// The one on screen.
    shown: Option<Told>,
    last: u64,
    /// How many there are that keep the corner empty.
    kept_empty: u32,
    /// Those still to be told, the next one last.
    waiting: Vec<Notice>,
    /// What goes on, to be told about whenever there is nothing else to tell.
    under_way: Vec<Numbered>,
}

/// A notice, and what it is known by for as long as it is on screen.
pub type Numbered = (u64, Notice);

/// A notice on screen, and since when.
struct Told {
    number: u64,
    notice: Notice,
    since: Instant,
}

impl Told {
    /// What there is still to be told, when somebody could read it. What goes on is told again in
    /// any case.
    fn rest(self) -> Option<Notice> {
        const WORTH_IT: Duration = Duration::from_millis(300);
        let left = self.notice.stays()?.saturating_sub(self.since.elapsed());
        (left >= WORTH_IT).then(|| self.notice.for_another(left))
    }
}

/// What becomes of the corner when a notice has been told.
#[allow(clippy::large_enum_variant, reason = "nobody keeps one")]
pub enum After {
    /// It was not there any more.
    Nothing,
    Empty,
    Next(Numbered),
}

impl Corner {
    /// Whether nothing may be in it now.
    pub fn is_kept_empty(&self) -> bool {
        self.kept_empty > 0
    }

    /// There is something new to tell. What is to be shown from now on, unless it has to wait.
    pub fn tell(&mut self, notice: Notice) -> Option<Numbered> {
        if self.is_kept_empty() {
            self.wait(notice);
            return None;
        }
        self.waiting.retain(|other| !other.says_the_same(&notice));
        let before = self.shown.take();
        let before = before.filter(|told| !told.notice.says_the_same(&notice));
        self.keep(before.filter(|told| told.notice.matters()));
        Some(self.show(notice))
    }

    /// Something goes on, which `notice` tells about, unless nobody wants to know. Its number, and
    /// what is to be shown from now on.
    pub fn begin(&mut self, notice: Option<Notice>) -> (u64, Option<Numbered>) {
        let Some(notice) = notice else {
            return (self.number(), None);
        };
        let shown = self.tell(notice.clone());
        let number = shown
            .as_ref()
            .map_or_else(|| self.number(), |(number, _)| *number);
        self.under_way.push((number, notice));
        (number, shown)
    }

    /// Have nothing in it, until [`Self::fill`] is called as often as this. `comes_back` when all of
    /// what it told is to be told again. Whether there is something to be taken away.
    pub fn empty(&mut self, comes_back: bool) -> bool {
        self.kept_empty += 1;
        let Some(told) = self.shown.take() else {
            return false;
        };
        self.keep(Some(told).filter(|told| comes_back || told.notice.matters()));
        true
    }

    /// What is to be shown from now on, now that there may be something again.
    pub fn fill(&mut self) -> Option<Numbered> {
        self.kept_empty = self.kept_empty.saturating_sub(1);
        if self.is_kept_empty() {
            None
        } else {
            self.next()
        }
    }

    /// Nobody wants to be told what the notice of that number says any more.
    pub fn take_away(&mut self, number: u64) -> After {
        self.under_way.retain(|(other, _)| *other != number);
        // Another one may be there by now.
        if self.shown.take_if(|told| told.number == number).is_none() {
            return After::Nothing;
        }
        self.next().map_or(After::Empty, After::Next)
    }

    fn next(&mut self) -> Option<Numbered> {
        if let Some(notice) = self.waiting.pop() {
            return Some(self.show(notice));
        }
        let (number, notice) = self.under_way.last().cloned()?;
        self.shown = Some(Told {
            number,
            notice: notice.clone(),
            since: Instant::now(),
        });
        Some((number, notice))
    }

    fn show(&mut self, notice: Notice) -> Numbered {
        let number = self.number();
        self.shown = Some(Told {
            number,
            notice: notice.clone(),
            since: Instant::now(),
        });
        (number, notice)
    }

    fn keep(&mut self, told: Option<Told>) {
        if let Some(rest) = told.and_then(Told::rest) {
            self.wait(rest);
        }
    }

    /// Have `notice` told before the others that wait. Those that only say what has been done are
    /// not worth it once there is something newer.
    fn wait(&mut self, notice: Notice) {
        /// A person who was away for an hour does not want to read them all.
        const MOST: usize = 5;
        if notice.is_under_way() {
            return;
        }
        self.waiting
            .retain(|other| other.matters() && !other.says_the_same(&notice));
        self.waiting.push(notice);
        if self.waiting.len() > MOST {
            self.waiting.remove(0);
        }
    }

    fn number(&mut self) -> u64 {
        self.last += 1;
        self.last
    }
}

#[cfg(test)]
mod tests {
    use veil_platform::programs::Stop;

    use super::*;

    fn done(title: &str) -> Notice {
        Notice::new(title, "")
    }

    fn mistake(title: &str) -> Notice {
        Notice::error(title, "for a reason")
    }

    fn going_on(title: &str) -> Notice {
        done(title).going_on(&Stop::default())
    }

    /// The title of what is shown.
    fn title(shown: Option<Numbered>) -> Option<String> {
        shown.map(|(_, notice)| notice.title().to_owned())
    }

    /// The titles of what comes when the one on screen has had its time, and so on to the end.
    fn told_after(corner: &mut Corner) -> Vec<String> {
        let mut titles = Vec::new();
        while let Some(number) = corner.shown.as_ref().map(|told| told.number) {
            if let After::Next((_, notice)) = corner.take_away(number) {
                titles.push(notice.title().to_owned());
            }
        }
        titles
    }

    #[test]
    fn a_mistake_is_told_to_the_end_after_something_newer() {
        let mut corner = Corner::default();
        assert_eq!(title(corner.tell(mistake("one"))).unwrap(), "one");
        assert_eq!(title(corner.tell(done("copied"))).unwrap(), "copied");
        assert_eq!(title(corner.tell(done("saved"))).unwrap(), "saved");
        assert_eq!(title(corner.tell(mistake("two"))).unwrap(), "two");
        assert_eq!(
            title(corner.tell(done("a link").link("here"))).unwrap(),
            "a link"
        );
        assert_eq!(told_after(&mut corner), ["two", "one"]);
    }

    #[test]
    fn what_was_told_while_nothing_may_be_there_comes_afterwards() {
        let mut corner = Corner::default();
        corner.tell(mistake("before"));
        assert!(corner.empty(false));
        assert!(!corner.empty(false), "it was taken away twice");
        for notice in [
            done("copied"),
            mistake("during"),
            done("saved"),
            done("pinned"),
        ] {
            assert!(corner.tell(notice).is_none());
        }
        assert!(corner.fill().is_none());
        assert_eq!(title(corner.fill()).unwrap(), "pinned");
        assert_eq!(told_after(&mut corner), ["during", "before"]);
    }

    /// Only another process that reads the screens gives them back as they were.
    #[test]
    fn something_done_is_told_again_when_it_was_only_in_the_way() {
        let mut corner = Corner::default();
        corner.tell(done("copied"));
        assert!(corner.empty(true));
        assert_eq!(title(corner.fill()).unwrap(), "copied");
        assert!(corner.empty(false));
        assert!(corner.fill().is_none());
    }

    #[test]
    fn what_was_dismissed_does_not_come_back() {
        let mut corner = Corner::default();
        let (first, _) = corner.tell(mistake("one")).unwrap();
        assert!(matches!(corner.take_away(first), After::Empty));
        corner.tell(done("copied"));
        assert!(matches!(corner.take_away(first), After::Nothing));
        assert!(told_after(&mut corner).is_empty());
    }

    #[test]
    fn the_same_mistake_is_told_once() {
        let mut corner = Corner::default();
        corner.tell(mistake("one"));
        corner.tell(mistake("one"));
        assert!(told_after(&mut corner).is_empty());

        corner.empty(false);
        corner.tell(mistake("one"));
        corner.tell(mistake("two"));
        corner.tell(mistake("one"));
        corner.fill();
        assert_eq!(told_after(&mut corner), ["two"]);
        corner.empty(false);
        for n in 0..20 {
            corner.tell(mistake(&n.to_string()));
        }
        assert_eq!(title(corner.fill()).unwrap(), "19");
        assert_eq!(told_after(&mut corner), ["18", "17", "16", "15"]);
    }

    #[test]
    fn what_goes_on_is_told_whenever_there_is_nothing_else() {
        let mut corner = Corner::default();
        corner.tell(mistake("one"));
        let (upload, shown) = corner.begin(Some(going_on("uploading")));
        // It can be called off at once.
        assert_eq!(title(shown).unwrap(), "uploading");
        let (copied, _) = corner.tell(done("copied")).unwrap();
        let After::Next((mistaken, notice)) = corner.take_away(copied) else {
            panic!("nothing is told after that");
        };
        assert_eq!(notice.title(), "one");
        let After::Next((number, notice)) = corner.take_away(mistaken) else {
            panic!("it goes on, and nobody is told");
        };
        assert_eq!((number, notice.title()), (upload, "uploading"));
        assert!(matches!(corner.take_away(upload), After::Empty));

        // Begun and over while nothing may be there.
        corner.empty(false);
        let (upload, shown) = corner.begin(Some(going_on("uploading")));
        assert!(shown.is_none());
        assert!(matches!(corner.take_away(upload), After::Nothing));
        assert!(corner.fill().is_none());
        assert_ne!(corner.begin(None).0, corner.begin(None).0);
    }
}
