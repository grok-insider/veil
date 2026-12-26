//! Everything in any order. Whatever a person does, the session stays sound, a redaction stays on
//! its pixels, and undo and redo know every state there was.

use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use super::*;
use crate::geometry::{AnnotationHandle, annotation_bounds, annotation_handles};

/// Numbers that are the same every time.
pub(super) struct Dice(pub(super) u64);

impl Dice {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let z = (self.0 ^ (self.0 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        let z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    pub(super) fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }

    fn between(&mut self, low: f32, high: f32) -> f32 {
        low + (high - low) * (self.next() >> 40) as f32 / (1u64 << 24) as f32
    }

    pub(super) fn of<T: Copy>(&mut self, some: &[T]) -> T {
        some[self.below(some.len())]
    }

    /// Also what makes no sense.
    fn odd(&mut self, low: f32, high: f32) -> f32 {
        if self.one_in(12) {
            self.of(&[f32::NAN, f32::INFINITY, f32::NEG_INFINITY, 0.0, -1.0, 1e30])
        } else {
            self.between(low, high)
        }
    }
}

/// What an action may do to the layers there are.
#[derive(Clone, Copy, PartialEq)]
enum May {
    ChangeNothing,
    Change(Option<u64>),
    /// It comes after what is being dragged, which is a step of its own.
    ComeAfter(Option<u64>),
    GoThroughTime,
}

type State = (ViewState, Vec<Layer>, Vec<Layer>);

struct Walk {
    s: SelectionSession,
    dice: Dice,
    /// Whether the button is down.
    down: bool,
    /// What was chosen on another screen.
    elsewhere: Choices,
    is_one_of_two: bool,
    /// How everything was after so many steps.
    times: Vec<State>,
    /// What could be redone before the last step.
    ahead: Vec<State>,
    log: Vec<String>,
}

const TOOLS: [Tool; 12] = [
    Tool::Select,
    Tool::Arrow,
    Tool::Rect,
    Tool::Freehand,
    Tool::Highlighter,
    Tool::Redact,
    Tool::Text,
    Tool::Step,
    Tool::Spotlight,
    Tool::SmartErase,
    Tool::Eraser,
    Tool::Eyedropper,
];

impl Walk {
    fn new(monitor: MonitorGeometry, seed: u64) -> Self {
        let s = session_on(monitor);
        let times = vec![s.state()];
        Self {
            elsewhere: s.choices(),
            s,
            dice: Dice(seed),
            down: false,
            is_one_of_two: false,
            times,
            ahead: Vec::new(),
            log: Vec::new(),
        }
    }

    /// A place where something can be expected, or any.
    fn place(&mut self) -> Pt {
        let (vw, vh) = self.s.view_size();
        let some = self.dice.below(self.s.layers.len().max(1));
        let near = |dice: &mut Dice, at: Pt| {
            Pt::new(
                at.x + dice.between(-9.0, 9.0),
                at.y + dice.between(-9.0, 9.0),
            )
        };
        match self.dice.below(8) {
            0 | 1 => {
                if let Some(layer) = self.s.layers.get(some) {
                    let handles = annotation_handles(&layer.annotation, self.s.tool_scale());
                    let at = self.dice.of(&handles).1;
                    return near(&mut self.dice, at);
                }
            }
            2 => {
                if let Some(bounds) = self
                    .s
                    .layers
                    .get(some)
                    .and_then(|layer| self.s.layer_bounds(layer.id))
                {
                    return near(&mut self.dice, bounds.center());
                }
            }
            3 => {
                if let Some(crop) = self.s.crop {
                    let handle = self.dice.of(&Handle::PERIMETER);
                    return near(&mut self.dice, handle.center(crop));
                }
            }
            4 | 5 => {
                if let Some(crop) = self.s.crop {
                    let (x, y) = (
                        self.dice.between(0.0, crop.w),
                        self.dice.between(0.0, crop.h),
                    );
                    return Pt::new(crop.x + x, crop.y + y);
                }
            }
            6 => {
                return Pt::new(
                    self.dice.between(-vw, vw * 2.0),
                    self.dice.between(-vh, vh * 2.0),
                );
            }
            _ => {}
        }
        Pt::new(self.dice.between(0.0, vw), self.dice.between(0.0, vh))
    }

