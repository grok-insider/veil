//! Scrolling captures of pages that are drawn here, so that the picture can be held against them.

use veil_core::{CaptureFrame, Scrolled, ScrollingStitcher};

type Pixel = [u8; 4];

const WHITE: Pixel = [255, 255, 255, 255];
const INK: Pixel = [36, 40, 48, 255];
const GREY: Pixel = [214, 218, 226, 255];
const BLUE: Pixel = [46, 104, 220, 255];
const DARK: Pixel = [14, 15, 19, 255];

/// Random numbers, the same ones every time.
struct Dice(u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d) >> 16
    }

    fn below(&mut self, end: usize) -> usize {
        (self.next() % end.max(1) as u64) as usize
    }

    fn within(&mut self, start: usize, end: usize) -> usize {
        start + self.below(end - start)
    }
}

/// A picture to draw on.
#[derive(Clone)]
struct Sheet {
    width: usize,
    height: usize,
    pixels: Vec<Pixel>,
}

impl Sheet {
    fn new(width: usize, height: usize, ground: Pixel) -> Self {
        Self {
            width,
            height,
            pixels: vec![ground; width * height],
        }
    }

    fn fill(&mut self, x: usize, y: usize, width: usize, height: usize, color: Pixel) {
        for row in y..(y + height).min(self.height) {
            let end = (x + width).min(self.width);
            self.pixels[row * self.width + x.min(end)..row * self.width + end].fill(color);
        }
    }

    /// Words in letters of 10 by 14 pixels, each always drawn the same.
    fn write(&mut self, x: usize, y: usize, words: &str, color: Pixel) {
        for (at, letter) in words
            .bytes()
            .enumerate()
            .filter(|(_, letter)| *letter != b' ')
        {
            let shape = Dice(u64::from(letter) * 0x9e37_79b9 + 77).next();
            for bit in (0..35).filter(|bit| shape >> bit & 1 == 1) {
                let (across, down) = (x + at * 12 + bit % 5 * 2, y + bit / 5 * 2);
                self.fill(across, down, 2, 2, color);
            }
        }
    }

    /// Something without two rows alike.
    fn photo(&mut self, x: usize, y: usize, width: usize, height: usize, dice: &mut Dice) {
        let (a, b) = (dice.within(3, 9), dice.within(2, 7));
        for row in y..(y + height).min(self.height) {
            for column in x..(x + width).min(self.width) {
                let noise = dice.below(24);
                let red = (column * a + row * b) / 3 % 200 + noise;
                let green = (column + row * a) / 2 % 180 + noise;
                self.pixels[row * self.width + column] = [red as u8, green as u8, 120, 255];
            }
        }
    }

    fn put(&mut self, other: &Self, x: usize, y: usize) {
        for row in 0..other.height.min(self.height - y) {
            let width = other.width.min(self.width - x);
            let from = &other.pixels[row * other.width..][..width];
            self.pixels[(y + row) * self.width + x..][..width].copy_from_slice(from);
        }
    }

    fn rows(&self, start: usize, end: usize) -> Self {
        Self {
            width: self.width,
            height: end - start,
            pixels: self.pixels[start * self.width..end * self.width].to_vec(),
        }
    }

    fn frame(&self) -> CaptureFrame {
        let (width, height) = (self.width as u32, self.height as u32);
        CaptureFrame::new(width, height, self.pixels.as_flattened().to_vec()).unwrap()
    }
}

const WORDS: [&str; 24] = [
    "the", "page", "of", "a", "veil", "and", "to", "row", "in", "light", "is", "that", "it",
    "scrolls", "with", "for", "picture", "as", "was", "on", "every", "be", "at", "words",
];

fn words(dice: &mut Dice, letters: usize) -> String {
    let mut line = String::new();
    while line.len() < letters {
        line.push_str(WORDS[dice.below(WORDS.len())]);
        line.push(' ');
    }
    line.truncate(letters);
    line
}

fn article(dice: &mut Dice, width: usize, height: usize) -> Sheet {
    let mut page = Sheet::new(width, height, WHITE);
    let (margin, mut y) = (width / 8, 30);
    let letters = (width - 2 * margin) / 12;
    while y < height {
        match dice.below(10) {
            0 => {
                page.write(margin, y, &words(dice, letters / 3), BLUE);
                y += 50;
            }
            1 => {
                let tall = dice.within(120, 380);
                page.photo(margin, y, width - 2 * margin, tall, dice);
                y += tall + 24;
            }
            _ => {
                for _ in 0..dice.within(2, 8) {
                    let some = letters * dice.within(60, 100) / 100;
                    page.write(margin, y, &words(dice, some), INK);
                    y += 24;
                }
                y += 20;
            }
        }
    }
    page
}

