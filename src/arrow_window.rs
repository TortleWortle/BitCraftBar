//! Arrow overlay (user request): while prospecting, a big arrow with no
//! window around it, placed by the user over their character, pointing
//! the way to walk to the estimated next step, with the distance under it
//! and a ring when they're on top of it. Click-through once placed
//! (locked), so it never blocks the game; "Move" in the prospecting window
//! unlocks it for dragging. Relative to the way the character is going
//! (user request, "instead of north"): up = keep walking that way, tilted
//! = turn; north up until the character has moved.

use std::f64::consts::FRAC_PI_2;
use std::time::Duration;

use gpui::{
    App, BorderStyle, Bounds, Context, Entity, FontWeight, MouseButton, PathBuilder, Pixels, Point, Render, Rgba,
    Subscription, Task, Window, WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowHandle, WindowKind,
    WindowOptions, canvas, div, point, prelude::*, px, rgb, rgba, size,
};

use crate::core::prospecting::{Nearness, Prospect};
use crate::floating::PROSPECT_RGB;
use crate::ui::AppState;

const WIDTH: f32 = 150.0;
const HEIGHT: f32 = 180.0;
/// Height of the arrow area (the distance label is below it).
const ARROW_AREA: f32 = 132.0;
/// Close / on-top color.
const NEAR_RGB: u32 = 0x34c759;

pub type Handle = WindowHandle<ArrowWindow>;

/// Open / close each character's arrow with its search (setting on).
pub fn sync(state: &Entity<AppState>, cx: &mut App) {
    let (to_open, to_close) = {
        let s = state.read(cx);
        let mut to_open = Vec::new();
        let mut to_close = Vec::new();
        for m in &s.characters {
            let wanted = s.settings.prospect_arrow && m.prospecting().is_some();
            let open = s.arrow_windows.contains_key(&m.user_id);
            if wanted && !open {
                to_open.push(m.user_id.clone());
            } else if !wanted && open {
                to_close.push(m.user_id.clone());
            }
        }
        to_close.extend(s.arrow_windows.keys().filter(|id| s.character(id).is_none()).cloned());
        (to_open, to_close)
    };
    for user_id in to_close {
        let handle = state.update(cx, |s, _| {
            s.arrow_unlocked.remove(&user_id);
            s.arrow_windows.remove(&user_id)
        });
        if let Some(handle) = handle {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
    for user_id in to_open {
        open(state, &user_id, cx);
    }
}

/// Unlock (clickable, draggable) or lock (clicks pass through) a
/// character's arrow.
pub fn set_unlocked(state: &Entity<AppState>, user_id: &str, unlocked: bool, cx: &mut App) {
    let handle = state.update(cx, |s, cx| {
        if unlocked {
            s.arrow_unlocked.insert(user_id.to_string());
        } else {
            s.arrow_unlocked.remove(user_id);
        }
        cx.notify();
        s.arrow_windows.get(user_id).copied()
    });
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, _| crate::platform::set_click_through(window, !unlocked));
    }
}

/// Where the window goes with no offset: the arrow's middle on the middle
/// of the main display, roughly where the character is.
fn base_origin(cx: &App) -> Point<Pixels> {
    match cx.primary_display().map(|d| d.bounds()) {
        Some(screen) => {
            let c = screen.center();
            point(c.x - px(WIDTH / 2.0), c.y - px(ARROW_AREA / 2.0))
        }
        None => point(px(400.0), px(300.0)),
    }
}

fn offset(state: &Entity<AppState>, user_id: &str, cx: &App) -> (f32, f32) {
    state.read(cx).settings.character(user_id).map_or((0.0, 0.0), |c| c.arrow_offset)
}

fn origin_for(offset: (f32, f32), cx: &App) -> Point<Pixels> {
    let base = base_origin(cx);
    point(base.x + px(offset.0), base.y + px(offset.1))
}

