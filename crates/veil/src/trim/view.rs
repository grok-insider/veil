//! What the trimmer looks like.

use std::path::PathBuf;

use rune::{Align, Color, Cursor, Cx, El, Icon, SurfaceFit, Tx, col, el, icon, row, spacer, text};
use veil_core::RecordKind;
use veil_core::trim::{TrimQualityMode, TrimSession};

use super::clip::Clip;
use super::timeline::{MARGIN, timeline};
use super::{About, TrimState, loop_or_not, mute_or_not, set_in, set_out, sooner};
use crate::daemon::name_of;
use crate::theme::{self, Palette};

pub fn view(state: &TrimState, cx: &mut Cx<TrimState>) -> El {
    let dark = state.dark.unwrap_or_else(|| cx.system_dark());
    let p = &theme::palette(dark);
    // A click leaves the keys to the window, so that Space goes on playing the clip.
    cx.keyboard_focus_only();
    cx.press_on_return();
    cx.focus_ring(2.0, 1.0, p.stormlight);
    let window = col().key("trim-root").w_full().h_full().on_drop_files(
        |s: &mut TrimState, paths: &[PathBuf], tx| {
            tx.instant();
            if let Some(path) = paths.first() {
                s.open_file(path.clone());
            }
        },
    );
    let Some(clip) = &state.clip else {
        return window.fill(p.page).child(nothing(state, p));
    };
    window
        .fill(p.surface)
        .child(header(clip, p))
        .child(stage(clip, p))
        .child(transport(clip, p))
        .child(timeline(clip, state.cursor, cx, p))
        .child(status(state, clip, p))
        .child(footer(state, clip, p))
}

fn nothing(state: &TrimState, p: &Palette) -> El {
    let (words, color) = told(state, p)
        .unwrap_or_else(|| ("Drop a video or a GIF here to trim it".into(), p.ink_muted));
    let words = text(&words).font(theme::LABEL).color(color);
    col()
        .key("trim-empty")
        .w_full()
        .h_full()
        .px(40.0)
        .gap(12.0)
        .center()
        .child(icon(&theme::ICON_TRIM, 28.0).color(p.stormlight))
        .child(words.max_w(560.0).wrap().align(Align::Center))
        .child(word_button(
            "trim-open",
            "Open…",
            "Choose a clip (Ctrl+O)",
            Look::Plain,
            p,
            TrimState::choose_file,
        ))
}

/// What there is to say, and in which colour.
fn told(state: &TrimState, p: &Palette) -> Option<(String, Color)> {
    if let Some(note) = &state.note {
        let color = match note.about {
            About::News => p.ink,
            About::Problem => p.danger,
            About::Replacing | About::Leaving => p.stormlight,
        };
        return Some((note.text.clone(), color));
    }
    let opening = format!("Opening {}…", name_of(state.being_opened()?));
    Some((opening, p.ink_muted))
}

fn header(clip: &Clip, p: &Palette) -> El {
    let session = &clip.session;
    let media = &session.media;
    let name = name_of(&media.path);
    let badge = text(media.badge()).font(theme::KEYCAP).color(p.stormlight);
    let badge = row()
        .h(18.0)
        .px(6.0)
        .center()
        .radius(theme::RADIUS_KEYCAP)
        .fill(p.active)
        .child(badge);
    let about = format!(
        "{}×{} · {} fps · {}",
        media.width,
        media.height,
        rate(media.fps),
        TrimSession::format_timecode(media.duration_ms)
    );
    let look = |can| if can { Look::Plain } else { Look::Off };
    row()
        .key("trim-header")
        .w_full()
        .h(42.0)
        .px(MARGIN)
        .gap(8.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], p.separator)
        .child(icon(&theme::ICON_TRIM, 15.0).color(p.stormlight))
        .child(
            text(&name)
                .key("trim-name")
                .font(theme::HEADING)
                .color(p.ink)
                .shrink()
                .truncate_middle()
                .help_when_truncated(name),
        )
        .child(badge)
        .child(readout(about, p.ink_muted))
        .child(spacer())
        .child(icon_button(
            "trim-undo",
            "Undo (Ctrl+Z)",
            &theme::ICON_UNDO,
            look(session.can_undo()),
            p,
            |s, _| {
                s.edit(|session| {
                    session.undo();
                });
            },
        ))
        .child(icon_button(
            "trim-redo",
            "Redo (Ctrl+Y)",
            &theme::ICON_REDO,
            look(session.can_redo()),
            p,
            |s, _| {
                s.edit(|session| {
                    session.redo();
                });
            },
        ))
        .child(icon_button(
            "trim-reset",
            "Keep all of it again",
            &theme::ICON_RESET,
            look(session.has_timeline_edits()),
            p,
            |s, _| s.edit(TrimSession::reset),
        ))
}

