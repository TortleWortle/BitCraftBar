//! Minimap overlay (user request): while prospecting, the search area
//! drawn over the game's own minimap (top right; the game's minimap is
//! locked north up, as the user set it). A transparent, click-through
//! window over that circle: the band where the next step can be, the
//! estimate with its find radius, a dashed line to it, the steps found;
//! a marker on the rim when the estimate is off the minimap. Placed from
//! the prospecting window (Move / size, user's choice), scale calibrated
//! there too (`core::minimap`: click the shown marker, walk there).

use gpui::{
    App, BorderStyle, Bounds, Context, Entity, MouseButton, PathBuilder, Pixels, Point, Render, Rgba, Subscription,
    Window, WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowHandle, WindowKind, WindowOptions, canvas,
    div, point, prelude::*, px, rgb, rgba, size,
};

use crate::core::minimap::{self, Calibration, PendingClick, Progress};
use crate::core::prospecting::{FIND_RADIUS, Prospect};
use crate::floating::PROSPECT_RGB;
use crate::ui::AppState;

pub type Handle = WindowHandle<MinimapWindow>;

/// Room around the circle (the outline while moving it).
const PAD: f32 = 6.0;
/// Size buttons: radius change per click (px).
pub const RADIUS_STEP: f32 = 2.0;

/// Where the game's minimap is: its center (screen, logical px) and
/// radius. Unset: estimated from the user's screenshot (2000×1334: center
/// 205 px from the right and 207 from the top, radius 147; the game's UI
/// scales with the screen height).
pub fn placement(state: &AppState, cx: &App) -> (Point<Pixels>, f32) {
    let screen = cx.primary_display().map(|d| d.bounds());
    let (right, top, height) = match screen {
        Some(b) => (f32::from(b.right()), f32::from(b.top()), f32::from(b.size.height)),
        None => (1512.0, 0.0, 982.0),
    };
    let (dx, dy) = state.settings.minimap_center.unwrap_or((-0.1537 * height, 0.155 * height));
    let radius = state.settings.minimap_radius.unwrap_or(0.110 * height);
    (point(px(right + dx), px(top + dy)), radius)
}

fn frame(center: Point<Pixels>, radius: f32) -> Bounds<Pixels> {
    let half = radius + PAD;
    Bounds { origin: point(center.x - px(half), center.y - px(half)), size: size(px(2.0 * half), px(2.0 * half)) }
}

/// Open / close the overlay: for the first character that's prospecting
/// (setting on).
pub fn sync(state: &Entity<AppState>, cx: &mut App) {
    let (wanted, open) = {
        let s = state.read(cx);
        let wanted = s
            .settings
            .minimap_overlay
            .then(|| s.characters.iter().find(|m| m.prospecting().is_some()).map(|m| m.user_id.clone()))
            .flatten();
        (wanted, s.minimap_window.as_ref().map(|(id, _)| id.clone()))
    };
    if wanted == open {
        return;
    }
    if let Some((_, handle)) = state.update(cx, |s, _| s.minimap_window.take()) {
        let _ = handle.update(cx, |_, window, _| window.remove_window());
    }
    if let Some(user_id) = wanted {
        let (center, radius) = placement(state.read(cx), cx);
        let unlocked = state.read(cx).minimap_unlocked;
        let options = WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(crate::platform::open_bounds(frame(center, radius)))),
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
        let id = user_id.clone();
        match cx.open_window(options, move |window, cx| {
            crate::platform::make_overlay(window);
            crate::platform::set_click_through(window, !unlocked);
            cx.new(|cx| MinimapWindow::new(st, id, window, cx))
        }) {
            Ok(handle) => state.update(cx, |s, _| s.minimap_window = Some((user_id, handle))),
            Err(e) => eprintln!("failed to open the minimap overlay: {e}"),
        }
    }
}