fn code(dice: &mut Dice, width: usize, height: usize) -> Sheet {
    let mut page = Sheet::new(width, height, [24, 26, 32, 255]);
    let mut deep = 0;
    for line in 0..height / 22 {
        let y = line * 22 + 4;
        page.write(8, y, &format!("{:5}", line + 1), [96, 100, 112, 255]);
        deep = match dice.below(6) {
            0 => deep + 1,
            1 => (deep - 1i32).max(0),
            _ => deep,
        }
        .min(6);
        let x = 90 + deep as usize * 48;
        match dice.below(8) {
            0 => {}
            1 | 2 => page.write(x, y, "}", GREY),
            3 => page.write(x, y, "return None;", GREY),
            _ => {
                let letters = dice.within(8, ((width - x) / 12).max(9)).min(60);
                page.write(x, y, &words(dice, letters), GREY);
            }
        }
    }
    page
}

/// Rows of `pitch` pixels that differ only in a number `digits` long.
fn table(width: usize, height: usize, pitch: usize, digits: usize) -> Sheet {
    let mut page = Sheet::new(width, height, WHITE);
    for row in 0..height.div_ceil(pitch) {
        let y = row * pitch;
        page.fill(0, y + pitch - 1, width, 1, GREY);
        if digits > 0 {
            page.write(
                230,
                y + (pitch - 15) / 2,
                &format!("{:0digits$}", 1000 + row),
                INK,
            );
        }
        page.write(
            320,
            y + (pitch - 15) / 2,
            "same in every row   ok   edit",
            INK,
        );
    }
    page
}

fn blank(dice: &mut Dice, width: usize, height: usize) -> Sheet {
    let mut page = Sheet::new(width, height, WHITE);
    let mut y = 60;
    while y < height {
        let letters = dice.within(8, 20);
        page.write(dice.within(20, width / 2), y, &words(dice, letters), INK);
        y += dice.within(260, 420);
    }
    page
}

fn cards(dice: &mut Dice, width: usize, height: usize) -> Sheet {
    let mut page = Sheet::new(width, height, [244, 245, 248, 255]);
    for card in 0..height / 320 + 1 {
        let y = card * 320 + 10;
        page.fill(40, y, width - 80, 300, WHITE);
        page.photo(60, y + 20, 200, 150, dice);
        page.write(290, y + 30, &words(dice, 24), INK);
        page.write(290, y + 60, &words(dice, 40), INK);
        page.fill(290, y + 230, 120, 36, BLUE);
        page.write(302, y + 241, "add it", WHITE);
        page.write(430, y + 241, "reply  share  report", INK);
    }
    page
}

/// A page of numbered rows and columns with a few cells filled in.
fn spreadsheet(dice: &mut Dice, width: usize, height: usize) -> Sheet {
    let mut page = Sheet::new(width, height, WHITE);
    page.fill(0, 0, 52, height, [246, 247, 249, 255]);
    for row in 0..height / 21 + 1 {
        let y = row * 21;
        page.fill(0, y + 20, width, 1, GREY);
        page.write(2, y + 4, &format!("{:4}", row + 1), [110, 114, 124, 255]);
        for column in 0..width / 100 {
            if dice.below(12) == 0 {
                let number = format!("{:7}", dice.below(90_000));
                page.write(56 + column * 100, y + 4, &number, INK);
            }
        }
    }
    for column in 0..width / 100 + 1 {
        page.fill(52 + column * 100, 0, 1, height, GREY);
    }
    page
}

fn log(dice: &mut Dice, width: usize, height: usize) -> Sheet {
    let mut page = Sheet::new(width, height, [18, 20, 24, 255]);
    let mut time = 40_000_000;
    for line in 0..height / 18 {
        time += dice.within(1, 900);
        let clock = format!(
            "{:02}:{:02}:{:02}.{:03}",
            time / 3_600_000,
            time / 60_000 % 60,
            time / 1000 % 60,
            time % 1000
        );
        let y = line * 18 + 2;
        page.write(6, y, &clock, [120, 124, 136, 255]);
        let what = [
            "INFO  request served",
            "INFO  request served",
            "WARN  retry",
            "INFO  idle",
        ];
        page.write(168, y, what[dice.below(4)], GREY);
    }
    page
}

