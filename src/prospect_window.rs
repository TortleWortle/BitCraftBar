//! Prospecting window (user request): while a character is prospecting, a
//! small always-on-top window with the distance and direction to the
//! estimated next step and a top-down minimap (north up): the player with
//! the direction they're moving, the area the step can be in, the
//! estimate with the radius it's found within, and the steps found so far.
//! Opens by itself on a ping (`sync`, every second) and closes when the
//! search ends; ✕ hides it for the rest of that search. Movable; position
//! saved per character.

use std::cell::Cell;
use std::f64::consts::{FRAC_PI_2, PI};
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, BorderStyle, Bounds, ContentMask, Context, Entity, FontWeight, MouseButton, PathBuilder, Pixels, Point, Render,
    Rgba, Subscription, Task, Window, WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowHandle,
    WindowKind, WindowOptions, canvas, div, point, prelude::*, px, rgb, size,
};

use crate::core::prospecting::{Area, FIND_RADIUS, Prospect};
use crate::ui::{AppState, Theme};

const WIDTH: f32 = 220.0;
const PADDING: f32 = 12.0;
const MAP_SIZE: f32 = WIDTH - 2.0 * PADDING;
/// Room between the map's edge and the outermost thing drawn.
const MAP_INSET: f32 = 8.0;
/// The map shows at least this many small tiles around its center.
const MIN_VIEW: f64 = 15.0;
/// Scale bar lengths to pick from, in the game's coordinate units.
const SCALE_STEPS: [f64; 9] = [2.0, 5.0, 10.0, 20.0, 50.0, 100.0, 200.0, 500.0, 1000.0];
/// Small tiles per game coordinate unit (`core::prospecting`).
const MAP_UNIT: f64 = 3.0;
const MARGIN: f32 = 16.0;

pub type Handle = WindowHandle<ProspectWindow>;

/// Open / close each character's window to match: open while it's
/// prospecting (setting on, not dismissed for this search), closed
/// otherwise or once the character is gone.
pub fn sync(state: &Entity<AppState>, cx: &mut App) {
    let (to_open, to_close) = {
        let s = state.read(cx);
        let mut to_open = Vec::new();
        let mut to_close = Vec::new();
        for m in &s.characters {
            let trail = m.prospecting().map(|p| p.trail.clone());
            let wanted = s.settings.prospect_window
                && trail.as_ref().is_some_and(|t| s.prospect_dismissed.get(&m.user_id) != Some(t));
            let open = s.prospect_windows.contains_key(&m.user_id);
            if wanted && !open {
                to_open.push(m.user_id.clone());
            } else if !wanted && open {
                to_close.push(m.user_id.clone());
            }
        }
        to_close.extend(s.prospect_windows.keys().filter(|id| s.character(id).is_none()).cloned());
        (to_open, to_close)
    };
    for user_id in to_close {
        let handle = state.update(cx, |s, _| s.prospect_windows.remove(&user_id));
        if let Some(handle) = handle {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
    for user_id in to_open {
        open(state, &user_id, cx);
    }
}

fn open(state: &Entity<AppState>, user_id: &str, cx: &mut App) {
    let (saved, index, count) = {
        let s = state.read(cx);
        let index = s.settings.characters.iter().position(|c| c.user_id == user_id).unwrap_or(0);
        (s.settings.character(user_id).and_then(|c| c.prospect_origin), index, s.settings.characters.len())
    };
    let origin = match saved {
        Some((x, y)) if cx.displays().iter().any(|d| d.bounds().contains(&point(px(x), px(y)))) => point(px(x), px(y)),
        // Default: top right, left of the floating windows' default spots.
        _ => match cx.primary_display().map(|d| d.bounds()) {
            Some(screen) => point(
                screen.right() - px((260.0 + MARGIN) * count as f32 + (WIDTH + MARGIN) * (index as f32 + 1.0)),
                screen.top() + px(40.0),
            ),
            None => point(px(100.0), px(100.0)),
        },
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(crate::platform::open_bounds(Bounds {
            origin,
            size: size(px(WIDTH), px(320.0)),
        }))),
        titlebar: None,
        // Never take focus from the game; on top like the floating window.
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
        cx.new(|cx| ProspectWindow::new(st, id, window, cx))
    }) {
        Ok(handle) => state.update(cx, |s, _| {
            s.prospect_windows.insert(user_id.to_string(), handle);
        }),
        Err(e) => eprintln!("failed to open prospecting window: {e}"),
    }
}

