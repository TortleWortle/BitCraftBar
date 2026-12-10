//! Slayer window (user request: "a feature for tracking mobs and their
//! dens"): one small always-on-top window while the setting is on, for
//! the character the slayer lookups follow (`AppState::slayer_character`).
//! A row per picked monster kind (main window *Slayer* page) in its own
//! color: a dot when its mobs are tracked, a triangle when its dens are;
//! how far the nearest one is and which way, and its region / biome.
//! Below them, the minimap overlay's controls (placement, calibration),
//! like the prospecting window's: the overlay draws the picked kinds
//! (`crate::minimap_window`). ✕ turns the setting off. Movable; position
//! saved (`slayer_origin`).

use gpui::{
    App, Bounds, Context, Entity, FontWeight, Pixels, Point, Render, Subscription, Window, WindowControlArea,
    WindowHandle, canvas, div, point, prelude::*, px, rgb, size,
};

use crate::core::slayer::{self, MobKind, Target};
use crate::ui::{AppState, Theme};

const WIDTH: f32 = 240.0;
const PADDING: f32 = 12.0;
const MARGIN: f32 = 16.0;

pub type Handle = WindowHandle<SlayerWindow>;

/// Open while the setting is on (and a character is tracked), closed
/// otherwise.
pub fn sync(state: &Entity<AppState>, cx: &mut App) {
    let (wanted, open) = {
        let s = state.read(cx);
        (s.settings.slayer_window && !s.characters.is_empty(), s.slayer_window.is_some())
    };
    if wanted == open {
        return;
    }
    if !wanted {
        if let Some(handle) = state.update(cx, |s, _| s.slayer_window.take()) {
            crate::overlay::close(handle, cx);
        }
        return;
    }
    let saved = state.read(cx).settings.slayer_origin;
    // Default: top right, under the game's minimap.
    let origin = crate::overlay::origin(
        saved,
        |screen| point(screen.right() - px(WIDTH + MARGIN), screen.top() + px(0.3 * f32::from(screen.size.height))),
        cx,
    );
    let bounds = Bounds { origin, size: size(px(WIDTH), px(200.0)) };
    let st = state.clone();
    if let Some(handle) =
        crate::overlay::open(bounds, "slayer window", crate::overlay::Shown::WithGame, cx, move |window, cx| cx.new(|cx| SlayerWindow::new(st, window, cx)))
    {
        state.update(cx, |s, _| s.slayer_window = Some(handle));
    }
}

pub struct SlayerWindow {
    state: Entity<AppState>,
    fit: crate::overlay::Fit,
    _subscriptions: Vec<Subscription>,
}

impl SlayerWindow {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            crate::overlay::remember_origin(&state, |s| Some(&mut s.slayer_origin), window, cx),
        ];
        Self { state, fit: Default::default(), _subscriptions: subscriptions }
    }
}

impl Render for SlayerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let mut theme = Theme::for_appearance(window.appearance());
        theme.bg.a = 0.94;
        let state = self.state.read(cx);
        let Some(m) = state.slayer_character() else { return div().into_any_element() };
        let title = if state.characters.len() > 1 { format!("Slayer · {}", m.name()) } else { "Slayer".to_string() };
        let here = m.overworld_tiles().filter(|_| !m.is_offline && m.is_outside());
        // The minimap's reach (small tiles), once calibrated: "on minimap".
        let reach = state.settings.minimap_scale.map(|scale| crate::minimap_window::placement(state, cx).1 as f64 / scale);

        let close_state = self.state.clone();
        let close = crate::overlay::close_button("close", theme).on_click(move |_, window, cx| {
            window.remove_window();
            close_state.update(cx, |s, cx| {
                s.slayer_window = None;
                s.settings.slayer_window = false;
                s.settings.save();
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

        let picks = state.settings.slayer_picks();
        let picked: Vec<(&MobKind, Target)> = slayer::MOBS
            .iter()
            .filter_map(|k| picks.iter().find(|t| t.enemy_type == k.enemy_type).map(|t| (k, *t)))
            .collect();
        let rows: Vec<gpui::AnyElement> = if picked.is_empty() {
            vec![
                div()
                    .text_color(theme.secondary)
                    .child("Pick mobs on the Slayer page in Settings.")
                    .into_any_element(),
            ]
        } else {
            picked.iter().map(|(k, t)| row(k, t, &m.slayer, here, reach, theme).into_any_element()).collect()
        };

        let card = crate::overlay::card(theme)
            .gap_1p5()
            .p(px(PADDING))
            .child(header)
            .children(rows)
            // The overlay is open (to place / calibrate) once something's
            // picked.
            .when(state.settings.slayer_active(), |d| {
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

/// One picked kind: its marks, name and the nearest one's distance and
/// direction ("~" = its herd, standing in for mobs not looked up: they're
/// within ~60 tiles of it), then its region and biome (and how many are
/// on the minimap), or where it spawns when none is alive.
fn row(
    k: &MobKind,
    t: &Target,
    data: &slayer::SlayerData,
    here: Option<(f64, f64)>,
    reach: Option<f64>,
    theme: Theme,
) -> impl IntoElement {
    let nearest = here.and_then(|h| Some((h, data.nearest(t, h)?)));
    let (distance, details) = match &nearest {
        Some((h, n)) => {
            let (d, dir) = crate::core::prospecting::distance_and_direction(*h, n.at);
            let approx = if t.mobs && !n.live && d != "here" { "~" } else { "" };
            let mut details = format!("Region {}", n.region);
            if let Some(b) = &n.biome {
                details.push_str(&format!(" · {b}"));
            }
            if let Some(r) = reach {
                let on = data
                    .overlay(std::slice::from_ref(t), *h, r, f64::INFINITY)
                    .mobs
                    .len();
                if on > 0 {
                    details.push_str(&format!(" · {on} on minimap"));
                }
            }
            (format!("{approx}{d} {dir}").trim().to_string(), details)
        }
        None => {
            let homes = data.homes_of(k.enemy_type);
            let details = match (here, homes.is_empty()) {
                (None, _) => "Position unknown (inside, or offline)".to_string(),
                (_, true) => "None found yet".to_string(),
                (_, false) => format!("None alive · lives in {}", homes.join(", ")),
            };
            ("–".to_string(), details)
        }
    };
    let icon_color = rgb(k.color);
    let (mobs, dens) = (t.mobs, t.dens);
    let icon = canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let c = bounds.center();
            let at = |dx: f32| Point::<Pixels> { x: c.x + px(dx), y: c.y };
            match (mobs, dens) {
                (true, true) => {
                    crate::minimap_window::paint_mob(window, at(-5.0), icon_color);
                    crate::minimap_window::paint_den(window, at(5.0), icon_color);
                }
                (true, false) => crate::minimap_window::paint_mob(window, c, icon_color),
                _ => crate::minimap_window::paint_den(window, c, icon_color),
            }
        },
    )
    .w(px(20.0))
    .h(px(14.0))
    .flex_none();
    div()
        .flex()
        .flex_col()
        .child(
            div()
                .flex()
                .items_center()
                .gap_1p5()
                .child(icon)
                .child(div().min_w_0().flex_1().overflow_hidden().whitespace_nowrap().text_ellipsis().font_weight(FontWeight::SEMIBOLD).child(k.name))
                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(distance)),
        )
        .child(
            div()
                .pl(px(26.0))
                .text_size(px(11.0))
                .text_color(theme.secondary)
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .child(details),
        )
}
