//! DPS meter window (user request: "like WoW addons often have", for the
//! Starseeker Armory boss whose loot follows contribution): the fight's
//! players by damage, top 15 visible and the rest scrollable, the
//! character's own row pinned at the bottom when it's further down.
//! Setting `dps_meter` (main window, default off); opens by itself when
//! the character enters a dungeon room (`sync`, every second) and stays
//! open until closed with ✕ (user request: also after the boss dies and
//! the dungeon collapses / they leave, to read the result). Movable;
//! position saved per character. Data: `core::combat`.


use gpui::{
    App, Bounds, Context, Entity, FontWeight, MouseButton, Render, Rgba, Subscription, Window, WindowControlArea, WindowHandle, div, point,
    prelude::*, px, rgb, size,
};

use crate::core::combat::{Cast, MeterRow, Segment, ThreatRow};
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
    crate::overlay::sync_per_character(
        state,
        cx,
        |s| &mut s.dps_windows,
        |s, m, open| s.settings.dps_meter && (open || m.dungeon.in_dungeon() && !s.dps_dismissed.contains(&m.user_id)),
        open,
    );
    // Left the dungeon: a closed meter opens again next time.
    state.update(cx, |s, _| {
        let inside: Vec<String> = s.characters.iter().filter(|m| m.dungeon.in_dungeon()).map(|m| m.user_id.clone()).collect();
        s.dps_dismissed.retain(|id| inside.contains(id));
    });
}

fn open(state: &Entity<AppState>, user_id: &str, cx: &mut App) {
    let (saved, index) = {
        let s = state.read(cx);
        let index = s.settings.characters.iter().position(|c| c.user_id == user_id).unwrap_or(0);
        (s.settings.character(user_id).and_then(|c| c.dps_origin), index)
    };
    // Default: left edge of the main display, one column per character.
    let origin = crate::overlay::origin(
        saved,
        |screen| point(screen.left() + px(MARGIN + (WIDTH + MARGIN) * index as f32), screen.top() + px(120.0)),
        cx,
    );
    let bounds = Bounds { origin, size: size(px(WIDTH), px(200.0)) };
    let st = state.clone();
    let id = user_id.to_string();
    if let Some(handle) =
        crate::overlay::open(bounds, "DPS meter", crate::overlay::Shown::WithGame, cx, move |window, cx| cx.new(|cx| DpsWindow::new(st, id, window, cx)))
    {
        state.update(cx, |s, _| {
            s.dps_windows.insert(user_id.to_string(), handle);
        });
    }
}

pub struct DpsWindow {
    state: Entity<AppState>,
    user_id: String,
    fit: crate::overlay::Fit,
    _subscriptions: Vec<Subscription>,
}

impl DpsWindow {
    fn new(state: Entity<AppState>, user_id: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            crate::overlay::remember_origin(
                &state,
                {
                    let id = user_id.clone();
                    move |s| s.character_mut(&id).map(|c| &mut c.dps_origin)
                },
                window,
                cx,
            ),
        ];
        Self { state, user_id, fit: Default::default(), _subscriptions: subscriptions }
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
        let close = crate::overlay::close_button("close", theme)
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
            .child(threat_toggle(&self.state, state.settings.dps_show_threat, theme))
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
                body.extend(fight(s, &self.user_id, claim, state.settings.dps_show_threat, now, theme))
            }
        }

        let card = crate::overlay::card(theme).gap_1().p(px(PADDING)).children(body);
        crate::overlay::sized_to_card(card, self.fit.width(WIDTH)).into_any_element()
    }
}

/// Health bar, the players (top 15 visible, scrolls; own row pinned when
/// further down) and the group's DPS.
/// "DPS" / "Threat" in the header (user request: show threat instead).
/// Saved.
fn threat_toggle(state: &Entity<AppState>, on: bool, theme: Theme) -> impl IntoElement {
    let st = state.clone();
    header_pill("show-threat", if on { "Threat" } else { "DPS" }, on, theme)
        .tooltip(crate::floating::tooltip(
            if on { "Showing threat on the enemy; click for damage" } else { "Showing damage; click for threat on the enemy" },
            theme,
        ))
        .on_click(move |_, _, cx| {
            st.update(cx, |s, cx| {
                s.settings.dps_show_threat = !on;
                s.settings.save();
                cx.notify();
            })
        })
}

