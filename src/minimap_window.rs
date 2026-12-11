//! Minimap overlay (user request): while prospecting, the search area
//! drawn over the game's own minimap (top right; the game's minimap is
//! locked north up, as the user set it). A transparent, click-through
//! window over that circle: the band where the next step can be, the
//! estimate with its find radius, a dashed line to it;
//! a marker on the rim when the estimate is off the minimap. Placed and
//! its scale calibrated from the calibration window
//! (`crate::minimap_controls`: Move / size; `core::minimap`: click the
//! shown marker, walk there), which the prospecting, slayer and traderun
//! windows open with a button.
//! Also the slayer window's picked monster kinds (user request): mobs on
//! the minimap as dots and dens as triangles in the kind's color, and a
//! piece of the rim in that color toward the nearest one when none is on
//! it, with its rough distance (`core::slayer::SlayerData::overlay`; only
//! the player's region, within the max range setting).
//! And the traderun window's drop-off (user request: "minimap direction
//! indicator (like slayer)"): an amber crate mark when it's on the
//! minimap, else an amber rim arc toward it with its distance and the
//! biome it's in (`core::traderun::Contract::overlay`; any region, no max
//! range: it's where the shipment goes).
//! And paved roads and river platforms (user request: "show paved roads
//! and river platforms on the minimap", platforms told apart): light
//! stone tiles for roads, blue large tiles for platforms, under every
//! other layer; from the shared terrain cache (`route_planner::
//! roads_fetch` downloads it). Its own setting and the small minimap
//! window (`crate::minimap_controls`) open the overlay for the first
//! character online.

use gpui::{
    App, BorderStyle, Bounds, Context, Entity, MouseButton, PathBuilder, Pixels, Point, Render, Rgba, Subscription,
    Window, WindowControlArea, WindowHandle, canvas,
    div, point, prelude::*, px, rgb, rgba, size,
};