fn stage(clip: &Clip, p: &Palette) -> El {
    let picture = el()
        .key("trim-preview")
        .w_full()
        .h_full()
        .pixels_fit(&clip.stage, SurfaceFit::Fit)
        .on_layout_tx(|s: &mut TrimState, [_, _, width, height], tx| {
            let pixels = |points: f32| (points * tx.scale()).round() as u32;
            s.make_room((pixels(width), pixels(height)));
            tx.live_only();
        });
    let time = TrimSession::format_timecode(clip.session.playhead_ms);
    let time = row()
        .key("trim-stage-time")
        .pin(None, None, Some(14.0), Some(10.0))
        .h(22.0)
        .px(8.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(p.surface.alpha(0.88))
        .border(1.0, p.border)
        .child(readout(time, p.ink));
    el().key("trim-stage")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(12.0)
        .fill(theme::rgba8_to_color(theme::GROUND))
        .child(picture)
        .child(time)
}

fn transport(clip: &Clip, p: &Palette) -> El {
    let session = &clip.session;
    let (play, help) = if clip.is_playing() {
        (&theme::ICON_PAUSE, "Pause (Space)")
    } else {
        (&theme::ICON_PLAY, "Play (Space)")
    };
    let cut_look = Look::lit(!session.cuts.is_empty());
    let cut = button(
        "trim-cut-mid",
        "Cut out something around the playhead (X)",
        cut_look,
        p,
        |s, _| s.cut(),
    );
    let mut transport = controls("trim-transport")
        .border_sides([1.0, 0.0, 0.0, 0.0], p.separator)
        .child(icon_button(
            "trim-play",
            help,
            play,
            Look::lit(clip.is_playing()),
            p,
            |s, _| s.act(Clip::play_or_pause),
        ))
        .child(word_button(
            "trim-step-back",
            "-1f",
            "One picture back (Left)",
            Look::Plain,
            p,
            |s, _| s.go(|session| session.step_frames(-1)),
        ))
        .child(word_button(
            "trim-step-fwd",
            "+1f",
            "One picture on (Right)",
            Look::Plain,
            p,
            |s, _| s.go(|session| session.step_frames(1)),
        ))
        .child(divider(p))
        .child(word_button(
            "trim-set-in",
            "Set In [I]",
            "Keep it from the playhead on",
            Look::Plain,
            p,
            |s, _| s.edit(set_in),
        ))
        .child(word_button(
            "trim-set-out",
            "Set Out [O]",
            "Keep it up to the playhead",
            Look::Plain,
            p,
            |s, _| s.edit(set_out),
        ))
        .child(
            cut.child(icon(&theme::ICON_SCISSORS, 12.0).color(cut_look.ink(p)))
                .child(text("Cut [X]").font(theme::LABEL).color(cut_look.ink(p))),
        )
        .child(icon_button(
            "trim-loop",
            "Play it over and over (L)",
            &theme::ICON_LOOP,
            Look::lit(session.looping),
            p,
            |s, _| s.edit(loop_or_not),
        ));
    // There may be more of them than there is room for.
    let shown = match session.cuts.as_slice() {
        [only] => Some(only),
        cuts => cuts.iter().find(|cut| session.selected_cut == Some(cut.id)),
    };
    if let Some(cut) = shown {
        let (id, length) = (cut.id, cut.duration_ms() as f64 / 1000.0);
        let words = text(format!("Cut {length:.1}s ×"));
        transport = transport.child(
            row()
                .key(format!("trim-cut-chip-{id}"))
                .role("button")
                .help("Keep this again (Delete)")
                .h(22.0)
                .px(6.0)
                .center()
                .radius(theme::RADIUS_KEYCAP)
                .fill(p.danger.alpha(0.18))
                .border(1.0, p.danger)
                .cursor(Cursor::Pointer)
                .focusable(true)
                .on_press(move |s: &mut TrimState, tx: &mut Tx| {
                    tx.instant();
                    s.edit(|session| session.remove_cut(id));
                })
                .child(words.font(theme::KEYCAP).color(p.danger)),
        );
    } else if !session.cuts.is_empty() {
        let words = format!("{} cuts", session.cuts.len());
        transport = transport.child(readout(words, p.danger));
    }
    let [start, end, kept] = [session.in_ms, session.out_ms, session.kept_duration_ms()]
        .map(TrimSession::format_timecode);
    let kept = format!("In {start} · Out {end} · Kept {kept}");
    transport.child(spacer()).child(readout(kept, p.ink))
}

/// What goes on, what there is to say, or what to know before exporting.
fn status(state: &TrimState, clip: &Clip, p: &Palette) -> El {
    let mut status = row()
        .key("trim-status")
        .w_full()
        .h(20.0)
        .px(MARGIN)
        .gap(10.0)
        .center_y();
    if let Some(export) = &state.export {
        const WIDTH: f32 = 160.0;
        let done = el()
            .w(WIDTH * export.part)
            .h_full()
            .radius(2.0)
            .fill(p.stormlight);
        let words = format!("Exporting {}%", (export.part * 100.0) as u32);
        status = status
            .child(readout(words, p.ink))
            .child(el().size(WIDTH, 4.0).radius(2.0).fill(p.active).child(done));
    }
    let hint = || {
        let plan = clip.session.plan(false).ok()?;
        let sooner = sooner(&clip.session, plan.starts_ms)?;
        let hint = format!("Fast Copy will begin {sooner} sooner, at a whole picture");
        Some((hint, p.ink_muted))
    };
    if let Some((words, color)) = told(state, p).or_else(hint) {
        status = status.child(
            text(&words)
                .key("trim-note")
                .font(theme::LABEL)
                .color(color)
                .shrink()
                .truncate()
                .help_when_truncated(words),
        );
    }
    status
}

fn footer(state: &TrimState, clip: &Clip, p: &Palette) -> El {
    let session = &clip.session;
    let format = |key, word, help, kind| {
        let look = Look::lit(session.output == kind);
        word_button(key, word, help, look, p, move |s, _| {
            s.choose(|session| session.output = kind);
        })
    };
    let footer = controls("trim-footer")
        .py(9.0)
        .child(format(
            "trim-fmt-mp4",
            "MP4",
            "Make a video of it",
            RecordKind::Video,
        ))
        .child(format(
            "trim-fmt-gif",
            "GIF",
            "Make a GIF of it",
            RecordKind::Gif,
        ))
        .child(divider(p));
    let footer = match session.output {
        RecordKind::Video => footer.children(video_options(session, p)),
        RecordKind::Gif => footer.children(gif_options(session, p)),
    };

    let is_exporting = state.export.is_some();
    let is_asked = |note: &super::Note| note.about == About::Replacing;
    let (help, look) = match session.plan(true) {
        Err(reason) => (reason.to_string(), Look::Off),
        Ok(_) if is_exporting || state.opening.is_some() => ("Not now".into(), Look::Off),
        Ok(_) => (
            format!("Write over {}", name_of(&session.media.path)),
            Look::lit(state.note.as_ref().is_some_and(is_asked)),
        ),
    };
    let replace = word_button("trim-replace", "Replace", help, look, p, |s, _| {
        s.start_export(true);
    });
    let export = if is_exporting {
        word_button(
            "trim-cancel",
            "Cancel",
            "Stop exporting and leave everything as it was",
            Look::Plain,
            p,
            |s, _| s.cancel_export(),
        )
    } else {
        let ink = p.on_stormlight;
        button(
            "trim-export",
            "Save it beside the clip (Enter)",
            Look::Plain,
            p,
            |s, _| s.start_export(false),
        )
        .px(12.0)
        .fill(p.stormlight)
        .hover(p.stormlight)
        .border(1.0, p.stormlight)
        .child(icon(&theme::ICON_SAVE, 13.0).color(ink))
        .child(text("Export").font(theme::LABEL).color(ink))
    };
    footer
        .child(spacer())
        .child(row().gap(5.0).child(replace).child(export))
}

fn video_options(session: &TrimSession, p: &Palette) -> Vec<El> {
    let plan = session.plan(false);
    let is_copy = plan.is_ok_and(|plan| plan.quality == TrimQualityMode::FastCopy);
    let quality = |key, word, help, look, quality| {
        word_button(key, word, help, look, p, move |s, _| {
            s.choose(|session| session.quality = Some(quality));
        })
    };
    let (copy_help, copy_look) = match session.copy_starts(false) {
        Ok(_) => (
            "Quick and without any loss, but it can only begin at a whole picture",
            Look::lit(is_copy),
        ),
        Err(reason) => (reason, Look::Off),
    };
    let (sound, sound_help, sound_look) = match (session.media.audio.as_slice(), session.mute_audio)
    {
        ([], _) => (&theme::ICON_VOLUME_OFF, "It has no sound", Look::Off),
        (_, true) => (&theme::ICON_VOLUME_OFF, "Keep the sound (M)", Look::Lit),
        (_, false) => (&theme::ICON_VOLUME, "Leave the sound out (M)", Look::Plain),
    };
    vec![
        quality(
            "trim-qual-copy",
            "Fast Copy",
            copy_help,
            copy_look,
            TrimQualityMode::FastCopy,
        ),
        quality(
            "trim-qual-acc",
            "Accurate",
            "Encoded again, to begin and end exactly where it was cut",
            Look::lit(!is_copy),
            TrimQualityMode::Accurate,
        ),
        icon_button("trim-mute", sound_help, sound, sound_look, p, |s, _| {
            s.choose(mute_or_not);
        }),
    ]
}

fn gif_options(session: &TrimSession, p: &Palette) -> Vec<El> {
    /// How a choice is called when it is as many or as wide as the clip.
    fn or_own(choice: Option<u32>) -> String {
        choice.map_or("own".into(), |choice| choice.to_string())
    }
    let rates = session.gif_rates().into_iter().map(|(choice, fps)| {
        let key = format!("trim-gif-fps-{}", or_own(choice));
        let look = Look::lit(fps == session.gif_rate());
        let help = "Pictures in a second";
        word_button(key, rate(fps), help, look, p, move |s, _| {
            s.choose(|session| session.gif_fps = choice);
        })
    });
    let widths = session.gif_widths().into_iter().map(|(choice, width)| {
        let key = format!("trim-gif-w-{}", or_own(choice));
        let look = Look::lit(width == session.gif_width());
        let help = "How wide it is, in pixels";
        word_button(key, width.to_string(), help, look, p, move |s, _| {
            s.choose(|session| session.gif_max_width = choice);
        })
    });
    let unit = |unit: &str| text(unit).font(theme::LABEL).color(p.ink_muted);
    let mut options: Vec<_> = rates.collect();
    options.extend([unit("fps"), divider(p)]);
    options.extend(widths);
    options.push(unit("px wide"));
    options
}

/// `60`, or `7.5` when that matters.
fn rate(fps: f64) -> String {
    let near = fps.round();
    if fps < 10.0 && (fps - near).abs() >= 0.05 {
        format!("{fps:.1}")
    } else {
        format!("{near:.0}")
    }
}

fn readout(words: String, color: Color) -> El {
    text(words).font(theme::MONO_READOUT).color(color)
}

fn divider(p: &Palette) -> El {
    el().size(1.0, 16.0).fill(p.separator)
}

/// A line of buttons, which goes on below in a narrow window.
fn controls(key: &'static str) -> El {
    row()
        .key(key)
        .w_full()
        .px(MARGIN)
        .py(6.0)
        .gap(5.0)
        .center_y()
        .flex_wrap()
}

/// What a button tells about what it is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Look {
    Plain,
    /// It is what goes on, or what was chosen.
    Lit,
    /// It cannot be used now.
    Off,
}

