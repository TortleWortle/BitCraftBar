//! Traderun window (user request: a contract tracker with an arrow, opened
//! "automatically when there is a shipment in the player's inventory",
//! optional): while a character carries a shipment, a small always-on-top
//! window with the route ("Swamp → Autumn Forest"), an arrow (north up,
//! like the game's locked minimap) and the distance to the nearest
//! drop-off that takes it, the contract's time left as a bar, and what
//! delivering pays. Below, the minimap overlay's controls (the overlay
//! points to the drop-off, `crate::minimap_window`). ✕ hides it for the
//! rest of that contract. Movable; position saved per character.

use gpui::{
    App, Bounds, Context, Entity, FontWeight, PathBuilder, Pixels, Point, Render, Subscription, Window, WindowControlArea,
    WindowHandle, canvas, div, point, prelude::*, px, rgb, rgba, size,
};

use crate::core::traderun::{Contract, Dropoff};
use crate::core::types::duration_string;
use crate::ui::{AppState, Theme};

const WIDTH: f32 = 230.0;
const PADDING: f32 = 12.0;
const MARGIN: f32 = 16.0;
/// The arrow and the drop-off's mark (amber, a merchant's crate).
pub const TRADERUN_RGB: u32 = 0xffb340;
const ARROW_SIZE: f32 = 46.0;

pub type Handle = WindowHandle<TraderunWindow>;

/// A contract, for "✕ until the next one": its buff and end.
pub fn contract_key(c: &Contract) -> (i64, i64) {
    (c.route.contract, c.ends_at.unwrap_or(0.0) as i64)
}

/// Open while the character carries a shipment (setting on, online, not
/// closed for this contract), closed otherwise.
pub fn sync(state: &Entity<AppState>, cx: &mut App) {
    crate::overlay::sync_per_character(
        state,
        cx,
        |s| &mut s.traderun_windows,
        |s, m, _| {
            s.settings.traderun_window
                && m.traderun().is_some_and(|c| s.traderun_dismissed.get(&m.user_id) != Some(&contract_key(&c)))
        },
        open,
    );
}

fn open(state: &Entity<AppState>, user_id: &str, cx: &mut App) {
    let (saved, index) = {
        let s = state.read(cx);
        let index = s.settings.characters.iter().position(|c| c.user_id == user_id).unwrap_or(0);
        (s.settings.character(user_id).and_then(|c| c.traderun_origin), index)
    };
    // Default: top middle-right, one window further down per character.
    let origin = crate::overlay::origin(
        saved,
        |screen| {
            point(
                screen.right() - px(WIDTH + MARGIN) - px(0.25 * f32::from(screen.size.width)),
                screen.top() + px(40.0 + 200.0 * index as f32),
            )
        },
        cx,
    );
    let bounds = Bounds { origin, size: size(px(WIDTH), px(180.0)) };
    let st = state.clone();
    let id = user_id.to_string();
    if let Some(handle) = crate::overlay::open(bounds, "traderun window", crate::overlay::Shown::WithGame, cx, move |window, cx| {
        cx.new(|cx| TraderunWindow::new(st, id, window, cx))
    }) {
        state.update(cx, |s, _| {
            s.traderun_windows.insert(user_id.to_string(), handle);
        });
    }
}

pub struct TraderunWindow {
    state: Entity<AppState>,
    user_id: String,
    fit: crate::overlay::Fit,
    _subscriptions: Vec<Subscription>,
}

impl TraderunWindow {
    fn new(state: Entity<AppState>, user_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            crate::overlay::remember_origin(
                &state,
                {
                    let id = user_id.clone();
                    move |s| s.character_mut(&id).map(|c| &mut c.traderun_origin)
                },
                window,
                cx,
            ),
        ];
        Self { state, user_id, fit: Default::default(), _subscriptions: subscriptions }
    }
}