fn chat(dice: &mut Dice, width: usize, height: usize) -> Sheet {
    let mut page = Sheet::new(width, height, [236, 240, 244, 255]);
    let mut y = 20;
    while y < height {
        let letters = dice.within(2, (width / 24).max(3));
        let lines = dice.within(1, 5);
        let (wide, mine) = (letters * 12 + 24, dice.below(2) == 0);
        let x = if mine {
            width.saturating_sub(wide + 16)
        } else {
            16
        };
        page.fill(x, y, wide, lines * 20 + 16, if mine { BLUE } else { WHITE });
        for line in 0..lines {
            let color = if mine { WHITE } else { INK };
            page.write(x + 12, y + 10 + line * 20, &words(dice, letters), color);
        }
        y += lines * 20 + 16 + dice.within(8, 60);
    }
    page
}

/// Photos beside and below each other, and nothing else.
fn photos(dice: &mut Dice, width: usize, height: usize) -> Sheet {
    let mut page = Sheet::new(width, height, WHITE);
    let (wide, tall) = (dice.within(90, 300), dice.within(80, 420));
    for row in 0..height / (tall + 16) + 1 {
        for column in 0..width / (wide + 16) + 1 {
            let (x, y) = (16 + column * (wide + 16), 16 + row * (tall + 16));
            page.photo(x.min(width), y, wide, tall, dice);
        }
    }
    page
}

/// Names on stripes.
fn files(dice: &mut Dice, width: usize, height: usize) -> Sheet {
    let mut page = Sheet::new(width, height, WHITE);
    let pitch = dice.within(20, 34);
    for row in 0..height / pitch + 1 {
        let y = row * pitch;
        if row % 2 == 1 {
            page.fill(0, y, width, pitch, [243, 245, 249, 255]);
        }
        page.fill(10, y + pitch / 2 - 6, 14, 12, BLUE);
        let letters = dice.within(3, 24);
        page.write(34, y + pitch / 2 - 7, &words(dice, letters), INK);
        page.write(340, y + pitch / 2 - 7, "24 Dec", [120, 124, 136, 255]);
        page.write(
            460,
            y + pitch / 2 - 7,
            &format!("{:3} KB", dice.below(400)),
            INK,
        );
    }
    page
}

/// What is over the page and does not go with it.
#[derive(Clone, Default)]
struct Around {
    header: usize,
    footer: usize,
    left: usize,
    right: usize,
    /// A button in the corner, a bar for scrolling, a caret, and the row below the pointer lit up.
    button: bool,
    bar: bool,
    caret: bool,
    pointer: bool,
    /// A film in a corner of the screen, and one that is part of the page.
    film: bool,
    film_at: Option<(usize, usize, usize, usize)>,
}

struct Screen<'a> {
    page: &'a Sheet,
    height: usize,
    around: Around,
    dice: Dice,
    time: usize,
}

impl<'a> Screen<'a> {
    fn new(page: &'a Sheet, height: usize, around: Around) -> Self {
        Self {
            page,
            height,
            around,
            dice: Dice(4711),
            time: 0,
        }
    }

    /// The screen with row `at` of the page at its top.
    fn at(&mut self, at: usize) -> CaptureFrame {
        self.time += 1;
        let (width, height) = (self.page.width, self.height);
        let mut view = self.page.rows(at, at + height);
        let around = self.around.clone();
        if let Some((x, y, wide, tall)) = around.film_at {
            let mut film = Sheet::new(wide, tall, WHITE);
            film.photo(0, 0, wide, tall, &mut self.dice);
            for row in y.max(at)..(y + tall).min(at + height) {
                view.put(&film.rows(row - y, row - y + 1), x, row - at);
            }
        }
        if around.pointer {
            // The line of the page that the pointer is on.
            let (row, pitch) = (at + height / 2, 24);
            let start = (row - row % pitch).max(at) - at;
            for pixel in &mut view.pixels[start * width..(start + pitch) * width] {
                *pixel = [pixel[0] / 8 * 7, pixel[1] / 8 * 7, pixel[2], 255];
            }
        }
        let side = |view: &mut Sheet, x: usize, wide: usize, seed: u64| {
            view.fill(x, 0, wide, height, [236, 238, 243, 255]);
            let mut dice = Dice(seed);
            for line in 0..height / 34 {
                let letters = dice.within(4, wide / 12 - 2);
                view.write(x + 12, line * 34 + 10, &words(&mut dice, letters), INK);
            }
        };
        if around.left > 0 {
            side(&mut view, 0, around.left, 5);
        }
        if around.right > 0 {
            side(&mut view, width - around.right, around.right, 6);
        }
        if around.bar {
            let start = around.header + at * (height - around.header - 60) / self.page.height;
            view.fill(width - 14, 0, 14, height, [240, 240, 240, 255]);
            view.fill(width - 12, start, 10, 60, [150, 150, 150, 255]);
        }
        if around.header > 0 {
            view.fill(0, 0, width, around.header, [28, 32, 44, 255]);
            view.write(
                20,
                around.header / 2 - 7,
                "header of the page  menu  help",
                WHITE,
            );
        }
        if around.footer > 0 {
            view.fill(
                0,
                height - around.footer,
                width,
                around.footer,
                [250, 240, 200, 255],
            );
            let y = height - around.footer / 2 - 7;
            view.write(40, y, "we use cookies  accept", INK);
        }
        if around.button {
            view.fill(width - 90, height - 90 - around.footer, 56, 56, BLUE);
            view.write(width - 74, height - 70 - around.footer, "up", WHITE);
        }
        if around.film {
            view.photo(width - 330, height - 220, 300, 180, &mut self.dice);
        }
        if around.caret && self.time.is_multiple_of(2) {
            view.fill(width / 2, height / 3, 2, 20, INK);
        }
        view.frame()
    }
}