impl Look {
    fn lit(is_lit: bool) -> Self {
        if is_lit { Self::Lit } else { Self::Plain }
    }

    fn ink(self, p: &Palette) -> Color {
        match self {
            Self::Plain => p.ink,
            Self::Lit => p.stormlight,
            Self::Off => p.off,
        }
    }
}

/// A button with nothing in it yet.
fn button(
    key: impl Into<String>,
    help: impl Into<String>,
    look: Look,
    p: &Palette,
    press: impl Fn(&mut TrimState, &mut Tx) + 'static,
) -> El {
    let (fill, line) = match look {
        Look::Lit => (p.active, p.stormlight),
        Look::Plain | Look::Off => (p.surface, p.border),
    };
    let button = row()
        .key(key.into())
        .role("button")
        .help(help)
        .h(26.0)
        .px(8.0)
        .gap(4.0)
        .center()
        .radius(theme::RADIUS_CONTROL)
        .fill(fill)
        .border(1.0, line);
    if look == Look::Off {
        return button.disabled(true);
    }
    button
        .hover(p.raised)
        .cursor(Cursor::Pointer)
        .focusable(true)
        .on_press(move |s: &mut TrimState, tx: &mut Tx| {
            tx.instant();
            press(s, tx);
        })
}

fn word_button(
    key: impl Into<String>,
    word: impl Into<String>,
    help: impl Into<String>,
    look: Look,
    p: &Palette,
    press: impl Fn(&mut TrimState, &mut Tx) + 'static,
) -> El {
    let word = text(word.into()).font(theme::LABEL).color(look.ink(p));
    button(key, help, look, p, press).child(word)
}

fn icon_button(
    key: &'static str,
    help: &'static str,
    picture: &'static Icon,
    look: Look,
    p: &Palette,
    press: impl Fn(&mut TrimState, &mut Tx) + 'static,
) -> El {
    button(key, help, look, p, press)
        .label(help)
        .w(26.0)
        .px(0.0)
        .child(icon(picture, 13.0).color(look.ink(p)))
}