    fn any_layer(&mut self) -> u64 {
        let ids = self.s.ids();
        if ids.is_empty() || self.dice.one_in(20) {
            9999
        } else {
            self.dice.of(&ids)
        }
    }

    fn any_region(&mut self) -> PhysicalRect {
        let (w, h) = (
            self.s.monitor.physical_width,
            self.s.monitor.physical_height,
        );
        let mut side = |most: u32| self.dice.below(most as usize * 2) as u32;
        PhysicalRect::new(side(w) / 2, side(h) / 2, side(w), side(h))
    }

    /// Does something.
    fn act(&mut self) -> May {
        let s = &mut self.s;
        let dice = &mut self.dice;
        let on = dice.one_in(2);
        let mut say = |what: String| self.log.push(what);
        // The one that a drag, a key or a button is about.
        let held = match s.hovered() {
            Some(Target::Layer(id) | Target::LayerHandle(id, _)) if s.press.is_some() => Some(id),
            _ => None,
        };
        let selected = s.selected;
        match dice.below(105) {
            // The buttons for the size of the file come with a region.
            46 | 47 | 100 if self.is_one_of_two && !s.has_region() => {}
            // Undo and redo are for whoever knows what was done on the other screen.
            78..89 if self.is_one_of_two => {}
            0..30 => {
                let pt = self.place();
                let s = &mut self.s;
                if self.down && self.dice.one_in(20) {
                    // The button was let go, and nobody said so.
                    self.log.push(format!("down again {pt:?}"));
                    self.down = false;
                    s.on_drag_down(pt);
                    s.on_drag_up(pt, true);
                    return May::Change(held);
                }
                if self.down {
                    if self.dice.one_in(4) {
                        self.down = false;
                        let cancelled = self.dice.one_in(6);
                        self.log.push(format!("up {pt:?} {cancelled}"));
                        s.on_drag_up(pt, cancelled);
                    } else {
                        self.log.push(format!("move {pt:?}"));
                        s.on_drag_move(pt);
                    }
                    return May::Change(held);
                }
                if self.dice.one_in(3) {
                    self.log.push(format!("hover {pt:?}"));
                    s.on_pointer_move(pt);
                } else {
                    self.log.push(format!("down {pt:?}"));
                    s.on_drag_down(pt);
                    self.down = true;
                }
            }
            30..34 => {
                let tool = dice.of(&TOOLS);
                say(format!("tool {tool:?}"));
                s.select_tool(tool);
            }
            34 => {
                say(format!("shift {on}"));
                s.hold_modifiers(on, dice.one_in(8));
            }
            35 => {
                say(format!("space {on}"));
                s.hold(on);
            }
            36 => {
                say("multi region".into());
                s.toggle_multi_region();
            }
            37..41 => {
                let (dx, dy) = (dice.below(21) as i32 - 10, dice.below(21) as i32 - 10);
                say(format!("nudge {dx} {dy}"));
                s.nudge(dx, dy);
                return May::Change(selected);
            }
            41 => {
                let (dw, dh) = (dice.below(2001) as i32 - 1000, dice.below(21) as i32 - 10);
                say(format!("resize region {dw} {dh}"));
                s.resize_region(dw, dh);
            }
            42..45 => {
                let turn = dice.of(&TURNS);
                say(format!("{turn:?}"));
                s.apply_transform(turn);
            }
            45 => {
                say("reset transforms".into());
                s.reset_transforms();
            }
            46 => {
                let percent = dice.below(500) as u16;
                say(format!("percent {percent}"));
                s.set_resize_percent(percent);
            }
            47 => {
                let mut side = || (!dice.one_in(3)).then(|| dice.below(9000) as u32);
                let (w, h) = (side(), side());
                s.resize_lock_aspect = on;
                say(format!("size {w:?} {h:?} {on}"));
                s.set_resize_custom(w, h);
            }
            48 => {
                let aspect = dice.of(&AspectPreset::ALL);
                say(format!("aspect {aspect:?}"));
                s.set_aspect_preset(aspect);
            }
            49 => {
                say("full screen".into());
                s.select_fullscreen();
            }
            50 => {
                let region = self.any_region();
                self.log.push(format!("region {region:?}"));
                self.s.select_physical_region(region);
            }
            51 => {
                say(format!("options edit {on}"));
                s.begin_options_edit();
            }
            52 => {
                say(format!("options done {on}"));
                s.end_options_edit(on);
                return May::ChangeNothing;
            }
            53..60 => {
                let value = dice.odd(0.0, 80.0);
                let which = dice.below(20);
                say(format!("option {which} {value} {on}"));
                match which {
                    0 => s.set_color(dice.of(&PALETTE_6)),
                    1 => s.set_stroke_width(value),
                    2 => s.adjust_stroke_width(value - 40.0),
                    3 => s.set_arrow_double(on),
                    4 => s.set_arrow_dashed(on),
                    5 => s.set_shape_kind(dice.of(&[ShapeKind::Rect, ShapeKind::Ellipse])),
                    6 => s.set_rect_fill(dice.of(&[
                        FillStyle::Outline,
                        FillStyle::Tinted,
                        FillStyle::Solid,
                    ])),
                    7 => s.set_rect_corner_radius(value),
                    8 => s.set_rect_dashed(on),
                    9 => s.set_stroke_opacity(value / 80.0),
                    10 => s.set_redact_mode(dice.of(&[
                        RedactMode::Pixelate,
                        RedactMode::Blur,
                        RedactMode::Solid,
                    ])),
                    11 => s.set_redact_inverse(on),
                    12 => s.adjust_redact_strength(value as i32),
                    13 => s.set_text_bg(dice.of(&[
                        TextBg::None,
                        TextBg::DarkPill,
                        TextBg::TintedPill,
                    ])),
                    14 => s.set_text_mono(on),
                    15 => s.set_text_size(value),
                    16 => s.set_step_radius(value),
                    17 => s.set_spotlight_dim(value / 80.0),
                    18 => {
                        s.toggle_selected_style();
                    }
                    _ => {
                        let choices = s.tool_choices();
                        s.use_tools(choices);
                    }
                }
                return May::Change(selected);
            }
            60 => {
                say("delete".into());
                s.delete_selected_annotation();
            }
            61 => {
                say("clear".into());
                if dice.one_in(4) {
                    s.clear_layers();
                }
            }
            62..64 => {
                say("duplicate".into());
                s.duplicate_selected_annotation();
            }
            64 => {
                say(format!("forward {on}"));
                if on {
                    s.bring_selected_forward();
                } else {
                    s.send_selected_backward();
                }
            }
            65..69 => {
                let which = dice.below(5);
                let id = self.any_layer();
                self.log.push(format!("layer {id} {which} {on}"));
                match which {
                    0 => self.s.reorder_layer(id, self.dice.below(12)),
                    1 => self.s.toggle_layer_visible(id),
                    2 => self.s.toggle_layer_locked(id),
                    3 => self.s.set_layer_opacity(id, self.dice.odd(-0.5, 1.5)),
                    _ => self.s.delete_layer(id),
                };
            }
            69..72 => {
                let id = self.any_layer();
                self.log.push(format!("select {id}"));
                self.s.select_layer(Some(id));
            }
            72 => {
                let (w, h) = (dice.below(300) as u32, dice.below(300) as u32);
                let at =
                    on.then(|| Pt::new(dice.between(-50.0, 2000.0), dice.between(-50.0, 2000.0)));
                say(format!("paste {w} {h} {at:?}"));
                s.paste_image_layer(Arc::new(CaptureFrame::blank(w, h)), at);
                return May::ComeAfter(held);
            }
            73..77 => {
                let words = dice.of(&[
                    "",
                    "a",
                    "Some words",
                    "Zwei\nZeilen",
                    "  ",
                    "\u{1f600}\u{301}\u{4f60}",
                    "a\n\n\nb",
                ]);
                say(format!("text {words:?}"));
                return May::Change(s.commit_text(words));
            }
            77 => {
                let pt = self.place();
                self.log.push(format!("edit text {pt:?}"));
                self.s.try_begin_edit_text_at(pt);
            }
            78..85 => {
                say("undo".into());
                s.undo();
                return May::GoThroughTime;
            }
            85..89 => {
                say("redo".into());
                s.redo();
                return May::GoThroughTime;
            }
            89 => {
                say("escape".into());
                s.on_escape();
            }
            90 => {
                say("put away".into());
                if dice.one_in(3) {
                    s.put_away();
                }
            }
            91..95 => {
                let pt = self.place();
                let (s, dice) = (&mut self.s, &mut self.dice);
                let (which, factor) = (dice.below(5), dice.odd(0.2, 4.0));
                self.log.push(format!("zoom {which} {factor} {pt:?}"));
                match which {
                    0..3 => s.zoom_by(factor, pt),
                    3 => s.zoom_to_actual_size(pt),
                    _ => s.zoom_to_fit(),
                };
            }
            95 => {
                let (dx, dy) = (dice.between(-900.0, 900.0), dice.between(-900.0, 900.0));
                say(format!("pan {dx} {dy}"));
                s.pan(dx, dy);
            }
            96 => {
                let (vw, vh) = s.view_size();
                let mut windows = Vec::new();
                for _ in 0..dice.below(4) {
                    let (x, y) = (dice.between(-vw * 0.5, vw), dice.between(-vh * 0.5, vh));
                    let rect = RectF::new(x, y, dice.between(1.0, vw), dice.between(1.0, vh));
                    windows.push(WindowCandidate {
                        address: String::new(),
                        class: "a".into(),
                        title: "Ein Fenster mit einem sehr langen Titel \u{1f600}\u{1f600}".into(),
                        rect,
                    });
                }
                say(format!("windows {windows:?}"));
                s.set_windows(windows);
            }
            97 => {
                let by = dice.below(7) as i32 - 3;
                say(format!("snap {by}"));
                s.step_snap_level(by);
                if dice.one_in(8) {
                    s.toggle_window_snap();
                }
            }
            98 => {
                say("ruler".into());
                s.toggle_ruler();
                s.active_pixel_ruler();
            }
            99 => {
                say(format!("next layer {on}"));
                s.select_next_layer(on);
            }
            100 => {
                say("size of the file".into());
                s.cycle_export_scale();
            }
            101 => {
                say("layout".into());
                s.cycle_multi_layout();
            }
            102 if !self.down => {
                let color = dice.of(&PALETTE_6);
                say(format!("pick {color:?}"));
                s.pick_color(color);
                return May::Change(selected);
            }
            103 => {
                say(format!("elsewhere {on}"));
                if on {
                    self.elsewhere = s.choices();
                } else {
                    s.take_over(self.elsewhere);
                }
            }
            _ => {
                say("confirm".into());
                match dice.below(5) {
                    0 => s.confirm_copy(),
                    1 => s.confirm_pin(),
                    2 => s.confirm_record(RecordKind::Video),
                    3 => s.confirm_scrolling(),
                    _ => s.confirm_save_as(),
                };
                return May::Change(held);
            }
        }
        // Something that ends a drag may first have finished it.
        May::Change(held)
    }