/// The rows of a picture that are not as those of the page between the bars, looking at the
/// columns `left..right`.
fn wrong(
    picture: &CaptureFrame,
    page: &Sheet,
    from: usize,
    rows: std::ops::Range<usize>,
    columns: std::ops::Range<usize>,
) -> Vec<usize> {
    let pixels = picture.rgba.as_chunks::<4>().0;
    let width = picture.width as usize;
    rows.filter(|row| {
        let is = &pixels[row * width + columns.start..row * width + columns.end];
        let at = (from + row) * width;
        page.pixels.get(at + columns.start..at + columns.end) != Some(is)
    })
    .collect()
}

/// Scroll through `stops`, and tell what the stitcher said about each.
fn scroll(
    screen: &mut Screen,
    start: usize,
    stops: impl IntoIterator<Item = usize>,
) -> (CaptureFrame, Vec<Scrolled>) {
    let mut stitcher = ScrollingStitcher::new(screen.at(start));
    let told = stops
        .into_iter()
        .map(|stop| stitcher.push_frame(screen.at(stop)));
    let told = told.collect();
    (stitcher.finish(), told)
}

/// Every `by` rows from `start` on, so many times.
fn steps(start: usize, by: usize, count: usize) -> impl Iterator<Item = usize> {
    (1..=count).map(move |step| start + by * step)
}

/// `picture` is the page from row `from` on, as far as `columns` go.
#[track_caller]
fn assert_is_page(
    picture: &CaptureFrame,
    page: &Sheet,
    from: usize,
    rows: std::ops::Range<usize>,
    columns: std::ops::Range<usize>,
) {
    let wrong = wrong(picture, page, from, rows, columns);
    assert!(wrong.is_empty(), "rows {wrong:?} are not those of the page");
}

/// The whole picture is the page from row `from` to row `to`.
#[track_caller]
fn assert_is_whole(picture: &CaptureFrame, page: &Sheet, from: usize, to: usize) {
    assert_eq!(picture.height as usize, to - from);
    assert_is_page(picture, page, from, 0..to - from, 0..page.width);
}

const WIDE: usize = 480;
const TALL: usize = 360;

#[test]
fn every_row_of_a_table_is_kept() {
    let page = table(WIDE, 6000, 40, 4);
    for by in [25, 60, 100, 170, 280] {
        let count = 5000 / by;
        let mut screen = Screen::new(&page, TALL, Around::default());
        let (picture, told) = scroll(&mut screen, 130, steps(130, by, count));
        assert!(told.iter().all(|it| *it == Scrolled::Added(by as u32)));
        assert_is_whole(&picture, &page, 130, 130 + by * count + TALL);
    }
}

#[test]
fn rows_that_are_all_alike_are_counted() {
    let page = table(WIDE, 2000, 22, 0);
    let mut screen = Screen::new(&page, TALL, Around::default());
    let (picture, _) = scroll(&mut screen, 100, steps(100, 5, 170));
    let more = picture.height as usize - TALL;
    assert!(more.abs_diff(850) <= 22, "{more} rows more");
}

#[test]
fn pages_of_every_kind_are_whole() {
    let dice = &mut Dice(31);
    let pages = [
        ("article", article(dice, WIDE, 4000)),
        ("code", code(dice, WIDE, 4000)),
        ("spreadsheet", spreadsheet(dice, WIDE, 4000)),
        ("log", log(dice, WIDE, 4000)),
        ("photos", photos(dice, WIDE, 4000)),
        ("files", files(dice, WIDE, 4000)),
        ("cards", cards(dice, WIDE, 4000)),
        ("chat", chat(dice, WIDE, 4000)),
    ];
    for (name, page) in &pages {
        for most in [14, 110, 230] {
            let mut stops = vec![70];
            while stops.len() < 14 {
                stops.push(stops[stops.len() - 1] + dice.within(most / 3, most));
            }
            let mut screen = Screen::new(page, TALL, Around::default());
            let (picture, told) = scroll(&mut screen, 70, stops[1..].iter().copied());
            assert!(!told.contains(&Scrolled::Lost), "{name} {most} {told:?}");
            assert_is_whole(&picture, page, 70, stops[13] + TALL);
        }
    }
}