impl Render for TraderunWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut theme = Theme::for_appearance(window.appearance());
        theme.bg.a = 0.94;
        let state = self.state.read(cx);
        // Delivered or character removed: `sync` closes it.
        let Some(m) = state.character(&self.user_id) else { return div().into_any_element() };
        let Some(c) = m.traderun() else { return div().into_any_element() };
        let now = m.now;
        let route = c.route;
        let title = format!("{} → {}", route.from, route.to);
        let title = if state.characters.len() > 1 { format!("{} · {title}", m.name()) } else { title };
        let here = m.overworld_tiles();
        let target: Option<&Dropoff> = here.and_then(|h| c.nearest(&m.dropoffs, h));

        let close_state = self.state.clone();
        let close_id = self.user_id.clone();
        let key = contract_key(&c);
        let close = crate::overlay::close_button("close", theme).on_click(move |_, window, cx| {
            window.remove_window();
            close_state.update(cx, |s, cx| {
                s.traderun_windows.remove(&close_id);
                s.traderun_dismissed.insert(close_id.clone(), key);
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

        // Distance + direction to the drop-off, and the arrow.
        let (distance, direction, angle, arrived) = match (here, target) {
            (Some(h), Some(d)) => {
                let (dist, dir) = crate::core::prospecting::distance_and_direction(h, d.at);
                let arrived = dist == "here";
                (dist, dir, Some((d.at.1 - h.1).atan2(d.at.0 - h.0)), arrived)
            }
            _ => ("–".to_string(), "", None, false),
        };
        let where_text = match (here, target) {
            (None, _) if m.is_outside() => "Position unknown".to_string(),
            (None, _) => "Inside: go outside to point the way".to_string(),
            (_, None) => format!("No {} drop-off found", route.to),
            (Some(_), Some(d)) => {
                let (n, e) = crate::core::prospecting::map_coords(d.at);
                format!("Region {} · N {n} E {e}", d.region)
            }
        };
        let arrow = canvas(
            |_, _, _| {},
            move |bounds, _, window, _| paint_arrow(window, bounds.center(), angle, arrived),
        )
        .w(px(ARROW_SIZE))
        .h(px(ARROW_SIZE))
        .flex_none();
        let pointer = div()
            .flex()
            .items_center()
            .gap_3()
            .child(arrow)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_1()
                            .child(div().text_size(px(22.0)).font_weight(FontWeight::BOLD).child(if arrived {
                                "Here".to_string()
                            } else {
                                distance
                            }))
                            .child(div().text_size(px(15.0)).font_weight(FontWeight::SEMIBOLD).child(direction)),
                    )
                    .child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme.secondary)
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .child(where_text),
                    ),
            );

        // Contract time left (bar = what's left).
        let (fraction, color, text) = match c.left(now) {
            Some(left) if left <= 0.0 => (1.0, rgb(0xff453a), "Contract expired".to_string()),
            Some(left) => {
                let color = if left <= crate::core::traderun::WARN_BEFORE { rgb(0xff9f0a) } else { rgb(0x30d158) };
                (1.0 - c.elapsed_fraction(now).unwrap_or(0.0), color, format!("{} left", duration_string(left)))
            }
            None => (0.0, theme.secondary, "Contract time unknown".to_string()),
        };
        let timer = div()
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(11.0))
            .child(div().flex_none().text_color(theme.secondary).child("Contract"))
            .child(crate::floating::labeled_bar(fraction, color, text, theme.text, theme));
        let pays = div()
            .text_size(px(11.0))
            .text_color(theme.secondary)
            .child(format!("Pays {} coins · {} XP", thousands(route.coins), thousands(route.xp)));
        let more = m.contracts().len().saturating_sub(1);
        let route_section = (state.settings.traderun_route && m.is_outside() && target.is_some())
            .then(|| route_section(&self.state, state, m, here, theme));

        let card = crate::overlay::card(theme)
            .gap_1p5()
            .p(px(PADDING))
            .child(header)
            .child(pointer)
            .child(timer)
            .children(route_section)
            .child(pays)
            .when(more > 0, |d| {
                d.child(div().text_size(px(11.0)).text_color(theme.secondary).child(format!("+{more} more shipment{}", if more == 1 { "" } else { "s" })))
            })
            .when(state.settings.traderun_minimap, |d| {
                d.child(crate::prospect_window::minimap_controls(
                    &self.state,
                    state.minimap_unlocked,
                    state.minimap_calibration.is_some(),
                    state.settings.minimap_scale.is_some(),
                    theme,
                ))
            });
        crate::overlay::sized_to_card(card, self.fit.width(WIDTH)).into_any_element()
    }
}

