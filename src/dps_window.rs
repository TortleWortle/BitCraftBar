//! DPS meter window (user request: "like WoW addons often have", for the
//! Starseeker Armory boss whose loot follows contribution): the fight's
//! players by damage, top 15 visible and the rest scrollable, the
//! character's own row pinned at the bottom when it's further down.
//! Setting `dps_meter` (main window, default off); opens by itself while
//! the character is in a dungeon room (`sync`, every second) and closes
//! when they leave; ✕ hides it until then. Movable; position saved per
//! character. Data: `core::combat`.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Entity, FontWeight, MouseButton, Pixels, Render, Rgba, Subscription, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowHandle, WindowKind, WindowOptions, div, point,
    prelude::*, px, rgb, size,
};

use crate::core::combat::{MeterRow, Segment};
use crate::core::types::{group_thousands, now};
use crate::ui::{AppState, Theme};

const WIDTH: f32 = 260.0;
const PADDING: f32 = 10.0;
const MARGIN: f32 = 16.0;
const ROW_HEIGHT: f32 = 18.0;
/// Rows visible before scrolling (user request: top 15).
const ROWS_SHOWN: usize = 15;
const OTHERS_RGB: u32 = 0x0a84ff;
const SELF_RGB: u32 = 0x30d158;
const HEALTH_RGB: u32 = 0xff375f;

pub type Handle = WindowHandle<DpsWindow>;

/// Open / close each character's meter to match: open while the setting is
/// on and the character is in a dungeon room (not closed by the user since
/// entering), closed otherwise or once the character is gone.
pub fn sync(state: &Entity<AppState>, cx: &mut App) {
    let (to_open, to_close) = {
        let s = state.read(cx);
        let mut to_open = Vec::new();
        let mut to_close = Vec::new();
        for m in &s.characters {
            let wanted = s.settings.dps_meter && m.in_dungeon && !s.dps_dismissed.contains(&m.user_id);
            let open = s.dps_windows.contains_key(&m.user_id);
            if wanted && !open {
                to_open.push(m.user_id.clone());
            } else if !wanted && open {
                to_close.push(m.user_id.clone());
            }
        }
        to_close.extend(s.dps_windows.keys().filter(|id| s.character(id).is_none()).cloned());
        (to_open, to_close)
    };
    // Left the dungeon: a closed meter opens again next time.
    state.update(cx, |s, _| {
        let inside: Vec<String> = s.characters.iter().filter(|m| m.in_dungeon).map(|m| m.user_id.clone()).collect();
        s.dps_dismissed.retain(|id| inside.contains(id));
    });
    for user_id in to_close {
        let handle = state.update(cx, |s, _| s.dps_windows.remove(&user_id));
        if let Some(handle) = handle {
            let _ = handle.update(cx, |_, window, _| window.remove_window());
        }
    }
    for user_id in to_open {
        open(state, &user_id, cx);
    }
}