#[test]
fn a_page_with_white_space_is_whole() {
    let page = blank(&mut Dice(5), WIDE, 3000);
    let mut screen = Screen::new(&page, 600, Around::default());
    let (picture, _) = scroll(&mut screen, 0, steps(0, 60, 40));
    assert_is_whole(&picture, &page, 0, 3000);
}

#[test]
fn a_page_longer_than_other_formats_allow_is_whole() {
    let page = code(&mut Dice(8), 400, 21_000);
    let mut screen = Screen::new(&page, TALL, Around::default());
    let (picture, _) = scroll(&mut screen, 0, steps(0, 300, 68));
    assert_is_whole(&picture, &page, 0, 20_400 + TALL);
}

#[test]
fn a_jump_of_most_of_the_view_is_followed() {
    let page = article(&mut Dice(12), WIDE, 4000);
    let mut screen = Screen::new(&page, 450, Around::default());
    let (picture, told) = scroll(&mut screen, 40, [440].into_iter().chain(steps(440, 9, 50)));
    assert_eq!(told[0], Scrolled::Added(400));
    assert!(told[1..].iter().all(|it| *it == Scrolled::Added(9)));
    assert_is_whole(&picture, &page, 40, 440 + 450 + 450);
}

#[test]
fn a_jump_past_the_view_is_told_and_followed_after_going_back() {
    let page = article(&mut Dice(13), WIDE, 4000);
    let mut screen = Screen::new(&page, TALL, Around::default());
    let stops = [120, 620, 640, 900, 420, 520, 760];
    let (picture, told) = scroll(&mut screen, 20, stops);
    assert_eq!(
        told,
        [
            Scrolled::Added(100),
            Scrolled::Lost,
            Scrolled::Lost,
            Scrolled::Lost,
            Scrolled::Added(300),
            Scrolled::Added(100),
            Scrolled::Added(240),
        ]
    );
    assert_is_whole(&picture, &page, 20, 760 + TALL);
}

/// All that two views have in common is a line that is below every photo.
#[test]
fn a_line_that_comes_again_and_again_does_not_tell_where_a_view_is() {
    let mut page = Sheet::new(WIDE, 4000, WHITE);
    let dice = &mut Dice(25);
    for photo in 0..12 {
        page.photo(40, photo * 320, WIDE - 80, 270, dice);
        page.write(40, photo * 320 + 284, "reply  share  report", INK);
    }
    let mut screen = Screen::new(&page, 240, Around::default());
    let mut stitcher = ScrollingStitcher::new(screen.at(120));
    for by in [250, 320, 390, 570, 1210] {
        let told = stitcher.push_frame(screen.at(120 + by));
        assert_eq!(told, Scrolled::Lost, "{by}");
    }
    assert_eq!(stitcher.push_frame(screen.at(250)), Scrolled::Added(130));
}

#[test]
fn repeated_captions_are_not_a_fractional_scroll() {
    let mut page = Sheet::new(WIDE, 900, WHITE);
    for entry in 0..10 {
        let y = entry * 90;
        page.fill(16, y + 12, 36, 36, BLUE);
        page.write(64, y + 12, &format!("message {entry} of the day"), INK);
        page.write(64, y + 66, "like reply share", GREY);
        page.fill(0, y + 89, WIDE, 1, GREY);
    }
    for (height, start, jump) in [(140, 80, 322), (180, 0, 206), (180, 15, 193)] {
        let view = |at| page.rows(at, at + height).frame();
        let mut stitcher = ScrollingStitcher::new(view(start));
        assert_eq!(stitcher.push_frame(view(start + jump)), Scrolled::Lost);
        assert_eq!(stitcher.frame_count(), 1);
        assert_eq!(stitcher.push_frame(view(start + 21)), Scrolled::Added(21));
        assert_is_whole(&stitcher.finish(), &page, start, start + height + 21);
    }
}