pub struct ProspectWindow {
    state: Entity<AppState>,
    user_id: String,
    save_task: Option<Task<()>>,
    /// Size last fitted to the content (avoids resize loops); shared with
    /// the prepaint callback, which can't update this view.
    fitted: Rc<Cell<Option<gpui::Size<Pixels>>>>,
    _subscriptions: Vec<Subscription>,
}

impl ProspectWindow {
    fn new(state: Entity<AppState>, user_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            // Remember where the user moved it (debounced).
            cx.observe_window_bounds(window, |this, window, cx| {
                let origin = window.bounds().origin;
                let origin = (f32::from(origin.x), f32::from(origin.y));
                let saved = this.state.read(cx).settings.character(&this.user_id).and_then(|c| c.prospect_origin);
                if saved == Some(origin) {
                    return;
                }
                let state = this.state.clone();
                let user_id = this.user_id.clone();
                this.save_task = Some(cx.spawn(async move |_, cx| {
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    let _ = state.update(cx, |s, _| {
                        if let Some(c) = s.settings.character_mut(&user_id) {
                            c.prospect_origin = Some(origin);
                            s.settings.save();
                        }
                    });
                }));
            }),
        ];
        Self { state, user_id, save_task: None, fitted: Rc::default(), _subscriptions: subscriptions }
    }
}

impl Render for ProspectWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut theme = Theme::for_appearance(window.appearance());
        theme.bg.a = 0.94;
        let state = self.state.read(cx);
        // Search over or character removed: `sync` closes it.
        let Some(m) = state.character(&self.user_id) else { return div().into_any_element() };
        let Some(p) = m.prospecting().cloned() else { return div().into_any_element() };
        let here = m.overworld_tiles();
        let (distance, direction) = here.and_then(|h| p.distance_and_direction(h)).unwrap_or(("–".into(), ""));
        // Several characters: say whose search it is.
        let title = if state.characters.len() > 1 { format!("{} · {}", m.name(), p.short_name()) } else { p.short_name() };

        let close_state = self.state.clone();
        let close_id = self.user_id.clone();
        let trail = p.trail.clone();
        let close = div()
            .id("close")
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .text_color(theme.secondary)
            .hover(move |s| s.bg(theme.hover))
            .child("✕")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Hidden for the rest of this search; the next one opens it.
            .on_click(move |_, window, cx| {
                window.remove_window();
                close_state.update(cx, |s, _| {
                    s.prospect_windows.remove(&close_id);
                    s.prospect_dismissed.insert(close_id.clone(), trail.clone());
                });
            });
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .window_control_area(WindowControlArea::Drag)
            .child(div().min_w_0().flex_1().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().flex_none().text_color(theme.secondary).child(format!("step {}", p.step_string())))
            .child(close);
        let distance_row = div()
            .flex()
            .items_baseline()
            .gap_1p5()
            .child(div().text_size(px(26.0)).font_weight(FontWeight::BOLD).child(distance))
            .child(div().text_size(px(16.0)).font_weight(FontWeight::SEMIBOLD).child(direction))
            .child(div().flex_1())
            .child(
                div()
                    .text_color(theme.secondary)
                    .child(p.target_string().unwrap_or_else(|| "Ping to locate".into())),
            );

        let fitted = self.fitted.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .on_children_prepainted(move |bounds, window, cx| {
                let Some(card) = bounds.first() else { return };
                let wanted = size(px(WIDTH), card.size.height.ceil());
                let current = fitted.get().unwrap_or(window.bounds().size);
                if (wanted.height - current.height).abs() < px(1.0) {
                    return;
                }
                fitted.set(Some(wanted));
                crate::platform::resize_keeping_top_left(window, wanted, cx);
            })
            .child(
                div()
                    .w_full()
                    .flex_none()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p(px(PADDING))
                    .bg(theme.bg)
                    .border_1()
                    .border_color(theme.border)
                    .rounded_lg()
                    .text_size(px(12.0))
                    .text_color(theme.text)
                    .cursor_move()
                    .on_mouse_down(MouseButton::Left, |_, window, _| crate::platform::start_window_drag(window))
                    .child(header)
                    .child(distance_row)
                    .when(state.settings.prospect_timer, |d| {
                        let elapsed = m.prospect_timer.elapsed(&p.trail, crate::core::types::now());
                        let times = state.settings.prospect_times.get(&p.name).map(Vec::as_slice).unwrap_or(&[]);
                        d.child(timer_row(&self.state, &p, elapsed, times, theme))
                    })
                    .child(minimap(&p, here, m.heading.angle, state.settings.prospect_map_turns, &self.state, theme))
                    .when(state.settings.minimap_overlay, |d| {
                        d.child(minimap_controls(
                            &self.state,
                            state.minimap_unlocked,
                            state.minimap_calibration.is_some(),
                            state.settings.minimap_scale.is_some(),
                            theme,
                        ))
                    }),
            )
            .into_any_element()
    }
}