/// A small clickable label in the meter's header (DPS / Threat, All /
/// Claim).
fn header_pill(id: &'static str, label: &'static str, on: bool, theme: Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex_none()
        .px_1()
        .rounded_sm()
        .border_1()
        .border_color(if on { theme.text } else { theme.border })
        .text_size(px(10.0))
        .text_color(if on { theme.text } else { theme.secondary })
        .cursor_pointer()
        .hover(move |s| s.bg(theme.hover))
        .child(label)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

/// "All" / "Claim" in the header (user request: show only people in the
/// character's claims). Saved.
fn claim_toggle(state: &Entity<AppState>, on: bool, theme: Theme) -> impl IntoElement {
    let st = state.clone();
    header_pill("claim-only", if on { "Claim" } else { "All" }, on, theme)
        .tooltip(crate::floating::tooltip(
            if on { "Showing players in your claims; click for everyone" } else { "Showing everyone; click for players in your claims only" },
            theme,
        ))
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
    show_threat: bool,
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
    if show_threat {
        out.extend(threat_list(s, user, claim, theme));
        return out;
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

/// The threat view (user request): the main enemy's aggro list, most
/// threat first; bar = share of the top threat, the character's own row
/// in the threat bar colors (green, yellow from 60% to red on top).
/// Same 15 rows / scroll / pinned own row as the damage list.
fn threat_list(
    s: &Segment,
    user: &str,
    claim: Option<&std::collections::HashSet<String>>,
    theme: Theme,
) -> Vec<gpui::AnyElement> {
    let mut out = Vec::new();
    let all = s.threat_rows(user);
    let everyone = all.len();
    let mut rows: Vec<ThreatRow> = all.into_iter().filter(|r| claim.is_none_or(|c| r.is_self || c.contains(&r.player))).collect();
    for (i, r) in rows.iter_mut().enumerate() {
        r.rank = i + 1;
    }
    if rows.is_empty() {
        let text = if claim.is_some() && everyone > 0 { "No one from your claims is on its threat list" } else { "No threat yet" };
        out.push(div().text_color(theme.secondary).child(text).into_any_element());
        return out;
    }
    let row = |r: &ThreatRow| {
        let name = r.name.clone().unwrap_or_else(|| unnamed(&r.player));
        let share = format!("{:.0}%", r.share * 100.0);
        let threat = group_thousands(r.threat.round() as i64);
        let color = rgb(if r.is_self { crate::core::status::threat_rgb(r.share) } else { OTHERS_RGB });
        div()
            .id(gpui::SharedString::from(format!("threat-{}", r.player)))
            .tooltip(crate::floating::tooltip(format!("{threat} threat · {share} of the top"), theme))
            .child(bar_row(r.share, color, format!("{}. {name}", r.rank), format!("{threat}  {share}"), theme))
    };
    out.push(
        div()
            .id("threat-rows")
            .flex()
            .flex_col()
            .gap(px(1.0))
            .max_h(px(ROWS_SHOWN as f32 * (ROW_HEIGHT + 1.0)))
            .overflow_y_scroll()
            .children(rows.iter().map(row))
            .into_any_element(),
    );
    if let Some(own) = rows.iter().find(|r| r.is_self && r.rank > ROWS_SHOWN) {
        out.push(div().h(px(1.0)).bg(theme.border).into_any_element());
        out.push(row(own).into_any_element());
    }
    let right = if claim.is_some() { format!("{} of {everyone}", rows.len()) } else { format!("{} players", rows.len()) };
    out.push(
        div()
            .flex()
            .gap_2()
            .text_size(px(11.0))
            .text_color(theme.secondary)
            .child(div().min_w_0().flex_1().child("Threat"))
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
