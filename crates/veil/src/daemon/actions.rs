//! What becomes of a capture once it is decided: the clipboard, a file, the text in it.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, MutexGuard};
use std::time::Duration;

use chrono::Local;
use veil_core::{
    CaptureFrame, Config, Document, ImageFormat, OnRelease, PhysicalRect, SessionAction,
};
use veil_export::{
    encode_image, find_qr_codes, format_that_fits, render_document_arc, save_atomic, save_new,
};
use veil_ipc::{CaptureRequest, CaptureTarget};
use veil_platform::ditox_bridge::{self, Ditox};
use veil_platform::ocr;
use veil_platform::programs::Stop;

use crate::clipboard::{Clipboard, Watch};
use crate::overlay::read_text_in;
use crate::picture;

const INDEX_PIXELS: u64 = 20_000_000;

/// What was done, to be told to whoever asked for it.
#[derive(Default)]
pub struct Done {
    pub title: String,
    pub detail: String,
    pub image: Option<Arc<CaptureFrame>>,
    pub saved: Option<PathBuf>,
    /// What went wrong, when the image did not go where it was meant to.
    pub problem: Option<String>,
    /// The PNG now in the clipboard.
    pub copied: Option<Arc<Vec<u8>>>,
    /// What it was made from, to read the text in it.
    document: Option<Document>,
    /// Knows whether something else has been copied since.
    pub since: Option<Watch>,
    /// Why this is not all of it, when it ended before anybody said so.
    pub ended_early: Option<String>,
}

impl Done {
    fn new(title: impl Into<String>, detail: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            detail: detail.into(),
            ..Self::default()
        }
    }

    fn with_image(self, image: Arc<CaptureFrame>) -> Self {
        Self {
            image: Some(image),
            ..self
        }
    }

    /// Whether it may be worth reading the text in it. An icon has none, and a long scrolling
    /// capture takes minutes.
    pub fn has_text_for_ditox(&self, config: &Config) -> bool {
        const LEAST_SIDE: u32 = 32;
        let Some(image) = self.image.as_ref().filter(|_| self.copied.is_some()) else {
            return false;
        };
        config.ditox.enabled
            && (config.ditox.ingest_qr_sibling
                || config.ditox.ingest_ocr_sibling && config.ocr.enabled)
            && image.width.min(image.height) >= LEAST_SIDE
            && u64::from(image.width) * u64::from(image.height) <= INDEX_PIXELS
    }

    /// Give Ditox the text in the image that was copied, to find it by. Reading that text takes a
    /// while, so this goes last. `stop` calls it off.
    pub fn index(self, config: &Config, stop: &Stop) {
        const LIMIT: Duration = Duration::from_secs(3);
        if stop.is_called_off() || !self.has_text_for_ditox(config) || !ditox_bridge::is_running() {
            return;
        }
        let (Some(image), Some(png)) = (self.image, self.copied) else {
            return;
        };
        let texts = texts_in(&image, &png, self.document.as_ref(), config, stop);
        // It would go on top of what has been copied since.
        if texts.is_empty() || stop.is_called_off() {
            return;
        }
        let Some(mut ditox) = Ditox::connect(LIMIT) else {
            return;
        };
        for text in texts {
            if stop.is_called_off() {
                break;
            }
            if let Err(err) = ditox.add_text(&text) {
                veil_platform::complain!("Ditox did not take the text of a capture: {err}");
            }
        }
    }
}

/// The QR codes and the words in the `image` of `document`, as far as `config` wants them known.
fn texts_in(
    image: &CaptureFrame,
    png: &[u8],
    document: Option<&Document>,
    config: &Config,
    stop: &Stop,
) -> Vec<String> {
    if stop.is_called_off() {
        return Vec::new();
    }
    let wanted = &config.ditox;
    let whole = PhysicalRect::new(0, 0, image.width, image.height);
    let mut texts = if wanted.ingest_qr_sibling {
        find_qr_codes(image, whole)
    } else {
        Vec::new()
    };
    // Without an engine there is nothing to tell: nobody asked for this capture to be read.
    if wanted.ingest_ocr_sibling && config.ocr.enabled && !stop.is_called_off() {
        let words = match document {
            Some(document) => read_text_in(document, &config.ocr, stop).ok(),
            None => ocr::read_text(&config.ocr, png, stop).ok(),
        };
        texts.extend(words.map(|reading| reading.text));
    }
    for text in &mut texts {
        *text = text.trim().to_string();
    }
    texts.retain(|text| !text.is_empty());
    texts.dedup();
    texts
}