/// The planned route (user request): the mode toggle, time and clicks,
/// the next click, and whether it swims or can't avoid deep water.
fn route_section(
    entity: &Entity<AppState>,
    state: &AppState,
    m: &crate::model::Model,
    here: Option<(f64, f64)>,
    theme: Theme,
) -> gpui::AnyElement {
    use crate::core::route::Mode;
    use crate::route_planner::RouteStatus;
    let current = state.settings.traderun_route_mode;
    let modes = div().flex().gap_1().children(Mode::ALL.into_iter().map(|mode| {
        let on = mode == current;
        let entity = entity.clone();
        div()
            .id(mode.label())
            .px_1p5()
            .py_0p5()
            .rounded_md()
            .text_size(px(10.0))
            .cursor_pointer()
            .when(on, |d| d.bg(rgb(TRADERUN_RGB)).text_color(rgb(0x1c1c1e)).font_weight(FontWeight::SEMIBOLD))
            .when(!on, |d| d.bg(theme.track).text_color(theme.secondary))
            .child(mode.label())
            .on_click(move |_, _, cx| {
                entity.update(cx, |s, cx| {
                    s.settings.traderun_route_mode = mode;
                    s.settings.save();
                    cx.notify();
                });
            })
    }));
    let small = |text: String, color: gpui::Rgba| div().text_size(px(11.0)).text_color(color).child(text);
    let mut lines: Vec<gpui::AnyElement> = Vec::new();
    let mount = match &m.mount {
        None => "Checking your mount…".to_string(),
        Some(mv) => mv.name.as_ref().map_or("On foot".to_string(), |n| format!("On {n}")),
    };
    match state.planner.status(&m.user_id) {
        None | Some(RouteStatus::Planning) => lines.push(small("Planning the route…".into(), theme.secondary).into_any_element()),
        Some(RouteStatus::Loading) => lines.push(small("Loading terrain…".into(), theme.secondary).into_any_element()),
        Some(RouteStatus::NoRoute) => lines.push(small("No route found (cliffs all around?)".into(), rgb(0xff9f0a)).into_any_element()),
        Some(RouteStatus::Ready(r)) => {
            let clicks = r.clicks();
            let mut summary = format!(
                "≈ {} · {clicks} click{}",
                duration_string(r.seconds.max(1.0)),
                if clicks == 1 { "" } else { "s" }
            );
            if r.road_share >= 0.05 {
                summary.push_str(&format!(" · {:.0}% road", r.road_share * 100.0));
            }
            if r.partial {
                summary.push_str(" · first part");
            }
            lines.push(small(summary, theme.text).into_any_element());
            if let Some(next) = here.and_then(|h| r.next_click(h).map(|n| (h, n))) {
                let (dist, dir) = crate::core::prospecting::distance_and_direction(next.0, next.1);
                lines.push(small(format!("Next click: {dist} {dir}"), theme.secondary).into_any_element());
            }
            let water = if r.blocked_tiles > 0 {
                let who = m.mount.as_ref().and_then(|mv| mv.name.clone()).unwrap_or_else(|| "this mount".into());
                small(format!("⚠ {who} can't cross: ~{} tiles of deep water, no way around nearby", r.blocked_tiles), rgb(0xff453a))
                    .font_weight(FontWeight::SEMIBOLD)
            } else if r.swim_tiles > 0 {
                small(format!("Swims ~{} tiles of water", r.swim_tiles), rgb(0x64d2ff))
            } else {
                small("No swimming".into(), theme.secondary)
            };
            lines.push(water.into_any_element());
        }
    }
    div()
        .flex()
        .flex_col()
        .gap_0p5()
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(small(mount, theme.secondary))
                .child(modes),
        )
        .children(lines)
        .into_any_element()
}

/// 1316 → "1,316".
fn thousands(n: u32) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// The arrow toward the drop-off, north up (`angle`: atan2(dz, dx), 0 =
/// east, π/2 = north); a ring with a dot when there, a ring alone when
/// the way isn't known.
fn paint_arrow(window: &mut Window, c: Point<Pixels>, angle: Option<f64>, arrived: bool) {
    let color = rgb(TRADERUN_RGB);
    let r = ARROW_SIZE as f64 / 2.0 - 2.0;
    let (cx, cy) = (f64::from(f32::from(c.x)), f64::from(f32::from(c.y)));
    let ring = |window: &mut Window, alpha: f32| {
        let mut b = PathBuilder::stroke(px(1.5));
        let pts: Vec<Point<Pixels>> = (0..40)
            .map(|i| {
                let a = std::f64::consts::TAU * i as f64 / 40.0;
                point(px((cx + r * a.cos()) as f32), px((cy + r * a.sin()) as f32))
            })
            .collect();
        b.add_polygon(&pts, true);
        if let Ok(path) = b.build() {
            let mut col = color;
            col.a = alpha;
            window.paint_path(path, col);
        }
    };
    ring(window, 0.45);
    // "N" tick at the top.
    let mut b = PathBuilder::stroke(px(2.0));
    b.move_to(point(px(cx as f32), px((cy - r) as f32)));
    b.line_to(point(px(cx as f32), px((cy - r + 5.0) as f32)));
    if let Ok(path) = b.build() {
        window.paint_path(path, rgba(0xffffffb0));
    }
    let Some(a) = angle.filter(|_| !arrived) else {
        if arrived {
            window.paint_quad(gpui::fill(Bounds::centered_at(c, size(px(10.0), px(10.0))), color).corner_radii(px(5.0)));
        }
        return;
    };
    // Screen: x right = east, y down = south.
    let dir = (a.cos(), -a.sin());
    let side = (-dir.1, dir.0);
    let at = |along: f64, across: f64| {
        point(px((cx + dir.0 * along + side.0 * across) as f32), px((cy + dir.1 * along + side.1 * across) as f32))
    };
    let tip = r - 3.0;
    let shape = [at(tip, 0.0), at(-tip * 0.55, tip * 0.55), at(-tip * 0.25, 0.0), at(-tip * 0.55, -tip * 0.55)];
    let mut b = PathBuilder::fill();
    b.add_polygon(&shape, true);
    if let Ok(path) = b.build() {
        window.paint_path(path, color);
    }
    let mut b = PathBuilder::stroke(px(1.0));
    b.add_polygon(&shape, true);
    if let Ok(path) = b.build() {
        window.paint_path(path, rgba(0x000000a0));
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn thousands_separators() {
        assert_eq!(super::thousands(44), "44");
        assert_eq!(super::thousands(1316), "1,316");
        assert_eq!(super::thousands(234500), "234,500");
    }
}