    /// Tells the session how large the texts are that nobody has measured yet, as an overlay does.
    /// One that has to make room for itself is measured again.
    fn measure(&mut self) {
        let size_of = |layer: &Layer| match &layer.annotation {
            Annotation::Text {
                text,
                size,
                wrap,
                extent: None,
                ..
            } => {
                let (whole, room) = (text.len() as f32 * size, wrap.unwrap_or(f32::MAX));
                let lines = (whole / room).ceil();
                Some((layer.id, whole.min(room), lines * size))
            }
            _ => None,
        };
        for _ in 0..3 {
            let sizes: Vec<_> = self.s.layers.iter().filter_map(size_of).collect();
            for (id, width, height) in sizes {
                self.s.set_text_extent(id, width, height);
            }
        }
        let unknown = self.s.layers.iter().find_map(size_of);
        assert!(unknown.is_none(), "measured again and again: {unknown:?}");
    }

    fn step(&mut self) {
        let (mut steps, run) = (self.s.history.steps(), self.s.history.run);
        let covered = self.covered();
        let may = self.act();
        self.measure();
        self.check();
        if may != May::GoThroughTime {
            let may = match may {
                May::Change(id) | May::ComeAfter(id) => id,
                _ => None,
            };
            for (id, now) in self.covered() {
                let was = covered.iter().find(|(same, _)| *same == id);
                assert!(
                    Some(id) == may || was.is_none_or(|(_, was)| *was == now),
                    "{id} went from {was:?} to {now:?}"
                );
            }
        }
        if self.s.press.is_some() {
            return;
        }
        // Whatever changed is a step, or belongs to the last one.
        let (now, after) = (self.s.state(), self.s.history.steps());
        if may == May::GoThroughTime || after < steps {
            assert_eq!(
                now, self.times[after],
                "not what it was after {after} steps"
            );
            if may != May::GoThroughTime {
                // The last step turned out to be none, and what could be redone before it is back.
                self.times.truncate(steps);
                self.times.append(&mut self.ahead);
            }
            return;
        }
        if matches!(may, May::ComeAfter(_)) && after == steps + 2 {
            self.s.undo();
            steps += 1;
            self.times.truncate(steps);
            self.times.push(self.s.state());
            self.s.redo();
            assert_eq!(self.s.state(), now, "not what it was before undo and redo");
        }
        if after == steps {
            if now == self.times[steps] {
                return;
            }
            assert!(
                run.is_some() && run == self.s.history.run,
                "something changed without a step"
            );
        }
        if after > steps {
            assert!(now != self.times[steps], "a step that changes nothing");
            self.ahead = self.times.split_off(after.min(self.times.len()));
        }
        self.times.truncate(after);
        self.times.push(now);
        assert_eq!(self.times.len(), after + 1, "more than a step");
    }

