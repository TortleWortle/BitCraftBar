//! The small minimap window (user request: "a small calibration window
//! toggle" on the Minimap page): the minimap overlay's placement and
//! calibration controls, the only place they are. The prospecting,
//! slayer and traderun windows have a button that opens it (`open_row`;
//! user request: it replaced their copies of the controls). While it's on, the overlay is open
//! (`minimap_window::sync`). ✕ turns the setting off. Movable; position
//! saved (`minimap_controls_origin`).

use gpui::{
    App, Bounds, Context, Entity, FontWeight, MouseButton, Render, Subscription, Window, WindowControlArea, WindowHandle,
    div, point, prelude::*, px, rgb, size,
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
            .child(controls(
                &self.state,
                state.minimap_unlocked,
                state.minimap_calibration.is_some(),
                state.settings.minimap_scale.is_some(),
                theme,
            ));
        crate::overlay::sized_to_card(card, self.fit.width(WIDTH)).into_any_element()
    }
}

/// The minimap overlay's controls (`crate::minimap_window`): unlock to drag it onto the game's minimap /
/// lock, its size, and the scale calibration (click the shown circle on
/// the minimap and walk there; redo after zooming).
fn controls(
    state: &Entity<AppState>,
    unlocked: bool,
    calibrating: bool,
    calibrated: bool,
    theme: Theme,
) -> impl IntoElement {
    let button = |id: &'static str, text: &'static str, tip: &'static str, action: Box<dyn Fn(&Entity<AppState>, &mut App)>| {
        let st = state.clone();
        let action: std::rc::Rc<dyn Fn(&Entity<AppState>, &mut App)> = action.into();
        div()
            .id(id)
            .px_1p5()
            .rounded_sm()
            .border_1()
            .border_color(theme.border)
            .cursor_pointer()
            .hover(move |s| s.bg(theme.hover))
            .child(text)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .tooltip(crate::floating::tooltip(tip, theme))
            // Deferred: these update the overlay's window from this one's
            // handler.
            .on_click(move |_, _, cx| {
                let (st, action) = (st.clone(), action.clone());
                cx.defer(move |cx| action(&st, cx));
            })
    };
    let step = crate::minimap_window::RADIUS_STEP;
    let label = div()
        .text_color(if calibrated || calibrating { theme.secondary } else { rgb(0xff9f0a) })
        .child(if calibrated || calibrating { "Minimap overlay" } else { "Minimap overlay: needs calibrating" });
    let mut buttons = vec![
        button(
            "minimap-move",
            if unlocked { "Lock" } else { "Move" },
            if unlocked { "Lock the overlay: clicks go through it to the game" } else { "Unlock the overlay to drag it onto the game's minimap" },
            Box::new(move |st, cx| crate::minimap_window::set_unlocked(st, !unlocked, cx)),
        )
        .into_any_element(),
        button("minimap-smaller", "−", "Smaller circle", Box::new(move |st, cx| crate::minimap_window::resize(st, -step, cx)))
            .into_any_element(),
        button("minimap-bigger", "+", "Bigger circle", Box::new(move |st, cx| crate::minimap_window::resize(st, step, cx)))
            .into_any_element(),
        button(
            "minimap-calibrate",
            if calibrating { "Other spot" } else { "Calibrate" },
            "Shows a circle on the minimap: click it, let your character walk there, and the overlay learns the minimap's scale (redo after zooming)",
            Box::new(|st, cx| crate::minimap_window::calibrate(st, true, cx)),
        )
        .into_any_element(),
    ];
    if calibrating {
        buttons.push(
            button("minimap-cancel", "Cancel", "Stop calibrating", Box::new(|st, cx| crate::minimap_window::calibrate(st, false, cx)))
                .into_any_element(),
        );
    }
    control_row(label, buttons)
}

/// A label line with its buttons under it, wrapping (user report: on one
/// line the minimap and the old arrow controls were clipped in the 220px
/// prospecting window).
fn control_row(label: impl IntoElement, buttons: Vec<gpui::AnyElement>) -> impl IntoElement {
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .pt_1()
        .text_size(px(11.0))
        .child(label)
        .child(div().flex().flex_wrap().gap_1().children(buttons))
}

/// The prospecting, slayer and traderun windows' minimap row (user
/// request: one button opening this window instead of the controls in
/// each): the overlay's label (orange until calibrated) and a button that
/// opens / closes this window.
pub fn open_row(state: &Entity<AppState>, s: &AppState, theme: Theme) -> impl IntoElement {
    let calibrated = s.settings.minimap_scale.is_some();
    let open = s.settings.minimap_controls;
    let label = div()
        .text_color(if calibrated { theme.secondary } else { rgb(0xff9f0a) })
        .child(if calibrated { "Minimap overlay" } else { "Minimap overlay: needs calibrating" });
    let st = state.clone();
    let button = div()
        .id("minimap-open")
        .px_1p5()
        .rounded_sm()
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .hover(move |s| s.bg(theme.hover))
        .child(if open { "Close calibration window" } else { "Calibration window" })
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .tooltip(crate::floating::tooltip("Move the overlay onto the game's minimap, size it and calibrate its scale", theme))
        // Deferred: opens / closes another window from this one's handler.
        .on_click(move |_, _, cx| {
            let st = st.clone();
            cx.defer(move |cx| {
                st.update(cx, |s, cx| {
                    s.settings.minimap_controls = !open;
                    s.settings.save();
                    cx.notify();
                });
                sync(&st, cx);
            });
        });
    control_row(label, vec![button.into_any_element()])
}