/// Move a character's arrow by (dx, dy) pixels (main window X / Y
/// buttons; `None` = back to the middle). Saved, and applied to the open
/// window.
pub fn nudge(state: &Entity<AppState>, user_id: &str, by: Option<(f32, f32)>, cx: &mut App) {
    let offset = state.update(cx, |s, cx| {
        let c = s.settings.character_mut(user_id)?;
        c.arrow_offset = match by {
            Some((dx, dy)) => (c.arrow_offset.0 + dx, c.arrow_offset.1 + dy),
            None => (0.0, 0.0),
        };
        let offset = c.arrow_offset;
        s.settings.save();
        cx.notify();
        Some(offset)
    });
    let Some(offset) = offset else { return };
    let origin = origin_for(offset, cx);
    if let Some(handle) = state.read(cx).arrow_windows.get(user_id).copied() {
        let _ = handle.update(cx, |_, window, cx| {
            let frame = Bounds { origin, size: window.bounds().size };
            crate::platform::set_window_frame(window, frame, cx);
        });
    }
}

fn open(state: &Entity<AppState>, user_id: &str, cx: &mut App) {
    let origin = origin_for(offset(state, user_id, cx), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(crate::platform::open_bounds(Bounds {
            origin,
            size: size(px(WIDTH), px(HEIGHT)),
        }))),
        titlebar: None,
        focus: false,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("bitcraft-tracker".into()),
        ..Default::default()
    };
    let st = state.clone();
    let id = user_id.to_string();
    match cx.open_window(options, move |window, cx| {
        crate::platform::make_overlay(window);
        // Locked when it opens: clicks go to the game.
        crate::platform::set_click_through(window, true);
        cx.new(|cx| ArrowWindow::new(st, id, window, cx))
    }) {
        Ok(handle) => state.update(cx, |s, _| {
            s.arrow_windows.insert(user_id.to_string(), handle);
        }),
        Err(e) => eprintln!("failed to open the arrow overlay: {e}"),
    }
}

pub struct ArrowWindow {
    state: Entity<AppState>,
    user_id: String,
    save_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ArrowWindow {
    fn new(state: Entity<AppState>, user_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            // Dragged: the new spot becomes the offset (debounced).
            cx.observe_window_bounds(window, |this, window, cx| {
                let origin = window.bounds().origin;
                let base = base_origin(cx);
                let moved = (f32::from(origin.x - base.x).round(), f32::from(origin.y - base.y).round());
                let saved = offset(&this.state, &this.user_id, cx);
                if (moved.0 - saved.0).abs() < 1.0 && (moved.1 - saved.1).abs() < 1.0 {
                    return;
                }
                let state = this.state.clone();
                let user_id = this.user_id.clone();
                this.save_task = Some(cx.spawn(async move |_, cx| {
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    let _ = state.update(cx, |s, _| {
                        if let Some(c) = s.settings.character_mut(&user_id) {
                            c.arrow_offset = moved;
                            s.settings.save();
                        }
                    });
                }));
            }),
        ];
        Self { state, user_id, save_task: None, _subscriptions: subscriptions }
    }
}

/// What the arrow shows.
enum Look {
    /// Screen angle (0 = right, π/2 = up), close enough to uncover it.
    Arrow(f64, bool),
    /// On top of the estimate.
    Here,
    /// No estimate yet.
    Unknown,
}

fn look(p: &Prospect, here: Option<(f64, f64)>, up: Option<f64>) -> Look {
    let Some(h) = here else { return Look::Unknown };
    match (p.nearness(h), p.screen_angle(h, up)) {
        (Some(Nearness::Here), _) => Look::Here,
        (Some(n), Some(angle)) => Look::Arrow(angle, n == Nearness::Close),
        _ => Look::Unknown,
    }
}