fn open(state: &Entity<AppState>, user_id: &str, cx: &mut App) {
    let (saved, index) = {
        let s = state.read(cx);
        let index = s.settings.characters.iter().position(|c| c.user_id == user_id).unwrap_or(0);
        (s.settings.character(user_id).and_then(|c| c.dps_origin), index)
    };
    let origin = match saved {
        Some((x, y)) if cx.displays().iter().any(|d| d.bounds().contains(&point(px(x), px(y)))) => point(px(x), px(y)),
        // Default: left edge of the main display, one column per character.
        _ => match cx.primary_display().map(|d| d.bounds()) {
            Some(screen) => point(screen.left() + px(MARGIN + (WIDTH + MARGIN) * index as f32), screen.top() + px(120.0)),
            None => point(px(100.0), px(100.0)),
        },
    };
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(crate::platform::open_bounds(Bounds {
            origin,
            size: size(px(WIDTH), px(200.0)),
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
        cx.new(|cx| DpsWindow::new(st, id, window, cx))
    }) {
        Ok(handle) => state.update(cx, |s, _| {
            s.dps_windows.insert(user_id.to_string(), handle);
        }),
        Err(e) => eprintln!("failed to open DPS meter: {e}"),
    }
}

pub struct DpsWindow {
    state: Entity<AppState>,
    user_id: String,
    save_task: Option<Task<()>>,
    /// Size last fitted to the content (avoids resize loops).
    fitted: Rc<Cell<Option<gpui::Size<Pixels>>>>,
    _subscriptions: Vec<Subscription>,
}

impl DpsWindow {
    fn new(state: Entity<AppState>, user_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            // Remember where the user moved it (debounced).
            cx.observe_window_bounds(window, |this, window, cx| {
                let origin = window.bounds().origin;
                let origin = (f32::from(origin.x), f32::from(origin.y));
                let saved = this.state.read(cx).settings.character(&this.user_id).and_then(|c| c.dps_origin);
                if saved == Some(origin) {
                    return;
                }
                let state = this.state.clone();
                let user_id = this.user_id.clone();
                this.save_task = Some(cx.spawn(async move |_, cx| {
                    cx.background_executor().timer(Duration::from_millis(500)).await;
                    let _ = state.update(cx, |s, _| {
                        if let Some(c) = s.settings.character_mut(&user_id) {
                            c.dps_origin = Some(origin);
                            s.settings.save();
                        }
                    });
                }));
            }),
        ];
        Self { state, user_id, save_task: None, fitted: Rc::default(), _subscriptions: subscriptions }
    }
}

/// DPS: one decimal under 10, else whole with thousands separators.
fn dps_string(dps: f64) -> String {
    if dps < 10.0 { format!("{dps:.1}") } else { group_thousands(dps.round() as i64) }
}

/// "1:05", "12:30".
fn clock(seconds: f64) -> String {
    let s = seconds.max(0.0) as i64;
    format!("{}:{:02}", s / 60, s % 60)
}

fn player_name(row: &MeterRow) -> String {
    row.name.clone().unwrap_or_else(|| format!("Player …{}", &row.player[row.player.len().saturating_sub(4)..]))
}

impl Render for DpsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut theme = Theme::for_appearance(window.appearance());
        theme.bg.a = 0.94;
        let state = self.state.read(cx);
        let Some(m) = state.character(&self.user_id) else { return div().into_any_element() };
        let now = now();
        let segment = m.dps.segment();
        // Several of a type in the room are one group: "Starseeker
        // Skirmisher ×3".
        let title = match segment {
            Some(s) => {
                let name = s.name.clone().unwrap_or_else(|| "Enemy".into());
                if s.seen() > 1 { format!("{name} ×{}", s.seen()) } else { name }
            }
            None => "DPS meter".into(),
        };
        let title = if state.characters.len() > 1 { format!("{} · {title}", m.name()) } else { title };

        let close_state = self.state.clone();
        let close_id = self.user_id.clone();
        let close = div()
            .id("close")
            .px_1()
            .rounded_sm()
            .cursor_pointer()
            .text_color(theme.secondary)
            .hover(move |s| s.bg(theme.hover))
            .child("✕")
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            // Hidden until the character leaves the dungeon.
            .on_click(move |_, window, cx| {
                window.remove_window();
                close_state.update(cx, |s, _| {
                    s.dps_windows.remove(&close_id);
                    s.dps_dismissed.insert(close_id.clone());
                });
            });
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .window_control_area(WindowControlArea::Drag)
            .child(div().min_w_0().flex_1().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::SEMIBOLD).child(title))
            .children(segment.map(|s| div().flex_none().text_color(theme.secondary).child(clock(s.duration(now)))))
            .child(close);

        let mut body = vec![header.into_any_element()];
        match segment {
            None => body.push(
                div().text_color(theme.secondary).child("No fight yet: damage shows once someone hits an enemy").into_any_element(),
            ),
            Some(s) => body.extend(fight(s, &self.user_id, now, theme)),
        }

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
                    .children(body),
            )
            .into_any_element()
    }
}