/// Unlock (drag it onto the minimap) or lock (clicks pass through).
pub fn set_unlocked(state: &Entity<AppState>, unlocked: bool, cx: &mut App) {
    let handle = state.update(cx, |s, cx| {
        s.minimap_unlocked = unlocked;
        cx.notify();
        s.minimap_window.as_ref().map(|(_, h)| *h)
    });
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, _| crate::platform::set_click_through(window, !unlocked));
    }
}

/// Make the circle bigger / smaller (px), keeping its center.
pub fn resize(state: &Entity<AppState>, by: f32, cx: &mut App) {
    let (center, radius) = placement(state.read(cx), cx);
    let radius = (radius + by).clamp(30.0, 400.0);
    let handle = state.update(cx, |s, cx| {
        s.settings.minimap_radius = Some(radius);
        s.settings.save();
        cx.notify();
        s.minimap_window.as_ref().map(|(_, h)| *h)
    });
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, cx| crate::platform::set_window_frame(window, frame(center, radius), cx));
    }
}

/// Start (or move to another spot) / cancel a calibration.
pub fn calibrate(state: &Entity<AppState>, start: bool, cx: &mut App) {
    let radius = placement(state.read(cx), cx).1;
    state.update(cx, |s, cx| {
        s.minimap_calibration = match (start, &s.minimap_window) {
            (true, Some((user_id, _))) => {
                s.minimap_attempt += 1;
                Some(Calibration {
                    user_id: user_id.clone(),
                    marker: minimap::marker_offset(radius as f64, s.minimap_attempt - 1),
                    click: None,
                    failed: false,
                })
            }
            _ => None,
        };
        cx.notify();
    });
}

/// A mouse press anywhere on screen (polled, `main::watch_minimap_clicks`):
/// on the calibration marker, remember it and where the player was.
pub fn mouse_pressed(state: &Entity<AppState>, at: Point<Pixels>, cx: &mut App) {
    let (center, _) = placement(state.read(cx), cx);
    state.update(cx, |s, cx| {
        let here = s.minimap_calibration.as_ref().and_then(|c| s.character(&c.user_id)).and_then(|m| m.overworld_tiles());
        let Some(cal) = s.minimap_calibration.as_mut().filter(|c| c.click.is_none()) else { return };
        let offset = (f64::from(f32::from(at.x - center.x)), f64::from(f32::from(at.y - center.y)));
        let (Some(here), true) = (here, (offset.0 - cal.marker.0).hypot(offset.1 - cal.marker.1) <= minimap::MARKER_HIT)
        else {
            return;
        };
        cal.click = Some(PendingClick { at: crate::core::types::now(), offset, start: here });
        cal.failed = false;
        cx.notify();
    });
}

/// On the 1s tick: finish a calibration once the player stopped walking.
pub fn check_calibration(state: &Entity<AppState>, cx: &mut App) {
    state.update(cx, |s, cx| {
        let Some(cal) = s.minimap_calibration.as_ref() else { return };
        let Some(m) = s.character(&cal.user_id) else {
            s.minimap_calibration = None;
            return;
        };
        match minimap::progress(cal.click.as_ref(), m.moved_at, m.overworld_tiles(), crate::core::types::now()) {
            Progress::Waiting => {}
            Progress::Done(scale) => {
                s.settings.minimap_scale = Some(scale);
                s.settings.save();
                s.minimap_calibration = None;
                cx.notify();
            }
            Progress::Failed => {
                if let Some(cal) = s.minimap_calibration.as_mut() {
                    cal.click = None;
                    cal.failed = true;
                }
                cx.notify();
            }
        }
    });
}

pub struct MinimapWindow {
    state: Entity<AppState>,
    user_id: String,
    _subscriptions: Vec<Subscription>,
}