    /// What the layers that have a rectangle cover of the picture.
    fn covered(&self) -> Vec<(u64, RectF)> {
        let doc = self.s.build_document();
        let with_rect = doc.layers.iter().filter(|layer| {
            matches!(
                layer.annotation,
                Annotation::Redact { .. }
                    | Annotation::SmartErase { .. }
                    | Annotation::Spotlight { .. }
            )
        });
        with_rect
            .map(|layer| (layer.id, covered(&doc, rect_of(&layer.annotation))))
            .collect()
    }

    fn check(&self) {
        let s = &self.s;
        let fine = |r: RectF| {
            [r.x, r.y, r.w, r.h]
                .iter()
                .all(|v| v.is_finite() && v.abs() < 1e7)
                && r.w >= 0.0
                && r.h >= 0.0
        };
        let (vw, vh) = s.view_size();
        let screen = RectF::new(0.0, 0.0, vw, vh);
        let (width, height) = (s.monitor.physical_width, s.monitor.physical_height);
        let picture = s.monitor.picture_rect();
        assert!(fine(picture) && !picture.is_empty());
        assert!(s.view.turned.is_some() || screen.meets(picture));

        // The regions.
        assert_eq!(s.crop.is_some(), !s.view.regions.is_empty());
        assert_eq!(s.all_crops().len(), s.view.regions.len());
        for region in &s.view.regions {
            assert!(
                !region.is_empty() && region.clamped_to(width, height) == *region,
                "{region:?}"
            );
        }
        for crop in s.all_crops() {
            assert!(fine(crop) && !crop.is_empty(), "{crop:?}");
            if s.view.turned.is_none() {
                assert!(
                    picture.grown(0.05).contains_rect(crop),
                    "{crop:?} in {picture:?}"
                );
            } else if s.view.zoom == Zoom::default() {
                assert!(
                    screen.grown(0.05).contains_rect(crop),
                    "{crop:?} in {screen:?}"
                );
            }
        }
        assert!(s.view.turned.is_none() || s.view.regions.len() == 1);
        // On the last pixel it is on the edge of the picture, which can be up to a point further.
        assert!(s.cursor.is_none_or(|at| screen.grown(1.0).contains(at)));

        // The phase.
        let settled = matches!(s.phase, SelectionPhase::Idle | SelectionPhase::Selected);
        assert!(settled || s.press.is_some(), "{:?}", s.phase);
        assert!(s.phase != SelectionPhase::Idle || s.crop.is_none());
        assert!(
            s.crop.is_some() || matches!(s.phase, SelectionPhase::Idle | SelectionPhase::Panning)
        );
        assert_eq!(s.draft.is_some(), s.phase == SelectionPhase::Drawing);

        // The layers.
        let mut ids = s.ids();
        assert_eq!(ids, s.kept.iter().map(|layer| layer.id).collect::<Vec<_>>());
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(
            (ids.len(), s.bounds.len()),
            (s.layers.len(), s.layers.len())
        );
        assert!(s.selected.is_none_or(|id| s.layer(id).is_some()));
        for (index, layer) in s.layers.iter().enumerate() {
            assert!(fine(s.bounds[index]), "{layer:?}");
            assert!((0.1..=1.0).contains(&layer.opacity));
            let near = annotation_bounds(&s.kept[index].annotation, s.unit);
            assert!(near.meets(s.canvas()), "{layer:?} is off the picture");
            if s.press.is_none() {
                let mut shown = s.kept[index].annotation.clone();
                shown.go(&s.to_view);
                assert_eq!(layer.annotation, shown);
            }
        }
        if let Some(draft) = &s.draft {
            assert!(fine(annotation_bounds(draft, s.tool_scale())));
        }
        assert!(s.editing.is_none() || s.crop.is_some());
        match s.hovered() {
            Some(Target::Layer(id)) => assert!(s.layer(id).is_some()),
            Some(Target::LayerHandle(id, AnnotationHandle::Box(_))) => {
                assert!(s.layer(id).is_some())
            }
            Some(Target::OtherRegion(index)) => {
                assert!(index < s.extra_crops.len() || s.press.is_some())
            }
            _ => {}
        }
        if let Some((rect, _)) = s.hovered_snap() {
            assert!(picture.grown(0.05).contains_rect(rect) && !rect.is_empty());
        }

        // The file.
        let doc = s.build_document();
        for region in doc.all_crops() {
            assert!(!region.is_empty() && region.clamped_to(width, height) == region);
        }
        assert_eq!(doc.all_crops().len(), s.view.regions.len().max(1));
        // Several regions in a row can be larger than any picture that is made larger.
        let ((whole_w, whole_h), (w, h)) = (s.picture_dims(), s.output_pixel_dims());
        let sides = 1..=whole_w.max(whole_h).max(8192);
        assert!(sides.contains(&w) && sides.contains(&h), "{w}x{h}");
    }