/// Top-down map, north up, centered on the player.
/// A label line with its buttons under it, wrapping (user report: on one
/// line the minimap and the old arrow controls were clipped in the 220px
/// window).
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

/// Search timer (user request, setting `prospect_timer`): this search's
/// time from step 0 (green once the prize is found and it stopped), and
/// the average / best / worst of this kind's finished searches, with a
/// *Clear* that forgets them (user request: "a button to clear time"), and
/// steps per hour (user request), this search's and over the finished ones,
/// counting only search time (not mining the prize).
fn timer_row(
    state: &Entity<AppState>,
    p: &Prospect,
    elapsed: Option<(f64, bool)>,
    times: &[crate::core::prospecting::SearchTime],
    theme: Theme,
) -> impl IntoElement {
    use crate::core::prospecting::{SearchTime, clock_string, steps_per_hour, time_stats};
    let rate = |per_hour: f64| format!("{per_hour:.0} steps/h");
    // This search's pace so far (frozen once stopped).
    let pace = elapsed
        .and_then(|(seconds, _)| steps_per_hour(&[SearchTime { seconds, steps: p.completed }]))
        .map(rate);
    let overall = steps_per_hour(times).map(|r| format!("{} over finished searches", rate(r)));
    let (time, color) = match elapsed {
        Some((seconds, true)) => (clock_string(seconds), rgb(crate::floating::PROSPECT_FOUND_RGB)),
        Some((seconds, false)) => (clock_string(seconds), theme.text),
        None => ("–".to_string(), theme.secondary),
    };
    let stats = match time_stats(times) {
        Some((avg, best, worst)) => format!(
            "avg {} · best {} · worst {} ({})",
            clock_string(avg),
            clock_string(best),
            clock_string(worst),
            times.len()
        ),
        None => "No finished searches yet".to_string(),
    };
    let st = state.clone();
    let name = p.name.clone();
    let clear = div()
        .id("timer-clear")
        .px_1p5()
        .rounded_sm()
        .border_1()
        .border_color(theme.border)
        .cursor_pointer()
        .hover(move |s| s.bg(theme.hover))
        .child("Clear")
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .tooltip(crate::floating::tooltip(&format!("Forget the times of finished {} searches", p.short_name()), theme))
        .on_click(move |_, _, cx| {
            st.update(cx, |s, cx| {
                if s.settings.prospect_times.remove(&name).is_some() {
                    s.settings.save();
                    cx.notify();
                }
            });
        });
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .pt_1()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(div().text_color(theme.secondary).child("Time"))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color).child(time))
                .children(pace.map(|pace| div().text_color(theme.secondary).child(format!("· {pace}"))))
                .child(div().flex_1())
                .when(!times.is_empty(), |d| d.child(div().text_size(px(11.0)).child(clear))),
        )
        .child(div().text_size(px(11.0)).text_color(theme.secondary).child(stats))
        .children(overall.map(|o| div().text_size(px(11.0)).text_color(theme.secondary).child(o)))
}