#[test]
fn scrolling_up_adds_nothing() {
    let dice = &mut Dice(14);
    for page in [
        article(dice, WIDE, 4000),
        code(dice, WIDE, 4000),
        table(WIDE, 4000, 36, 4),
        cards(dice, WIDE, 4000),
    ] {
        let mut screen = Screen::new(&page, TALL, Around::default());
        let up = (0..12).map(|step| 1500 - step * 67);
        let down = [900, 1100, 1300, 1450, 1500];
        let stops = [1200, 1350, 1500].into_iter().chain(up).chain(down);
        let (picture, told) = scroll(&mut screen, 1000, stops.chain([1610]));
        assert!(
            told[3..20].iter().all(|it| *it == Scrolled::Known),
            "{told:?}"
        );
        assert_eq!(told[20], Scrolled::Added(110));
        assert_is_whole(&picture, &page, 1000, 1610 + TALL);
    }
}

#[test]
fn something_small_that_moves_on_a_page_at_rest_is_no_scroll() {
    let dice = &mut Dice(15);
    let ticker = files(dice, 64, 2000);
    for page in [article(dice, WIDE, 2000), chat(dice, WIDE, 2000)] {
        for (x, y) in [(200, 100), (30, 250), (400, 20)] {
            let mut stitcher = ScrollingStitcher::new(page.rows(500, 500 + TALL).frame());
            for step in 0..40 {
                let mut view = page.rows(500, 500 + TALL);
                view.put(&ticker.rows(step * 5, step * 5 + 64), x, y);
                assert_eq!(stitcher.push_frame(view.frame()), Scrolled::Known);
            }
            assert_eq!(stitcher.height() as usize, TALL);
        }
    }
}

#[test]
fn what_stands_around_the_page_is_there_once() {
    let page = article(&mut Dice(16), 640, 4000);
    let around = Around {
        header: 40,
        footer: 50,
        left: 130,
        right: 110,
        bar: true,
        ..Around::default()
    };
    for by in [11, 60, 150] {
        let mut screen = Screen::new(&page, TALL, around.clone());
        let (picture, _) = scroll(&mut screen, 60, steps(60, by, 12));
        let end = 60 + by * 12;
        assert_eq!(picture.height as usize, end - 60 + TALL);
        let rows = 40..end - 60 + TALL - 50;
        assert_is_page(&picture, &page, 60, rows, 130..640 - 110);
        // The first view is all there is of the side bars, up to where the footer was.
        let first = Screen::new(&page, TALL, around.clone()).at(60);
        let pixel = |view: &CaptureFrame, x, y| view.rgba.as_chunks::<4>().0[y * 640 + x];
        for y in 40..end - 60 + TALL - 50 {
            for x in (0..130).chain(530..620) {
                let due = if y < TALL - 50 {
                    pixel(&first, x, y)
                } else {
                    [236, 238, 243, 255]
                };
                assert_eq!(pixel(&picture, x, y), due, "step {by}, {x}, {y}");
            }
        }
    }
}

#[test]
fn a_caret_a_pointer_and_a_film_are_left_out() {
    let page = article(&mut Dice(17), 800, 4000);
    let plain = Around::default();
    let caret = Around {
        caret: true,
        ..plain.clone()
    };
    let film = Around {
        film: true,
        ..plain
    };
    for (around, below) in [(caret, TALL / 3), (film, TALL - 220)] {
        for by in [12, 70] {
            let mut screen = Screen::new(&page, TALL, around.clone());
            let (picture, _) = scroll(&mut screen, 60, steps(60, by, 16));
            assert_eq!(picture.height as usize, by * 16 + TALL);
            // The last view is the only one with its lower rows.
            assert_is_page(&picture, &page, 60, 0..by * 16 + below, 0..800);
        }
    }
}

#[test]
fn a_dark_page_with_little_on_it_is_whole() {
    let mut page = Sheet::new(400, 900, DARK);
    let dice = &mut Dice(18);
    for line in 0..40 {
        let letters = dice.within(3, 20);
        page.write(32, line * 22 + 4, &words(dice, letters), GREY);
    }
    for footer in [0, 36] {
        let around = Around {
            footer,
            ..Around::default()
        };
        let mut screen = Screen::new(&page, 300, around);
        let (picture, told) = scroll(&mut screen, 0, [88, 196, 268]);
        assert_eq!(told, [88, 108, 72].map(Scrolled::Added));
        assert_is_page(&picture, &page, 0, 0..268 + 300 - footer, 0..400);
    }
}

