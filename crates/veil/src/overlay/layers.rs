//! The panel with the layers.

use rune::{Cursor, El, ScrollSpec, Tx, col, row, spacer, text};
use veil_core::{Layer, SelectionSession, Tool};

use super::cards::{Card, card, close_button, header};
use super::commands::Command;
use super::controls::{idle_icon_pill, idle_pill, mini_icon_pill, mini_pill, rule};
use super::{OverlayState, PasteFrom};
use crate::theme::{self, Palette};

const WIDTH: f32 = 296.0;
const LOCKED: &str = "Unlock it first";

/// The next of the few opacities that a press goes through, in percent.
fn next_opacity(now: u32) -> u32 {
    match now {
        95.. => 75,
        70.. => 50,
        45.. => 25,
        _ => 100,
    }
}

fn layer_row(at: usize, layer: &Layer, selected: bool, p: Palette) -> El {
    let id = layer.id;
    let ink = match (layer.visible, selected) {
        (false, _) => p.ink_muted,
        (true, true) => p.stormlight,
        (true, false) => p.ink,
    };
    let summary = layer.annotation.display_summary();
    let name = text(summary.as_str())
        .font(theme::KEYCAP)
        .color(ink)
        .truncate()
        .help_when_truncated(summary);
    let opacity = layer.annotation.can_fade().then(|| {
        let percent = (layer.opacity * 100.0).round() as u32;
        let (key, label) = (format!("layer-op-{at}"), format!("{percent}%"));
        if layer.locked {
            return idle_pill(key, label, LOCKED, p);
        }
        let next = next_opacity(percent) as f32 / 100.0;
        mini_pill(
            key,
            label,
            "How much of it can be seen",
            percent < 100,
            p,
            move |s, _| {
                s.change(|session| session.set_layer_opacity(id, next));
            },
        )
    });
    let (eye, padlock) = (
        if layer.visible {
            ("Hide", &theme::ICON_EYE)
        } else {
            ("Show", &theme::ICON_EYE_OFF)
        },
        if layer.locked {
            ("Unlock", &theme::ICON_LOCK)
        } else {
            ("Lock", &theme::ICON_UNLOCK)
        },
    );
    type Act = fn(&mut SelectionSession, u64, usize) -> bool;
    let button = |key: &str, name, tip, icon, act: Act| {
        let key = format!("{key}-{at}");
        if layer.locked {
            return idle_icon_pill(key, name, LOCKED, icon, p);
        }
        mini_icon_pill(key, name, tip, icon, false, p, move |s, _| {
            s.change(|session| act(session, id, at));
        })
    };
    row()
        .key(format!("layer-row-{at}"))
        .w_full()
        .h(26.0)
        .px(5.0)
        .gap(3.0)
        .center_y()
        .radius(theme::RADIUS_CONTROL)
        .fill(if selected { p.active } else { p.well })
        .border(1.0, if selected { p.stormlight } else { p.border })
        .cursor(Cursor::Pointer)
        .on_press(move |s: &mut OverlayState, tx: &mut Tx| {
            tx.instant();
            s.change(|session| {
                session.select_tool(Tool::Select);
                session.select_layer(Some(id));
                true
            });
        })
        .child(row().grow(1.0).min_w(0.0).child(name))
        .children(opacity)
        .child(button(
            "layer-up",
            "Forward",
            "Bring forward",
            &theme::ICON_UP,
            |session, id, at| session.reorder_layer(id, at + 1),
        ))
        .child(button(
            "layer-dn",
            "Backward",
            "Send backward",
            &theme::ICON_DOWN,
            |session, id, at| session.reorder_layer(id, at.saturating_sub(1)),
        ))
        .child(mini_icon_pill(
            format!("layer-vis-{at}"),
            eye.0,
            eye.0,
            eye.1,
            !layer.visible,
            p,
            move |s, _| {
                s.change(|session| session.toggle_layer_visible(id));
            },
        ))
        .child(mini_icon_pill(
            format!("layer-lock-{at}"),
            padlock.0,
            padlock.0,
            padlock.1,
            layer.locked,
            p,
            move |s, _| {
                s.change(|session| session.toggle_layer_locked(id));
            },
        ))
        .child(button(
            "layer-del",
            "Delete",
            "Delete",
            &theme::ICON_CLOSE,
            |session, id, _| session.delete_layer(id),
        ))
}

pub(super) fn layers_panel(
    state: &OverlayState,
    session: &SelectionSession,
    height: f32,
    p: Palette,
) -> El {
    let list = col()
        .key("layers-list")
        .w_full()
        .max_h((height - 140.0).clamp(80.0, 260.0))
        .px(6.0)
        .py(4.0)
        .scroll(ScrollSpec::default());
    let list = if session.layers.is_empty() {
        let none = text("Nothing is drawn yet")
            .font(theme::KEYCAP)
            .color(p.ink_muted);
        list.child(row().w_full().h(48.0).center().child(none))
    } else {
        // The one on top is the first, as on the capture.
        let layers = session.layers.iter().enumerate().rev();
        let rows = layers.map(|(at, layer)| {
            let selected = session.selected == Some(layer.id);
            layer_row(at, layer, selected, p)
        });
        list.child(col().w_full().gap(2.0).children(rows))
    };

    let ditox = if state.ditox_installed {
        mini_pill(
            "layers-ditox-btn",
            "Ditox",
            "Put an image from the clipboard history on the capture",
            state.ditox_picker_open,
            p,
            |s, _| {
                s.run(Command::History);
            },
        )
        .help_keys(["Alt", "D"])
    } else {
        mini_pill(
            "layers-ditox-btn",
            "Get Ditox",
            "Ditox keeps what was copied, also pictures. This opens its page on GitHub",
            false,
            p,
            |s, _| s.open_external_url(veil_platform::ditox_bridge::DITOX_GITHUB_URL),
        )
    };
    let footer = row()
        .w_full()
        .h(30.0)
        .px(8.0)
        .gap(5.0)
        .center_y()
        .child(
            mini_pill(
                "layers-paste-img",
                "Paste",
                "Put the image in the clipboard on the capture",
                false,
                p,
                |s, _| s.paste(PasteFrom::Clipboard, None),
            )
            .help_keys(["Ctrl", "V"]),
        )
        .child(ditox)
        .child(spacer())
        .child(mini_pill(
            "layers-clear-all",
            "Clear",
            "Delete all layers that are not locked",
            false,
            p,
            |s, _| {
                s.change(SelectionSession::clear_layers);
            },
        ));

    let name = format!("Layers ({})", session.layers.len());
    card(Card::Layers, p)
        .w(WIDTH)
        .child(
            header(Card::Layers, &theme::ICON_LAYERS, name, p).child(close_button(
                "layers-close",
                "Close (Alt+L)",
                p,
                |s| s.layers_panel_open = false,
            )),
        )
        .child(rule(p))
        .child(list)
        .child(rule(p))
        .child(footer)
}