/// The minimap overlay's controls (`crate::minimap_window`; user: placing
/// it from here is fine): unlock to drag it onto the game's minimap /
/// lock, its size, and the scale calibration (click the shown circle on
/// the minimap and walk there; redo after zooming).
fn minimap_controls(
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

/// `turns` (user request, setting): the map turns so the direction the
/// player moves points up (a solid arrow up, "N" on the edge where north
/// is); north up until they've moved.
fn minimap(
    p: &Prospect,
    here: Option<(f64, f64)>,
    heading: Option<f64>,
    turns: bool,
    state: &Entity<AppState>,
    theme: Theme,
) -> impl IntoElement {
    // Rotation applied to the world (radians, counter-clockwise).
    let rotation = match (turns, heading) {
        (true, Some(h)) => Some(FRAC_PI_2 - h),
        _ => None,
    };
    let center = here.or(p.target).or(p.origin).or(p.found.last().copied());
    let radius = center.map_or(MIN_VIEW, |c| view_radius(p, c));
    // Pixels per small tile.
    let scale = (MAP_SIZE / 2.0 - MAP_INSET) as f64 / radius;
    let (bar_units, bar_px) = scale_bar(scale);
    let earlier = p.earlier_ping;
    let p = p.clone();
    let map = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let Some(center) = center else { return };
            window.with_content_mask(Some(ContentMask { bounds }), |window| {
                paint_map(window, bounds, center, scale, rotation, &p, here, heading, theme);
            });
        },
    )
    .size_full();
    let label = |text: String| div().text_size(px(10.0)).text_color(theme.secondary).child(text);
    // "N" where north is: top center, or on the edge when turning.
    let north = match rotation {
        None => div().absolute().top_0p5().left_0().right_0().flex().justify_center().child(label("N".into())),
        Some(r) => {
            let a = FRAC_PI_2 + r;
            let edge = (MAP_SIZE / 2.0 - 7.0) as f64;
            let (x, y) = (MAP_SIZE as f64 / 2.0 + edge * a.cos(), MAP_SIZE as f64 / 2.0 - edge * a.sin());
            div()
                .absolute()
                .left(px(x as f32 - 4.0))
                .top(px(y as f32 - 7.0))
                .text_size(px(10.0))
                .font_weight(FontWeight::BOLD)
                .text_color(theme.text)
                .child("N")
        }
    };
    // Switch between north up and turning (saved).
    let toggle_state = state.clone();
    let toggle = div()
        .id("map-turns")
        .absolute()
        .top_0p5()
        .right_1()
        .px_1()
        .rounded_sm()
        .cursor_pointer()
        .hover(move |s| s.bg(theme.hover))
        .child(label(if turns { "turns".into() } else { "north up".into() }))
        // Don't start a window drag.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            toggle_state.update(cx, |s, cx| {
                s.settings.prospect_map_turns = !turns;
                s.settings.save();
                cx.notify();
            })
        });
    div()
        .relative()
        .w(px(MAP_SIZE))
        .h(px(MAP_SIZE))
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .bg(theme.track)
        .child(map)
        .child(north)
        .child(toggle)
        .child(
            div()
                .absolute()
                .bottom_1()
                .left_1p5()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(label(format!("{bar_units}")))
                .child(div().w(px(bar_px)).h(px(2.0)).bg(theme.secondary)),
        )
        // The area is from an earlier ping of this step (the last one's
        // position isn't known): still valid, the step doesn't move.
        .when(earlier, |d| d.child(div().absolute().bottom_1().right_1p5().child(label("earlier ping".into()))))
}

/// How far (small tiles) from the center (the player) the map shows.
/// With an estimate: just the estimate and its find radius, so it zooms
/// in steadily while walking there (user report: it didn't, since the
/// area's far corners, the ping and the last step found were fitted too
/// and stay behind; they may now go past the edge). Without one: the
/// ping and the last step found (the route so far).
fn view_radius(p: &Prospect, center: (f64, f64)) -> f64 {
    let furthest = match p.target {
        Some(t) => dist(center, t) + FIND_RADIUS,
        None => p.origin.into_iter().chain(p.found.last().copied()).map(|q| dist(center, q)).fold(0.0, f64::max),
    };
    (furthest * VIEW_MARGIN).max(MIN_VIEW)
}

/// Room around what's fitted (the find radius ring doesn't touch the
/// edge).
const VIEW_MARGIN: f64 = 1.15;

fn dist(a: (f64, f64), b: (f64, f64)) -> f64 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The longest round length (game units) that fits in ~40% of the map.
fn scale_bar(px_per_tile: f64) -> (f64, f32) {
    let max_px = MAP_SIZE as f64 * 0.4;
    let units = SCALE_STEPS.iter().copied().rev().find(|u| u * MAP_UNIT * px_per_tile <= max_px).unwrap_or(SCALE_STEPS[0]);
    (units, (units * MAP_UNIT * px_per_tile) as f32)
}

