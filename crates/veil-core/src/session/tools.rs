//! The tool in hand and its options, for what is drawn next and for the selected layer.

use serde::{Deserialize, Serialize};

use super::SelectionSession;
use super::history::Run;
use super::layers::stay_inside;
use crate::config::{Config, RedactMode};
use crate::document::{
    Annotation, CleanFrameStyle, FillStyle, Layer, PALETTE_6, RedactKind, ShapeKind, TextBg, Tool,
};
use crate::geometry::{Pt, RectF, STEP_RADII, TEXT_SIZES, annotation_bounds};
use crate::pixel::Rgba8;

const WIDTHS: (f32, f32) = (1.5, 24.0);
const MARKER_WIDTHS: (f32, f32) = (10.0, 48.0);
const CORNERS: (f32, f32) = (0.0, 32.0);
pub(super) const OPACITIES: (f32, f32) = (0.1, 1.0);
const DIMS: (f32, f32) = (0.2, 0.88);
const BLOCKS: (u32, u32) = (4, 48);
const BLURS: (u32, u32) = (2, 36);

/// How much wider than the pen the marker is.
const MARKER: f32 = 4.2;

/// How wide the marker is when the pen has this width.
fn marker_width(width: f32) -> f32 {
    (width * MARKER).clamp(12.0, 40.0)
}

/// How large a text is that goes with lines of this width.
fn text_size(width: f32) -> f32 {
    width * 3.8 + 6.0
}

/// How large a step is that goes with them.
fn step_radius(width: f32) -> f32 {
    width * 2.2 + 8.0
}

/// The nearest value within the limits, also for what is not a number.
pub(super) fn within(value: f32, (low, high): (f32, f32)) -> f32 {
    value.max(low).min(high)
}

/// The tool in hand and everything that can be chosen for the tools, in points of the monitor. It
/// can be stored, and the next capture started with it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolChoices {
    pub active: Tool,
    pub color: Rgba8,
    pub stroke_width: f32,
    pub arrow_double: bool,
    pub arrow_dashed: bool,
    pub shape_kind: ShapeKind,
    pub rect_fill: FillStyle,
    pub rect_corner_radius: f32,
    pub rect_dashed: bool,
    pub stroke_opacity: f32,
    pub highlighter_opacity: f32,
    pub redact_mode: RedactMode,
    pub redact_inverse: bool,
    pub pixelate_block_px: u32,
    pub blur_radius: u32,
    pub solid_redact_color: Rgba8,
    pub text_bg: TextBg,
    pub text_mono: bool,
    pub text_size: f32,
    pub step_radius: f32,
    pub spotlight_dim: f32,
}

impl Default for ToolChoices {
    fn default() -> Self {
        Self::from_config(&Config::default())
    }
}

impl ToolChoices {
    /// What a person has who has not chosen anything yet.
    pub fn from_config(config: &Config) -> Self {
        let look = &config.appearance;
        Self {
            active: Tool::Select,
            color: Rgba8::from_hex(&look.default_color).unwrap_or(PALETTE_6[0]),
            stroke_width: look.default_stroke_width,
            arrow_double: false,
            arrow_dashed: false,
            shape_kind: ShapeKind::Rect,
            rect_fill: FillStyle::Outline,
            rect_corner_radius: 0.0,
            rect_dashed: false,
            stroke_opacity: 1.0,
            highlighter_opacity: 0.34,
            redact_mode: look.redact_mode,
            redact_inverse: false,
            pixelate_block_px: look.pixelate_block_px,
            blur_radius: look.blur_radius,
            solid_redact_color: Rgba8::rgb(10, 10, 12),
            text_bg: TextBg::DarkPill,
            text_mono: false,
            text_size: 18.0,
            step_radius: 14.0,
            spotlight_dim: 0.58,
        }
        .within_limits()
    }

    /// Values from a file can be anything.
    fn within_limits(mut self) -> Self {
        for (value, limits) in [
            (&mut self.stroke_width, WIDTHS),
            (&mut self.rect_corner_radius, CORNERS),
            (&mut self.stroke_opacity, OPACITIES),
            (&mut self.highlighter_opacity, OPACITIES),
            (&mut self.text_size, TEXT_SIZES),
            (&mut self.step_radius, STEP_RADII),
            (&mut self.spotlight_dim, DIMS),
        ] {
            *value = within(*value, limits);
        }
        self.pixelate_block_px = self.pixelate_block_px.clamp(BLOCKS.0, BLOCKS.1);
        self.blur_radius = self.blur_radius.clamp(BLURS.0, BLURS.1);
        self
    }