/// Do what was decided on. `None` when there is nothing to tell about it. `leaving` is as for
/// [`Clipboard::watch`].
pub fn perform(
    action: SessionAction,
    config: &Config,
    request: &CaptureRequest,
    clipboard: &Clipboard,
    leaving: Option<&Stop>,
) -> Result<Option<Done>, String> {
    let copies = matches!(action, SessionAction::CopyPng(_)) && request.output_path.is_none();
    let turn = clipboard.turn();
    let done = match action {
        SessionAction::Cancel
        | SessionAction::StartRecording { .. }
        | SessionAction::StartScrolling { .. }
        | SessionAction::Pin(_)
        | SessionAction::PinMultiple(_)
        | SessionAction::Upload(_) => return Ok(None),
        SessionAction::CopyHex(hex) => {
            clipboard.copy_text(&hex)?;
            Done::new(format!("Copied {hex}"), "Color copied to clipboard")
        }
        SessionAction::CopyQr(text) => {
            clipboard.copy_text(&text)?;
            Done::new("Copied QR code", beginning_of(&text))
        }
        SessionAction::CopyPng(document)
        | SessionAction::SavePng(document)
        | SessionAction::SaveAs(document) => {
            let result = Rendered::new(&document, config, clipboard)?;
            if request.is_printed() {
                // Whoever reads it may take their time.
                drop(turn);
                let printed = result.encode(ImageFormat::Png).and_then(|png| {
                    match request.output_path.as_deref() {
                        Some(path) if veil_ipc::is_held(path) => {
                            save_atomic(path, &png).map_err(|err| err.to_string())
                        }
                        Some(_) => Err("the command that asked for the image is gone".into()),
                        None => print(&png),
                    }
                });
                let turn = clipboard.turn();
                return match (printed, request.on_release) {
                    // That was asked for as well.
                    (Ok(()), Some(OnRelease::Copy)) => Ok(Some(result.copy_for_request(leaving))),
                    (Ok(()), Some(OnRelease::Save)) => {
                        let usual = CaptureRequest {
                            output_path: None,
                            ..request.clone()
                        };
                        result.save_or_copy(&usual, turn, leaving).map(Some)
                    }
                    (Ok(()), _) => Ok(None),
                    // Somebody chose what is in it.
                    (Err(reason), _) if request.target == CaptureTarget::Region => {
                        Ok(Some(result.keep(&reason)))
                    }
                    (Err(reason), _) => Err(reason),
                };
            }
            if copies {
                result.copy_for_request(leaving)
            } else {
                result.save_or_copy(request, turn, leaving)?
            }
        }
    };
    Ok(Some(done))
}

/// Write a picture to the standard output.
fn print(png: &[u8]) -> Result<(), String> {
    let mut out = std::io::stdout().lock();
    out.write_all(png)
        .and_then(|()| out.flush())
        .map_err(|err| format!("could not write the image: {err}"))
}

/// Write the picture that the daemon took for this process to the standard output. When nobody
/// reads it, one that somebody chose is copied.
pub fn hand_on(png: &[u8], was_chosen: bool) -> Result<(), String> {
    let reason = match print(png) {
        Err(reason) if was_chosen => reason,
        printed => return printed,
    };
    let image = picture::decode(png).map_err(|also| format!("{reason}; {also}"))?;
    let (config, clipboard) = (super::config(), Clipboard::new(false));
    let kept = Rendered::of(image, &config, &clipboard).keep(&reason);
    Err(kept.problem.unwrap_or(reason))
}

