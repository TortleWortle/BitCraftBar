//! DPS meter window (user request: "like WoW addons often have", for the
//! Starseeker Armory boss whose loot follows contribution): the fight's
//! players by damage, top 15 visible and the rest scrollable, the
//! character's own row pinned at the bottom when it's further down.
//! Setting `dps_meter` (main window, default off); opens by itself when
//! the character enters a dungeon room (`sync`, every second) and stays
//! open until closed with ✕ (user request: also after the boss dies and
//! the dungeon collapses / they leave, to read the result). Movable;
//! position saved per character. Data: `core::combat`.

use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    App, Bounds, Context, Entity, FontWeight, MouseButton, Pixels, Render, Rgba, Subscription, Task, Window,
    WindowBackgroundAppearance, WindowBounds, WindowControlArea, WindowHandle, WindowKind, WindowOptions, div, point,
    prelude::*, px, rgb, size,
};

use crate::core::combat::{Cast, MeterRow, Segment};
use crate::core::dungeon_run::{BossWeakness, DungeonPresence, ExitGathering, RoomMobs, WeaknessPhase};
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
const WAITING_RGB: u32 = 0xff9f0a;
/// Enemy windups (user request: the boss's attacks being wound up).
pub(crate) const WINDUP_RGB: u32 = 0xbf5af2;
/// At most this many windup rows.
const WINDUPS_SHOWN: usize = 3;
/// A windup whose landing time just passed stays this long (its row is
/// deleted when it lands; the delete can arrive a bit later).
pub(crate) const WINDUP_HOLD: f64 = 0.3;

pub type Handle = WindowHandle<DpsWindow>;