    fn blacks_out(&self, tool: Tool) -> bool {
        tool == Tool::Redact && self.redact_mode == RedactMode::Solid
    }

    /// The redaction these choices make, where a point of the tools is `unit` pixels.
    fn redaction(&self, unit: f32) -> RedactKind {
        let pixels = |size: u32| ((size as f32 * unit).round() as u32).max(1);
        match self.redact_mode {
            RedactMode::Pixelate => RedactKind::Pixelate {
                block_px: pixels(self.pixelate_block_px),
            },
            RedactMode::Blur => RedactKind::Blur {
                radius: pixels(self.blur_radius),
            },
            RedactMode::Solid => RedactKind::Solid {
                color: self.solid_redact_color,
            },
        }
    }

    /// Takes over what an annotation looks like. It is in pixels of the picture.
    fn read(&mut self, ann: &Annotation, unit: f32) {
        let points = |pixels: u32| (pixels as f32 / unit).round() as u32;
        if let Some(color) = ann.color() {
            self.color = color;
        }
        match ann {
            Annotation::Arrow {
                width,
                double_headed,
                dashed,
                ..
            } => {
                self.stroke_width = width / unit;
                self.arrow_double = *double_headed;
                self.arrow_dashed = *dashed;
            }
            Annotation::Rect {
                width,
                fill,
                corner_radius,
                dashed,
                shape,
                ..
            } => {
                self.stroke_width = width / unit;
                self.rect_fill = *fill;
                self.rect_corner_radius = corner_radius / unit;
                self.rect_dashed = *dashed;
                self.shape_kind = *shape;
            }
            Annotation::Freehand { width, opacity, .. } => {
                self.stroke_width = width / unit;
                self.stroke_opacity = *opacity;
            }
            Annotation::Highlighter { width, opacity, .. } => {
                self.stroke_width = width / unit / MARKER;
                self.highlighter_opacity = *opacity;
            }
            Annotation::Redact { kind, inverse, .. } => {
                self.redact_inverse = *inverse;
                match *kind {
                    RedactKind::Pixelate { block_px } => {
                        self.redact_mode = RedactMode::Pixelate;
                        self.pixelate_block_px = points(block_px);
                    }
                    RedactKind::Blur { radius } => {
                        self.redact_mode = RedactMode::Blur;
                        self.blur_radius = points(radius);
                    }
                    RedactKind::Solid { color } => {
                        self.redact_mode = RedactMode::Solid;
                        self.solid_redact_color = color;
                    }
                }
            }
            Annotation::Text { size, bg, mono, .. } => {
                self.text_size = size / unit;
                self.text_bg = *bg;
                self.text_mono = *mono;
            }
            Annotation::Step { radius, .. } => self.step_radius = radius / unit,
            Annotation::Spotlight { dim_opacity, .. } => self.spotlight_dim = *dim_opacity,
            Annotation::SmartErase { .. } | Annotation::Image { .. } => {}
        }
    }
}

/// How everything was before a drag in the colour picker or on a slider.
#[derive(Clone, Debug)]
pub(super) struct OptionsEdit {
    tools: ToolChoices,
    /// The frame around the picture, and whether there was one.
    frame: (bool, CleanFrameStyle),
    steps: usize,
}

/// Gives a line, a text or a step a new size, in points of the tools.
fn set_size(ann: &mut Annotation, unit: f32, new: impl FnOnce(Size) -> f32) {
    let (value, sized, limits) = match ann {
        Annotation::Arrow { width, .. }
        | Annotation::Rect { width, .. }
        | Annotation::Freehand { width, .. } => (width, Size::Line, WIDTHS),
        Annotation::Highlighter { width, .. } => (width, Size::Marker, MARKER_WIDTHS),
        Annotation::Text { size, .. } => (size, Size::Text, TEXT_SIZES),
        Annotation::Step { radius, .. } => (radius, Size::Step, STEP_RADII),
        _ => return,
    };
    let new = within(new(sized), limits) * unit;
    // The way from pixels to points and back can change the last digit.
    if (new - *value).abs() < 1e-3 * unit {
        return;
    }
    match sized {
        Size::Text => ann.resize_text(new),
        _ => *value = new,
    }
}

#[derive(Clone, Copy)]
enum Size {
    Line,
    Marker,
    Text,
    Step,
}

