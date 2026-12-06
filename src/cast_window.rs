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

use std::time::Duration;

use gpui::{
    App, Bounds, Context, Entity, FontWeight, MouseButton, Render, Subscription, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowHandle, WindowKind, WindowOptions, div, point,
    prelude::*, px, rgb, size,
};

use crate::core::types::now;
use crate::dps_window::{WINDUP_HOLD, WINDUP_RGB, weakness_text, windup_text};
use crate::ui::{AppState, Theme};

const WIDTH: f32 = 280.0;
const HEIGHT: f32 = 22.0;

pub type Handle = WindowHandle<CastWindow>;

/// The character whose fight the bar shows: the first one in a dungeon
/// room.
fn shown_character(s: &AppState) -> Option<String> {
    s.characters.iter().find(|m| m.in_dungeon).map(|m| m.user_id.clone())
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
    } else if !wanted && open {
        let handle = state.update(cx, |s, _| s.cast_window.take());
        if let Some(handle) = handle {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
}

fn open_window(state: &Entity<AppState>, cx: &mut App) {
    let saved = state.read(cx).settings.cast_bar_origin;
    let origin = match saved {
        Some((x, y)) if cx.displays().iter().any(|d| d.bounds().contains(&point(px(x), px(y)))) => point(px(x), px(y)),
        // Default: top middle of the main display (where boss names
        // usually are); the user moves it.
        _ => match cx.primary_display().map(|d| d.bounds()) {
            Some(screen) => point(screen.center().x - px(WIDTH / 2.0), screen.top() + px(80.0)),
            None => point(px(100.0), px(100.0)),
        },
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(crate::platform::open_bounds(Bounds {
            origin,
            size: size(px(WIDTH), px(HEIGHT)),
        }))),
        titlebar: None,
        // Never take focus from the game; on top like the meter.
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
    match cx.open_window(options, move |window, cx| {
        crate::platform::make_overlay(window);
        cx.new(|cx| CastWindow::new(st, window, cx))
    }) {
        Ok(handle) => state.update(cx, |s, _| s.cast_window = Some(handle)),
        Err(e) => eprintln!("failed to open the cast bar: {e}"),
    }
}

pub struct CastWindow {
    state: Entity<AppState>,
    save_task: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl CastWindow {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            // Remember where the user moved it (debounced).
            cx.observe_window_bounds(window, |this, window, cx| {
                let origin = window.bounds().origin;
                let origin = (f32::from(origin.x), f32::from(origin.y));
                if this.state.read(cx).settings.cast_bar_origin == Some(origin) {
                    return;
                }
                let state = this.state.clone();
                this.save_task = Some(cx.spawn(async move |_, cx| {
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    let _ = state.update(cx, |s, _| {
                        s.settings.cast_bar_origin = Some(origin);
                        s.settings.save();
                    });
                }));
            }),
        ];
        Self { state, save_task: None, _subscriptions: subscriptions }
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
        // T7 (user request): only the boss's Defenseless matters, so no
        // other windups (the boss's or the adds').
        let t7 = user
            .as_deref()
            .and_then(|u| state.character(u))
            .is_some_and(|m| m.weakness.is_some() || m.presence.and_then(|p| p.tier) == Some(crate::core::dungeons::BOSS_ROOM_ALERT_TIER));
        let cast = segment.filter(|_| !t7).and_then(|s| s.casts().iter().find(|c| c.lands_at > now - WINDUP_HOLD));
        // T7 boss: the Defenseless countdown while no windup shows.
        let weakness = user.as_deref().and_then(|u| state.character(u)).and_then(|m| m.weakness).and_then(|w| weakness_text(&w, now));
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
            _ if t7 => ("Defenseless".into(), String::new(), 0.0, false, WINDUP_RGB),
            _ => (segment.and_then(|s| s.name.clone()).unwrap_or_else(|| "Boss windups".into()), String::new(), 0.0, false, WINDUP_RGB),
        };
        let mut fill = rgb(color);
        fill.a = 0.75;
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