fn with_alpha(mut c: Rgba, a: f32) -> Rgba {
    c.a = a;
    c
}

#[allow(clippy::too_many_arguments)]
fn paint_map(
    window: &mut Window,
    bounds: Bounds<Pixels>,
    center: (f64, f64),
    scale: f64,
    rotation: Option<f64>,
    p: &Prospect,
    here: Option<(f64, f64)>,
    heading: Option<f64>,
    theme: Theme,
) {
    let mid = bounds.center();
    let at = |q: (f64, f64)| -> Point<Pixels> {
        let (x, y) = screen_offset(q, center, scale, rotation);
        point(mid.x + px(x as f32), mid.y + px(y as f32))
    };
    let purple = rgb(crate::floating::prospect_map_rgb(p));
    let circle = |window: &mut Window, c: Point<Pixels>, r: f32, fill: Rgba, border: Rgba, width: f32| {
        window.paint_quad(gpui::quad(
            Bounds::centered_at(c, size(px(2.0 * r), px(2.0 * r))),
            px(r),
            fill,
            px(width),
            border,
            BorderStyle::Solid,
        ));
    };
    let line = |window: &mut Window, points: &[Point<Pixels>], color: Rgba, width: f32, dashed: bool| {
        if points.len() < 2 {
            return;
        }
        let mut b = PathBuilder::stroke(px(width));
        if dashed {
            b = b.dash_array(&[px(4.0), px(3.0)]);
        }
        b.move_to(points[0]);
        for q in &points[1..] {
            b.line_to(*q);
        }
        if let Ok(path) = b.build() {
            window.paint_path(path, color);
        }
    };
    let transparent = with_alpha(theme.bg, 0.0);

    // Steps found so far: a faint trail.
    let trail: Vec<Point<Pixels>> = p.found.iter().map(|&q| at(q)).collect();
    line(window, &trail, with_alpha(theme.secondary, 0.5), 1.0, false);
    for &q in &trail {
        circle(window, q, 2.5, theme.secondary, transparent, 0.0);
    }

    // Where the step can be: an arc band from the ping, then the
    // estimate with the radius it's uncovered within.
    if let Some(area) = p.area() {
        let band = area_polygon(&area).into_iter().map(at).collect::<Vec<_>>();
        let mut b = PathBuilder::fill();
        b.add_polygon(&band, true);
        if let Ok(path) = b.build() {
            window.paint_path(path, with_alpha(purple, 0.28));
        }
        let mut outline = band.clone();
        outline.push(band[0]);
        line(window, &outline, with_alpha(purple, 0.7), 1.0, false);
        // The ping position.
        circle(window, at(area.origin), 3.0, transparent, theme.secondary, 1.5);
    }
    if let Some(target) = p.target {
        let t = at(target);
        if let Some(h) = here {
            line(window, &[at(h), t], with_alpha(purple, 0.8), 1.5, true);
        }
        circle(window, t, (FIND_RADIUS * scale) as f32, with_alpha(purple, 0.12), with_alpha(purple, 0.8), 1.0);
        circle(window, t, 3.5, purple, transparent, 0.0);
    }

    // The player: an arrow the way they last moved, a dot before that.
    // Turning map: a solid triangle pointing up.
    if let Some(h) = here {
        let c = at(h);
        match heading {
            Some(angle) => {
                let tip = |a: f64, r: f64| point(c.x + px((r * a.cos()) as f32), c.y - px((r * a.sin()) as f32));
                let arrow = match rotation {
                    Some(r) => {
                        let up = angle + r;
                        vec![tip(up, 10.0), tip(up + 2.45, 7.5), tip(up - 2.45, 7.5)]
                    }
                    None => vec![tip(angle, 9.0), tip(angle + 2.5, 6.5), tip(angle + PI, 2.5), tip(angle - 2.5, 6.5)],
                };
                let mut b = PathBuilder::fill();
                b.add_polygon(&arrow, true);
                if let Ok(path) = b.build() {
                    window.paint_path(path, theme.text);
                }
            }
            None => circle(window, c, 4.5, theme.text, theme.bg, 1.5),
        }
    }
}