impl SelectionSession {
    pub fn select_tool(&mut self, tool: Tool) {
        self.cancel_drag();
        self.history.end_run();
        if !matches!(self.tools.active, Tool::Eyedropper) {
            self.previous_tool = self.tools.active;
        }
        self.shown.tools.active = tool;
        if !matches!(tool, Tool::Select | Tool::Eyedropper) {
            self.shown.selected = None;
        }
        if tool != Tool::Text {
            self.shown.editing = None;
        }
    }

    /// The eyedropper is for one colour, and then the tool before it is back.
    pub(super) fn put_eyedropper_down(&mut self) {
        self.shown.tools.active = self.previous_tool;
    }

    /// Starts with the choices of an earlier capture.
    pub fn use_tools(&mut self, choices: ToolChoices) {
        let mut choices = choices.within_limits();
        // There is nothing to erase yet, and no colour is wanted.
        if matches!(choices.active, Tool::Eraser | Tool::Eyedropper) {
            choices.active = Tool::Select;
        }
        self.shown.tools = choices;
    }

    /// The choices as they are now, for the next capture.
    pub fn tool_choices(&self) -> ToolChoices {
        let mut choices = self.tools;
        if choices.active == Tool::Eyedropper {
            choices.active = self.previous_tool;
        }
        choices
    }

    /// The tool whose options are to be shown, and their values: those of the selected layer, or
    /// what is drawn next will have them.
    pub fn options(&self) -> (Tool, ToolChoices) {
        let mut choices = self.tools;
        let Some(layer) = self
            .selected
            .and_then(|id| self.kept.iter().find(|layer| layer.id == id))
        else {
            if choices.blacks_out(choices.active) {
                choices.color = choices.solid_redact_color;
            }
            return (choices.active, choices);
        };
        choices.read(&layer.annotation, self.unit);
        let tool = match layer.annotation {
            Annotation::Arrow { .. } => Tool::Arrow,
            Annotation::Rect { .. } => Tool::Rect,
            Annotation::Freehand { .. } => Tool::Freehand,
            Annotation::Highlighter { .. } => Tool::Highlighter,
            Annotation::Redact { .. } => Tool::Redact,
            Annotation::Text { .. } => Tool::Text,
            Annotation::Step { .. } => Tool::Step,
            Annotation::Spotlight { .. } => Tool::Spotlight,
            Annotation::SmartErase { .. } => Tool::SmartErase,
            Annotation::Image { .. } => Tool::Select,
        };
        (tool, choices)
    }

    /// A drag in the colour picker or on a slider begins: whatever it changes is one step.
    pub fn begin_options_edit(&mut self) {
        self.cancel_drag();
        self.history.end_run();
        self.options_edit = Some(OptionsEdit {
            tools: self.tools,
            frame: (self.clean_frame, self.clean_frame_style),
            steps: self.history.steps(),
        });
    }

    /// The drag is over. When it was given up, everything is as it was before.
    pub fn end_options_edit(&mut self, cancelled: bool) {
        let Some(before) = self.options_edit.take() else {
            return;
        };
        if cancelled {
            self.cancel_drag();
            self.shown.tools = ToolChoices {
                active: self.tools.active,
                ..before.tools
            };
            (self.clean_frame, self.clean_frame_style) = before.frame;
            // Not what was done by something else in the meantime.
            if self.history.run == Some(Run::Options) && self.history.steps() == before.steps + 1 {
                self.forget_step();
            }
        }
        self.history.end_run();
    }

    pub(super) fn options_run(&self) -> Option<Run> {
        self.options_edit.as_ref().map(|_| Run::Options)
    }

    /// Chooses something for whatever is drawn next, and for the selected layer. Not in the middle
    /// of a drag: what is being drawn has its look already.
    fn choose(
        &mut self,
        tools: impl FnOnce(&mut ToolChoices),
        layer: impl FnOnce(&mut Annotation, f32),
    ) -> bool {
        if self.press.is_some() {
            return false;
        }
        tools(&mut self.shown.tools);
        self.change_selected(self.options_run(), layer)
    }

    fn change_selected(
        &mut self,
        run: Option<Run>,
        change: impl FnOnce(&mut Annotation, f32),
    ) -> bool {
        let unit = self.unit;
        let Some(id) = self
            .selected_layer()
            .filter(|layer| !layer.locked)
            .map(|layer| layer.id)
        else {
            return false;
        };
        let region = self
            .index_of(id)
            .and_then(|index| self.region_around(index));
        self.change_layer(id, run, |Layer { annotation, .. }| {
            let was = annotation_bounds(annotation, unit);
            change(annotation, unit);
            if let Some(region) = region.filter(|_| annotation_bounds(annotation, unit) != was) {
                stay_inside(region, annotation, unit);
            }
        })
    }

