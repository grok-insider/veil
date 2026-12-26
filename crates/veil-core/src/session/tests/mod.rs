//! The session driven as a person does: with presses, drags and keys.

use super::*;
use crate::config::RedactMode;
use crate::document::{FillStyle, PALETTE_6, RedactKind, ShapeKind, TextBg, TransformOp};
use crate::geometry::MonitorTransform;

mod finished;
mod gestures;
mod history;
mod output;
mod timeline;
mod tools;
mod view;
mod walk;
mod zoom;

/// A monitor of that many pixels.
fn monitor(width: u32, height: u32, scale: f64) -> MonitorGeometry {
    let points = |pixels: u32| (f64::from(pixels) / scale).round() as u32;
    MonitorGeometry {
        display_id: 1,
        name: "DP-1".into(),
        logical: LogicalRect {
            x: 0,
            y: 0,
            width: points(width),
            height: points(height),
        },
        physical_width: width,
        physical_height: height,
        scale,
        transform: MonitorTransform::Normal,
        focused: true,
        picture: None,
    }
}

/// A picture of that many pixels opened on `on`: in the middle, as large as it is or as fits.
fn opened(width: u32, height: u32, on: MonitorGeometry) -> MonitorGeometry {
    let (across, down) = (on.physical_width as f32, on.physical_height as f32);
    let shrink = (across / width as f32).min(down / height as f32).min(1.0);
    let side = |pixels: u32| (pixels as f32 * shrink).round().max(1.0);
    let (w, h) = (side(width), side(height));
    let scale = on.scale as f32;
    let picture = RectF::new(
        ((across - w) / 2.0).floor() / scale,
        ((down - h) / 2.0).floor() / scale,
        w / scale,
        h / scale,
    );
    MonitorGeometry {
        physical_width: width,
        physical_height: height,
        picture: Some(picture),
        ..on
    }
}

fn session_on(monitor: MonitorGeometry) -> SelectionSession {
    session_with(monitor, |_| {})
}

fn session_with(monitor: MonitorGeometry, settings: impl FnOnce(&mut Config)) -> SelectionSession {
    let (width, height) = (monitor.physical_width, monitor.physical_height);
    let frame =
        CaptureFrame::new(width, height, vec![0; width as usize * height as usize * 4]).unwrap();
    let mut config = Config::default();
    settings(&mut config);
    SelectionSession::new(monitor, Arc::new(frame), &config)
}

/// 1280 by 720 points with two pixels to a point.
fn session() -> SelectionSession {
    session_on(monitor(2560, 1440, 2.0))
}

/// The same with the region from (100, 100) to (500, 400).
fn with_region() -> SelectionSession {
    let mut s = session();
    s.drag((100.0, 100.0), (500.0, 400.0));
    s
}

impl SelectionSession {
    fn down(&mut self, (x, y): (f32, f32)) {
        self.on_drag_down(Pt::new(x, y));
    }

    fn go(&mut self, (x, y): (f32, f32)) {
        self.on_drag_move(Pt::new(x, y));
    }

    fn up(&mut self, (x, y): (f32, f32)) -> Option<SessionAction> {
        self.on_drag_up(Pt::new(x, y), false)
    }

    fn lose(&mut self, (x, y): (f32, f32)) {
        assert!(self.on_drag_up(Pt::new(x, y), true).is_none());
    }

    fn drag(&mut self, from: (f32, f32), to: (f32, f32)) -> Option<SessionAction> {
        self.down(from);
        self.go(((from.0 + to.0) * 0.5, (from.1 + to.1) * 0.5));
        self.go(to);
        self.up(to)
    }

    fn click(&mut self, at: (f32, f32)) -> Option<SessionAction> {
        self.down(at);
        self.up(at)
    }

    /// Draws something with a tool and returns its layer.
    fn draw(&mut self, tool: Tool, from: (f32, f32), to: (f32, f32)) -> u64 {
        self.select_tool(tool);
        self.drag(from, to);
        if tool == Tool::Text {
            self.commit_text("Some words");
        }
        self.select_tool(Tool::Select);
        self.layers.last().unwrap().id
    }

    fn undo_all(&mut self) -> usize {
        std::iter::from_fn(|| self.undo().then_some(())).count()
    }

    fn redo_all(&mut self) -> usize {
        std::iter::from_fn(|| self.redo().then_some(())).count()
    }

    fn ids(&self) -> Vec<u64> {
        self.layers.iter().map(|layer| layer.id).collect()
    }

    /// Everything that undo has to bring back. How near a picture is looked at, and which shape the
    /// next region will have, is not part of that.
    fn state(&self) -> (ViewState, Vec<Layer>, Vec<Layer>) {
        let view = ViewState {
            zoom: Zoom::default(),
            aspect: AspectPreset::Free,
            drawn: None,
            ..self.view.clone()
        };
        (view, self.kept.clone(), self.build_document().layers)
    }
}

fn window(rect: RectF) -> WindowCandidate {
    WindowCandidate {
        address: "0x1".into(),
        class: "ghostty".into(),
        title: "term".into(),
        rect,
    }
}

fn rect_of(ann: &Annotation) -> RectF {
    match ann {
        Annotation::Rect { rect, .. }
        | Annotation::Redact { rect, .. }
        | Annotation::Spotlight { rect, .. }
        | Annotation::SmartErase { rect }
        | Annotation::Image { rect, .. } => *rect,
        _ => panic!("{ann:?}"),
    }
}

/// What a rectangle of a document covers of the picture as it was taken.
fn covered(doc: &Document, rect: RectF) -> RectF {
    let (x, y) = (f64::from(doc.crop.x), f64::from(doc.crop.y));
    let turned = Affine::turning(doc.transform, doc.crop.width, doc.crop.height);
    Affine::moving(-x, -y)
        .then(turned.back())
        .then(Affine::moving(x, y))
        .rect(rect)
}

/// The pixels that the redactions of a document hide or keep.
fn redacted(s: &SelectionSession) -> Vec<RectF> {
    let doc = s.build_document();
    let redactions = doc
        .layers
        .iter()
        .filter(|layer| matches!(layer.annotation, Annotation::Redact { .. }));
    redactions
        .map(|layer| covered(&doc, rect_of(&layer.annotation)))
        .collect()
}

const TURNS: [TransformOp; 4] = [
    TransformOp::RotateCw,
    TransformOp::RotateCcw,
    TransformOp::FlipH,
    TransformOp::FlipV,
];

/// Every tool that draws.
const DRAWING: [Tool; 9] = [
    Tool::Arrow,
    Tool::Rect,
    Tool::Freehand,
    Tool::Highlighter,
    Tool::Redact,
    Tool::Text,
    Tool::Step,
    Tool::Spotlight,
    Tool::SmartErase,
];