    /// To the beginning and to the end again.
    fn there_and_back(&mut self) {
        self.down = false;
        self.s.finish_drag();
        self.s.redo_all();
        let end = (self.s.state(), self.covered());
        let steps = self.s.history.steps();
        assert_eq!(self.s.undo_all(), steps);
        assert_eq!(
            (self.s.crop, self.s.layers.len(), self.s.phase.clone()),
            (None, 0, SelectionPhase::Idle)
        );
        assert_eq!(self.s.redo_all(), steps);
        assert_eq!((self.s.state(), self.covered()), end);
    }
}

/// Two screens of one capture, with what a daemon does for them.
struct Two {
    timeline: Timeline,
    screens: [Walk; 2],
    dice: Dice,
    /// The screen with the region.
    chosen: Option<usize>,
    /// The screen that has to give way, and has not heard of it yet.
    gives_way: Option<usize>,
    /// How both were after so many steps on each of them, and which of these times it is now.
    times: Vec<([usize; 2], [State; 2])>,
    now: usize,
    /// What could be redone before the last step.
    ahead: Vec<([usize; 2], [State; 2])>,
    log: Vec<String>,
}

impl Two {
    fn new(monitors: [MonitorGeometry; 2], seed: u64) -> Self {
        let timeline = Timeline::default();
        let mut at = 0;
        let screens = monitors.map(|monitor| {
            let mut walk = Walk::new(monitor, seed * 2 + at as u64);
            walk.s.share_history(timeline.clone(), at);
            walk.is_one_of_two = true;
            at += 1;
            walk
        });
        let mut two = Self {
            timeline,
            screens,
            dice: Dice(!seed),
            chosen: None,
            gives_way: None,
            times: Vec::new(),
            now: 0,
            ahead: Vec::new(),
            log: Vec::new(),
        };
        two.times.push(two.state());
        two
    }