use crate::core::minimap::{self, Calibration, PendingClick, Progress};
use crate::core::prospecting::{FIND_RADIUS, Prospect};
use crate::core::slayer::{self, Overlay};
use crate::floating::PROSPECT_RGB;
use crate::traderun_window::TRADERUN_RGB;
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
/// (setting on), else the first carrying a traderun shipment (setting
/// on), else the slayer window's character (window on, kinds picked),
/// else (roads on, or the minimap window open) the first character
/// online, else the first.
pub fn sync(state: &Entity<AppState>, cx: &mut App) {
    let (wanted, open) = {
        let s = state.read(cx);
        let prospecting = s
            .settings
            .minimap_overlay
            .then(|| s.characters.iter().find(|m| m.prospecting().is_some()).map(|m| m.user_id.clone()))
            .flatten();
        let traderun = s
            .settings
            .traderun_minimap
            .then(|| s.characters.iter().find(|m| m.traderun().is_some()).map(|m| m.user_id.clone()))
            .flatten();
        let slayer = s.settings.slayer_active().then(|| s.slayer_character().map(|m| m.user_id.clone())).flatten();
        let general = (s.settings.minimap_roads || s.settings.minimap_controls)
            .then(|| s.characters.iter().find(|m| !m.is_offline).or(s.characters.first()).map(|m| m.user_id.clone()))
            .flatten();
        (prospecting.or(traderun).or(slayer).or(general), s.minimap_window.as_ref().map(|(id, _)| id.clone()))
    };
    if wanted == open {
        return;
    }
    if let Some((_, handle)) = state.update(cx, |s, _| s.minimap_window.take()) {
        crate::overlay::close(handle, cx);
    }
    if let Some(user_id) = wanted {
        let (center, radius) = placement(state.read(cx), cx);
        let unlocked = state.read(cx).minimap_unlocked;
        let st = state.clone();
        let id = user_id.clone();
        if let Some(handle) = crate::overlay::open(frame(center, radius), "minimap overlay", crate::overlay::Shown::WithGame, cx, move |window, cx| {
            crate::platform::set_click_through(window, !unlocked);
            cx.new(|cx| MinimapWindow::new(st, id, window, cx))
        }) {
            state.update(cx, |s, _| s.minimap_window = Some((user_id, handle)));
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
        let p = m.prospecting().cloned().filter(|_| state.settings.minimap_overlay);
        // The slayer layer: when this is the slayer window's character,
        // outside (inside, the game's minimap shows the interior).
        let here = m.overworld_tiles();
        let scale = state.settings.minimap_scale;
        let slayer: Option<Overlay> = (state.settings.slayer_active()
            && m.is_outside()
            && state.slayer_character().is_some_and(|s| s.user_id == self.user_id))
        .then_some((here, scale))
        .and_then(|(here, scale)| {
            // A margin so a mark doesn't stick out over the rim.
            let reach = (radius as f64 - 1.0 - 5.0) / scale?;
            let range = slayer::range_tiles(state.settings.slayer_range);
            Some(m.slayer.overlay(&state.settings.slayer_picks(), here?, reach, range))
        });
        // The traderun layer: carrying a shipment, outside.
        let trade: Option<(crate::core::traderun::Overlay, &'static str)> = (state.settings.traderun_minimap && m.is_outside())
            .then(|| {
                let c = m.traderun()?;
                let reach = (radius as f64 - 1.0 - 6.0) / scale?;
                Some((c.overlay(&m.dropoffs, here?, reach)?, c.route.to))
            })
            .flatten();
        // The planned route (user request): from the player through the
        // click points, when the route is this character's.
        let route_line: Option<(Vec<(f64, f64)>, Option<(f64, f64)>)> = (state.settings.traderun_minimap && m.is_outside())
            .then(|| {
                let r = state.planner.route(&self.user_id)?;
                let here = here?;
                let next = r.next_click(here)?;
                let at = r.points.iter().position(|p| *p == next)?;
                let mut line = vec![here];
                line.extend_from_slice(&r.points[at..]);
                Some((line, Some(next)))
            })
            .flatten();
        // Its rim arc goes one lane in from the slayer arcs.
        let trade_lane = slayer.as_ref().map_or(0, |o| o.arcs.len());
        // The arcs' distances with the kind's name under them (user
        // request), just inside each arc (window coordinates; the
        // minimap's center is the window's). Text size: the setting.
        let text = state.settings.slayer_text_size as f32;
        let labels: Vec<gpui::AnyElement> = slayer
            .iter()
            .flat_map(|o| o.arcs.iter().enumerate())
            .filter_map(|(i, arc)| {
                let k = slayer::mob(arc.enemy_type)?;
                let distance = slayer::rough_distance(arc.distance);
                // The label's size, estimated (GPUI measures text only at
                // layout): ~0.58 em per character, the pill's padding.
                let chars = k.name.len().max(distance.len()) as f64;
                let size = (chars * text as f64 * 0.58 + 8.0, 2.0 * text as f64 + 7.0);
                let half = (radius + PAD) as f64;
                let rim = arc_radius(radius as f64 - 1.0, i) - ARC_WIDTH - 2.0;
                let (x, y) = minimap::label_center((half, half), rim, arc.angle, size);
                Some(
                    div()
                        .absolute()
                        .left(px(x as f32 - 60.0))
                        .top(px((y - size.1 / 2.0) as f32))
                        .w(px(120.0))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .items_center()
                                .px_1()
                                .rounded_sm()
                                .bg(rgba(0x000000a0))
                                .text_color(rgb(k.color))
                                .child(
                                    div()
                                        .text_size(px(text + 1.0))
                                        .line_height(px(text + 3.0))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .child(distance),
                                )
                                .child(div().text_size(px(text)).line_height(px(text + 2.0)).child(k.name)),
                        )
                        .into_any_element(),
                )
            })
            .collect();
        let text_px = text;
        let mut labels = labels;
        let trade_label = |distance: Option<String>, name: &'static str| {
            div()
                .flex()
                .flex_col()
                .items_center()
                .px_1()
                .rounded_sm()
                .bg(rgba(0x000000a0))
                .text_color(rgb(TRADERUN_RGB))
                .children(distance.map(|d| {
                    div().text_size(px(text_px + 1.0)).line_height(px(text_px + 3.0)).font_weight(gpui::FontWeight::SEMIBOLD).child(d)
                }))
                .child(div().text_size(px(text_px)).line_height(px(text_px + 2.0)).child(name))
        };
        match (trade, here, scale) {
            (Some((crate::core::traderun::Overlay::Rim { angle, distance }, to)), _, _) => {
                let distance = slayer::rough_distance(distance);
                let chars = to.len().max(distance.len()) as f64;
                let size = (chars * text as f64 * 0.58 + 8.0, 2.0 * text as f64 + 7.0);
                let half = (radius + PAD) as f64;
                let rim = arc_radius(radius as f64 - 1.0, trade_lane) - ARC_WIDTH - 2.0;
                let (x, y) = minimap::label_center((half, half), rim, angle, size);
                labels.push(
                    div()
                        .absolute()
                        .left(px(x as f32 - 60.0))
                        .top(px((y - size.1 / 2.0) as f32))
                        .w(px(120.0))
                        .flex()
                        .justify_center()
                        .child(trade_label(Some(distance), to))
                        .into_any_element(),
                );
            }
            (Some((crate::core::traderun::Overlay::OnMap(at), _)), Some(here), Some(scale)) => {
                let half = (radius + PAD) as f64;
                let p = (half + (at.0 - here.0) * scale, half - (at.1 - here.1) * scale);
                labels.push(
                    div()
                        .absolute()
                        .left(px(p.0 as f32 - 50.0))
                        .top(px((p.1 + 7.0) as f32))
                        .w(px(100.0))
                        .flex()
                        .justify_center()
                        .child(trade_label(None, "Drop-off"))
                        .into_any_element(),
                );
            }
            _ => {}
        }
        let calibration = state.minimap_calibration.clone().filter(|c| c.user_id == self.user_id);
        // The roads layer: setting on, outside, calibrated.
        let roads: Option<(Vec<(i32, i32)>, Vec<(f64, f64)>)> = (state.settings.minimap_roads && m.is_outside())
            .then(|| {
                let here = here?;
                let reach = (radius as f64 - 1.0) / scale?;
                let chunks = crate::core::route::chunks_around(here, reach);
                Some(state.planner.cache.roads_near(&chunks, here, reach + 2.0))
            })
            .flatten();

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
            (None, false, None) => Some("Calibrate it: Settings › Minimap"),
            _ => None,
        };
        // The marks' names in small text under them (user request: "write
        // in small text what mob it is on the minimap"); one per kind
        // within `NAME_GAP` px, so a herd isn't a pile of names.
        let mut names: Vec<gpui::AnyElement> = Vec::new();
        if let (Some(o), Some(here), Some(scale)) = (&slayer, here, scale) {
            const NAME_GAP: f64 = 30.0;
            let half = (radius + PAD) as f64;
            let mut shown: Vec<(i64, (f64, f64))> = Vec::new();
            let marks = o.dens.iter().map(|(t, at)| (*t, *at, 6.0)).chain(o.mobs.iter().map(|(t, at)| (*t, *at, 5.0)));
            for (t, (x, z), below) in marks {
                let p = (half + (x - here.0) * scale, half - (z - here.1) * scale);
                if shown.iter().any(|(st, sp)| *st == t && (sp.0 - p.0).hypot(sp.1 - p.1) < NAME_GAP) {
                    continue;
                }
                shown.push((t, p));
                let Some(k) = slayer::mob(t) else { continue };
                names.push(
                    div()
                        .absolute()
                        .left(px(p.0 as f32 - 50.0))
                        .top(px((p.1 + below) as f32))
                        .w(px(100.0))
                        .flex()
                        .justify_center()
                        .child(
                            div()
                                .px(px(3.0))
                                .rounded_sm()
                                .bg(rgba(0x00000090))
                                .text_size(px(text))
                                .line_height(px(text + 2.0))
                                .text_color(rgb(k.color))
                                .child(k.name),
                        )
                        .into_any_element(),
                );
            }
        }
        let marker = calibration.as_ref().filter(|c| c.click.is_none()).map(|c| c.marker);
        let map = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let c = bounds.center();
                let center = (f64::from(f32::from(c.x)), f64::from(f32::from(c.y)));
                if unlocked {
                    paint_outline(window, c, radius);
                }
                if let (Some((paved, platforms)), Some(here), Some(scale)) = (&roads, here, scale) {
                    paint_roads(window, center, radius as f64 - 1.0, scale, paved, platforms, here);
                }
                if let (Some(p), Some(here), Some(scale)) = (&p, here, scale) {
                    paint_search(window, center, radius as f64 - 1.0, scale, p, here);
                }
                if let (Some(overlay), Some(here), Some(scale)) = (&slayer, here, scale) {
                    paint_slayer(window, center, radius as f64 - 1.0, scale, overlay, here);
                }
                if let (Some((line, next)), Some(here), Some(scale)) = (&route_line, here, scale) {
                    paint_route(window, center, radius as f64 - 1.0, scale, line, *next, here);
                }
                if let (Some((overlay, _)), Some(here), Some(scale)) = (&trade, here, scale) {
                    paint_traderun(window, center, radius as f64 - 1.0, scale, *overlay, here, trade_lane);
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
            .children(labels)
            .children(names)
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

/// A slayer mob: a dot in its kind's color, a dark edge so it shows on
/// any ground (also the slayer window's icon).
pub(crate) fn paint_mob(window: &mut Window, c: Point<Pixels>, color: Rgba) {
    dot(window, c, 4.0, color, rgba(0x000000c0), 1.5);
}

/// A slayer den: a triangle pointing up in its kind's color, dark edge.
pub(crate) fn paint_den(window: &mut Window, c: Point<Pixels>, color: Rgba) {
    let (x, y) = (f64::from(f32::from(c.x)), f64::from(f32::from(c.y)));
    let points = [(x, y - 6.0), (x + 5.5, y + 4.0), (x - 5.5, y + 4.0)];
    fill(window, &points, color);
    let mut b = PathBuilder::stroke(px(1.5));
    b.add_polygon(&points.iter().copied().map(to_point).collect::<Vec<_>>(), true);
    if let Ok(path) = b.build() {
        window.paint_path(path, rgba(0x000000c0));
    }
}

/// Rim arcs: width (radians) and thickness (px).
const ARC_SPAN: f64 = 0.38;
const ARC_WIDTH: f64 = 4.0;

/// The outer edge of the `i`th rim arc: one lane (5.5 px) further in per
/// arc, so arcs in the same direction don't hide each other.
fn arc_radius(radius: f64, i: usize) -> f64 {
    radius - 1.0 - 5.5 * (i % 4) as f64
}

/// The slayer layer, north up, the player at the center: rim arcs toward
/// kinds with nothing on the minimap (their distance labels are elements,
/// see `render`), then dens, then mobs on top.
fn paint_slayer(window: &mut Window, center: (f64, f64), radius: f64, scale: f64, overlay: &Overlay, here: (f64, f64)) {
    let color = |t: i64| slayer::mob(t).map_or(rgb(0xffffff), |k| rgb(k.color));
    let at = |(x, z): (f64, f64)| (center.0 + (x - here.0) * scale, center.1 - (z - here.1) * scale);
    for (i, arc) in overlay.arcs.iter().enumerate() {
        let r = arc_radius(radius, i);
        fill(window, &minimap::rim_arc(center, r, arc.angle, ARC_SPAN, ARC_WIDTH), color(arc.enemy_type));
    }
    for (t, spot) in &overlay.dens {
        paint_den(window, to_point(at(*spot)), color(*t));
    }
    for (t, spot) in &overlay.mobs {
        paint_mob(window, to_point(at(*spot)), color(*t));
    }
}

/// Roads: light stone.
const ROAD_RGB: u32 = 0xe9dcc0;
/// River platforms: blue, so they stand apart from roads.
const PLATFORM_RGB: u32 = 0x3fa9ff;

/// The roads layer, north up, the player at the center: every paved small
/// tile as a light square on a dark edge (adjacent ones join into a road),
/// then each river platform's large tile as a blue hexagon with a white
/// edge. Inside the circle only.
fn paint_roads(
    window: &mut Window,
    center: (f64, f64),
    radius: f64,
    scale: f64,
    paved: &[(i32, i32)],
    platforms: &[(f64, f64)],
    here: (f64, f64),
) {
    let at = |(x, z): (f64, f64)| (center.0 + (x - here.0) * scale, center.1 - (z - here.1) * scale);
    let inside = |p: (f64, f64), margin: f64| (p.0 - center.0).hypot(p.1 - center.1) <= radius - margin;
    // A tile at least 2px, so roads show at any zoom.
    let side = (scale * 1.15).max(2.0);
    let tiles: Vec<(f64, f64)> =
        paved.iter().map(|&(x, z)| at((x as f64 + 0.5, z as f64 + 0.5))).filter(|&p| inside(p, side)).collect();
    let square = |p: (f64, f64), half: f64| {
        Bounds::centered_at(to_point(p), size(px((2.0 * half) as f32), px((2.0 * half) as f32)))
    };
    for &p in &tiles {
        window.paint_quad(gpui::fill(square(p, side / 2.0 + 1.0), rgba(0x00000070)));
    }
    let mut road = rgb(ROAD_RGB);
    road.a = 0.9;
    for &p in &tiles {
        window.paint_quad(gpui::fill(square(p, side / 2.0), road));
    }
    // A large tile is 3 small tiles across; pointy-top hexagon.
    let r = (1.75 * scale).max(4.0);
    let mut blue = rgb(PLATFORM_RGB);
    blue.a = 0.9;
    for &spot in platforms {
        let c = at(spot);
        if !inside(c, r) {
            continue;
        }
        let hex: Vec<(f64, f64)> = (0..6)
            .map(|i| {
                let a = std::f64::consts::FRAC_PI_6 + std::f64::consts::FRAC_PI_3 * i as f64;
                (c.0 + r * a.cos(), c.1 + r * a.sin())
            })
            .collect();
        fill(window, &hex, blue);
        let mut b = PathBuilder::stroke(px(1.0));
        b.add_polygon(&hex.iter().copied().map(to_point).collect::<Vec<_>>(), true);
        if let Ok(path) = b.build() {
            window.paint_path(path, rgba(0xffffffd0));
        }
    }
}

/// The traderun route: an amber line through the click points (clipped
/// to the minimap), a dot at each, a ring at the next one.
fn paint_route(
    window: &mut Window,
    center: (f64, f64),
    radius: f64,
    scale: f64,
    line: &[(f64, f64)],
    next: Option<(f64, f64)>,
    here: (f64, f64),
) {
    let to_px = |p: (f64, f64)| (center.0 + (p.0 - here.0) * scale, center.1 - (p.1 - here.1) * scale);
    let mut color = rgb(TRADERUN_RGB);
    color.a = 0.85;
    for w in line.windows(2) {
        let Some((a, b)) = minimap::clip_segment(to_px(w[0]), to_px(w[1]), center, radius) else { continue };
        let mut shadow = PathBuilder::stroke(px(4.0));
        shadow.move_to(to_point(a));
        shadow.line_to(to_point(b));
        if let Ok(path) = shadow.build() {
            window.paint_path(path, rgba(0x00000070));
        }
        let mut stroke = PathBuilder::stroke(px(2.0));
        stroke.move_to(to_point(a));
        stroke.line_to(to_point(b));
        if let Ok(path) = stroke.build() {
            window.paint_path(path, color);
        }
    }
    let inside = |p: (f64, f64)| ((p.0 - center.0).powi(2) + (p.1 - center.1).powi(2)).sqrt() <= radius - 3.0;
    for &p in &line[1..] {
        let q = to_px(p);
        if !inside(q) {
            continue;
        }
        if Some(p) == next {
            dot(window, to_point(q), 5.0, rgba(0x00000000), rgb(TRADERUN_RGB), 2.0);
        } else {
            dot(window, to_point(q), 2.5, rgb(TRADERUN_RGB), rgba(0x000000c0), 1.0);
        }
    }
}

/// The traderun drop-off: an amber crate (square, dark edge) on the
/// minimap, or an amber rim arc toward it (its label is an element).
fn paint_traderun(
    window: &mut Window,
    center: (f64, f64),
    radius: f64,
    scale: f64,
    overlay: crate::core::traderun::Overlay,
    here: (f64, f64),
    lane: usize,
) {
    let color = rgb(TRADERUN_RGB);
    match overlay {
        crate::core::traderun::Overlay::Rim { angle, .. } => {
            fill(window, &minimap::rim_arc(center, arc_radius(radius, lane), angle, ARC_SPAN, ARC_WIDTH + 1.0), color);
        }
        crate::core::traderun::Overlay::OnMap((x, z)) => {
            let c = (center.0 + (x - here.0) * scale, center.1 - (z - here.1) * scale);
            let square = [(c.0 - 5.0, c.1 - 5.0), (c.0 + 5.0, c.1 - 5.0), (c.0 + 5.0, c.1 + 5.0), (c.0 - 5.0, c.1 + 5.0)];
            fill(window, &square, color);
            let mut b = PathBuilder::stroke(px(1.5));
            b.add_polygon(&square.iter().copied().map(to_point).collect::<Vec<_>>(), true);
            if let Ok(path) = b.build() {
                window.paint_path(path, rgba(0x000000c0));
            }
        }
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
    let purple = rgb(crate::floating::prospect_map_rgb(p));

    // No dots for the steps found (user request: "not all inbetween
    // steps"); the prospecting window's map still shows them.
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
