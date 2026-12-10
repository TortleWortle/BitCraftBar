//! Boss cast bar (user request: "make this combat bar a separate thin
//! window I can pop under the boss name"): the DPS meter's windup bar on
//! its own, a thin always-on-top strip the user drags under the boss's
//! name in the game. Shows the soonest attack the meter's shown enemy is
//! winding up ("Web Throw → you", time until it lands); idle, a faint bar
//! with the enemy's name so it can still be found and moved. In the T7
//! dungeon only the boss's Defenseless (user request). Setting
//! `cast_bar` (main window, under DPS meter; default on); open while a
//! tracked character is in a dungeon room (`sync`, every second), for the
//! first such character. Movable; position saved (`cast_bar_origin`).
//! A thin threat bar along the bottom (user request): the player's threat
//! on the shown enemy against the top threat (`Segment::threat`).


use gpui::{
    App, Bounds, Context, Entity, FontWeight, MouseButton, Render, Subscription, Window, WindowControlArea, WindowHandle, div, point,
    prelude::*, px, rgb, size,
};

use crate::core::types::now;
use crate::dps_window::{WINDUP_HOLD, WINDUP_RGB, weakness_text, windup_text};
use crate::ui::{AppState, Theme};

const WIDTH: f32 = 280.0;
const HEIGHT: f32 = 22.0;
/// The threat bar along the bottom edge.
const THREAT_HEIGHT: f32 = 3.0;
pub type Handle = WindowHandle<CastWindow>;

/// The character whose fight the bar shows: the first one in a dungeon
/// room.
fn shown_character(s: &AppState) -> Option<String> {
    s.characters.iter().find(|m| m.dungeon.in_dungeon()).map(|m| m.user_id.clone())
}

/// Open while the setting is on and a character is in a dungeon room;
/// close otherwise.
pub fn sync(state: &Entity<AppState>, cx: &mut App) {
    let (wanted, open) = {
        let s = state.read(cx);
        (s.settings.cast_bar && shown_character(s).is_some(), s.cast_window.is_some())
    };
    if wanted && !open {
        open_window(state, cx);
    } else if !wanted
        && open
        && let Some(handle) = state.update(cx, |s, _| s.cast_window.take())
    {
        crate::overlay::close(handle, cx);
    }
}

fn open_window(state: &Entity<AppState>, cx: &mut App) {
    // Default: top middle of the main display (where boss names usually
    // are); the user moves it.
    let origin = crate::overlay::origin(
        state.read(cx).settings.cast_bar_origin,
        |screen| point(screen.center().x - px(WIDTH / 2.0), screen.top() + px(80.0)),
        cx,
    );
    let bounds = Bounds { origin, size: size(px(WIDTH), px(HEIGHT)) };
    let st = state.clone();
    if let Some(handle) = crate::overlay::open(bounds, "cast bar", crate::overlay::Shown::WithGame, cx, move |window, cx| cx.new(|cx| CastWindow::new(st, window, cx))) {
        state.update(cx, |s, _| s.cast_window = Some(handle));
    }
}

pub struct CastWindow {
    state: Entity<AppState>,
    _subscriptions: Vec<Subscription>,
}

impl CastWindow {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            crate::overlay::remember_origin(&state, |s| Some(&mut s.cast_bar_origin), window, cx),
        ];
        Self { state, _subscriptions: subscriptions }
    }
}

impl Render for CastWindow {
    fn render(&mut self, window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        let mut theme = Theme::for_appearance(window.appearance());
        theme.bg.a = 0.85;
        let state = self.state.read(_cx);
        let now = now();
        let user = shown_character(state);
        let segment = user.as_deref().and_then(|u| state.character(u)).and_then(|m| m.dps.segment());
        // A dungeon with a boss mechanic (T7, user request: only the
        // boss's Defenseless matters): just that, no other windups (the
        // boss's or the adds').
        let mechanic = user.as_deref().and_then(|u| state.character(u)).and_then(|m| m.dungeon.mechanic());
        let cast = segment.filter(|_| mechanic.is_none()).and_then(|s| s.casts().iter().find(|c| c.lands_at > now - WINDUP_HOLD));
        // The mechanic's countdown while no windup shows.
        let weakness = user.as_deref().and_then(|u| state.character(u)).and_then(|m| m.dungeon.weakness()).and_then(|w| weakness_text(w, now));
        let (left, right, fraction, active, color) = match (cast, user.as_deref(), weakness) {
            (Some(c), Some(u), _) => {
                // Smooth bar while winding up.
                window.request_animation_frame();
                let (text, time, fraction) = windup_text(c, u, now);
                (text, time, fraction, true, WINDUP_RGB)
            }
            (_, _, Some((text, time, fraction, color, casting))) => {
                if casting {
                    window.request_animation_frame();
                }
                (text, time, fraction, true, color)
            }
            _ if let Some(m) = mechanic => (m.name.into(), String::new(), 0.0, false, WINDUP_RGB),
            _ => (segment.and_then(|s| s.name.clone()).unwrap_or_else(|| "Boss windups".into()), String::new(), 0.0, false, WINDUP_RGB),
        };
        let mut fill = rgb(color);
        fill.a = 0.75;
        let threat = user
            .as_deref()
            .filter(|_| state.settings.cast_bar_threat)
            .and_then(|u| segment?.threat(u))
            .map(|t| t.fraction());
        div()
            .size_full()
            .relative()
            .rounded_md()
            .overflow_hidden()
            .bg(theme.bg)
            .border_1()
            .border_color(theme.border)
            .text_size(px(12.0))
            .text_color(if active { theme.text } else { theme.secondary })
            .cursor_move()
            .window_control_area(WindowControlArea::Drag)
            .on_mouse_down(MouseButton::Left, |_, window, _| crate::platform::start_window_drag(window))
            .child(div().absolute().top_0().left_0().h_full().bg(fill).w(gpui::relative(fraction.clamp(0.0, 1.0) as f32)))
            .when_some(threat, |d, fraction| {
                d.child(
                    div()
                        .absolute()
                        .bottom_0()
                        .left_0()
                        .h(px(THREAT_HEIGHT))
                        .bg(rgb(crate::core::status::threat_rgb(fraction)))
                        .w(gpui::relative(fraction.max(0.02) as f32)),
                )
            })
            .child(
                div()
                    .absolute()
                    .size_full()
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                            .child(left),
                    )
                    .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(right)),
            )
    }
}