    /// What was done, and how both stand now, for whoever has to find out what went wrong.
    fn note(&mut self, what: String) {
        let stand = |walk: &Walk| {
            let s = &walk.s;
            let (steps, regions) = (s.history.steps(), s.region_count());
            format!(
                "{steps} steps, {regions} regions, {} layers",
                s.layers.len()
            )
        };
        let [a, b] = self.screens.each_ref().map(stand);
        self.log.push(format!("{what} ({a}; {b})"));
    }

    fn state(&self) -> ([usize; 2], [State; 2]) {
        (
            [0, 1].map(|at| self.screens[at].s.history.steps()),
            [0, 1].map(|at| self.screens[at].s.state()),
        )
    }

    /// Notices whether there is a region on this screen now.
    fn notice(&mut self, on: usize) {
        let s = &self.screens[on].s;
        if s.phase == SelectionPhase::DraggingNew {
            return;
        }
        if !s.has_region() {
            self.chosen = self.chosen.filter(|chosen| *chosen != on);
        } else if self.chosen.replace(on) != Some(on) {
            self.gives_way = Some(1 - on);
        }
    }

    /// The other screen hears of it. Returns whether it had to put something away.
    fn give_way(&mut self) -> bool {
        self.gives_way.take().is_some_and(|other| {
            let other = &mut self.screens[other].s;
            other.commit_text("Still typed");
            other.give_way()
        })
    }