/// Between a list, a column, a title and a field to write in, with a button that comes and goes.
#[test]
fn a_conversation_among_bars_is_whole() {
    const FIELD: Pixel = [240, 40, 220, 255];
    let mut page = Sheet::new(800, 1200, DARK);
    let dice = &mut Dice(19);
    for line in 2..58 {
        let letters = dice.within(4, 38);
        page.write(150, line * 20 + 4, &words(dice, letters), GREY);
    }
    let view = |top: usize, button: bool, caret: bool, [x, y]: [usize; 2]| {
        let mut view = page.rows(top, top + 420);
        for (x, wide) in [(0, 120), (660, 140)] {
            view.fill(x, 0, wide, 420, [16, 17, 22, 255]);
            for line in 1..12 {
                view.write(x + 14, line * 34 + 8, "someone", GREY);
            }
        }
        view.fill(654, 32 + top / 4, 4, 40, GREY);
        view.fill(0, 0, 800, 32, [18, 20, 26, 255]);
        view.fill(130, 340, 510, 80, FIELD);
        if button {
            view.fill(350, 316, 80, 18, [34, 38, 46, 255]);
        }
        if caret {
            view.fill(150, 355, 3, 20, WHITE);
        }
        view.fill(x, y, 12, 12, WHITE);
        view.frame()
    };
    let mut stitcher = ScrollingStitcher::new(view(0, false, true, [220, 140]));
    let mut push = |top, button, caret, at| stitcher.push_frame(view(top, button, caret, at));
    assert_eq!(push(0, false, false, [225, 145]), Scrolled::Known);
    assert_eq!(push(90, true, false, [225, 145]), Scrolled::Added(90));
    assert_eq!(push(60, true, true, [225, 145]), Scrolled::Known);
    assert_eq!(push(230, true, true, [230, 150]), Scrolled::Added(140));
    assert_eq!(push(350, false, false, [230, 150]), Scrolled::Added(120));
    let picture = stitcher.finish();
    assert_eq!(picture.height, 420 + 350);
    // Away from the pointer.
    assert_is_page(&picture, &page, 0, 32..340 + 350, 260..650);
    let pixel = |x: usize, y: usize| picture.rgba.as_chunks::<4>().0[y * 800 + x];
    for y in 0..420 + 350 {
        assert_eq!(pixel(500, y) == FIELD, y >= 340 + 350, "the field at {y}");
    }
    for y in 420..340 + 350 {
        for x in (0..120).chain(660..800) {
            assert_eq!(pixel(x, y), [16, 17, 22, 255], "a bar at {x}, {y}");
        }
    }
}

#[test]
fn a_header_that_comes_later_is_left_out() {
    let mut page = Sheet::new(640, 1600, WHITE);
    for item in 0..25 {
        let y = item * 64;
        page.fill(60, y, 520, 1, GREY);
        page.write(80, y + 8, &format!("{item:02}"), INK);
        page.write(80, y + 36, "the same words in every one", INK);
    }
    let view = |top: usize| {
        let mut view = page.rows(top, top + 400);
        if top > 180 {
            view.fill(0, 0, 640, 40, DARK);
        }
        // The pointer.
        view.fill(560, 190, 16, 20, INK);
        view.frame()
    };
    let mut stitcher = ScrollingStitcher::new(view(0));
    for (top, by) in [(140, 140), (280, 140), (430, 150), (570, 140)] {
        assert_eq!(stitcher.push_frame(view(top)), Scrolled::Added(by));
    }
    let picture = stitcher.finish();
    assert_eq!(picture.height, 400 + 570);
    assert_is_page(&picture, &page, 0, 0..400 + 570, 0..560);
}

#[test]
fn a_button_in_the_corner_is_there_once() {
    let mut page = Sheet::new(640, 1000, DARK);
    let dice = &mut Dice(20);
    for line in 0..41 {
        let letters = dice.within(3, 24);
        page.write(180, line * 24 + 4, &words(dice, letters), GREY);
    }
    // A picture as wide as the page, where there was nothing at the sides before.
    page.fill(24, 420, 592, 100, [220, 80, 40, 255]);
    for button in [false, true] {
        let view = |top: usize| {
            let mut view = page.rows(top, top + 360);
            if button {
                view.fill(576, 296, 44, 44, BLUE);
            }
            view.frame()
        };
        let mut stitcher = ScrollingStitcher::new(view(0));
        for top in [120, 240, 380] {
            stitcher.push_frame(view(top));
        }
        let picture = stitcher.finish();
        assert_eq!(picture.height, 360 + 380);
        let rows = if button { 296 } else { 360 };
        assert_is_page(&picture, &page, 0, 0..rows + 380, 0..640);
    }
}

/// Neither it nor the header is taken for a menu beside a page that has nothing there.
#[test]
fn a_button_over_empty_space_is_left_out() {
    let page = code(&mut Dice(24), 820, 2000);
    let around = Around {
        header: 40,
        button: true,
        ..Around::default()
    };
    for by in [9, 40] {
        let mut screen = Screen::new(&page, TALL, around.clone());
        let (picture, _) = scroll(&mut screen, 200, steps(200, by, 30));
        assert_eq!(picture.height as usize, by * 30 + TALL);
        // The last view is the only one with its lower rows.
        assert_is_page(&picture, &page, 200, 40..by * 30 + TALL - 90, 0..820);
    }
}