pub fn render(document: &Document) -> Result<Arc<CaptureFrame>, String> {
    render_document_arc(document).map_err(|err| err.to_string())
}

/// The format to write a file of that name in: what its extension says, or `usual` when it has
/// none.
pub fn format_of(path: &Path, usual: ImageFormat) -> Result<ImageFormat, String> {
    let Some(extension) = path.extension() else {
        return Ok(usual);
    };
    ImageFormat::from_path(path).ok_or_else(|| {
        let extension = extension.to_string_lossy();
        format!("Veil writes png, webp and jpg images, not {extension}")
    })
}

/// A picture with everything drawn on it, and how it is to be written.
pub struct Rendered<'a> {
    document: Option<&'a Document>,
    pub image: Arc<CaptureFrame>,
    pub format: ImageFormat,
    /// The format that was wanted instead, for which the image is too large.
    too_large_for: Option<ImageFormat>,
    jpeg_quality: u8,
    config: &'a Config,
    clipboard: &'a Clipboard,
}

impl<'a> Rendered<'a> {
    pub fn new(
        document: &'a Document,
        config: &'a Config,
        clipboard: &'a Clipboard,
    ) -> Result<Self, String> {
        let usual = &config.general;
        let format = document.export_format.unwrap_or(usual.format);
        let quality = document.jpeg_quality.unwrap_or(usual.jpeg_quality);
        let image = render(document)?;
        Ok(Self {
            document: Some(document),
            ..Self::written(image, format, quality, config, clipboard)
        })
    }

    /// A picture there is nothing to draw on.
    pub fn of(image: Arc<CaptureFrame>, config: &'a Config, clipboard: &'a Clipboard) -> Self {
        let usual = &config.general;
        Self::written(image, usual.format, usual.jpeg_quality, config, clipboard)
    }

    fn written(
        image: Arc<CaptureFrame>,
        wanted: ImageFormat,
        jpeg_quality: u8,
        config: &'a Config,
        clipboard: &'a Clipboard,
    ) -> Self {
        let format = format_that_fits(wanted, image.width, image.height);
        Self {
            document: None,
            image,
            format,
            too_large_for: (format != wanted).then_some(wanted),
            jpeg_quality,
            config,
            clipboard,
        }
    }

    pub fn encode(&self, format: ImageFormat) -> Result<Vec<u8>, String> {
        encode_image(&self.image, format, self.jpeg_quality).map_err(|err| err.to_string())
    }

    /// Copy it, now that for this `reason` it could not go where it was meant to.
    fn keep(&self, reason: &str) -> Done {
        let done = self.copy_or_save();
        let problem = match &done.problem {
            Some(also) => format!("{reason}; {also}"),
            None => format!("{reason}. Copied instead"),
        };
        Done {
            title: "Could not write the image".into(),
            problem: Some(problem),
            ..done
        }
    }

    fn copy_for_request(&self, leaving: Option<&Stop>) -> Done {
        let mut done = self.copy_or_save();
        if leaving.is_some()
            && (super::after::watches(&self.config.after_capture)
                || done.has_text_for_ditox(self.config))
        {
            done.since = Some(self.clipboard.watch(leaving));
        }
        done
    }

    /// Copy it, or save it when that is not possible: what it shows may never be there again.
    pub fn copy_or_save(&self) -> Done {
        let reason = match self.copy() {
            Ok(done) => return done,
            Err(reason) => reason,
        };
        let done = match self.save(None).or_else(|_| self.save_elsewhere(None)) {
            Ok(path) => Done {
                problem: Some(format!(
                    "could not copy: {reason}. Saved as {} instead",
                    path.display()
                )),
                saved: Some(path.clone()),
                ..Done::new("Could not copy", format!("Saved as {}", name_of(&path)))
            },
            Err(also) => Done {
                problem: Some(format!(
                    "could not copy: {reason}. Could not save either: {also}"
                )),
                ..Done::new("Could not copy or save", reason)
            },
        };
        done.with_image(Arc::clone(&self.image))
    }