    fn travel(&mut self, way: Travel) -> bool {
        let Some(step) = self.timeline.travel(way) else {
            return false;
        };
        for &at in &step {
            let walk = &mut self.screens[at];
            assert!(walk.s.travel(way), "nothing to do on {at}");
            walk.measure();
        }
        for at in step {
            self.notice(at);
            assert!(!self.give_way(), "two regions");
        }
        true
    }

    fn step(&mut self) {
        let held = [0, 1].into_iter().find(|at| self.screens[*at].down);
        let on = held.unwrap_or_else(|| self.dice.below(2));
        let what = self.dice.below(if held.is_some() { 60 } else { 12 });
        if what < 4 {
            let way = if what < 3 { Travel::Undo } else { Travel::Redo };
            self.note(format!("{way:?}"));
            // A drag is given up instead.
            if self.screens[on].s.cancel_drag() {
                self.notice(on);
                self.give_way();
                return;
            }
            let there = if way == Travel::Undo {
                self.now.checked_sub(1)
            } else {
                Some(self.now + 1).filter(|to| *to < self.times.len())
            };
            assert_eq!(self.travel(way), there.is_some(), "{way:?}");
            self.now = there.unwrap_or(self.now);
            assert_eq!(self.state(), self.times[self.now], "after {way:?}");
            return;
        }
        // What was typed on the other one is taken first.
        if self.dice.one_in(2) && held.is_none() {
            self.screens[1 - on].s.commit_text("Typed");
            self.screens[1 - on].measure();
            self.see();
        }
        let run = self.screens[on].s.history.run;
        let acts = 1 + self.dice.below(8) / 7;
        for _ in 0..acts {
            self.screens[on].act();
            self.note(format!("{on}: {:?}", self.screens[on].log.last()));
            self.screens[on].measure();
            self.notice(on);
            let s = &self.screens[on].s;
            let goes_on = run.is_some() && run == s.history.run && s.press.is_none();
            let now = self.state();
            if goes_on && now.0 == self.times[self.now].0 {
                self.times[self.now] = now;
            }
        }
        if acts > 1 {
            // A drag that has begun would hide that there was a step before it.
            self.screens[on].down = false;
            self.screens[on].s.cancel_drag();
            self.notice(on);
        }
        self.give_way();
        for walk in &mut self.screens {
            walk.measure();
            walk.check();
        }
        if self.screens.iter().any(|walk| walk.s.press.is_some()) {
            return;
        }
        let regions = self.screens.iter().filter(|walk| walk.s.has_region());
        assert!(regions.count() < 2, "two regions");
        self.see();
    }