#[test]
fn a_page_between_two_rows_of_pixels_is_followed() {
    let dice = &mut Dice(21);
    let pages = [
        article(dice, WIDE, 3000),
        code(dice, WIDE, 3000),
        photos(dice, WIDE, 3000),
        chat(dice, WIDE, 3000),
    ];
    for page in &pages {
        let mut top = 80.25;
        let mut stitcher = ScrollingStitcher::new(between(page, top, TALL));
        for by in [37.5, 60.25, 140.3, 8.6, 211.7, 90.0, 33.4] {
            top += by;
            match stitcher.push_frame(between(page, top, TALL)) {
                Scrolled::Added(rows) => {
                    assert!((rows as f32 - by).abs() <= 0.5, "{rows} for {by}")
                }
                other => panic!("{other:?} for {by}"),
            }
        }
        // Back up, and somewhere else.
        assert_eq!(
            stitcher.push_frame(between(page, top - 50.5, TALL)),
            Scrolled::Known
        );
        assert_eq!(
            stitcher.push_frame(between(page, top + 900.5, TALL)),
            Scrolled::Lost
        );
    }
}

/// The rows of a page from between two of them on, each of which is a mix of two.
fn between(page: &Sheet, at: f32, height: usize) -> CaptureFrame {
    let (start, part) = (at as usize, at.fract());
    let mut view = page.rows(start, start + height);
    for (at, pixel) in view.pixels.iter_mut().enumerate() {
        let below = page.pixels[(start + 1) * page.width + at];
        for (level, below) in pixel.iter_mut().zip(below) {
            let mix = f32::from(*level) * (1.0 - part) + f32::from(below) * part;
            *level = mix.round() as u8;
        }
    }
    view.frame()
}

/// Up and down, over the start and past the end of what is there.
#[test]
fn going_back_and_forth_leaves_no_trace() {
    let dice = &mut Dice(22);
    let pages = [
        ("article", article(dice, WIDE, 3000)),
        ("code", code(dice, WIDE, 3000)),
        ("table", table(WIDE, 3000, 37, 5)),
        ("spreadsheet", spreadsheet(dice, WIDE, 3000)),
        ("log", log(dice, WIDE, 3000)),
        ("files", files(dice, WIDE, 3000)),
        ("chat", chat(dice, WIDE, 3000)),
    ];
    let bars = Around {
        header: 40,
        footer: 36,
        ..Around::default()
    };
    let more = Around {
        bar: true,
        caret: true,
        ..bars.clone()
    };
    for (name, page) in &pages {
        for around in [Around::default(), bars.clone(), more.clone()] {
            let (header, footer) = (around.header, around.footer);
            let mut screen = Screen::new(page, TALL, around);
            let mut stitcher = ScrollingStitcher::new(screen.at(300));
            let (mut at, mut lowest) = (300, 300);
            for _ in 0..16 {
                let leap = dice.within(1, 180);
                let is_up = dice.below(3) == 0 && at > lowest - 200 && at > 200 + leap;
                at = if is_up { at - leap } else { at + leap };
                let told = stitcher.push_frame(screen.at(at));
                assert_ne!(told, Scrolled::Lost, "{name} at {at}");
                lowest = lowest.max(at);
                assert_eq!(
                    stitcher.height() as usize,
                    lowest - 300 + TALL,
                    "{name} at {at}"
                );
            }
            let rows = header..lowest - 300 + TALL - footer;
            // Away from the caret and the bar for scrolling.
            let picture = stitcher.finish();
            for columns in [0..WIDE / 2, WIDE / 2 + 2..WIDE - 14] {
                assert_is_page(&picture, page, 300, rows.clone(), columns);
            }
        }
    }
}

/// Numbers next to the edge change with every row, and are no menu for it.
#[test]
fn what_is_at_the_very_edge_belongs_to_the_page() {
    let dice = &mut Dice(23);
    for page in [log(dice, WIDE, 4000), spreadsheet(dice, WIDE, 4000)] {
        let mut stops = vec![40];
        while stops.len() < 25 {
            stops.push(stops[stops.len() - 1] + dice.within(3, 140));
        }
        let mut screen = Screen::new(&page, TALL, Around::default());
        let (picture, _) = scroll(&mut screen, 40, stops[1..].iter().copied());
        assert_is_whole(&picture, &page, 40, stops[24] + TALL);
    }
}