    /// Save it, and copy it first when that was asked for or is how it was set up. `turn` is over
    /// once the clipboard has what it gets: a folder may take long to have its file. What somebody
    /// chose and cannot be saved is copied in any case, and goes somewhere else when by then there
    /// is something newer in the clipboard.
    fn save_or_copy(
        &self,
        request: &CaptureRequest,
        turn: MutexGuard<'_, ()>,
        leaving: Option<&Stop>,
    ) -> Result<Done, String> {
        let asked = request.output_path.as_deref();
        let copies =
            self.config.general.copy_after_save || request.on_release == Some(OnRelease::Copy);
        let copied = copies.then(|| self.copy());
        let since = self.clipboard.watch(leaving);
        drop(turn);
        let reason = match self.save(asked) {
            Ok(path) => {
                let mut done = self.saved(path, copied);
                if let Some(format) = self.too_large_for.filter(|_| asked.is_none()) {
                    done.detail = format!("{} · too large for {}", done.detail, format.label());
                }
                done.since = Some(since);
                return Ok(done);
            }
            Err(reason) => reason,
        };
        if asked.is_some() && request.target != CaptureTarget::Region {
            // Nobody chose it, and it can be taken again.
            let is_there = matches!(copied, Some(Ok(_))) && since.is_newest();
            return Err(if is_there {
                format!("{reason}. The picture is in the clipboard")
            } else {
                reason
            });
        }
        let mut since = since;
        let copied = match copied {
            None => {
                let _turn = self.clipboard.turn();
                since.is_newest().then(|| {
                    let copied = self.copy();
                    since = self.clipboard.watch(leaving);
                    copied
                })
            }
            copied => copied.filter(|_| since.is_newest()),
        };
        if let Some(Ok(done)) = copied {
            return Ok(Done {
                since: Some(since),
                title: "Could not save".into(),
                detail: format!("Copied instead · {reason}"),
                problem: Some(format!("{reason}. Copied instead")),
                ..done
            });
        }
        let done = match self.save_elsewhere(asked) {
            Ok(path) => {
                let told = format!(
                    "{reason}. Saved as {} instead",
                    veil_platform::folders().short(&path)
                );
                Done {
                    saved: Some(path),
                    since: Some(since),
                    problem: Some(told.clone()),
                    ..Done::new("Could not save there", told)
                }
            }
            Err(also) => Done {
                problem: Some(format!("{reason}. Nor could it go elsewhere: {also}")),
                ..Done::new("Could not save or copy", reason)
            },
        };
        Ok(done.with_image(Arc::clone(&self.image)))
    }

    /// Save it wherever that can be done, when it is nowhere else and could not be saved as `asked`,
    /// or where captures usually go.
    pub fn save_elsewhere(&self, asked: Option<&Path>) -> Result<PathBuf, String> {
        if asked.is_some()
            && let Ok(path) = self.save(None)
        {
            return Ok(path);
        }
        let bytes = self.encode(self.format)?;
        let folders = veil_platform::folders();
        let path = Config::default().next_save_path(&folders, Local::now(), self.format);
        // It is on another disk than the home of whoever uses it, and nobody else reads there.
        let last = veil_ipc::socket_path().with_file_name(name_of(&path));
        save_new(&path, &bytes)
            .or_else(|_| save_new(&last, &bytes))
            .map_err(|err| err.to_string())
    }

    fn for_ocr(&self) -> Option<Document> {
        let config = self.config;
        if !(config.ditox.enabled && config.ditox.ingest_ocr_sibling && config.ocr.enabled) {
            return None;
        }
        let (width, height) = (self.image.width, self.image.height);
        let pixels = u64::from(width) * u64::from(height);
        if pixels > INDEX_PIXELS {
            return None;
        }
        let mut scale = 1.0;
        if let Some(doc) = self.document {
            if doc.clean_frame
                || doc.resize != veil_core::document::ImageResize::Original
                || doc.export_scale != veil_core::ExportScale::Native
            {
                return (doc.native_pixels() <= INDEX_PIXELS).then(|| doc.clone());
            }
            scale = doc.source_scale;
        }
        if ocr::enlargement(&config.ocr, scale, pixels) == 1 {
            return None;
        }
        let mut doc = Document::new(
            Arc::clone(&self.image),
            PhysicalRect::new(0, 0, width, height),
        );
        doc.source_scale = scale;
        Some(doc)
    }