    /// A blackout has a colour of its own: red arrows and black bars go together.
    pub fn set_color(&mut self, color: Rgba8) {
        let (tool, now) = self.options();
        let is_blackout = now.blacks_out(tool);
        self.choose(
            |tools| {
                if is_blackout {
                    tools.solid_redact_color = color;
                } else {
                    tools.color = color;
                }
            },
            |ann, _| {
                ann.set_color(color);
            },
        );
    }

    /// Whether the selected layer, or what is drawn next, is thicker or thinner with another width.
    pub fn has_width(&self) -> bool {
        !matches!(
            self.options().0,
            Tool::Redact | Tool::Spotlight | Tool::SmartErase
        )
    }

    /// Which of a few widths it has. A text and a step have the one that would make them as large as
    /// they are.
    pub fn width_among(&self, widths: &[f32]) -> Option<usize> {
        if !self.has_width() {
            return None;
        }
        let (tool, now) = self.options();
        // As large as that width makes it, and how much larger a width of one more makes it.
        let (size, per_width, sized): (f32, f32, fn(f32) -> f32) = match tool {
            Tool::Highlighter => (marker_width(now.stroke_width), MARKER, marker_width),
            Tool::Text => (now.text_size, 3.8, text_size),
            Tool::Step => (now.step_radius, 2.2, step_radius),
            _ => (now.stroke_width, 1.0, |width| width),
        };
        let off = |width: f32| (sized(width) - size).abs() / per_width;
        (0..widths.len())
            .min_by(|&a, &b| off(widths[a]).total_cmp(&off(widths[b])))
            .filter(|&nearest| off(widths[nearest]) <= 0.6)
    }

    pub fn set_stroke_width(&mut self, width: f32) {
        let width = within(width, WIDTHS);
        let tool = self.options().0;
        self.choose(
            |tools| match tool {
                Tool::Text => tools.text_size = within(text_size(width), TEXT_SIZES),
                Tool::Step => tools.step_radius = within(step_radius(width), STEP_RADII),
                _ => tools.stroke_width = width,
            },
            |ann, unit| {
                set_size(ann, unit, |sized| match sized {
                    Size::Line => width,
                    Size::Marker => marker_width(width),
                    Size::Text => text_size(width),
                    Size::Step => step_radius(width),
                });
            },
        );
    }

    /// Makes the selected layer larger or smaller, or what is drawn next when none is selected. A
    /// turn of the wheel is one step.
    pub fn adjust_stroke_width(&mut self, delta: f32) {
        if self.press.is_some() || !self.has_width() {
            return;
        }
        if let Some(id) = self.selected {
            let (_, now) = self.options();
            // From how it was before the wheel began to turn. So a text that had to make room for
            // itself gets back to where it was when it is as large as before.
            if self.history.run == Some(Run::LayerSize(id)) {
                self.forget_step();
            }
            let run = self.options_run().unwrap_or(Run::LayerSize(id));
            self.change_selected(Some(run), |ann, unit| {
                set_size(ann, unit, |sized| match sized {
                    Size::Line => now.stroke_width + delta,
                    Size::Marker => now.stroke_width * MARKER + delta * 3.0,
                    Size::Text => now.text_size + delta * 3.0,
                    Size::Step => now.step_radius + delta * 2.0,
                });
            });
            return;
        }
        let tools = &mut self.shown.tools;
        let (value, by, limits) = match tools.active {
            Tool::Text => (&mut tools.text_size, delta * 3.0, TEXT_SIZES),
            Tool::Step => (&mut tools.step_radius, delta * 2.0, STEP_RADII),
            _ => (&mut tools.stroke_width, delta, WIDTHS),
        };
        *value = within(*value + by, limits);
    }

    pub fn set_arrow_double(&mut self, on: bool) {
        self.choose(
            |tools| tools.arrow_double = on,
            |ann, _| {
                if let Annotation::Arrow { double_headed, .. } = ann {
                    *double_headed = on;
                }
            },
        );
    }

    pub fn set_arrow_dashed(&mut self, on: bool) {
        self.choose(
            |tools| tools.arrow_dashed = on,
            |ann, _| {
                if let Annotation::Arrow { dashed, .. } = ann {
                    *dashed = on;
                }
            },
        );
    }