impl MinimapWindow {
    fn new(state: Entity<AppState>, user_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            // Dragged onto the minimap: save its center (offset from the
            // display's top-right corner).
            cx.observe_window_bounds(window, |this, window, cx| {
                if !this.state.read(cx).minimap_unlocked {
                    return;
                }
                let b = window.bounds();
                let Some(screen) = cx.primary_display().map(|d| d.bounds()) else { return };
                let c = b.center();
                let offset = (f32::from(c.x - screen.right()).round(), f32::from(c.y - screen.top()).round());
                this.state.update(cx, |s, _| {
                    if s.settings.minimap_center != Some(offset) {
                        s.settings.minimap_center = Some(offset);
                        s.settings.save();
                    }
                });
            }),
        ];
        Self { state, user_id, _subscriptions: subscriptions }
    }
}

impl Render for MinimapWindow {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.state.read(cx);
        let (_, radius) = placement(state, cx);
        let unlocked = state.minimap_unlocked;
        let Some(m) = state.character(&self.user_id) else { return div().into_any_element() };
        let p = m.prospecting().cloned();
        let here = m.overworld_tiles();
        let scale = state.settings.minimap_scale;
        let calibration = state.minimap_calibration.clone().filter(|c| c.user_id == self.user_id);

        let hint = |text: &str| {
            div()
                .px_1p5()
                .rounded_sm()
                .bg(rgba(0x000000b0))
                .text_size(px(11.0))
                .text_color(rgb(0xffffff))
                .child(text.to_string())
        };
        let message = match (&calibration, unlocked, scale) {
            (_, true, _) => Some("Drag onto the minimap"),
            (Some(c), _, _) if c.click.is_some() => Some("Walking there…"),
            (Some(c), _, _) if c.failed => Some("Didn't match: click it again"),
            (Some(_), _, _) => Some("Click the circle, walk there"),
            (None, false, None) => Some("Calibrate in the prospecting window"),
            _ => None,
        };
        let marker = calibration.as_ref().filter(|c| c.click.is_none()).map(|c| c.marker);
        let map = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let c = bounds.center();
                let center = (f64::from(f32::from(c.x)), f64::from(f32::from(c.y)));
                if unlocked {
                    paint_outline(window, c, radius);
                }
                if let (Some(p), Some(here), Some(scale)) = (&p, here, scale) {
                    paint_search(window, center, radius as f64 - 1.0, scale, p, here);
                }
                if let Some((x, y)) = marker {
                    paint_marker(window, point(c.x + px(x as f32), c.y + px(y as f32)));
                }
            },
        )
        .size_full();
        div()
            .size_full()
            .relative()
            .when(unlocked, |d| {
                d.cursor_move()
                    .window_control_area(WindowControlArea::Drag)
                    .on_mouse_down(MouseButton::Left, |_, window, _| crate::platform::start_window_drag(window))
            })
            .child(map)
            .children(message.map(|t| {
                div().absolute().bottom(px(PAD + radius * 0.18)).left_0().right_0().flex().justify_center().child(hint(t))
            }))
            .into_any_element()
    }
}

fn with_alpha(mut c: Rgba, a: f32) -> Rgba {
    c.a = a;
    c
}

fn to_point((x, y): (f64, f64)) -> Point<Pixels> {
    point(px(x as f32), px(y as f32))
}

fn fill(window: &mut Window, points: &[(f64, f64)], color: Rgba) {
    if points.len() < 3 {
        return;
    }
    let mut b = PathBuilder::fill();
    b.add_polygon(&points.iter().copied().map(to_point).collect::<Vec<_>>(), true);
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
}

fn dot(window: &mut Window, c: Point<Pixels>, r: f32, fill: Rgba, border: Rgba, width: f32) {
    window.paint_quad(gpui::quad(
        Bounds::centered_at(c, size(px(2.0 * r), px(2.0 * r))),
        px(r),
        fill,
        px(width),
        border,
        BorderStyle::Solid,
    ));
}