    fn copy(&self) -> Result<Done, String> {
        let png = self.encode(ImageFormat::Png)?;
        self.clipboard.copy_image(&self.image, &png)?;
        let title = format!("Copied {}", size_of(&self.image));
        let mut done =
            Done::new(title, "PNG ready on clipboard").with_image(Arc::clone(&self.image));
        done.copied = Some(Arc::new(png));
        if done.has_text_for_ditox(self.config) {
            done.document = self.for_ocr();
        }
        Ok(done)
    }

    /// Write it under exactly the name asked for, or under one of its own that is not taken.
    pub fn save(&self, asked: Option<&Path>) -> Result<PathBuf, String> {
        match asked {
            Some(path) => {
                let bytes = self.encode(format_of(path, self.format)?)?;
                save_atomic(path, &bytes).map(|()| path.to_path_buf())
            }
            None => {
                let folders = veil_platform::folders();
                let path = self
                    .config
                    .next_save_path(&folders, Local::now(), self.format);
                save_new(&path, &self.encode(self.format)?)
            }
        }
        .map_err(|err| err.to_string())
    }

    /// It is at `path`, and in the clipboard as well if it was `copied`.
    fn saved(&self, path: PathBuf, copied: Option<Result<Done, String>>) -> Done {
        let title = format!("Saved {}", size_of(&self.image));
        let mut done = Done::new(title, name_of(&path)).with_image(Arc::clone(&self.image));
        done.saved = Some(path);
        match copied {
            Some(Ok(copy)) => (done.copied, done.document) = (copy.copied, copy.document),
            Some(Err(err)) => done.detail = format!("{} · not copied: {err}", done.detail),
            None => {}
        }
        done
    }
}

fn size_of(image: &CaptureFrame) -> String {
    format!("{} × {}", image.width, image.height)
}

pub fn name_of(path: &Path) -> String {
    let name = path.file_name().unwrap_or(path.as_os_str());
    name.to_string_lossy().into_owned()
}

/// As much of `text` as fits in a notice.
fn beginning_of(text: &str) -> String {
    let line = text.lines().find(|line| !line.trim().is_empty());
    line.unwrap_or_default().trim().chars().take(48).collect()
}

#[cfg(test)]
mod tests {
    use std::fs;
    #[cfg(unix)]
    use std::io::BufReader;

    #[cfg(unix)]
    use veil_core::CommandLine;

    use super::*;

