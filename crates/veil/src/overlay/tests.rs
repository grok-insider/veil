//! The overlay without a screen: every action, driven as Rune would.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use rune::{Env, Mods, Runtime};
use rune::{Key, KeyEvent, TextEdit};
use veil_core::document::FillStyle;
use veil_core::geometry::{Pt, RectF};
use veil_core::{
    Annotation, CaptureFrame, Config, LogicalRect, MonitorGeometry, MonitorTransform, OnRelease,
    PhysicalRect, SelectionPhase, SessionAction, Tool,
};
use veil_platform::ocr::Reading;

use super::commands::Command;
use super::*;
use crate::picture::pixels_of;
use crate::{fixture, theme};

mod codes;
mod controls;
mod drawing;
mod panels;
mod walk;

fn reading(text: &str) -> Reading {
    Reading {
        text: text.into(),
        warning: None,
    }
}

fn make_runtime() -> Runtime<OverlayState> {
    make_runtime_with(&Config::default())
}

fn make_runtime_with(config: &Config) -> Runtime<OverlayState> {
    let mut state = OverlayState::default();
    let frame = Arc::new(fixture::synthetic_desktop(1280, 720));
    let monitor = MonitorGeometry {
        display_id: 1,
        name: "DP-1".into(),
        logical: LogicalRect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        },
        physical_width: 1280,
        physical_height: 720,
        scale: 1.0,
        transform: MonitorTransform::Normal,
        focused: true,
        picture: None,
    };
    let pixels = pixels_of(&frame);
    state.load_capture(
        monitor,
        frame,
        pixels,
        fixture::mock_windows(),
        config,
        None,
    );
    let mut rt = theme::runtime(
        state,
        view,
        (1280.0, 720.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    rt.on_key = Some(on_key);
    rt.frame(0.0);
    rt
}

#[test]
fn the_loupe_enlarges_as_much_as_the_settings_say() {
    for (zoom, across) in [(4, 33.0), (10, 13.0), (12, 11.0), (24, 5.0)] {
        let mut config = Config::default();
        config.capture.magnifier_zoom = zoom;
        let mut rt = make_runtime_with(&config);
        rt.pointer_move(120.0, 100.0);
        rt.frame(0.0);
        let rect = |key: &str| {
            let mut elements = rt.elements().into_iter();
            let element = elements.find(|element| element.key.as_deref() == Some(key));
            element.unwrap().rect
        };
        let [x, y, width, height] = rect("loupe-grid");
        let [one_x, one_y, one, _] = rect("loupe-reticle");
        assert!(
            (width / one - across).abs() < 0.01,
            "{zoom}: {width} / {one}"
        );
        // It marks the pixel in the middle.
        let away = [
            one_x + one / 2.0 - (x + width / 2.0),
            one_y + one / 2.0 - (y + height / 2.0),
        ];
        assert!(
            away.iter().all(|away| away.abs() <= 1.0),
            "{zoom}: {away:?}"
        );
    }
}

#[test]
fn headless_full_annotation_workflow_undo_redo_and_copy() {
    let mut rt = make_runtime();
    assert!(rt.find("veil-full").is_some());

    // Drag region (120, 100) -> (720, 500)
    rt.pointer_move(120.0, 100.0);
    rt.frame(0.0);
    assert!(rt.find("loupe").is_some());

    rt.pointer_down(120.0, 100.0);
    rt.pointer_move(720.0, 500.0);
    rt.pointer_up(720.0, 500.0);
    rt.frame(0.0);
    assert!(rt.find("action-bar").is_some());

    // Key `1` -> Arrow drag
    rt.key(KeyEvent {
        key: Key::Text("1".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(200.0, 200.0);
    rt.pointer_move(380.0, 260.0);
    rt.pointer_up(380.0, 260.0);
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 1);

    // Key `5` -> Redact drag + Tab toggles Blur
    rt.key(KeyEvent {
        key: Key::Text("5".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(240.0, 300.0);
    rt.pointer_move(400.0, 360.0);
    rt.pointer_up(400.0, 360.0);
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 2);
    assert!(rt.find("piece-0-0").is_some());

    // Key `7` -> Step 1
    rt.key(KeyEvent {
        key: Key::Text("7".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(480.0, 220.0);
    rt.pointer_up(480.0, 220.0);
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 3);

    // Ctrl+Z undoes Step, Ctrl+Shift+Z redoes it
    rt.key(KeyEvent {
        key: Key::Command('z'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 2);
    rt.key(KeyEvent {
        key: Key::Command('z'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    });
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 3);

    // Toggle Clean Frame (`K`) & confirm Copy (`Enter`)
    rt.key(KeyEvent {
        key: Key::Text("k".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    let Some(SessionAction::CopyPng(doc)) = &rt.state.last_action else {
        panic!("expected CopyPng document");
    };
    assert_eq!(doc.crop, PhysicalRect::new(120, 100, 600, 400));
    assert_eq!(doc.layers.len(), 3);
    assert!(doc.clean_frame);
}

#[test]
fn headless_two_step_escape_and_pin_shortcut() {
    let mut rt = make_runtime();
    rt.key(KeyEvent {
        key: Key::Text("f".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.key(KeyEvent {
        key: Key::Command('p'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.frame(0.0);
    assert!(matches!(rt.state.last_action, Some(SessionAction::Pin(_))));

    // 1st Esc clears selection; 2nd Esc closes
    rt.state.last_action = None;
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert!(rt.state.last_action.is_none());
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert!(matches!(rt.state.last_action, Some(SessionAction::Cancel)));
}

#[test]
fn multi_monitor_selection_redirects_keys_to_selected_display() {
    // Simulate Display 2 starting with focus, user dragging a selection on Display 1,
    // and Enter arriving at Display 2's overlay: key must redirect to Display 1 so
    // Display 1's selected region (not Display 2's fullscreen) is exported.
    let mut rt_dp1 = make_runtime();
    let mut rt_dp2 = make_runtime();
    let redirected = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let redirected_flag = redirected.clone();
    let told: Arc<Mutex<Vec<bool>>> = Arc::default();

    rt_dp1.state.on_selection_change = Some(Arc::new({
        let told = told.clone();
        move |has_region, _| told.lock().unwrap().push(has_region)
    }));
    let sel_check = told.clone();
    rt_dp2.state.on_key_redirect = Some(Arc::new(move |_ev, _down| {
        if sel_check.lock().unwrap().last() == Some(&true) {
            redirected_flag.store(true, std::sync::atomic::Ordering::SeqCst);
            true
        } else {
            false
        }
    }));

    // User drags region (80, 60) -> (480, 360) on Display 1.
    rt_dp1.pointer_down(80.0, 60.0);
    rt_dp1.pointer_move(480.0, 360.0);
    // Nothing is made while the button is held: the keyboard only moves after that.
    assert!(!told.lock().unwrap().contains(&true));
    rt_dp1.pointer_up(480.0, 360.0);
    rt_dp1.frame(0.0);
    assert_eq!(told.lock().unwrap().last(), Some(&true));

    // Enter arrives at Display 2 (which originally held focus): must redirect, never export DP-2!
    let enter = KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    };
    rt_dp2.key(enter.clone());
    rt_dp2.frame(0.0);
    assert!(redirected.load(std::sync::atomic::Ordering::SeqCst));
    assert!(
        rt_dp2.state.last_action.is_none(),
        "unselected Display 2 must not export its own frame"
    );

    // Redirected Enter delivered directly to Display 1 exports Display 1's exact crop.
    rt_dp1.key(enter);
    rt_dp1.frame(0.0);
    let Some(SessionAction::CopyPng(doc)) = &rt_dp1.state.last_action else {
        panic!("expected Display 1 CopyPng document");
    };
    assert_eq!(doc.crop, PhysicalRect::new(80, 60, 400, 300));
}

#[test]
fn moving_the_pointer_over_a_region_commits_nothing() {
    let mut rt = make_runtime();
    // Select a region.
    rt.pointer_down(120.0, 100.0);
    rt.pointer_move(720.0, 500.0);
    rt.pointer_up(720.0, 500.0);
    rt.frame(0.0);
    assert!(rt.find("action-bar").is_some());

    // Hovering inside the selected region (without crossing handles) must use `live_only`
    // and produce 0 extra commits.
    let live_before = rt.live_only_events();
    rt.pointer_move(300.0, 260.0);
    rt.frame(0.0);
    rt.pointer_move(320.0, 270.0);
    rt.frame(0.0);
    assert!(
        rt.live_only_events() > live_before,
        "expected no-op hover in Selected mode to skip commits via live_only"
    );

    // Only a small part around a redaction goes to the screen, and never the frozen picture again.
    rt.key(KeyEvent {
        key: Key::Text("5".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(200.0, 200.0);
    rt.pointer_move(360.0, 280.0);
    rt.pointer_up(360.0, 280.0);
    rt.frame(0.0);
    assert!(rt.find("piece-0-0").is_some());
}

#[test]
fn select_mode_shows_component_hover_and_selection_outlines_and_toolbar_buttons() {
    let mut rt = make_runtime();
    // Select a region.
    rt.pointer_down(100.0, 80.0);
    rt.pointer_move(760.0, 520.0);
    rt.pointer_up(760.0, 520.0);
    rt.frame(0.0);

    // Draw an Arrow (`1`) from (220, 200) -> (380, 200).
    rt.key(KeyEvent {
        key: Key::Text("1".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(220.0, 200.0);
    rt.pointer_move(380.0, 200.0);
    rt.pointer_up(380.0, 200.0);
    rt.frame(0.0);

    // Switch to Select mode (`V`).
    rt.key(KeyEvent {
        key: Key::Text("v".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);

    // Hover directly over the arrow -> dashed hover outline + tag appear.
    rt.pointer_move(300.0, 200.0);
    rt.frame(0.0);
    assert!(
        rt.find("ann-hover-outline").is_some(),
        "hovering component in Select mode must render hover outline"
    );
    assert!(rt.find("ann-hover-tag").is_some());

    // Move off the arrow into empty crop area -> hover outline clears.
    rt.pointer_move(520.0, 380.0);
    rt.frame(0.0);
    assert!(rt.find("ann-hover-outline").is_none());

    // Click and drag the arrow -> solid selection outline + 4 corner anchors appear.
    rt.pointer_down(300.0, 200.0);
    rt.pointer_move(340.0, 230.0);
    rt.frame(0.0);
    assert!(rt.find("ann-selected-outline").is_some());
    assert!(rt.find("ann-sel-corner-0").is_some());
    assert!(rt.find("ann-selected-tag").is_some());
    rt.pointer_up(340.0, 230.0);
    rt.frame(0.0);
    assert!(rt.find("ann-selected-outline").is_some());

    // All tools + key actions present in the floating toolbar and zero live_only warnings.
    assert!(rt.find("tool-Select").is_some());
    assert!(rt.find("tool-Pen").is_some());
    assert!(rt.find("tool-Highlight").is_some());
    assert!(rt.find("tool-Heal").is_some());
    assert!(rt.find("tool-Eraser").is_some());
    assert!(rt.find("btn-copy").is_some());
    assert!(rt.live_only_warnings().is_empty());
}

#[test]
fn overlapping_smart_erase_composites_and_canvas_eraser_swipes_atomically() {
    let mut rt = make_runtime();
    // Select a region.
    rt.pointer_down(80.0, 60.0);
    rt.pointer_move(820.0, 540.0);
    rt.pointer_up(820.0, 540.0);
    rt.frame(0.0);

    // 1. Draw two overlapping SmartErase (`9`) rects.
    rt.key(KeyEvent {
        key: Key::Text("9".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(180.0, 180.0);
    rt.pointer_move(320.0, 260.0);
    rt.pointer_up(320.0, 260.0);
    rt.frame(0.0);
    assert!(rt.find("piece-0-0").is_some());

    rt.pointer_down(260.0, 210.0);
    rt.pointer_move(400.0, 290.0);
    rt.pointer_up(400.0, 290.0);
    rt.frame(0.0);

    // 2. Draw an Arrow (`1`) and a Rect (`2`) on the canvas.
    rt.key(KeyEvent {
        key: Key::Text("1".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(480.0, 180.0);
    rt.pointer_move(600.0, 180.0);
    rt.pointer_up(600.0, 180.0);
    rt.frame(0.0);

    rt.key(KeyEvent {
        key: Key::Text("2".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(500.0, 260.0);
    rt.pointer_move(620.0, 340.0);
    rt.pointer_up(620.0, 340.0);
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 4);

    // 3. Switch to Canvas Eraser (`E`), hover Arrow -> red hover outline appears.
    rt.key(KeyEvent {
        key: Key::Text("e".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_move(540.0, 180.0);
    rt.frame(0.0);
    assert!(rt.find("ann-erase-hover").is_some());
    assert!(rt.find("ann-erase-tag").is_some());

    // 4. Swipe across BOTH the Arrow (y=180) and the Rect border (y=260).
    rt.pointer_down(540.0, 180.0);
    rt.pointer_move(540.0, 260.0);
    rt.frame(0.0);
    // Live preview shows both pending deletions before release, layers still intact.
    assert!(rt.find("ann-erase-pending-3").is_some());
    assert!(rt.find("ann-erase-pending-4").is_some());
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 4);

    // Release -> both erased atomically.
    rt.pointer_up(540.0, 260.0);
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 2);

    // Single Ctrl+Z restores BOTH erased components at once!
    rt.key(KeyEvent {
        key: Key::Command('z'),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 4);
    assert!(rt.live_only_warnings().is_empty());
}

#[test]
fn select_mode_resizes_annotations_reedits_text_duplicates_and_nudges() {
    let mut rt = make_runtime();
    // Select a region.
    rt.pointer_down(80.0, 60.0);
    rt.pointer_move(820.0, 540.0);
    rt.pointer_up(820.0, 540.0);
    rt.frame(0.0);

    // 1. Draw a Rect (200, 160) -> (320, 240).
    rt.key(KeyEvent {
        key: Key::Text("2".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(200.0, 160.0);
    rt.pointer_move(320.0, 240.0);
    rt.pointer_up(320.0, 240.0);
    rt.frame(0.0);

    // 2. Switch to Select (`V`), click the Rect border to select it.
    rt.key(KeyEvent {
        key: Key::Text("v".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(200.0, 200.0);
    rt.pointer_up(200.0, 200.0);
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().selected, Some(1));

    // Drag bottom-right handle (320, 240) -> (420, 300) to resize the existing Rect!
    rt.pointer_down(320.0, 240.0);
    rt.pointer_move(420.0, 300.0);
    rt.pointer_up(420.0, 300.0);
    rt.frame(0.0);
    match &rt.state.session.as_ref().unwrap().layers[0].annotation {
        Annotation::Rect { rect, .. } => {
            assert!(
                (rect.w - 220.0).abs() < 1.5 && (rect.h - 140.0).abs() < 1.5,
                "{rect:?}"
            );
        }
        other => panic!("expected resized Rect, got {other:?}"),
    }

    // Tab toggles filled style on the selected Rect (`Outline` -> `Tinted`).
    rt.key(KeyEvent {
        key: Key::Tab,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert!(matches!(
        rt.state.session.as_ref().unwrap().layers[0].annotation,
        Annotation::Rect {
            fill: FillStyle::Tinted,
            ..
        }
    ));

    // Arrow key nudges the selected Rect (not the crop!).
    let crop_before = rt.state.session.as_ref().unwrap().crop;
    rt.key(KeyEvent {
        key: Key::Right,
        mods: Mods {
            shift: true,
            ..Mods::default()
        },
    });
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().crop, crop_before);
    match &rt.state.session.as_ref().unwrap().layers[0].annotation {
        Annotation::Rect { rect, .. } => assert!((rect.x - 210.0).abs() < 1.0),
        _ => unreachable!(),
    }

    // Ctrl+D duplicates the selected Rect.
    rt.key(KeyEvent {
        key: Key::Command('d'),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 2);

    // 3. Place Text ("Before"), commit by switching tool (must NOT lose text!), then re-edit in-place.
    rt.key(KeyEvent {
        key: Key::Text("6".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(500.0, 200.0);
    rt.pointer_up(500.0, 200.0);
    rt.frame(0.0);
    rt.state.text_edit = TextEdit::new("Before");
    // Clicking Select tool button commits inline text before switching.
    rt.state.commit_inline_text();
    rt.state.session.as_mut().unwrap().select_tool(Tool::Select);
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 3);

    // Re-edit existing Text via `try_begin_edit_text_at` (invoked by double-click).
    let existing = rt
        .state
        .session
        .as_mut()
        .unwrap()
        .try_begin_edit_text_at(Pt::new(515.0, 210.0))
        .expect("double-click hit on existing text");
    assert_eq!(existing, "Before");
    rt.state.text_edit = TextEdit::new("After");
    rt.state.commit_inline_text();
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 3);
    assert!(matches!(
        &rt.state.session.as_ref().unwrap().layers[2].annotation,
        Annotation::Text { text, .. } if text == "After"
    ));

    // 4. Esc during active Drawing reverts cleanly without adding a stale annotation.
    rt.key(KeyEvent {
        key: Key::Text("1".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(200.0, 350.0);
    rt.pointer_move(360.0, 350.0);
    rt.frame(0.0);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(
        rt.state.session.as_ref().unwrap().phase,
        SelectionPhase::Selected
    );
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 3);
    assert!(rt.live_only_warnings().is_empty());
}

#[test]
fn single_click_full_display_and_double_click_window_select_entire_monitor() {
    // 1. Empty monitor (no windows): single click immediately selects full DP-1.
    let mut state = OverlayState::default();
    let frame = Arc::new(CaptureFrame::new(1280, 720, vec![28u8; 1280 * 720 * 4]).unwrap());
    let monitor = MonitorGeometry {
        display_id: 1,
        name: "DP-1".into(),
        logical: LogicalRect {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        },
        physical_width: 1280,
        physical_height: 720,
        scale: 1.0,
        transform: MonitorTransform::Normal,
        focused: true,
        picture: None,
    };
    let pixels = pixels_of(&frame);
    state.load_capture(monitor, frame, pixels, Vec::new(), &Config::default(), None);
    let mut rt = theme::runtime(
        state,
        view,
        (1280.0, 720.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    rt.on_key = Some(on_key);
    rt.frame(0.0);

    rt.pointer_move(640.0, 360.0);
    rt.frame(0.0);
    assert!(rt.find("window-snap-pill").is_some());

    rt.pointer_down(640.0, 360.0);
    rt.pointer_up(640.0, 360.0);
    rt.frame(0.0);
    let sess = rt.state.session.as_ref().unwrap();
    assert_eq!(sess.phase, SelectionPhase::Selected);
    assert_eq!(sess.crop, Some(RectF::new(0.0, 0.0, 1280.0, 720.0)));
    assert!(rt.find("action-bar").is_some());

    // 2. Over a smaller window: single click snaps to window; rapid 2nd click (double-click)
    //    promotes to the entire monitor.
    let mut rt_win = make_runtime();
    rt_win.pointer_move(200.0, 200.0);
    rt_win.frame(0.0);
    rt_win.pointer_down(200.0, 200.0);
    rt_win.pointer_up(200.0, 200.0);
    rt_win.frame(0.02);
    let crop_after_first = rt_win.state.session.as_ref().unwrap().crop.unwrap();
    assert!(
        crop_after_first.w < 1280.0,
        "first click should snap to hovered window, got {crop_after_first:?}"
    );

    rt_win.pointer_down(200.0, 200.0);
    rt_win.pointer_up(200.0, 200.0);
    rt_win.frame(0.04);
    assert_eq!(
        rt_win.state.session.as_ref().unwrap().crop,
        Some(RectF::new(0.0, 0.0, 1280.0, 720.0)),
        "double-click over a snapped window must select the full monitor"
    );
}

#[test]
fn layers_tool_options_transform_eyedropper_custom_picker_and_ocr_drawer() {
    let mut rt = make_runtime();
    let copied_texts = Arc::new(Mutex::new(Vec::<String>::new()));
    let copied_ref = copied_texts.clone();

    rt.state.ocr_enabled = true;
    rt.state.on_paste_image = Some(Arc::new(|_from, _stop| {}));
    rt.state.on_copy_text_keep_open = Some(Arc::new(move |txt| {
        copied_ref.lock().unwrap().push(txt);
    }));
    rt.state.on_ocr_inline = Some(Arc::new(|_doc, _stop| {}));

    // Select a region (100, 100) -> (700, 500).
    rt.pointer_down(100.0, 100.0);
    rt.pointer_move(700.0, 500.0);
    rt.pointer_up(700.0, 500.0);
    rt.frame(0.0);

    // Open Tool Options by switching to Shape (`2`), then open Layers (`Alt+L`), paste image (`Ctrl+V`).
    rt.key(KeyEvent {
        key: Key::Text("2".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert!(rt.find("drawer-tool-options").is_some());

    rt.key(KeyEvent {
        key: Key::Text("l".into()),
        mods: Mods {
            alt: true,
            ..Mods::default()
        },
    });
    rt.frame(0.0);
    assert!(rt.find("layers-panel").is_some());

    rt.key(KeyEvent {
        key: Key::Command('v'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            ..Mods::default()
        },
    });
    rt.update(|state, _| {
        let pasted = CaptureFrame::new(40, 30, vec![200u8; 40 * 30 * 4]).unwrap();
        state.receive_paste(&Stop::default(), vec![Ok(Arc::new(pasted))]);
    });
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 1);
    assert!(rt.find("layer-row-0").is_some());
    assert!(rt.find("piece-0-0").is_some());

    // Rotate clockwise (`]`) -> transformed preview renders & layers stay intact.
    rt.key(KeyEvent {
        key: Key::Text("]".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert!(rt.find("transformed-screen").is_some());
    assert_eq!(
        rt.state.session.as_ref().unwrap().picture_dims(),
        (400, 600)
    );

    // Eyedropper (`I`) picks color, copies hex WITHOUT closing, and restores prev draw tool.
    rt.key(KeyEvent {
        key: Key::Text("i".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    rt.pointer_down(640.0, 360.0);
    rt.pointer_up(640.0, 360.0);
    rt.frame(0.0);
    assert!(rt.state.last_action.is_none());
    assert!(!copied_texts.lock().unwrap().is_empty());

    // Custom color picker opens & closes cleanly via the `+` swatch and close button.
    let (cx, cy) = rt.find("color-custom").unwrap();
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(0.0);
    assert!(rt.find("color-picker-popover").is_some());
    let (px, py) = rt.find("picker-close").unwrap();
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.0);
    assert!(!rt.state.color_picker_open);

    // Inline OCR (`Ctrl+Shift+C`) opens drawer and displays delivered text cleanly.
    rt.key(KeyEvent {
        key: Key::Command('c'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    });
    rt.frame(0.0);
    assert!(rt.find("ocr-drawer").is_some());
    assert!(rt.state.ocr.is_open());
    rt.update(|s, _| s.receive_ocr_result(&Stop::default(), Ok(reading("Line 1\nLine 2"))));
    rt.frame(0.0);
    assert!(!rt.state.ocr.is_open());
    assert_eq!(rt.state.ocr_text_edit.text, "Line 1\nLine 2");
    rt.update(|s, _| {
        s.ocr_text_edit = TextEdit::new("Edited draft");
        s.trigger_inline_ocr();
    });
    rt.frame(0.0);
    assert!(rt.state.ocr.is_open());
    rt.update(|s, _| s.receive_ocr_result(&Stop::default(), Err("Synthetic OCR failure".into())));
    rt.frame(0.0);
    assert_eq!(rt.state.ocr_text_edit.text, "Edited draft");
    assert!(rt.find("ocr-text-input").is_some());
    assert!(rt.live_only_warnings().is_empty());
}

#[test]
fn ditox_picker_lists_thumbs_and_inserts_picked_image_as_layer() {
    let mut rt = make_runtime();
    let list_called = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let list_flag = list_called.clone();
    let picked_id = Arc::new(std::sync::atomic::AtomicI64::new(0));
    let picked_ref = picked_id.clone();

    rt.state.ditox_installed = true;
    rt.state.ditox_available = true;
    rt.state.on_ditox_list = Some(Arc::new(move |_stop| {
        list_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    }));
    rt.state.on_ditox_pick = Some(Arc::new(move |id, _stop| {
        picked_ref.store(id, std::sync::atomic::Ordering::SeqCst);
    }));

    // Select a crop first.
    rt.pointer_down(100.0, 100.0);
    rt.pointer_move(700.0, 500.0);
    rt.pointer_up(700.0, 500.0);
    rt.frame(0.0);

    // Open Ditox history picker via Ctrl+Shift+V.
    rt.key(KeyEvent {
        key: Key::Command('v'),
        mods: Mods {
            cmd: true,
            ctrl: true,
            shift: true,
            ..Mods::default()
        },
    });
    rt.frame(0.0);
    assert!(list_called.load(std::sync::atomic::Ordering::SeqCst));
    assert!(rt.state.ditox_picker_open);
    assert!(rt.find("ditox-picker").is_some());

    // Deliver synthetic thumbnail and click it.
    let thumb = DitoxImage {
        id: 77,
        width: 320,
        height: 200,
        source_app: Some("firefox".into()),
        thumbnail: pixels_of(&CaptureFrame::blank(16, 10)),
    };
    rt.state
        .receive_ditox_list(&Stop::default(), Ok(vec![thumb]));
    rt.key(KeyEvent {
        key: Key::Text("v".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    let (ix, iy) = rt.find("ditox-item-77").unwrap();
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(0.0);
    assert_eq!(picked_id.load(std::sync::atomic::Ordering::SeqCst), 77);

    let full = Arc::new(CaptureFrame::new(64, 40, vec![220u8; 64 * 40 * 4]).unwrap());
    rt.state.receive_ditox_image(&Stop::default(), Ok(full));
    rt.key(KeyEvent {
        key: Key::Text("v".into()),
        mods: Mods::default(),
    });
    rt.frame(0.0);
    assert_eq!(rt.state.session.as_ref().unwrap().layers.len(), 1);
    assert!(rt.find("piece-0-0").is_some());
    assert!(rt.live_only_warnings().is_empty());
}

/// The page of Ditox is behind the capture. What is drawn on that must not be lost for it.
#[test]
fn missing_ditox_opens_github_url_and_closes_only_an_empty_overlay() {
    for drawn in [false, true] {
        get_ditox(drawn);
    }
}

fn get_ditox(drawn: bool) {
    let mut rt = make_runtime();
    let opened = Arc::new(Mutex::new(Vec::<String>::new()));
    let opened_ref = opened.clone();
    rt.state.ditox_installed = false;
    rt.state.ditox_available = false;
    rt.state.on_open_url = Some(Arc::new(move |url| {
        opened_ref.lock().unwrap().push(url);
    }));

    // Select a crop and open Layers (`Alt+L`).
    rt.pointer_down(100.0, 100.0);
    rt.pointer_move(700.0, 500.0);
    rt.pointer_up(700.0, 500.0);
    rt.frame(0.0);
    if drawn {
        press(&mut rt, "2");
        drag(&mut rt, (200.0, 200.0), (300.0, 300.0));
    }
    rt.key(KeyEvent {
        key: Key::Text("l".into()),
        mods: Mods {
            alt: true,
            ..Mods::default()
        },
    });
    rt.frame(0.0);

    let (bx, by) = rt.find("layers-ditox-btn").unwrap();
    rt.pointer_down(bx, by);
    rt.pointer_up(bx, by);
    rt.frame(0.0);

    assert_eq!(
        *opened.lock().unwrap(),
        vec![veil_platform::ditox_bridge::DITOX_GITHUB_URL.to_string()]
    );
    let closed = matches!(rt.state.last_action, Some(SessionAction::Cancel));
    assert_eq!(closed, !drawn);
}

fn press(rt: &mut Runtime<OverlayState>, text: &str) {
    held(rt, Key::Text(text.into()), Mods::default());
}

fn command(rt: &mut Runtime<OverlayState>, key: char) {
    let mods = Mods {
        cmd: true,
        ctrl: true,
        ..Mods::default()
    };
    held(rt, Key::Command(key), mods);
}

fn held(rt: &mut Runtime<OverlayState>, key: Key, mods: Mods) {
    rt.key(KeyEvent { key, mods });
    rt.frame(0.0);
}

fn drag(rt: &mut Runtime<OverlayState>, from: (f32, f32), to: (f32, f32)) {
    rt.pointer_down(from.0, from.1);
    rt.pointer_move(to.0, to.1);
    rt.pointer_up(to.0, to.1);
    rt.frame(0.0);
}

fn click(rt: &mut Runtime<OverlayState>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
}

/// An overlay with the region from (100, 100) to (700, 500), and what `copy_text_keep_open` got.
fn with_region() -> (Runtime<OverlayState>, Arc<Mutex<Vec<String>>>) {
    let mut rt = make_runtime();
    let copied = Arc::new(Mutex::new(Vec::new()));
    let to = copied.clone();
    rt.state.on_copy_text_keep_open = Some(Arc::new(move |text| to.lock().unwrap().push(text)));
    drag(&mut rt, (100.0, 100.0), (700.0, 500.0));
    (rt, copied)
}

fn session(rt: &Runtime<OverlayState>) -> &SelectionSession {
    rt.state.session.as_ref().unwrap()
}

#[test]
fn ctrl_and_brackets_change_the_order_of_the_layers() {
    let (mut rt, _) = with_region();
    press(&mut rt, "2");
    drag(&mut rt, (200.0, 200.0), (300.0, 300.0));
    drag(&mut rt, (250.0, 250.0), (400.0, 400.0));
    press(&mut rt, "v");
    drag(&mut rt, (200.0, 250.0), (200.0, 250.0));
    let ids = |rt: &Runtime<OverlayState>| -> Vec<u64> {
        session(rt).layers.iter().map(|layer| layer.id).collect()
    };
    assert_eq!((ids(&rt), session(&rt).selected), (vec![1, 2], Some(1)));
    command(&mut rt, ']');
    assert_eq!(ids(&rt), [2, 1]);
    command(&mut rt, '[');
    assert_eq!(ids(&rt), [1, 2]);
}

#[test]
fn reading_a_colour_keeps_what_was_chosen() {
    let (mut rt, copied) = with_region();
    rt.pointer_move(300.0, 300.0);
    press(&mut rt, "c");
    assert_eq!(copied.lock().unwrap().len(), 1);
    assert!(rt.state.last_action.is_none());
    assert!(session(&rt).picked_color_feedback.is_some());

    // Without a region there is nothing to keep.
    let mut rt = make_runtime();
    rt.pointer_move(300.0, 300.0);
    press(&mut rt, "c");
    assert!(matches!(
        rt.state.last_action,
        Some(SessionAction::CopyHex(_))
    ));
}

/// What is chosen elsewhere is gone once the capture ends.
#[test]
fn a_colour_ends_the_capture_only_when_nothing_is_begun() {
    let mut rt = make_runtime();
    let copied = Arc::new(Mutex::new(Vec::new()));
    let copy = Arc::clone(&copied);
    rt.state.on_copy_text_keep_open = Some(Arc::new(move |text| copy.lock().unwrap().push(text)));
    drag(&mut rt, (200.0, 100.0), (700.0, 500.0));
    press(&mut rt, "2");
    drag(&mut rt, (300.0, 200.0), (400.0, 300.0));
    press(&mut rt, "v");
    // While another region is dragged out as well.
    rt.pointer_down(800.0, 200.0);
    rt.pointer_move(900.0, 300.0);
    rt.frame(0.0);
    press(&mut rt, "c");
    assert!(rt.state.last_action.is_none());
    assert_eq!(copied.lock().unwrap().len(), 1);
    rt.pointer_up(900.0, 300.0);
    rt.frame(0.0);
}

#[test]
fn a_region_is_not_copied_at_once_while_something_is_drawn_on_another_screen() {
    let mut config = Config::default();
    config.capture.on_release = OnRelease::Copy;
    for drawn_elsewhere in [false, true] {
        let mut rt = make_runtime_with(&config);
        rt.state.on_hold = Some(Arc::new(move |held| !held && drawn_elsewhere));
        drag(&mut rt, (200.0, 100.0), (700.0, 500.0));
        let copied = matches!(rt.state.last_action, Some(SessionAction::CopyPng(_)));
        assert_eq!(copied, !drawn_elsewhere);
        assert!(session(&rt).has_region());
    }
}

#[test]
fn the_others_know_whether_something_is_drawn_or_typed() {
    let mut rt = make_runtime();
    let told = Arc::new(Mutex::new((false, false)));
    let to = Arc::clone(&told);
    rt.state.on_selection_change = Some(Arc::new(move |has, drawn| {
        *to.lock().unwrap() = (has, drawn);
    }));
    let told = move || *told.lock().unwrap();
    drag(&mut rt, (200.0, 100.0), (700.0, 500.0));
    assert_eq!(told(), (true, false));
    press(&mut rt, "6");
    drag(&mut rt, (300.0, 200.0), (300.0, 200.0));
    assert_eq!(told(), (true, true));
    held(&mut rt, Key::Escape, Mods::NONE);
    press(&mut rt, "2");
    assert_eq!(told(), (true, false));
    drag(&mut rt, (300.0, 200.0), (400.0, 300.0));
    assert_eq!(told(), (true, true));
    command(&mut rt, 'z');
    assert_eq!(told(), (true, false));
}

#[test]
fn a_colour_that_is_taken_without_a_region_is_told() {
    let copied = Arc::new(Mutex::new(Vec::new()));
    let copy = Arc::clone(&copied);
    let mut rt = make_runtime();
    rt.state.on_copy_text_keep_open = Some(Arc::new(move |text| copy.lock().unwrap().push(text)));
    press(&mut rt, "i");
    drag(&mut rt, (300.0, 200.0), (300.0, 200.0));
    let color = copied.lock().unwrap().pop().unwrap();
    assert!(rt.find("overlay-note").is_none(), "it is not there yet");
    rt.update(|state, _| state.receive_copied(Ok(())));
    rt.frame(0.0);
    let note = |rt: &Runtime<OverlayState>| {
        let mut elements = rt.elements().into_iter();
        let note = elements.find(|el| el.key.as_deref() == Some("overlay-note"));
        note.and_then(|note| note.label)
    };
    assert_eq!(note(&rt), Some(format!("Copied {color}")));
    // It is in nobody's way.
    held(&mut rt, Key::Escape, Mods::NONE);
    assert!(matches!(rt.state.last_action, Some(SessionAction::Cancel)));
}

#[test]
fn what_is_being_read_goes_along_to_the_screen_that_is_worked_on() {
    let (mut here, mut there) = (make_runtime(), make_runtime());
    let asked = Asked::default();
    let ask = asked.clone();
    here.state.on_paste_image = Some(Arc::new(move |_, stop| ask.note(stop)));
    let files = PasteFrom::Files(vec!["/a.png".into()]);
    here.update(|state, _| state.paste(files, Some(Pt::new(30.0, 30.0))));
    drag(&mut there, (200.0, 100.0), (700.0, 500.0));
    let carried = here.state.leave().unwrap();
    assert!(!here.state.pasting.is_open());
    there.update(|state, _| state.arrive(carried));
    there.frame(0.0);
    assert!(there.find("overlay-note").is_some());
    let image = Arc::new(CaptureFrame::blank(40, 40));
    there.update(|state, _| state.receive_paste(&asked.nth(0), vec![Ok(image)]));
    let Annotation::Image { rect, .. } = &session(&there).layers[0].annotation else {
        panic!("no image");
    };
    // In the middle of the region there. Where it was dropped is a place on the other screen.
    assert_eq!((rect.x, rect.y), (430.0, 280.0));
    assert_eq!(
        session(&there).crop,
        Some(RectF::new(200.0, 100.0, 500.0, 400.0))
    );
}

#[test]
fn a_colour_on_another_screen_is_asked_for_there() {
    let (mut rt, copied) = with_region();
    rt.update(|state, _| state.session.as_mut().unwrap().cursor = None);
    let asked = Arc::new(AtomicUsize::new(0));
    let ask = Arc::clone(&asked);
    rt.state.on_far_color = Some(Arc::new(move || {
        ask.fetch_add(1, Ordering::SeqCst);
    }));
    press(&mut rt, "c");
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert!(copied.lock().unwrap().is_empty());

    let color = Rgba8::from_hex("#3366CC").unwrap();
    rt.update(move |state, _| state.copy_this_color(color));
    assert_eq!(copied.lock().unwrap()[..], ["#3366CC"]);
    assert!(rt.state.last_action.is_none());

    // The one that is here does not need anybody else.
    rt.pointer_move(300.0, 300.0);
    press(&mut rt, "c");
    assert_eq!(asked.load(Ordering::SeqCst), 1);
    assert_eq!(copied.lock().unwrap().len(), 2);
}

/// They may be meant for another screen.
#[test]
fn what_is_held_is_told_by_the_screen_that_has_the_keyboard() {
    let (mut rt, _) = with_region();
    let told: Arc<Mutex<Vec<Mods>>> = Arc::default();
    let tell = Arc::clone(&told);
    rt.state.on_modifiers = Some(Arc::new(move |held| tell.lock().unwrap().push(held)));
    rt.pointer_move(300.0, 300.0);
    assert!(told.lock().unwrap().is_empty());

    rt.window_focus(true);
    rt.frame(0.0);
    let alt = Key::Modifier {
        modifier: rune::Modifier::AltLeft,
        pressed: true,
    };
    rt.physical_input(rune::PhysicalInput::Modifiers(Mods::ALT));
    held(&mut rt, alt, Mods::ALT);
    rt.pointer_move(310.0, 300.0);
    rt.frame(0.0);
    assert_eq!(told.lock().unwrap().last(), Some(&Mods::ALT));
}

#[test]
fn a_region_that_is_turned_has_no_handles() {
    let (mut rt, _) = with_region();
    assert!(rt.find("handle-0").is_some());
    press(&mut rt, "]");
    assert!(rt.find("crop-frame").is_some());
    assert!(rt.find("handle-0").is_none());
}

#[test]
fn a_size_that_was_typed_is_taken_without_enter() {
    let (mut rt, _) = with_region();
    rt.state.active_drawer = ToolbarDrawer::Transform;
    rt.state.resize_w_edit = TextEdit::new("200");
    rt.frame(0.0);
    click(&mut rt, "btn-copy");
    let Some(SessionAction::CopyPng(doc)) = &rt.state.last_action else {
        panic!("{:?}", rt.state.last_action);
    };
    let size = doc
        .resize
        .resolve_dimensions(600, 400, doc.export_scale, 1.0);
    assert_eq!(size, (200, 133));
}

/// What is typed on the capture must not get lost when something else is pressed.
#[test]
fn a_text_that_was_typed_is_kept_whatever_is_pressed() {
    for button in ["tool-Select", "btn-undo", "btn-copy", "layer-row-0"] {
        let (mut rt, _) = with_region();
        press(&mut rt, "2");
        drag(&mut rt, (200.0, 200.0), (300.0, 300.0));
        rt.state.layers_panel_open = true;
        press(&mut rt, "6");
        drag(&mut rt, (400.0, 200.0), (400.0, 200.0));
        assert!(session(&rt).editing.is_some());
        rt.state.text_edit = TextEdit::new("Hello");
        rt.frame(0.0);
        click(&mut rt, button);
        if button == "btn-undo" {
            assert_eq!(session(&rt).layers.len(), 1);
            command(&mut rt, 'y');
        }
        let text = &session(&rt).layers[1].annotation;
        assert!(
            matches!(text, Annotation::Text { text, .. } if text == "Hello"),
            "{button}: {text:?}"
        );
    }
}

#[test]
fn a_spotlight_outside_the_region_darkens_nothing() {
    let (mut rt, _) = with_region();
    press(&mut rt, "8");
    drag(&mut rt, (150.0, 150.0), (250.0, 250.0));
    assert!(rt.find("piece-0-0").is_some());
    press(&mut rt, "v");
    // The right half of the region, away from the spotlight.
    drag(&mut rt, (100.0, 300.0), (400.0, 300.0));
    assert_eq!(
        session(&rt).crop,
        Some(RectF::new(400.0, 100.0, 300.0, 400.0))
    );
    assert!(rt.find("piece-0-0").is_none());
}

#[test]
fn what_gives_way_to_another_screen_comes_back_without_its_popovers() {
    let (mut rt, _) = with_region();
    press(&mut rt, "2");
    drag(&mut rt, (200.0, 200.0), (300.0, 300.0));
    rt.state.color_picker_open = true;
    rt.update(|state, _| assert!(state.give_way() && !state.give_way()));
    rt.frame(0.0);
    assert!(rt.find("veil-full").is_some() && rt.find("loupe").is_none());
    command(&mut rt, 'z');
    assert!(rt.find("action-bar").is_some() && !rt.state.color_picker_open);
    assert_eq!(session(&rt).layers.len(), 1);
}

/// Whoever is told of a region puts the work on the other screens away.
#[test]
fn a_press_that_makes_no_region_tells_nobody_of_one() {
    let mut rt = make_runtime();
    rt.state.session.as_mut().unwrap().window_snap_enabled = false;
    let told = Arc::new(Mutex::new(Vec::new()));
    let to = told.clone();
    rt.state.on_selection_change = Some(Arc::new(move |has, _| to.lock().unwrap().push(has)));
    drag(&mut rt, (200.0, 200.0), (200.0, 200.0));
    rt.pointer_down(200.0, 200.0);
    rt.pointer_move(400.0, 400.0);
    rt.frame(0.0);
    assert!(rt.find("crop-frame").is_some());
    assert!(!told.lock().unwrap().contains(&true));
    rt.pointer_up(400.0, 400.0);
    rt.frame(0.0);
    assert_eq!(told.lock().unwrap().last(), Some(&true));
}

/// Only the daemon knows on which screen the last step was made.
#[test]
fn undo_asks_the_daemon_where_the_last_step_was_made() {
    let (mut rt, _) = with_region();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let to = asked.clone();
    rt.state.on_travel = Some(Arc::new(move |way| {
        to.lock().unwrap().push(way);
        true
    }));
    // A drag that is going on is given up first.
    rt.pointer_down(300.0, 300.0);
    rt.pointer_move(400.0, 300.0);
    command(&mut rt, 'z');
    rt.pointer_up(400.0, 300.0);
    assert!(asked.lock().unwrap().is_empty());
    assert_eq!(
        session(&rt).crop,
        Some(RectF::new(100.0, 100.0, 600.0, 400.0))
    );

    command(&mut rt, 'z');
    command(&mut rt, 'y');
    click(&mut rt, "btn-undo");
    assert!(session(&rt).has_region());
    assert_eq!(
        *asked.lock().unwrap(),
        [Travel::Undo, Travel::Redo, Travel::Undo]
    );
}

#[test]
fn the_space_bar_moves_the_region_that_is_being_made() {
    let mut rt = make_runtime();
    let space = || KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods::default(),
    };
    rt.pointer_down(200.0, 200.0);
    rt.pointer_move(300.0, 300.0);
    rt.key(space());
    rt.pointer_move(350.0, 340.0);
    rt.key_up(space());
    rt.pointer_move(450.0, 440.0);
    rt.pointer_up(450.0, 440.0);
    rt.frame(0.0);
    assert_eq!(
        session(&rt).crop,
        Some(RectF::new(250.0, 240.0, 200.0, 200.0))
    );
    assert!(session(&rt).window_snap_enabled);
}

#[test]
fn letters_go_to_the_text_that_was_begun() {
    let (mut rt, _) = with_region();
    press(&mut rt, "6");
    // It is there before the button is let go.
    rt.pointer_down(400.0, 200.0);
    rt.frame(0.0);
    rt.pointer_up(400.0, 200.0);
    rt.frame(0.0);
    for letter in ["H", "e", "v", "2"] {
        press(&mut rt, letter);
    }
    assert_eq!(rt.state.text_edit.text, "Hev2");
    held(&mut rt, Key::Enter, Mods::default());
    let text = &session(&rt).layers[0].annotation;
    assert!(matches!(text, Annotation::Text { text, .. } if text == "Hev2"));
}

#[test]
fn the_wheel_makes_lines_thicker_upwards_and_does_nothing_to_the_side() {
    let (mut rt, _) = with_region();
    press(&mut rt, "2");
    let mut turn = |dx, dy| {
        let before = session(&rt).tools.stroke_width;
        rt.wheel_xy(300.0, 300.0, dx, dy);
        rt.frame(0.0);
        session(&rt).tools.stroke_width - before
    };
    assert_eq!(turn(120.0, 0.0), 0.0);
    assert!(turn(0.0, 60.0) > 0.0 && turn(0.0, -60.0) < 0.0);
}

/// Nobody may see what a redaction hides, also not while it is being moved.
#[test]
fn a_redaction_hides_what_is_below_it_while_it_is_moved() {
    let (mut rt, _) = with_region();
    press(&mut rt, "5");
    drag(&mut rt, (200.0, 200.0), (300.0, 260.0));
    press(&mut rt, "v");
    assert!(rt.find("piece-0-0").is_some());
    rt.pointer_down(250.0, 230.0);
    rt.pointer_move(350.0, 330.0);
    rt.frame(0.0);
    assert!(rt.find("piece-0-0").is_none());
    assert_eq!(rt.find("live-1-0"), Some((350.0, 330.0)));
    rt.pointer_up(350.0, 330.0);
    rt.frame(0.0);
    assert!(rt.find("live-1-0").is_none());
    assert!(rt.find("piece-0-0").is_some());
}

/// Has the exporter work on its own thread, as in the daemon, and returns what tells that it has
/// drawn something.
fn with_a_thread(rt: &mut Runtime<OverlayState>) -> mpsc::Receiver<()> {
    let (tell, told) = mpsc::channel();
    rt.state.on_drawn = Some(Arc::new(move || {
        let _ = tell.send(());
    }));
    told
}

/// Lets the overlay take what the exporter has drawn, once it is told of it.
fn take_drawn(rt: &mut Runtime<OverlayState>, told: &mpsc::Receiver<()>) {
    told.recv_timeout(Duration::from_secs(30)).unwrap();
    rt.update(|state, tx| {
        tx.instant();
        state.receive_drawn();
    });
    rt.frame(0.0);
}

#[test]
fn a_layer_stays_in_sight_until_the_exporter_has_drawn_it() {
    let (mut rt, _) = with_region();
    let told = with_a_thread(&mut rt);
    press(&mut rt, "2");
    rt.pointer_down(200.0, 200.0);
    rt.pointer_move(300.0, 300.0);
    rt.frame(0.0);
    assert!(rt.find("draft").is_some());
    rt.pointer_up(300.0, 300.0);
    rt.frame(0.0);
    assert!(rt.find("draft").is_none());
    assert!(rt.find("live-1").is_some() != rt.find("piece-0-0").is_some());
    take_drawn(&mut rt, &told);
    assert!(rt.find("live-1").is_none() && rt.find("piece-0-0").is_some());

    // Once more while it is moved, and when it goes.
    press(&mut rt, "v");
    rt.pointer_down(200.0, 250.0);
    rt.pointer_move(260.0, 280.0);
    rt.frame(0.0);
    assert!(rt.find("live-1").is_some() || rt.find("piece-0-0").is_some());
    rt.pointer_up(260.0, 280.0);
    rt.frame(0.0);
    assert!(rt.find("live-1").is_some() || rt.find("piece-0-0").is_some());
    while rt.find("live-1").is_some() {
        take_drawn(&mut rt, &told);
    }
    assert!(rt.find("piece-0-0").is_some());
    held(&mut rt, Key::Delete, Mods::default());
    assert!(rt.find("live-1").is_none() && rt.find("piece-0-0").is_none());
}

/// Neither its own pixels are there at once, nor may anybody see what is below in the meantime.
#[test]
fn a_new_redaction_never_shows_what_it_hides() {
    let (mut rt, _) = with_region();
    let _told = with_a_thread(&mut rt);
    press(&mut rt, "5");
    for at in [150.0, 250.0, 350.0] {
        drag(&mut rt, (at, at), (at + 90.0, at + 70.0));
        let id = session(&rt).layers.last().unwrap().id;
        let drawn = rt
            .state
            .preview
            .lock()
            .unwrap()
            .shows(session(&rt).layer(id).unwrap());
        assert!(drawn != rt.find(&format!("live-{id}-0")).is_some());
    }
}

#[test]
fn a_spotlight_shows_what_it_does_while_it_is_made() {
    let (mut rt, _) = with_region();
    press(&mut rt, "2");
    drag(&mut rt, (500.0, 200.0), (600.0, 300.0));
    press(&mut rt, "8");
    rt.pointer_down(150.0, 150.0);
    rt.pointer_move(250.0, 250.0);
    rt.frame(0.0);
    assert!(rt.find("light-0").is_some());
    // The box is not dimmed in the file, so it is drawn again on top.
    assert!(rt.find("piece-0-0").is_some() && rt.find("live-1").is_some());
    rt.pointer_up(250.0, 250.0);
    rt.frame(0.0);
    assert!(rt.find("light-0").is_none() && rt.find("live-1").is_none());
}

#[test]
fn the_frame_is_only_a_line_while_the_region_is_dragged() {
    let (mut rt, _) = with_region();
    press(&mut rt, "k");
    assert!(rt.find("clean-frame-0").is_some() && rt.find("clean-frame-edge").is_none());
    rt.pointer_down(700.0, 300.0);
    rt.pointer_move(650.0, 300.0);
    rt.frame(0.0);
    assert!(rt.find("clean-frame-0").is_none() && rt.find("clean-frame-edge").is_some());
    rt.pointer_up(650.0, 300.0);
    rt.frame(0.0);
    assert!(rt.find("clean-frame-0").is_some() && rt.find("clean-frame-edge").is_none());
    press(&mut rt, "k");
    assert!(rt.find("clean-frame-0").is_none() && rt.find("clean-frame-edge").is_none());
}

#[test]
fn how_large_a_text_is_comes_from_drawing_it() {
    let (mut rt, _) = with_region();
    let told = with_a_thread(&mut rt);
    press(&mut rt, "6");
    drag(&mut rt, (200.0, 200.0), (200.0, 200.0));
    rt.state.text_edit = TextEdit::new("a somewhat longer text");
    held(&mut rt, Key::Enter, Mods::default());
    let extent = |rt: &Runtime<OverlayState>| match session(rt).layers[0].annotation {
        Annotation::Text { extent, .. } => extent,
        _ => unreachable!(),
    };
    assert_eq!(extent(&rt), None);
    while extent(&rt).is_none() {
        take_drawn(&mut rt, &told);
    }
    let (width, height) = extent(&rt).unwrap();
    let size = session(&rt).tools.text_size;
    assert_eq!(height, (size * 1.25).round());
    assert!(width > size * 8.0 && width < size * 16.0, "{width}");
}

/// What the overlay asks for goes here, and is answered when the test says so.
#[derive(Clone, Default)]
struct Asked(Arc<Mutex<Vec<Stop>>>);

impl Asked {
    fn note(&self, stop: Stop) {
        self.0.lock().unwrap().push(stop);
    }

    fn nth(&self, n: usize) -> Stop {
        self.0.lock().unwrap()[n].clone()
    }
}

#[test]
fn a_clipboard_that_does_not_answer_is_given_up_with_escape() {
    let mut rt = make_runtime();
    let asked = Asked::default();
    let ask = asked.clone();
    rt.state.on_paste_image = Some(Arc::new(move |_from, stop| ask.note(stop)));
    drag(&mut rt, (100.0, 100.0), (700.0, 500.0));

    command(&mut rt, 'v');
    assert!(rt.find("overlay-note").is_some());
    press(&mut rt, "1");
    assert_eq!(
        rt.state.session.as_ref().unwrap().tools.active,
        Tool::Arrow,
        "everything goes on working meanwhile"
    );
    assert!(!asked.nth(0).is_called_off());

    held(&mut rt, Key::Escape, Mods::default());
    assert!(asked.nth(0).is_called_off());
    assert!(rt.find("overlay-note").is_none());
    assert!(rt.state.last_action.is_none(), "the overlay stays");

    let late = vec![Ok(Arc::new(CaptureFrame::blank(20, 20)))];
    rt.update(|state, _| state.receive_paste(&asked.nth(0), late));
    assert!(rt.state.session.as_ref().unwrap().layers.is_empty());

    // Another capture is not given what was asked for in this one either.
    command(&mut rt, 'v');
    rt.state.clear();
    assert!(asked.nth(1).is_called_off());
}

#[test]
fn why_nothing_was_pasted_is_told_until_the_next_key() {
    let mut rt = make_runtime();
    let asked = Asked::default();
    let ask = asked.clone();
    rt.state.on_paste_image = Some(Arc::new(move |_from, stop| ask.note(stop)));
    drag(&mut rt, (100.0, 100.0), (700.0, 500.0));
    command(&mut rt, 'v');

    let answer = vec![Err("there is no image in the clipboard".to_string())];
    rt.update(|state, _| state.receive_paste(&asked.nth(0), answer));
    rt.frame(0.0);
    assert!(rt.find("overlay-note").is_some());
    assert_eq!(
        rt.state.trouble.as_deref(),
        Some("Could not paste: there is no image in the clipboard")
    );

    press(&mut rt, "2");
    assert!(rt.find("overlay-note").is_none());
    assert_eq!(
        rt.state.session.as_ref().unwrap().tools.active,
        Tool::Rect,
        "the key does what it always does"
    );
}

#[test]
fn files_go_where_they_are_dropped() {
    let mut rt = make_runtime();
    let dropped = Arc::new(Mutex::new(Vec::new()));
    let drop = Arc::clone(&dropped);
    rt.state.on_paste_image = Some(Arc::new(move |from, _| drop.lock().unwrap().push(from)));
    drag(&mut rt, (100.0, 100.0), (700.0, 500.0));

    let files = PasteFrom::Files(vec!["/a.png".into(), "/notes.txt".into(), "/b.png".into()]);
    rt.update(|state, _| state.paste(files.clone(), Some(Pt::new(400.0, 300.0))));
    assert_eq!(*dropped.lock().unwrap(), [files]);
    // Reading them takes a while, and the pointer goes on.
    rt.pointer_move(200.0, 480.0);
    rt.frame(0.0);
    let image = || Ok(Arc::new(CaptureFrame::blank(40, 40)));
    let read = vec![image(), Err("not an image".into()), image()];
    rt.update(|state, _| state.receive_paste(&Stop::default(), read));
    let layers = &rt.state.session.as_ref().unwrap().layers;
    let corners: Vec<_> = layers
        .iter()
        .filter_map(|layer| match &layer.annotation {
            Annotation::Image { rect, .. } => Some((rect.x, rect.y)),
            _ => None,
        })
        .collect();
    assert_eq!(corners, [(380.0, 280.0), (412.0, 312.0)]);
    assert!(rt.state.trouble.is_some());
}

#[test]
fn text_that_is_read_late_is_not_copied() {
    let mut rt = make_runtime();
    let (asked, copied) = (Asked::default(), Arc::new(Mutex::new(Vec::new())));
    let (ask, copy) = (asked.clone(), Arc::clone(&copied));
    rt.state.ocr_enabled = true;
    rt.state.on_ocr_inline = Some(Arc::new(move |_, stop| ask.note(stop)));
    rt.state.on_copy_text_keep_open = Some(Arc::new(move |text| copy.lock().unwrap().push(text)));
    drag(&mut rt, (100.0, 100.0), (700.0, 500.0));

    // Closing the drawer, asking again, and leaving the capture: the answer comes after each.
    command(&mut rt, 'o');
    held(&mut rt, Key::Escape, Mods::default());
    rt.update(|state, _| state.receive_ocr_result(&asked.nth(0), Ok(reading("closed"))));
    command(&mut rt, 'o');
    command(&mut rt, 'o');
    rt.update(|state, _| state.receive_ocr_result(&asked.nth(1), Ok(reading("asked again"))));
    assert!(copied.lock().unwrap().is_empty());
    assert!(rt.state.ocr.is_open(), "the last one is still to come");

    rt.update(|state, _| state.receive_ocr_result(&asked.nth(2), Ok(reading("wanted"))));
    assert_eq!(*copied.lock().unwrap(), ["wanted"]);

    command(&mut rt, 'o');
    rt.state.clear();
    rt.state
        .receive_ocr_result(&asked.nth(3), Ok(reading("too late")));
    assert_eq!(*copied.lock().unwrap(), ["wanted"]);
    assert_eq!(rt.state.ocr_text_edit.text, "");
}

#[test]
fn a_very_long_text_is_shown_in_part_and_copied_whole() {
    let mut rt = make_runtime();
    let copied = Arc::new(Mutex::new(Vec::new()));
    let copy = Arc::clone(&copied);
    rt.state.on_ocr_inline = Some(Arc::new(|_, _| {}));
    rt.state.on_copy_text_keep_open = Some(Arc::new(move |text| copy.lock().unwrap().push(text)));
    drag(&mut rt, (100.0, 100.0), (700.0, 500.0));
    command(&mut rt, 'o');

    let long = "ñandú ".repeat(70_000);
    rt.update(|state, _| state.receive_ocr_result(&Stop::default(), Ok(reading(&long))));
    rt.frame(0.0);
    assert!(rt.state.ocr_text_edit.text.len() <= 32 * 1024);
    let (x, y) = rt.find("ocr-copy-btn").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.0);
    let copied = copied.lock().unwrap();
    assert_eq!(copied.len(), 2);
    assert!(copied.iter().all(|text| *text == long));
}

#[test]
fn text_counts_as_copied_only_once_it_is() {
    let mut rt = make_runtime();
    rt.state.on_ocr_inline = Some(Arc::new(|_, _| {}));
    rt.state.on_copy_text_keep_open = Some(Arc::new(|_| {}));
    drag(&mut rt, (100.0, 100.0), (700.0, 500.0));
    command(&mut rt, 'o');
    rt.update(|state, _| state.receive_ocr_result(&Stop::default(), Ok(reading("text"))));
    assert!(!rt.state.ocr_copied_flash);

    rt.update(|state, _| state.receive_copied(Err("wl-copy is not installed".into())));
    rt.frame(0.0);
    assert!(!rt.state.ocr_copied_flash);
    assert!(rt.find("overlay-note").is_some());

    rt.update(|state, _| state.receive_copied(Ok(())));
    rt.frame(0.0);
    assert!(rt.state.ocr_copied_flash);
    assert!(rt.find("overlay-note").is_none());
}