    pub fn set_shape_kind(&mut self, kind: ShapeKind) {
        self.choose(
            |tools| tools.shape_kind = kind,
            |ann, _| {
                if let Annotation::Rect { shape, .. } = ann {
                    *shape = kind;
                }
            },
        );
    }

    pub fn set_rect_fill(&mut self, style: FillStyle) {
        self.choose(
            |tools| tools.rect_fill = style,
            |ann, _| {
                if let Annotation::Rect { fill, .. } = ann {
                    *fill = style;
                }
            },
        );
    }

    pub fn set_rect_corner_radius(&mut self, radius: f32) {
        let radius = within(radius, CORNERS);
        self.choose(
            |tools| tools.rect_corner_radius = radius,
            |ann, unit| {
                if let Annotation::Rect { corner_radius, .. } = ann {
                    *corner_radius = radius * unit;
                }
            },
        );
    }

    pub fn set_rect_dashed(&mut self, on: bool) {
        self.choose(
            |tools| tools.rect_dashed = on,
            |ann, _| {
                if let Annotation::Rect { dashed, .. } = ann {
                    *dashed = on;
                }
            },
        );
    }

    /// How strong the ink of the pen or of the marker is: of whichever is selected or in hand.
    pub fn set_stroke_opacity(&mut self, opacity: f32) {
        let new = within(opacity, OPACITIES);
        let marker = self.options().0 == Tool::Highlighter;
        self.choose(
            |tools| {
                if marker {
                    tools.highlighter_opacity = new
                } else {
                    tools.stroke_opacity = new
                }
            },
            |ann, _| {
                if let Annotation::Freehand { opacity, .. }
                | Annotation::Highlighter { opacity, .. } = ann
                {
                    *opacity = new;
                }
            },
        );
    }

    pub fn set_redact_mode(&mut self, mode: RedactMode) {
        let choices = ToolChoices {
            redact_mode: mode,
            ..self.tools
        };
        self.choose(
            |tools| *tools = choices,
            |ann, unit| {
                if let Annotation::Redact { kind, .. } = ann {
                    *kind = choices.redaction(unit);
                }
            },
        );
    }

    /// Whether a redaction hides everything but its rectangle.
    pub fn set_redact_inverse(&mut self, on: bool) {
        self.choose(
            |tools| tools.redact_inverse = on,
            |ann, _| {
                if let Annotation::Redact { inverse, .. } = ann {
                    *inverse = on;
                }
            },
        );
    }

    /// Changes how coarse the blocks or how wide the blur is, of the kind that the selected redaction
    /// has, or of the tool's when none is selected.
    pub fn adjust_redact_strength(&mut self, delta: i32) {
        let mut choices = self.options().1;
        match choices.redact_mode {
            RedactMode::Pixelate => {
                choices.pixelate_block_px = choices.pixelate_block_px.saturating_add_signed(delta);
            }
            RedactMode::Blur => {
                choices.blur_radius = choices.blur_radius.saturating_add_signed(delta)
            }
            RedactMode::Solid => return,
        }
        let choices = choices.within_limits();
        self.choose(
            |tools| {
                if tools.redact_mode == choices.redact_mode {
                    tools.pixelate_block_px = choices.pixelate_block_px;
                    tools.blur_radius = choices.blur_radius;
                }
            },
            |ann, unit| {
                if let Annotation::Redact { kind, .. } = ann {
                    *kind = choices.redaction(unit);
                }
            },
        );
    }

    pub fn set_text_bg(&mut self, new: TextBg) {
        self.choose(
            |tools| tools.text_bg = new,
            |ann, _| {
                if let Annotation::Text { bg, .. } = ann {
                    *bg = new;
                }
            },
        );
    }

    pub fn set_text_mono(&mut self, on: bool) {
        self.choose(
            |tools| tools.text_mono = on,
            |ann, _| {
                if let Annotation::Text { mono, extent, .. } = ann
                    && *mono != on
                {
                    *mono = on;
                    *extent = None;
                }
            },
        );
    }

    pub fn set_text_size(&mut self, size: f32) {
        let new = within(size, TEXT_SIZES);
        self.choose(
            |tools| tools.text_size = new,
            |ann, unit| {
                if matches!(ann, Annotation::Text { .. }) {
                    set_size(ann, unit, |_| new);
                }
            },
        );
    }