/// Health bar, the players (top 15 visible, scrolls; own row pinned when
/// further down) and the group's DPS.
fn fight(s: &Segment, user: &str, now: f64, theme: Theme) -> Vec<gpui::AnyElement> {
    let mut out = Vec::new();
    // Health of the live ones together; how many are alive when several.
    let alive = s.alive();
    let (text, fraction) = match (alive, s.health()) {
        (0, _) if s.seen() > 1 => (format!("All {} defeated", s.seen()), 0.0),
        (0, _) => ("Defeated".to_string(), 0.0),
        (_, Some((h, max))) => (format!("{} / {}", group_thousands(h as i64), group_thousands(max as i64)), h / max),
        _ => ("–".to_string(), 0.0),
    };
    let count = if s.seen() > 1 && alive > 0 { format!("{alive} alive") } else { String::new() };
    out.push(bar_row(fraction, rgb(HEALTH_RGB), text, count, theme).into_any_element());
    if s.joined_late {
        out.push(
            div()
                .text_size(px(10.0))
                .text_color(theme.secondary)
                .child("Joined mid-fight: counting from when the meter saw it")
                .into_any_element(),
        );
    }
    let rows = s.rows(user, now);
    if rows.is_empty() {
        out.push(div().text_color(theme.secondary).child("No damage yet").into_any_element());
        return out;
    }
    let top = rows.iter().filter_map(|r| r.dps).fold(0.0, f64::max);
    let top_counted = rows.first().map_or(0.0, |r| r.counted);
    let row = |r: &MeterRow| {
        let fraction = match r.dps {
            Some(d) if top > 0.0 => d / top,
            _ if top_counted > 0.0 => r.counted / top_counted,
            _ => 0.0,
        };
        let value = r.dps.map_or_else(|| format!("{:.1}‰", r.counted), dps_string);
        let share = format!("{:.1}%", r.share * 100.0);
        let tip = match r.damage {
            Some(d) => format!("{} damage · {share} of all damage", group_thousands(d.round() as i64)),
            None => format!("{share} of all damage"),
        };
        let color = rgb(if r.is_self { SELF_RGB } else { OTHERS_RGB });
        div()
            .id(gpui::SharedString::from(format!("row-{}", r.player)))
            .tooltip(crate::floating::tooltip(tip, theme))
            .child(bar_row(fraction, color, format!("{}. {}", r.rank, player_name(r)), format!("{value}  {share}"), theme))
    };
    let list = div()
        .id("dps-rows")
        .flex()
        .flex_col()
        .gap(px(1.0))
        .max_h(px(ROWS_SHOWN as f32 * (ROW_HEIGHT + 1.0)))
        .overflow_y_scroll()
        .children(rows.iter().map(row));
    out.push(list.into_any_element());
    if let Some(own) = rows.iter().find(|r| r.is_self && r.rank > ROWS_SHOWN) {
        out.push(div().h(px(1.0)).bg(theme.border).into_any_element());
        out.push(row(own).into_any_element());
    }
    let group = s.group_dps(now).map_or("–".into(), dps_string);
    out.push(
        div()
            .flex()
            .text_size(px(11.0))
            .text_color(theme.secondary)
            .child(format!("Group {group} DPS"))
            .child(div().flex_1())
            .child(format!("{} players", rows.len()))
            .into_any_element(),
    );
    out
}

/// A WoW-style row: a bar filled to `fraction` behind a left and a right
/// text.
fn bar_row(fraction: f64, color: Rgba, left: String, right: String, theme: Theme) -> impl IntoElement {
    let mut fill = color;
    fill.a = 0.55;
    div()
        .relative()
        .w_full()
        .h(px(ROW_HEIGHT))
        .rounded_sm()
        .overflow_hidden()
        .bg(theme.track)
        .child(div().absolute().top_0().left_0().h_full().bg(fill).w(gpui::relative(fraction.clamp(0.0, 1.0) as f32)))
        .child(
            div()
                .absolute()
                .size_full()
                .px_1p5()
                .flex()
                .items_center()
                .gap_2()
                .child(div().min_w_0().flex_1().overflow_hidden().whitespace_nowrap().text_ellipsis().child(left))
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(right)),
        )
}