    /// Remembers how it is after another step. After more than one it goes back and forth to see
    /// what was in between.
    fn see(&mut self) {
        let seen = self.state();
        let before = self.times[self.now].clone();
        if seen == before {
            return;
        }
        let count = |state: &([usize; 2], [State; 2])| state.0[0] + state.0[1];
        if count(&seen) < count(&before) {
            // The last step turned out to be none.
            self.now -= 1;
            assert_eq!(seen, self.times[self.now], "after a step that was none");
            self.times.truncate(self.now + 1);
            self.times.append(&mut self.ahead);
            return;
        }
        assert_ne!(seen.0, before.0, "something changed without a step");
        self.ahead = self.times.split_off(self.now + 1);
        if count(&seen) == count(&before) + 1 {
            self.times.push(seen);
            self.now += 1;
            return;
        }
        self.ahead.clear();
        let mut new = vec![seen];
        while self.state().0 != before.0 {
            assert!(self.travel(Travel::Undo), "a step is missing");
            new.push(self.state());
        }
        assert_eq!(new.pop(), Some(before), "not as it was before");
        while let Some(next) = new.pop() {
            assert!(self.travel(Travel::Redo));
            assert_eq!(self.state(), next, "not as it was");
            self.times.push(next);
            self.now += 1;
        }
    }
}

fn screens() -> Vec<(&'static str, MonitorGeometry)> {
    vec![
        ("1", monitor(1920, 1080, 1.0)),
        ("1.25", monitor(2560, 1440, 1.25)),
        ("1.5 on its side", monitor(1440, 2560, 1.5)),
        ("2", monitor(2560, 1600, 2.0)),
        ("tiny", monitor(40, 30, 1.0)),
        ("8K", monitor(7680, 4320, 1.75)),
        (
            "an opened picture",
            opened(1500, 4000, monitor(2560, 1440, 1.25)),
        ),
        ("a small one", opened(60, 90, monitor(1920, 1080, 1.0))),
        ("a pixel", monitor(1, 1, 1.0)),
        (
            "a pixel of a picture",
            opened(1, 1, monitor(1366, 768, 1.0)),
        ),
        ("a line", opened(30_000, 1, monitor(1920, 1080, 1.5))),
        ("a high line", opened(3, 30_000, monitor(1920, 1080, 1.0))),
        ("1.6", monitor(2560, 1440, 1.6)),
        ("3", monitor(3840, 2160, 3.0)),
        ("less than 1", monitor(800, 600, 0.75)),
        (
            "not square",
            MonitorGeometry {
                logical: LogicalRect {
                    x: 0,
                    y: 0,
                    width: 900,
                    height: 700,
                },
                ..monitor(1000, 1400, 1.3)
            },
        ),
    ]
}

/// Goes on a walk, and tells how to get there again when something breaks.
fn go<W>(who: String, mut walk: W, log: fn(&W) -> &[String], how: impl FnOnce(&mut W)) {
    let how = std::panic::AssertUnwindSafe(|| how(&mut walk));
    if std::panic::catch_unwind(how).is_err() {
        let log = log(&walk);
        let last = log[log.len().saturating_sub(60)..].join("\n");
        panic!("{who}, step {}:\n{last}", log.len());
    }
}

fn walk(seed: u64, steps: usize) {
    for (name, screen) in screens() {
        let who = format!("seed {seed} on {name}");
        let how = |walk: &mut Walk| {
            (0..steps).for_each(|_| walk.step());
            walk.there_and_back();
        };
        go(who, Walk::new(screen, seed), |walk| &walk.log, how);
    }
}

fn walk_on_two(seed: u64, steps: usize) {
    let (all, mut dice) = (screens(), Dice(seed));
    let pair = [0, 1].map(|_| all[dice.below(all.len())].clone());
    let who = format!("seed {seed} on {} and {}", pair[0].0, pair[1].0);
    let two = Two::new(pair.map(|(_, monitor)| monitor), seed);
    let how = |two: &mut Two| (0..steps).for_each(|_| two.step());
    go(who, two, |two| &two.log, how);
}

/// Walks for three minutes, with other seeds every time.
fn for_long(walk: fn(u64, usize)) {
    let start = Instant::now();
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    let first = since.as_secs();
    let mut seed = first;
    while start.elapsed() < Duration::from_secs(180) {
        walk(seed, 1500);
        seed += 1;
    }
    println!("seeds {first} to {}", seed - 1);
}

#[test]
fn everything_in_any_order() {
    for seed in 0..4 {
        walk(seed, 400);
    }
}

#[test]
fn everything_in_any_order_on_two_screens() {
    for seed in 0..40 {
        walk_on_two(seed, 400);
    }
}

#[test]
#[ignore = "takes three minutes"]
fn everything_in_any_order_for_long() {
    for_long(walk);
}

#[test]
#[ignore = "takes three minutes"]
fn everything_in_any_order_on_two_screens_for_long() {
    for_long(walk_on_two);
}