/// Moving it: the circle and a cross on the center (line it up with the
/// player icon).
fn paint_outline(window: &mut Window, c: Point<Pixels>, radius: f32) {
    dot(window, c, radius, rgba(0x00000030), rgba(0xffffffd0), 2.0);
    for (dx, dy) in [(1.0, 0.0), (0.0, 1.0)] {
        let mut b = PathBuilder::stroke(px(1.5));
        b.move_to(point(c.x - px(10.0 * dx), c.y - px(10.0 * dy)));
        b.line_to(point(c.x + px(10.0 * dx), c.y + px(10.0 * dy)));
        if let Ok(path) = b.build() {
            window.paint_path(path, rgba(0xffffffd0));
        }
    }
}

/// The calibration target.
fn paint_marker(window: &mut Window, c: Point<Pixels>) {
    let purple = rgb(PROSPECT_RGB);
    dot(window, c, 11.0, with_alpha(purple, 0.5), rgba(0xffffffff), 3.0);
    dot(window, c, 3.0, rgba(0xffffffff), rgba(0x00000000), 0.0);
}

/// The search, north up, the player at the center; everything cut to the
/// minimap's circle.
fn paint_search(window: &mut Window, center: (f64, f64), radius: f64, scale: f64, p: &Prospect, here: (f64, f64)) {
    let at = |(x, z): (f64, f64)| (center.0 + (x - here.0) * scale, center.1 - (z - here.1) * scale);
    let inside = |q: (f64, f64)| (q.0 - center.0).hypot(q.1 - center.1) <= radius;
    let purple = rgb(PROSPECT_RGB);

    for q in p.found.iter().map(|&f| at(f)).filter(|&q| inside(q)) {
        dot(window, to_point(q), 3.0, rgba(0xd0d0d0ff), rgba(0x000000a0), 1.0);
    }
    if let Some(area) = p.area() {
        let band: Vec<(f64, f64)> = crate::prospect_window::area_polygon(&area).into_iter().map(at).collect();
        fill(window, &minimap::clip_to_circle(&band, center, radius), with_alpha(purple, 0.35));
    }
    let Some(target) = p.target.map(at) else { return };
    let (dx, dy) = (target.0 - center.0, target.1 - center.1);
    let distance = dx.hypot(dy);
    // Dashed line to the estimate (to the rim when it's off the map).
    let end = if distance > radius { (center.0 + dx / distance * radius, center.1 + dy / distance * radius) } else { target };
    let mut b = PathBuilder::stroke(px(1.5)).dash_array(&[px(4.0), px(3.0)]);
    b.move_to(to_point(center));
    b.line_to(to_point(end));
    if let Ok(path) = b.build() {
        window.paint_path(path, rgba(0xffffffd0));
    }
    // The find radius, then the estimate itself, or a pointer on the rim.
    let ring: Vec<(f64, f64)> = (0..32)
        .map(|i| {
            let a = std::f64::consts::TAU * i as f64 / 32.0;
            (target.0 + FIND_RADIUS * scale * a.cos(), target.1 + FIND_RADIUS * scale * a.sin())
        })
        .collect();
    fill(window, &minimap::clip_to_circle(&ring, center, radius), with_alpha(purple, 0.3));
    if inside(target) {
        dot(window, to_point(target), 4.0, purple, rgba(0xffffffff), 1.5);
    } else {
        // A triangle on the rim pointing out toward it.
        let angle = (-dy).atan2(dx);
        let tip = |a: f64, r: f64| (center.0 + r * a.cos(), center.1 - r * a.sin());
        let r = radius - 2.0;
        let pointer = [tip(angle, r), tip(angle + 0.09, r - 13.0), tip(angle - 0.09, r - 13.0)];
        fill(window, &pointer, purple);
        let mut b = PathBuilder::stroke(px(1.0));
        b.add_polygon(&pointer.iter().copied().map(to_point).collect::<Vec<_>>(), true);
        if let Ok(path) = b.build() {
            window.paint_path(path, rgba(0xffffffff));
        }
    }
}