/// Pixels right / down from the map's center for a point (small tiles):
/// east = right, north = up, turned by `rotation` (counter-clockwise).
fn screen_offset((x, z): (f64, f64), center: (f64, f64), scale: f64, rotation: Option<f64>) -> (f64, f64) {
    let (sin, cos) = rotation.unwrap_or(0.0).sin_cos();
    let (dx, dz) = ((x - center.0) * scale, (z - center.1) * scale);
    (dx * cos - dz * sin, -(dx * sin + dz * cos))
}

/// The area's outline (small tiles): the far arc, then the near arc back
/// (or the ping when it starts there).
pub(crate) fn area_polygon(a: &Area) -> Vec<(f64, f64)> {
    const STEPS: usize = 16;
    let (a0, a1) = a.angles;
    let arc = |r: f64| -> Vec<(f64, f64)> {
        (0..=STEPS)
            .map(|i| {
                let angle = a0 + (a1 - a0) * i as f64 / STEPS as f64;
                (a.origin.0 + r * angle.cos(), a.origin.1 + r * angle.sin())
            })
            .collect()
    };
    let mut points = arc(a.far);
    if a.near > 0.0 {
        points.extend(arc(a.near).into_iter().rev());
    } else {
        points.push(a.origin);
    }
    points
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_fits_the_search() {
        let p = Prospect {
            origin: Some((0.0, 0.0)),
            distance: 60.0,
            angles: (0.0, 0.2),
            target: Some((59.4, 6.0)),
            ..Default::default()
        };
        // Standing at the ping: the estimate + its find radius.
        let r = view_radius(&p, (0.0, 0.0));
        assert!((r - (59.7 + FIND_RADIUS) * VIEW_MARGIN).abs() < 0.5, "{r}");
        // Zooms in steadily while walking there (the ping and the area
        // behind don't hold it out), down to the minimum on top of it.
        let halfway = view_radius(&p, (30.0, 3.0));
        assert!(halfway < r * 0.65, "{halfway} vs {r}");
        assert_eq!(view_radius(&p, (59.0, 6.0)), MIN_VIEW);
        // No estimate: the route (last step found) and the ping.
        let route = Prospect { found: vec![(40.0, 0.0)], ..Default::default() };
        assert!((view_radius(&route, (0.0, 0.0)) - 40.0 * VIEW_MARGIN).abs() < 1e-9);
        // Nothing known: the minimum.
        assert_eq!(view_radius(&Prospect::default(), (0.0, 0.0)), MIN_VIEW);
        // Scale bar fits in 40% of the map.
        let (units, w) = scale_bar((MAP_SIZE / 2.0 - MAP_INSET) as f64 / r);
        assert!(w as f64 <= MAP_SIZE as f64 * 0.4 && units >= 5.0, "{units} {w}");
        // The band: far arc + near arc back.
        assert_eq!(area_polygon(&p.area().unwrap()).len(), 34);
    }

    #[test]
    fn turning_map_puts_the_heading_up() {
        let close = |(a, b): (f64, f64), (c, d): (f64, f64)| (a - c).abs() < 1e-9 && (b - d).abs() < 1e-9;
        // North up: east is right, north is up (screen y down).
        assert!(close(screen_offset((10.0, 0.0), (0.0, 0.0), 1.0, None), (10.0, 0.0)));
        assert!(close(screen_offset((0.0, 10.0), (0.0, 0.0), 1.0, None), (0.0, -10.0)));
        // Walking east (heading 0): east is up, north is left.
        let r = Some(FRAC_PI_2 - 0.0);
        assert!(close(screen_offset((10.0, 0.0), (0.0, 0.0), 1.0, r), (0.0, -10.0)));
        assert!(close(screen_offset((0.0, 10.0), (0.0, 0.0), 1.0, r), (-10.0, 0.0)));
        // Walking south-west: south-west is up.
        let h = -3.0 * PI / 4.0;
        let (x, y) = screen_offset((h.cos() * 10.0, h.sin() * 10.0), (0.0, 0.0), 1.0, Some(FRAC_PI_2 - h));
        assert!(x.abs() < 1e-9 && (y + 10.0).abs() < 1e-9, "{x} {y}");
    }
}
