//! The small minimap window (user request: "a small calibration window
//! toggle" on the Minimap page): the minimap overlay's placement and
//! calibration controls (`prospect_window::minimap_controls`, the same as
//! in the prospecting, slayer and traderun windows) without needing one
//! of those open. While it's on, the overlay is open
//! (`minimap_window::sync`). ✕ turns the setting off. Movable; position
//! saved (`minimap_controls_origin`).

use gpui::{
    App, Bounds, Context, Entity, FontWeight, Render, Subscription, Window, WindowControlArea, WindowHandle, div, point,
    prelude::*, px, size,
};

use crate::ui::{AppState, Theme};

const WIDTH: f32 = 240.0;
const PADDING: f32 = 12.0;
const MARGIN: f32 = 16.0;

pub type Handle = WindowHandle<MinimapControls>;

/// Open while the setting is on (and a character is tracked), closed
/// otherwise.
pub fn sync(state: &Entity<AppState>, cx: &mut App) {
    let (wanted, open) = {
        let s = state.read(cx);
        (s.settings.minimap_controls && !s.characters.is_empty(), s.minimap_controls_window.is_some())
    };
    if wanted == open {
        return;
    }
    if !wanted {
        if let Some(handle) = state.update(cx, |s, _| s.minimap_controls_window.take()) {
            crate::overlay::close(handle, cx);
        }
        return;
    }
    let saved = state.read(cx).settings.minimap_controls_origin;
    // Default: top right, under the game's minimap.
    let origin = crate::overlay::origin(
        saved,
        |screen| point(screen.right() - px(WIDTH + MARGIN), screen.top() + px(0.3 * f32::from(screen.size.height))),
        cx,
    );
    let bounds = Bounds { origin, size: size(px(WIDTH), px(100.0)) };
    let st = state.clone();
    if let Some(handle) = crate::overlay::open(bounds, "minimap window", crate::overlay::Shown::WithGame, cx, move |window, cx| {
        cx.new(|cx| MinimapControls::new(st, window, cx))
    }) {
        state.update(cx, |s, _| s.minimap_controls_window = Some(handle));
    }
}

pub struct MinimapControls {
    state: Entity<AppState>,
    fit: crate::overlay::Fit,
    _subscriptions: Vec<Subscription>,
}

impl MinimapControls {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            crate::overlay::remember_origin(&state, |s| Some(&mut s.minimap_controls_origin), window, cx),
        ];
        Self { state, fit: Default::default(), _subscriptions: subscriptions }
    }
}

impl Render for MinimapControls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut theme = Theme::for_appearance(window.appearance());
        theme.bg.a = 0.94;
        let state = self.state.read(cx);
        // Calibrating walks the overlay's character.
        let who = state.minimap_window.as_ref().and_then(|(id, _)| state.character(id));
        let title = match who {
            Some(m) if state.characters.len() > 1 => format!("Minimap · {}", m.name()),
            _ => "Minimap".to_string(),
        };
        let scale = match state.settings.minimap_scale {
            Some(s) => format!("Scale: {s:.2} px per tile"),
            None => "Not calibrated yet".to_string(),
        };

        let close_state = self.state.clone();
        let close = crate::overlay::close_button("close", theme).on_click(move |_, window, cx| {
            window.remove_window();
            close_state.update(cx, |s, cx| {
                s.minimap_controls_window = None;
                s.settings.minimap_controls = false;
                s.settings.save();
                cx.notify();
            });
        });
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .window_control_area(WindowControlArea::Drag)
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(close);

        let card = crate::overlay::card(theme)
            .gap_1p5()
            .p(px(PADDING))
            .child(header)
            .child(div().text_size(px(11.0)).text_color(theme.secondary).child(scale))
            .child(crate::prospect_window::minimap_controls(
                &self.state,
                state.minimap_unlocked,
                state.minimap_calibration.is_some(),
                state.settings.minimap_scale.is_some(),
                theme,
            ));
        crate::overlay::sized_to_card(card, self.fit.width(WIDTH)).into_any_element()
    }
}