impl Render for ArrowWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let Some(m) = state.character(&self.user_id) else { return div().into_any_element() };
        let Some(p) = m.prospecting() else { return div().into_any_element() };
        let here = m.overworld_tiles();
        // Up = the direction the character last moved.
        let look = look(p, here, m.heading.angle);
        let unlocked = state.arrow_unlocked.contains(&self.user_id);
        let text = match &look {
            Look::Here => "here".to_string(),
            Look::Unknown => if p.target.is_none() { "ping to locate".into() } else { "–".into() },
            Look::Arrow(..) => here.and_then(|h| p.distance_and_direction(h)).map(|(d, _)| d).unwrap_or_default(),
        };
        let near = matches!(look, Look::Here | Look::Arrow(_, true));
        let arrow = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| match look {
                Look::Arrow(angle, close) => paint_arrow(window, bounds, angle, rgb(if close { NEAR_RGB } else { PROSPECT_RGB })),
                Look::Here => paint_ring(window, bounds),
                Look::Unknown => {}
            },
        )
        .w_full()
        .h(px(ARROW_AREA));
        let label = div()
            .px_2()
            .py_0p5()
            .rounded_md()
            .bg(rgba(0x000000a0))
            .text_size(px(18.0))
            .font_weight(FontWeight::BOLD)
            .text_color(if near { rgb(NEAR_RGB) } else { rgb(0xffffff) })
            .child(text);
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            // Unlocked: a frame to grab it by (it's click-through when
            // locked, so this never shows over the game otherwise).
            .when(unlocked, |d| {
                d.bg(rgba(0x00000040))
                    .border_2()
                    .border_color(rgba(0xffffffb0))
                    .rounded_lg()
                    .cursor_move()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, window, _| crate::platform::start_window_drag(window))
            })
            .child(arrow)
            .child(label)
            .when(unlocked, |d| {
                d.child(div().pt_1().text_size(px(10.0)).text_color(rgb(0xffffff)).child("Drag over your character"))
            })
            .into_any_element()
    }
}

/// A thick arrow from the middle, outlined dark so it shows on any ground.
fn paint_arrow(window: &mut Window, bounds: Bounds<Pixels>, angle: f64, fill: Rgba) {
    const SHAPE: [(f64, f64); 7] =
        [(0.0, 50.0), (30.0, 12.0), (11.0, 12.0), (11.0, -42.0), (-11.0, -42.0), (-11.0, 12.0), (-30.0, 12.0)];
    let c = bounds.center();
    let (sin, cos) = (angle - FRAC_PI_2).sin_cos();
    let points: Vec<Point<Pixels>> = SHAPE
        .iter()
        .map(|&(x, y)| {
            let (rx, ry) = (x * cos - y * sin, x * sin + y * cos);
            point(c.x + px(rx as f32), c.y - px(ry as f32))
        })
        .collect();
    let mut b = PathBuilder::fill();
    b.add_polygon(&points, true);
    if let Ok(path) = b.build() {
        window.paint_path(path, fill);
    }
    let mut b = PathBuilder::stroke(px(2.5));
    b.add_polygon(&points, true);
    if let Ok(path) = b.build() {
        window.paint_path(path, rgba(0x000000b0));
    }
}

/// "You're on top of it": a green target ring.
fn paint_ring(window: &mut Window, bounds: Bounds<Pixels>) {
    let c = bounds.center();
    let mut green = rgb(NEAR_RGB);
    let ring = |window: &mut Window, r: f32, fill: Rgba, border: Rgba, width: f32| {
        window.paint_quad(gpui::quad(
            Bounds::centered_at(c, size(px(2.0 * r), px(2.0 * r))),
            px(r),
            fill,
            px(width),
            border,
            BorderStyle::Solid,
        ));
    };
    ring(window, 40.0, rgba(0x00000000), rgba(0x000000b0), 8.0);
    green.a = 0.25;
    let fill = green;
    green.a = 1.0;
    ring(window, 39.0, fill, green, 5.0);
    ring(window, 8.0, green, rgba(0x000000b0), 2.0);
}