    /// A folder of the test's own, removed with what it holds at the end.
    struct Folder(PathBuf);

    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("veil-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn names(&self) -> Vec<String> {
            let entries = fs::read_dir(&self.0).unwrap();
            let mut names: Vec<_> = entries
                .map(|entry| name_of(&entry.unwrap().path()))
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Folder {
        fn drop(&mut self) {
            for entry in fs::read_dir(&self.0).unwrap() {
                fs::remove_file(entry.unwrap().path()).unwrap();
            }
            fs::remove_dir(&self.0).unwrap();
        }
    }

    fn blank(width: u32, height: u32) -> Document {
        let frame = Arc::new(CaptureFrame::blank(width, height));
        Document::new(frame, PhysicalRect::new(0, 0, width, height))
    }

    fn document() -> Document {
        blank(8, 6)
    }

    fn done(
        action: SessionAction,
        config: &Config,
        request: &CaptureRequest,
    ) -> Result<Option<Done>, String> {
        perform(action, config, request, &Clipboard::new(false), None)
    }

    fn quiet() -> Config {
        let mut config = Config::default();
        config.general.copy_after_save = false;
        config
    }

    #[test]
    fn a_name_that_was_asked_for_decides_the_format() {
        let folder = Folder::new("asked-name");
        for (name, start) in [
            ("a.png", &b"\x89PNG"[..]),
            ("b.JPG", b"\xff\xd8"),
            ("c.webp", b"RIFF"),
            ("no-extension", b"\x89PNG"),
        ] {
            let request = CaptureRequest {
                output_path: Some(folder.0.join(name)),
                ..CaptureRequest::default()
            };
            let done = done(SessionAction::SavePng(document()), &quiet(), &request);
            let done = done.unwrap().unwrap();
            assert_eq!(done.title, "Saved 8 × 6");
            assert_eq!(done.saved, request.output_path);
            assert!(
                fs::read(folder.0.join(name)).unwrap().starts_with(start),
                "{name}"
            );
        }
    }

    #[test]
    fn saves_of_the_same_moment_keep_their_own_files() {
        let folder = Folder::new("same-moment");
        let mut config = quiet();
        config.general.save_dir = folder.0.to_string_lossy().into_owned();
        config.general.filename_template = "shot".into();
        for _ in 0..3 {
            let action = SessionAction::SavePng(document());
            done(action, &config, &CaptureRequest::default()).unwrap();
        }
        assert_eq!(folder.names(), ["shot (2).png", "shot (3).png", "shot.png"]);
    }

    /// Save a picture of noise as `slow.png` in `folder`, where writing goes on only once `read` is
    /// told that somebody else has had a turn. That is all there is to see of a slow disk.
    #[cfg(unix)]
    fn save_slowly(folder: &Folder, read: impl FnOnce(&Path, &Clipboard) + Send) -> Done {
        let slow = folder.0.join("slow.png");
        let made = std::process::Command::new("mkfifo").arg(&slow).status();
        assert!(made.unwrap().success());
        // More than a pipe holds.
        let noise = (0..200 * 200 * 4_u64).map(|at| ((at * at * 7919) >> 9) as u8);
        let noise = CaptureFrame::new(200, 200, noise.collect::<Vec<_>>()).unwrap();
        let mut config = quiet();
        config.general.save_dir = folder.0.to_string_lossy().into_owned();
        config.general.filename_template = "shot".into();
        let request = CaptureRequest {
            output_path: Some(slow.clone()),
            ..CaptureRequest::default()
        };
        let clipboard = Clipboard::new(false);
        let turn = clipboard.turn();
        std::thread::scope(|scope| {
            scope.spawn(|| {
                drop(clipboard.turn());
                read(&slow, &clipboard);
            });
            let picture = Rendered::of(Arc::new(noise), &config, &clipboard);
            picture.save_or_copy(&request, turn, None).unwrap()
        })
    }

    /// The next capture may be copied while a folder that is slow gets its file.
    #[cfg(unix)]
    #[test]
    fn a_turn_is_over_before_the_file_is_there() {
        let folder = Folder::new("turn");
        let done = save_slowly(&folder, |slow, _| {
            assert!(fs::read(slow).unwrap().starts_with(b"\x89PNG"));
        });
        assert_eq!(done.problem, None);
        assert_eq!(folder.names(), ["slow.png"]);
    }

    /// Something newer in the clipboard is not replaced by what should have gone to a file.
    #[cfg(unix)]
    #[test]
    fn a_save_that_fails_late_goes_elsewhere() {
        let folder = Folder::new("late");
        let done = save_slowly(&folder, |slow, clipboard| {
            clipboard.pretend_to_copy();
            // It is closed before all of it has been read.
            drop(fs::File::open(slow).unwrap());
        });
        assert!(done.copied.is_none());
        assert_eq!(done.saved, Some(folder.0.join("shot.png")));
        let told = done.problem.unwrap();
        assert!(
            told.contains("slow.png") && told.contains("shot.png"),
            "{told}"
        );
        assert_eq!(folder.names(), ["shot.png", "slow.png"]);
    }

    #[cfg(unix)]
    #[test]
    fn ditox_is_told_only_what_the_configuration_allows() {
        let document = blank(32, 32);
        let mut config = Config::default();
        config.ocr.engine = veil_core::OcrEngine::Command;
        config.ocr.command = CommandLine::Line("echo Captured error code E-42".into());
        let png = encode_image(&document.source, ImageFormat::Png, 100).unwrap();
        let texts =
            |config: &Config| texts_in(&document.source, &png, None, config, &Stop::default());
        assert_eq!(texts(&config), ["Captured error code E-42"]);

        config.ocr.enabled = false;
        assert!(texts(&config).is_empty());
        config.ocr.enabled = true;
        config.ditox.ingest_ocr_sibling = false;
        assert!(texts(&config).is_empty());
    }

    /// Small letters are read worse.
    #[cfg(unix)]
    #[test]
    fn the_text_for_ditox_is_read_from_all_pixels() {
        let mut config = Config::default();
        config.ditox.ingest_qr_sibling = false;
        config.ocr.engine = veil_core::OcrEngine::Command;
        // Where a PNG says how wide and how high it is.
        let sides = "head -c 24 | tail -c 8 | od -An -tu1";
        config.ocr.command = CommandLine::Words(["sh", "-c", sides].map(String::from).into());
        let mut document = blank(80, 60);
        document.export_scale = veil_core::ExportScale::Half;
        let image = render(&document).unwrap();
        assert_eq!(size_of(&image), "40 × 30");
        let clipboard = Clipboard::new(false);
        let result = Rendered::new(&document, &config, &clipboard).unwrap();
        let source = result.for_ocr().unwrap();
        let png = result.encode(ImageFormat::Png).unwrap();
        let texts = texts_in(&image, &png, Some(&source), &config, &Stop::default());
        let sides: Vec<_> = texts[0].split_whitespace().collect();
        assert_eq!(sides, ["0", "0", "0", "80", "0", "0", "0", "60"]);
    }

    #[cfg(unix)]
    #[test]
    #[allow(unsafe_code)]
    fn a_copy_reaches_the_clipboard_and_then_ditox() {
        use std::os::unix::net::UnixListener;

        let folder = Folder::new("copy");
        let (clipboard, socket) = (folder.0.join("clipboard.png"), folder.0.join("ditox.sock"));
        let listener = UnixListener::bind(&socket).unwrap();
        let ditox = std::thread::spawn(move || {
            // One only looks whether it is there.
            let (mut stream, asked) = listener
                .incoming()
                .find_map(|stream| {
                    let mut stream = BufReader::new(stream.unwrap());
                    let asked = ditox_bridge::read_frame(&mut stream).unwrap()?;
                    Some((stream.into_inner(), asked))
                })
                .unwrap();
            let stored = br#"{"jsonrpc":"2.0","id":1,"result":{"stored":true,"id":7,"reason":""}}"#;
            stream
                .write_all(&ditox_bridge::encode_frame(stored))
                .unwrap();
            String::from_utf8(asked).unwrap()
        });
        let mut config = Config::default();
        config.ocr.engine = veil_core::OcrEngine::Command;
        config.ocr.command = CommandLine::Line("echo hello-from-veil-ocr".into());
        config.ditox.ingest_qr_sibling = false;

        // SAFETY: no other test of this program reads or writes these two variables.
        unsafe {
            std::env::set_var("VEIL_CLIPBOARD_MOCK", &clipboard);
            std::env::set_var("DITOX_SOCKET", &socket);
        }
        let done = done(
            SessionAction::CopyPng(blank(40, 32)),
            &config,
            &CaptureRequest::default(),
        );
        let done = done.unwrap().unwrap();
        assert_eq!(done.title, "Copied 40 × 32");
        assert!(done.document.is_none());
        assert!(done.has_text_for_ditox(&config));
        assert!(fs::read(&clipboard).unwrap().starts_with(b"\x89PNG"));
        done.index(&config, &Stop::default());
        let asked = ditox.join().unwrap();
        unsafe {
            std::env::remove_var("VEIL_CLIPBOARD_MOCK");
            std::env::remove_var("DITOX_SOCKET");
        }
        assert!(asked.contains(r#""method":"clipboard.ingest""#));
        assert!(asked.contains(r#""kind":"text""#));
        // "hello-from-veil-ocr" in base64.
        assert!(asked.contains("aGVsbG8tZnJvbS12ZWlsLW9jcg=="));
    }

    #[test]
    fn a_capture_that_cannot_be_saved_is_told_and_kept() {
        let folder = Folder::new("not-a-folder");
        let mut config = quiet();
        // Where the folder should go there is a file.
        let file = folder.0.join("file");
        fs::write(&file, b"").unwrap();
        config.general.save_dir = file.to_string_lossy().into_owned();
        let request = CaptureRequest {
            target: CaptureTarget::Screen,
            output_path: Some(file.join("asked.png")),
            ..CaptureRequest::default()
        };
        let reason = done(SessionAction::SavePng(document()), &config, &request)
            .err()
            .unwrap();
        assert!(
            reason.contains("asked.png") || reason.contains("file"),
            "{reason}"
        );
        assert_eq!(folder.names(), ["file"]);
    }

    #[test]
    fn a_picture_too_large_for_webp_is_saved_as_png() {
        let folder = Folder::new("too-large");
        let mut config = quiet();
        config.general.save_dir = folder.0.to_string_lossy().into_owned();
        config.general.filename_template = "page".into();
        config.general.format = ImageFormat::Webp;
        let save = |height, output_path| {
            let request = CaptureRequest {
                target: CaptureTarget::Screen,
                output_path,
                ..CaptureRequest::default()
            };
            done(SessionAction::SavePng(blank(20, height)), &config, &request)
        };
        let detail = |height| save(height, None).unwrap().unwrap().detail;
        assert_eq!(detail(16_383), "page.webp");
        assert_eq!(detail(16_384), "page.png · too large for WebP");
        assert_eq!(folder.names(), ["page.png", "page.webp"]);

        let asked = folder.0.join("asked.webp");
        let reason = save(16_384, Some(asked)).err().unwrap();
        assert!(reason.contains("at most 16383 pixels"), "{reason}");
        assert_eq!(folder.names(), ["page.png", "page.webp"]);
    }

    #[test]
    fn the_name_of_a_file_says_its_format() {
        let of = |name: &str| format_of(Path::new(name), ImageFormat::Webp);
        assert_eq!(of("/a.b/shot"), Ok(ImageFormat::Webp));
        assert_eq!(of("shot.PNG"), Ok(ImageFormat::Png));
        assert_eq!(of("shot.jpeg"), Ok(ImageFormat::Jpeg));
        assert_eq!(
            of("shot.gif"),
            Err("Veil writes png, webp and jpg images, not gif".into())
        );
    }

    #[test]
    fn background_ocr_keeps_only_the_pixels_it_needs() {
        let mut config = Config::default();
        config.ocr.engine = veil_core::OcrEngine::Command;
        let clipboard = Clipboard::new(false);
        let mut document = blank(100, 50);
        let source = |doc: &Document, config: &Config| {
            Rendered::new(doc, config, &clipboard).unwrap().for_ocr()
        };
        assert!(source(&document, &config).is_none());
        document.clean_frame = true;
        assert!(source(&document, &config).is_some());
        config.ditox.ingest_ocr_sibling = false;
        assert!(source(&document, &config).is_none());
    }

    #[test]
    fn only_what_may_have_text_is_read_for_ditox() {
        let copied = |width, height| Done {
            copied: Some(Arc::default()),
            ..Done::default().with_image(Arc::new(CaptureFrame::blank(width, height)))
        };
        let config = Config::default();
        assert!(copied(300, 200).has_text_for_ditox(&config));
        assert!(!copied(300, 31).has_text_for_ditox(&config));
        assert!(!copied(2_000, 10_001).has_text_for_ditox(&config));
        let saved = Done {
            copied: None,
            ..copied(300, 200)
        };
        assert!(!saved.has_text_for_ditox(&config));
    }

    #[test]
    fn a_notice_shows_the_first_line_with_something_in_it() {
        assert_eq!(beginning_of("\n   \n  hello world \nmore"), "hello world");
        assert_eq!(beginning_of(""), "");
        assert_eq!(beginning_of(&"ñ".repeat(80)).chars().count(), 48);
    }
}