    pub fn set_step_radius(&mut self, radius: f32) {
        let new = within(radius, STEP_RADII);
        self.choose(
            |tools| tools.step_radius = new,
            |ann, unit| {
                if matches!(ann, Annotation::Step { .. }) {
                    set_size(ann, unit, |_| new);
                }
            },
        );
    }

    pub fn set_spotlight_dim(&mut self, dim: f32) {
        let new = within(dim, DIMS);
        self.choose(
            |tools| tools.spotlight_dim = new,
            |ann, _| {
                if let Annotation::Spotlight { dim_opacity, .. } = ann {
                    *dim_opacity = new;
                }
            },
        );
    }

    pub fn toggle_redact_mode(&mut self) {
        self.set_redact_mode(self.options().1.redact_mode.toggled());
    }

    pub fn toggle_rect_filled(&mut self) {
        self.set_rect_fill(self.options().1.rect_fill.next());
    }

    pub fn toggle_text_bg(&mut self) {
        self.set_text_bg(self.options().1.text_bg.next());
    }

    /// Goes to the next style of the selected layer: the fill of a shape, what is behind a text, or
    /// the kind of a redaction. Returns whether it had another one.
    pub fn toggle_selected_style(&mut self) -> bool {
        let tools = self.tools;
        self.press.is_none()
            && self.change_selected(None, |ann, unit| match ann {
                Annotation::Rect { fill, .. } => *fill = fill.next(),
                Annotation::Text { bg, .. } => *bg = bg.next(),
                Annotation::Redact { kind, .. } => {
                    let redact_mode = match kind {
                        RedactKind::Pixelate { .. } => RedactMode::Blur,
                        RedactKind::Blur { .. } => RedactMode::Solid,
                        RedactKind::Solid { .. } => RedactMode::Pixelate,
                    };
                    *kind = ToolChoices {
                        redact_mode,
                        ..tools
                    }
                    .redaction(unit);
                }
                _ => {}
            })
    }

    /// The number of the next step: one more than the highest since they were last counted anew.
    pub fn next_step_number(&self) -> u32 {
        let numbers = self
            .kept
            .iter()
            .filter(|layer| layer.id >= self.step_series_from)
            .filter_map(|layer| match layer.annotation {
                Annotation::Step { number, .. } => Some(number),
                _ => None,
            });
        numbers.max().unwrap_or(0).saturating_add(1)
    }

    /// The next step is number 1 again.
    pub fn reset_step_counter(&mut self) {
        self.step_series_from = self.next_layer_id;
    }

    /// What a tool draws at `at`, not yet dragged out, in points of the monitor.
    pub(super) fn new_annotation(&self, tool: Tool, at: Pt) -> Option<Annotation> {
        let tools = &self.tools;
        let scale = self.tool_scale();
        let rect = RectF::new(at.x, at.y, 0.0, 0.0);
        let color = tools.color;
        let width = tools.stroke_width * scale;
        Some(match tool {
            Tool::Arrow => Annotation::Arrow {
                from: at,
                to: at,
                color,
                width,
                double_headed: tools.arrow_double,
                dashed: tools.arrow_dashed,
            },
            Tool::Rect => Annotation::Rect {
                rect,
                color,
                width,
                fill: tools.rect_fill,
                corner_radius: tools.rect_corner_radius * scale,
                dashed: tools.rect_dashed,
                shape: tools.shape_kind,
            },
            Tool::Freehand => Annotation::Freehand {
                points: vec![at],
                color,
                width,
                opacity: tools.stroke_opacity,
            },
            Tool::Highlighter => Annotation::Highlighter {
                points: vec![at],
                color,
                width: marker_width(tools.stroke_width) * scale,
                opacity: tools.highlighter_opacity,
            },
            Tool::Redact => Annotation::Redact {
                rect,
                kind: tools.redaction(self.unit),
                inverse: tools.redact_inverse,
            },
            Tool::Text => Annotation::Text {
                pos: at,
                text: String::new(),
                color,
                size: tools.text_size * scale,
                bg: tools.text_bg,
                mono: tools.text_mono,
                wrap: self.room_for_text(at, tools.text_size * scale),
                extent: None,
            },
            Tool::Step => Annotation::Step {
                pos: at,
                number: self.next_step_number(),
                color,
                radius: tools.step_radius * scale,
            },
            Tool::Spotlight => Annotation::Spotlight {
                rect,
                dim_opacity: tools.spotlight_dim,
            },
            Tool::SmartErase => Annotation::SmartErase { rect },
            Tool::Select | Tool::Eraser | Tool::Eyedropper => return None,
        })
    }
}