/// Open each character's meter when they're in a dungeon room (setting on,
/// not closed with ✕ in this dungeon); once open it stays after they
/// leave, until ✕, the setting going off or the character being removed.
pub fn sync(state: &Entity<AppState>, cx: &mut App) {
    let (to_open, to_close) = {
        let s = state.read(cx);
        let mut to_open = Vec::new();
        let mut to_close = Vec::new();
        for m in &s.characters {
            let open = s.dps_windows.contains_key(&m.user_id);
            let wanted = s.settings.dps_meter && (open || m.dungeon.in_dungeon() && !s.dps_dismissed.contains(&m.user_id));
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
        let inside: Vec<String> = s.characters.iter().filter(|m| m.dungeon.in_dungeon()).map(|m| m.user_id.clone()).collect();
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
    row.name.clone().unwrap_or_else(|| unnamed(&row.player))
}

fn unnamed(player: &str) -> String {
    format!("Player …{}", &player[player.len().saturating_sub(4)..])
}

/// Final room signal (user request: whether everyone in the dungeon is
/// in the last room, and the percent): "Boss room 12 / 15 · 80%", green
/// when everyone's there, orange otherwise; "(not you)" when the player
/// isn't.
fn presence_line(p: &DungeonPresence, theme: Theme) -> impl IntoElement {
    let color = rgb(if p.everyone() { SELF_RGB } else { WAITING_RGB });
    let text = if p.everyone() {
        format!("Everyone's in the boss room ({})", p.total)
    } else {
        format!("Boss room {} / {} · {:.0}%", p.in_final, p.total, p.percent())
    };
    div()
        .flex()
        .items_center()
        .gap_1p5()
        .child(div().size(px(8.0)).rounded_full().bg(color))
        .child(div().font_weight(FontWeight::MEDIUM).text_color(color).child(text))
        .when(!p.here, |d| d.child(div().text_color(theme.secondary).child("(not you)")))
}

/// Mobs alive in this room (user request): "Mobs 7 / 19 alive · 37%"
/// with a bar of what's left, green "Room cleared" at 0.
fn mobs_line(mobs: &RoomMobs, theme: Theme) -> impl IntoElement {
    // Counts up to 100% cleared (user request), bar = cleared part.
    let (text, fraction, color) = match (mobs.alive, mobs.total, mobs.percent_cleared()) {
        (0, Some(total), _) => (format!("Cleared ({total})"), 1.0, rgb(SELF_RGB)),
        (alive, Some(total), Some(pct)) => (format!("{alive} / {total} alive · {pct:.0}% cleared"), pct / 100.0, rgb(WAITING_RGB)),
        (alive, _, _) => (format!("{alive} alive"), 0.0, rgb(WAITING_RGB)),
    };
    labeled(
        "Room",
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_none().text_color(if mobs.alive == 0 { color } else { theme.text }).child(text))
            .child(
                div()
                    .flex_1()
                    .h(px(4.0))
                    .rounded_full()
                    .bg(theme.track)
                    .child(div().h_full().rounded_full().bg(color).w(gpui::relative(fraction.clamp(0.0, 1.0) as f32))),
            ),
        theme,
    )
}

/// Players at the door to the boss room (user request, T7 once the first
/// room is cleared): green "Everyone's at the door" (or "Ready · 3
/// missing" when a group over 80 may miss 5), else orange "12 missing";
/// gathered / total on the right, bar = gathered part.
fn exit_row(g: &ExitGathering, theme: Theme) -> impl IntoElement {
    let (text, color) = match (g.ready(), g.missing()) {
        (true, 0) => ("Everyone's at the door".to_string(), SELF_RGB),
        (true, n) => (format!("Ready · {n} missing"), SELF_RGB),
        (false, n) => (format!("{n} missing"), WAITING_RGB),
    };
    let fraction = if g.total == 0 { 0.0 } else { g.gathered() as f64 / g.total as f64 };
    bar_row(fraction, rgb(color), text, format!("{} / {}", g.gathered(), g.total), theme)
}

/// Width of the label column ("Room", "In Combat").
const LABEL_WIDTH: f32 = 58.0;

/// A row with a label on the left (user request: "Room", "In Combat").
fn labeled(label: &'static str, content: impl IntoElement, theme: Theme) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().w(px(LABEL_WIDTH)).flex_none().text_size(px(11.0)).text_color(theme.secondary).child(label))
        .child(div().flex_1().min_w_0().child(content))
}

/// Who aggroed it and who hit it first (user request: "I want to know who
/// aggroed it"): "Pulled by A · first hit B", "Pulled and first hit by A".
/// Several of a type in the room: the first one's ("First pull by …").
fn pull_line(s: &Segment) -> Option<String> {
    let name = |p: &str| s.name_of(p).map_or_else(|| unnamed(p), str::to_string);
    let several = s.seen() > 1;
    let pulled = if several { "First pull by" } else { "Pulled by" };
    match s.pull() {
        (Some(a), Some(b)) if a == b => Some(format!("{} and first hit by {}", pulled.trim_end_matches(" by"), name(&a))),
        (Some(a), Some(b)) => Some(format!("{pulled} {} · first hit {}", name(&a), name(&b))),
        (Some(a), None) => Some(format!("{pulled} {}", name(&a))),
        (None, Some(b)) => Some(format!("First hit {}", name(&b))),
        (None, None) => None,
    }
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
            .child(claim_toggle(&self.state, state.settings.dps_claim_only, theme))
            .child(close);

        let mut body = vec![header.into_any_element()];
        if let Some(p) = m.dungeon.presence() {
            body.push(presence_line(p, theme).into_any_element());
        }
        if let Some(mobs) = m.dungeon.mobs() {
            body.push(mobs_line(mobs, theme).into_any_element());
        }
        // Boss door dungeons (T7), room cleared: everyone gathered at the
        // boss room's door?
        if let Some(g) = m.dungeon.presence().and_then(|p| p.exit) {
            body.push(labeled("Boss door", exit_row(&g, theme), theme).into_any_element());
        }
        // Boss mechanic (T7: Defenseless) countdown (user request).
        if let Some((text, right, fraction, color, casting)) = m.dungeon.weakness().and_then(|w| weakness_text(w, now)) {
            if casting {
                window.request_animation_frame();
            }
            body.push(labeled("Weakness", bar_row(fraction, rgb(color), text, right, theme), theme).into_any_element());
        }
        match segment {
            None => body.push(
                div().text_color(theme.secondary).child("No fight yet: damage shows once someone hits an enemy").into_any_element(),
            ),
            Some(s) => {
                // Windup bars move smoothly: redraw every frame while any
                // is shown.
                if s.casts().iter().any(|c| c.lands_at > now - WINDUP_HOLD) {
                    window.request_animation_frame();
                }
                let claim = state.settings.dps_claim_only.then_some(&m.claim_mates);
                body.extend(fight(s, &self.user_id, claim, now, theme))
            }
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
/// "All" / "Claim" in the header (user request: show only people in the
/// character's claims). Saved.
fn claim_toggle(state: &Entity<AppState>, on: bool, theme: Theme) -> impl IntoElement {
    let st = state.clone();
    div()
        .id("claim-only")
        .flex_none()
        .px_1()
        .rounded_sm()
        .border_1()
        .border_color(if on { theme.text } else { theme.border })
        .text_size(px(10.0))
        .text_color(if on { theme.text } else { theme.secondary })
        .cursor_pointer()
        .hover(move |s| s.bg(theme.hover))
        .child(if on { "Claim" } else { "All" })
        .tooltip(crate::floating::tooltip(
            if on { "Showing players in your claims; click for everyone" } else { "Showing everyone; click for players in your claims only" },
            theme,
        ))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_click(move |_, _, cx| {
            st.update(cx, |s, cx| {
                s.settings.dps_claim_only = !on;
                s.settings.save();
                cx.notify();
            })
        })
}

/// `claim`: only these players (and the character), ranked among
/// themselves; DPS and share stay of the whole fight.
fn fight(
    s: &Segment,
    user: &str,
    claim: Option<&std::collections::HashSet<String>>,
    now: f64,
    theme: Theme,
) -> Vec<gpui::AnyElement> {
    let mut out = Vec::new();
    // Health of the live ones together; how many are alive when several.
    let alive = s.alive();
    let (text, fraction) = match (alive, s.health()) {
        (0, _) if s.seen() > 1 => (format!("All {} defeated", s.seen()), 0.0),
        (0, _) => ("Defeated".to_string(), 0.0),
        (_, Some((h, max))) => (format!("{} / {}", group_thousands(h as i64), group_thousands(max as i64)), h / max),
        _ => ("–".to_string(), 0.0),
    };
    let count = if alive > 0 { format!("{alive} alive") } else { String::new() };
    out.push(labeled("In Combat", bar_row(fraction, rgb(HEALTH_RGB), text, count, theme), theme).into_any_element());
    // Attacks the shown enemies are winding up (`attack_timer`): the bar
    // fills over the windup, time until it lands on the right.
    let casts: Vec<_> = s.casts().iter().filter(|c| c.lands_at > now - WINDUP_HOLD).take(WINDUPS_SHOWN).collect();
    // One row stays while the fight is on, so the window doesn't jump
    // with every attack.
    if casts.is_empty() && alive > 0 {
        out.push(labeled("Windup", bar_row(0.0, rgb(WINDUP_RGB), "–".into(), String::new(), theme), theme).into_any_element());
    }
    for c in casts {
        let (text, right, fraction) = windup_text(c, user, now);
        out.push(labeled("Windup", bar_row(fraction, rgb(WINDUP_RGB), text, right, theme), theme).into_any_element());
    }
    if let Some(line) = pull_line(s) {
        out.push(div().text_size(px(11.0)).text_color(theme.secondary).child(line).into_any_element());
    }
    if s.joined_late {
        out.push(
            div()
                .text_size(px(10.0))
                .text_color(theme.secondary)
                .child("Joined mid-fight: counting from when the meter saw it")
                .into_any_element(),
        );
    }
    let all = s.rows(user, now);
    let everyone = all.len();
    let mut rows: Vec<MeterRow> = all.into_iter().filter(|r| claim.is_none_or(|c| r.is_self || c.contains(&r.player))).collect();
    for (i, r) in rows.iter_mut().enumerate() {
        r.rank = i + 1;
    }
    if rows.is_empty() {
        let text = if claim.is_some() && everyone > 0 { "No one from your claims has hit it" } else { "No damage yet" };
        out.push(div().text_color(theme.secondary).child(text).into_any_element());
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
    let (left, right) = if claim.is_some() {
        let dps: Option<f64> = rows.iter().map(|r| r.dps).sum();
        let share: f64 = rows.iter().map(|r| r.share).sum();
        (
            format!("Claim {} DPS ({:.0}%) · group {group}", dps.map_or("–".into(), dps_string), share * 100.0),
            format!("{} of {everyone}", rows.len()),
        )
    } else {
        (format!("Group {group} DPS"), format!("{} players", rows.len()))
    };
    out.push(
        div()
            .flex()
            .gap_2()
            .text_size(px(11.0))
            .text_color(theme.secondary)
            .child(div().min_w_0().flex_1().overflow_hidden().whitespace_nowrap().text_ellipsis().child(left))
            .child(div().flex_none().child(right))
            .into_any_element(),
    );
    out
}

/// A windup's texts and bar: "Web Throw → you", "0.6s" (or "now"), and
/// how much of the windup has passed (0–1). Shared with the cast bar.
pub(crate) fn windup_text(c: &Cast, user: &str, now: f64) -> (String, String, f64) {
    let left = c.lands_at - now;
    let fraction = c.lead_in.map_or(1.0, |lead| 1.0 - left / lead).clamp(0.0, 1.0);
    let name = c.name.clone().unwrap_or_else(|| "Attack".into());
    let text = match &c.target {
        Some(t) if t == user => format!("{name} → you"),
        Some(_) => format!("{name} → {}", c.target_name.clone().unwrap_or_else(|| "player".into())),
        None => name,
    };
    let right = if left > 0.0 { format!("{left:.1}s") } else { "now".into() };
    (text, right, fraction)
}

/// A boss mechanic's state for its countdown bar (DPS meter and cast
/// bar; T7: Defenseless): text, time, fill (0–1), bar color, and whether
/// it's being cast (redraw every frame then). None when nothing is known.
pub(crate) fn weakness_text(w: &BossWeakness, now: f64) -> Option<(String, String, f64, u32, bool)> {
    let secs = |at: f64| format!("{:.0}s", (at - now).max(0.0).ceil());
    let (name, m) = (w.mechanic.name, w.mechanic);
    Some(match w.phase(now)? {
        WeaknessPhase::Casting(at) => {
            let left = at - now;
            let right = if left > 0.0 { format!("{left:.1}s") } else { "now".into() };
            (format!("{name} casting"), right, 1.0 - left / m.lead_in.max(0.1), WINDUP_RGB, true)
        }
        WeaknessPhase::Active(end) => {
            let duration = w.active.map_or(m.buff_duration, |(start, end)| end - start).max(1.0);
            (name.into(), format!("{} left", secs(end)), (end - now) / duration, SELF_RGB, false)
        }
        WeaknessPhase::Cooldown(at) => (format!("{name} ready in"), secs(at), 1.0 - (at - now) / m.cooldown, WAITING_RGB, false),
        WeaknessPhase::Ready => (format!("{name} ready"), "any moment".into(), 1.0, WAITING_RGB, false),
    })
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
