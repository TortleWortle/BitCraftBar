//! Main window (user request, design "Main window (settings) · 680 V2"):
//! a sidebar with pages (General, Accounts, Prospecting, Dungeons,
//! Mining, Forestry, Fishing, Hunting, Slayer) plus the update row and Quit, and the selected page on the
//! right. Accounts holds the character cards (the floating window's
//! content plus the full crafts list and total XP, with mute / floating
//! window buttons) and the "Add character" search. Replaced the invisible
//! keepalive window.
//! Opened at launch; closing it quits the app (user request). The popup's
//! Settings button brings it to the front.

use gpui::{
    App, Bounds, Context, ElementId, Entity, FocusHandle, FontWeight, KeyDownEvent, Render,
    SharedString, Subscription, TitlebarOptions, Window, WindowBounds, WindowKind, WindowOptions,
    div, prelude::*, px, rgb, rgba, size, svg,
};

use crate::core::drops::DropKind;
use crate::core::dungeons;
use crate::core::placeables::Category;
use crate::core::slayer::{self, MobKind};
use crate::core::status::HealthStatus;
use crate::core::types::Rarity;
use crate::model::Model;
use crate::settings::{Settings, SoundSettings};
use crate::sound::Sound;
use crate::ui::{
    AppState, MAX_RESULTS_SHOWN, Theme, UpdateCheck, button, craft_rows, dot, group_thousands,
    status_color,
};

const WIDTH: f32 = 680.0;
const HEIGHT: f32 = 760.0;
const SIDEBAR_WIDTH: f32 = 160.0;
/// Width of the label column of a settings row ("Range", "Volume").
const ROW_LABEL_WIDTH: f32 = 50.0;
/// Tracker cards per row.
const TRACKER_COLUMNS: usize = 3;

/// Tracker cards (user request: a grid of small cards, click to show /
/// hide, a speaker to mute its notifications), in two groups. "Other"
/// also switches sifters and surveyors: the design left them out, and
/// they're "other placeables" too.
const GENERAL_TRACKERS: &[(&str, &[Category])] = &[
    ("Crafts", &[Category::Crafts]),
    ("Passive", &[Category::Passive]),
];
const PROFESSION_TRACKERS: &[(&str, &[Category])] = &[
    ("Plants", &[Category::Plants]),
    ("Trees", &[Category::Trees]),
    ("Fishing", &[Category::Fishing]),
    ("Animals", &[Category::Animals]),
    ("Traps", &[Category::Traps]),
    (
        "Other",
        &[Category::Other, Category::Sifters, Category::Surveyors],
    ),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    General,
    Accounts,
    Minimap,
    Prospecting,
    Traderun,
    Dungeons,
    Mining,
    Forestry,
    Fishing,
    Hunting,
    Slayer,
}

impl Page {
    const ALL: [Page; 11] = [
        Page::General,
        Page::Accounts,
        Page::Minimap,
        Page::Prospecting,
        Page::Traderun,
        Page::Dungeons,
        Page::Mining,
        Page::Forestry,
        Page::Fishing,
        Page::Hunting,
        Page::Slayer,
    ];

    fn label(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Accounts => "Accounts",
            Page::Minimap => "Minimap",
            Page::Prospecting => "Prospecting",
            Page::Traderun => "Traderun",
            Page::Dungeons => "Dungeons",
            Page::Mining => "Mining",
            Page::Forestry => "Forestry",
            Page::Fishing => "Fishing",
            Page::Hunting => "Hunting",
            Page::Slayer => "Slayer",
        }
    }
}

/// Bring the main window to the front (or open it if it failed to open
/// at launch). GPUI's `activate_window` defers the native call (and
/// restores a minimized window on Windows); calling AppKit's
/// `makeKeyAndOrderFront` directly from a click handler re-entered GPUI
/// and crashed.
pub fn show(state: &Entity<AppState>, cx: &mut App) {
    match state.read(cx).main {
        Some(handle) => {
            let _ = handle.update(cx, |_, window, _| window.activate_window());
            cx.activate(true);
        }
        None => open(state, cx),
    }
}

pub fn open(state: &Entity<AppState>, cx: &mut App) {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(crate::platform::open_bounds(
            Bounds::centered(None, size(px(WIDTH), px(HEIGHT)), cx),
        ))),
        titlebar: Some(TitlebarOptions {
            title: Some("BitCraft Tracker".into()),
            ..Default::default()
        }),
        focus: true,
        show: true,
        kind: WindowKind::Normal,
        is_movable: true,
        is_resizable: true,
        is_minimizable: true,
        window_min_size: Some(size(px(SIDEBAR_WIDTH + 360.0), px(300.0))),
        app_id: Some("bitcraft-tracker".into()),
        ..Default::default()
    };
    let st = state.clone();
    match cx.open_window(options, move |window, cx| {
        // Closing the main window quits (user request). `quit` is
        // deferred by GPUI, so it's safe from inside this callback.
        window.on_window_should_close(cx, |_, cx| {
            cx.quit();
            true
        });
        cx.new(|cx| MainWindow::new(st, window, cx))
    }) {
        Ok(handle) => {
            state.update(cx, |s, _| s.main = Some(handle));
            // Bring the app to the front (macOS opens it behind the
            // active app otherwise).
            cx.activate(true);
        }
        Err(e) => eprintln!("failed to open main window: {e}"),
    }
}

pub struct MainWindow {
    state: Entity<AppState>,
    focus: FocusHandle,
    page: Page,
    _subscriptions: Vec<Subscription>,
}

impl MainWindow {
    fn new(state: Entity<AppState>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle();
        focus.focus(window);
        let subscriptions = vec![cx.observe(&state, |_, _, cx| cx.notify())];
        Self {
            state,
            focus,
            page: Page::General,
            _subscriptions: subscriptions,
        }
    }

    /// Character search: typed via key events (GPUI has no text input).
    /// Escape cancels, Enter picks the first result.
    fn on_key(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let state = self.state.clone();
        if !state.read(cx).picking || keystroke.modifiers.platform || keystroke.modifiers.control {
            return;
        }
        let mut query = state.read(cx).query.clone();
        match keystroke.key.as_str() {
            "escape" => {
                state.update(cx, |s, cx| {
                    s.picking = false;
                    cx.notify();
                });
                return;
            }
            "backspace" => {
                query.pop();
            }
            "enter" => {
                if let Some(first) = state.read(cx).results.first().cloned() {
                    state.update(cx, |s, cx| s.add_character(first, cx));
                }
                return;
            }
            _ => match &keystroke.key_char {
                Some(text) if !text.chars().any(char::is_control) => query.push_str(text),
                _ => return,
            },
        }
        state.update(cx, |s, cx| s.set_query(query, cx));
    }

    /// A checkbox row that flips one setting and saves.
    fn toggle(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        on: bool,
        theme: Theme,
        set: impl Fn(&mut Settings, bool) + 'static,
    ) -> gpui::Stateful<gpui::Div> {
        let state = self.state.clone();
        div()
            .id(id)
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .child(checkbox(on, theme))
            .child(label.into())
            .on_click(move |_, _, cx: &mut App| {
                state.update(cx, |s, cx| {
                    set(&mut s.settings, !on);
                    s.settings.save();
                    cx.notify();
                })
            })
    }

    /// A checkbox row with a short note under its label.
    fn toggle_with_note(
        &self,
        id: impl Into<ElementId>,
        label: &'static str,
        note: &'static str,
        on: bool,
        theme: Theme,
        set: impl Fn(&mut Settings, bool) + 'static,
    ) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(self.toggle(id, label, on, theme, set))
            .child(
                div()
                    .ml(px(22.0))
                    .text_xs()
                    .text_color(theme.secondary)
                    .child(note),
            )
    }

    // ---- Sidebar ----

    fn sidebar(&self, state: &AppState, theme: Theme, cx: &Context<Self>) -> impl IntoElement {
        let items = Page::ALL.into_iter().enumerate().map(|(i, page)| {
            let selected = page == self.page;
            div()
                .id(("nav", i))
                .px(px(10.0))
                .py(px(5.0))
                .rounded_md()
                .cursor_pointer()
                .when(selected, |d| {
                    d.bg(theme.selected).font_weight(FontWeight::SEMIBOLD)
                })
                .when(!selected, |d| d.hover(move |s| s.bg(theme.hover)))
                .child(page.label())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.page = page;
                    // The search only lives on the Accounts page.
                    this.state.update(cx, |s, cx| {
                        if s.picking {
                            s.picking = false;
                            cx.notify();
                        }
                    });
                    cx.notify();
                }))
        });
        let update = state.update.as_ref().map(|release| {
            let url = release.html_url.clone();
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(dot(status_color(HealthStatus::Healthy), 8.0))
                        .child(
                            div()
                                .flex_1()
                                .font_weight(FontWeight::MEDIUM)
                                .child("Update available"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1p5()
                        .child(
                            div()
                                .flex_1()
                                .text_xs()
                                .text_color(theme.secondary)
                                .child(release.tag_name.clone()),
                        )
                        .child(
                            small_button("update", "Download", theme)
                                .on_click(move |_, _, cx: &mut App| cx.open_url(&url)),
                        ),
                )
        });
        div()
            .w(px(SIDEBAR_WIDTH))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .gap_0p5()
            .py_3()
            .px_2()
            .bg(theme.sidebar)
            .border_r_1()
            .border_color(theme.border)
            .children(items)
            .child(div().flex_1())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1p5()
                    .pt_2()
                    .px_1p5()
                    .border_t_1()
                    .border_color(theme.border)
                    .children(update)
                    .when(state.update.is_none(), |d| {
                        d.child(self.update_check(state, theme))
                    })
                    .child(
                        button("quit", "Quit", theme)
                            .mt_1()
                            .flex()
                            .justify_center()
                            .on_click(|_, _, cx: &mut App| cx.quit()),
                    ),
            )
    }

    /// "Check for updates" (user request), shown while no update is
    /// known, with the last check's result under it.
    fn update_check(&self, state: &AppState, theme: Theme) -> impl IntoElement {
        let check = state.update_check;
        let st = self.state.clone();
        let note = match check {
            UpdateCheck::Idle => None,
            UpdateCheck::Checking => Some("Checking…".to_string()),
            UpdateCheck::UpToDate => Some(format!("Up to date (v{})", env!("CARGO_PKG_VERSION"))),
            UpdateCheck::Failed => Some("Couldn't check, try again later".to_string()),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            // Above the button: the sidebar's bottom block grows upward,
            // so the buttons don't move when it appears (user request).
            .children(note.map(|n| div().text_xs().text_color(theme.secondary).child(n)))
            .child(
                button("check-updates", "Check for updates", theme)
                    .flex()
                    .justify_center()
                    .when(check == UpdateCheck::Checking, |d| {
                        d.text_color(theme.secondary)
                    })
                    .on_click(move |_, _, cx: &mut App| {
                        st.update(cx, |s, cx| s.check_for_updates(cx))
                    }),
            )
    }

    // ---- General ----

    /// Sounds that aren't about one page: which events play a sound,
    /// volume slider, test.
    fn sounds(&self, prefs: &SoundSettings, theme: Theme) -> impl IntoElement {
        let state = self.state.clone();
        // Volume: 20 segments (5% steps); click or drag across them.
        const STEPS: usize = 20;
        let volume = prefs.volume;
        let filled = (volume * STEPS as f32).round() as usize;
        let slider = div()
            .flex()
            .items_center()
            .gap_0p5()
            .children((1..=STEPS).map(|i| {
                let set_to = i as f32 / STEPS as f32;
                let (down, moved) = (state.clone(), state.clone());
                let set = move |state: &Entity<AppState>, cx: &mut App| {
                    state.update(cx, |s, cx| {
                        if (s.settings.sounds.volume - set_to).abs() > f32::EPSILON {
                            s.settings.sounds.volume = set_to;
                            s.settings.save();
                            cx.notify();
                        }
                    })
                };
                div()
                    .w(px(8.0))
                    .h(px(14.0))
                    .rounded_sm()
                    .bg(if i <= filled {
                        status_color(HealthStatus::Healthy)
                    } else {
                        theme.track
                    })
                    .on_mouse_down(gpui::MouseButton::Left, move |_, _, cx| set(&down, cx))
                    .on_mouse_move(move |e: &gpui::MouseMoveEvent, _, cx| {
                        if e.pressed_button == Some(gpui::MouseButton::Left) {
                            set(&moved, cx);
                        }
                    })
            }));
        group("Sounds")
            .child(self.toggle(
                "snd-craft",
                "Craft finished",
                prefs.craft_finished,
                theme,
                |s, v| s.sounds.craft_finished = v,
            ))
            .child(self.toggle(
                "snd-food",
                "Out of food",
                prefs.out_of_food,
                theme,
                |s, v| s.sounds.out_of_food = v,
            ))
            .child(self.toggle(
                "snd-idle",
                "Idle with stamina above 90%",
                prefs.idle_full,
                theme,
                |s, v| s.sounds.idle_full = v,
            ))
            .child(self.toggle(
                "snd-depleted",
                "Resource depleted",
                prefs.resource_depleted,
                theme,
                |s, v| s.sounds.resource_depleted = v,
            ))
            .child(self.toggle(
                "snd-trade",
                "Trade request",
                prefs.trade_request,
                theme,
                |s, v| s.sounds.trade_request = v,
            ))
            .child(
                div()
                    .mt_0p5()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .w(px(ROW_LABEL_WIDTH))
                            .flex_none()
                            .text_color(theme.secondary)
                            .child("Volume"),
                    )
                    .child(slider)
                    .child(
                        div()
                            .text_xs()
                            .text_color(theme.secondary)
                            .child(format!("{}%", (volume * 100.0).round() as i64)),
                    )
                    .child(
                        button("snd-test", "Test", theme).on_click(move |_, _, _| {
                            crate::sound::play(Sound::CraftFinished, volume)
                        }),
                    ),
            )
    }

    /// Tracker cards: per section, whether the floating windows (and the
    /// character cards) show it, and whether it notifies when something
    /// in it is finished / ready (trees: once mature).
    fn trackers(&self, settings: &Settings, theme: Theme) -> impl IntoElement {
        let subheading = |text: &'static str| {
            div()
                .mt_1()
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(theme.secondary)
                .child(text)
        };
        group("Trackers")
            .child(
                div()
                    .text_xs()
                    .text_color(theme.secondary)
                    .child("Click a card to show or hide it. The speaker mutes its notifications."),
            )
            .child(subheading("General"))
            .child(self.tracker_grid(0, GENERAL_TRACKERS, settings, theme))
            .child(subheading("Professions"))
            .child(self.tracker_grid(GENERAL_TRACKERS.len(), PROFESSION_TRACKERS, settings, theme))
    }

    fn tracker_grid(
        &self,
        first_id: usize,
        trackers: &'static [(&'static str, &'static [Category])],
        settings: &Settings,
        theme: Theme,
    ) -> impl IntoElement {
        card_grid(trackers.iter().enumerate().map(|(i, &(label, sections))| {
            let shown = sections.iter().any(|&s| settings.shows(s));
            let notifies = sections.iter().any(|&s| settings.notifies(s));
            let status = format!(
                "{}{}",
                if shown { "Shown" } else { "Hidden" },
                if notifies { "" } else { " · muted" }
            );
            let description = sections
                .iter()
                .map(|s| s.description())
                .collect::<Vec<_>>()
                .join("\n");
            let mute_tip = if notifies {
                format!("Mute {label} notifications")
            } else {
                format!("Unmute {label} notifications")
            };
            self.toggle_card(
                ("tracker", "tracker-mute", first_id + i),
                label,
                status,
                description,
                mute_tip,
                (shown, notifies),
                theme,
                move |s| {
                    sections
                        .iter()
                        .for_each(|&section| s.set_shown(section, !shown))
                },
                move |s| {
                    sections
                        .iter()
                        .for_each(|&section| s.set_notifies(section, !notifies))
                },
            )
            .into_any_element()
        }))
    }

    /// A small card (user request): click it to switch something on or
    /// off (green outline when on, grayed when off); the speaker in its
    /// top-right corner mutes / unmutes it. `ids` = (card id, speaker id,
    /// index).
    #[allow(clippy::too_many_arguments)]
    fn toggle_card(
        &self,
        ids: (&'static str, &'static str, usize),
        label: &'static str,
        status: String,
        tooltip: impl Into<SharedString>,
        mute_tooltip: String,
        (on, sounding): (bool, bool),
        theme: Theme,
        toggle: impl Fn(&mut Settings) + 'static,
        mute: impl Fn(&mut Settings) + 'static,
    ) -> impl IntoElement {
        let (st_toggle, st_mute) = (self.state.clone(), self.state.clone());
        let green = status_color(HealthStatus::Healthy);
        let tooltip: SharedString = tooltip.into();
        let card = div()
            .id((ids.0, ids.2))
            .flex()
            .flex_col()
            .gap_0p5()
            .min_h(px(56.0))
            .pl(px(10.0))
            .pr(px(36.0))
            .py_2()
            .rounded_lg()
            .border_1()
            .cursor_pointer()
            .when(on, |d| d.border_color(green).bg(rgba(0x34c7591f)))
            .when(!on, |d| {
                d.border_color(theme.border)
                    .text_color(theme.secondary)
                    .hover(move |s| s.bg(theme.hover))
            })
            .child(div().font_weight(FontWeight::SEMIBOLD).child(label))
            .child(div().text_xs().text_color(theme.secondary).child(status))
            .tooltip(move |_, cx| {
                cx.new(|_| crate::ui::Tooltip {
                    text: tooltip.clone(),
                    theme,
                })
                .into()
            })
            .on_click(move |_, _, cx: &mut App| {
                st_toggle.update(cx, |s, cx| {
                    toggle(&mut s.settings);
                    s.settings.save();
                    cx.notify();
                })
            });
        let speaker = div()
            .id((ids.1, ids.2))
            .absolute()
            .top_1()
            .right_1()
            .size(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            // Keeps the card underneath from taking the click too.
            .occlude()
            .hover(move |s| s.bg(theme.selected))
            .child(
                svg()
                    .path(if sounding {
                        "icons/speaker.svg"
                    } else {
                        "icons/speaker_muted.svg"
                    })
                    .size(px(15.0))
                    .text_color(if sounding {
                        theme.text
                    } else {
                        theme.secondary
                    }),
            )
            .tooltip(move |_, cx| {
                cx.new(|_| crate::ui::Tooltip {
                    text: mute_tooltip.clone().into(),
                    theme,
                })
                .into()
            })
            .on_click(move |_, _, cx: &mut App| {
                cx.stop_propagation();
                st_mute.update(cx, |s, cx| {
                    mute(&mut s.settings);
                    s.settings.save();
                    cx.notify();
                })
            });
        div()
            .flex_1()
            .min_w_0()
            .relative()
            .child(card)
            .child(speaker)
    }

    fn general_page(&self, state: &AppState, theme: Theme) -> Vec<gpui::AnyElement> {
        let mut page = vec![
            page_title("General").into_any_element(),
            self.sounds(&state.settings.sounds, theme)
                .into_any_element(),
            separator(theme).into_any_element(),
            self.trackers(&state.settings, theme).into_any_element(),
        ];
        // Linux can't tell which app is in front.
        if cfg!(any(target_os = "macos", target_os = "windows")) {
            page.push(separator(theme).into_any_element());
            page.push(
                group("Overlays")
                    .child(self.toggle_with_note(
                        "overlays-with-game",
                        "Only show overlays while BitCraft is focused",
                        "Prospecting, minimap, slayer, DPS meter and cast bar. This window counts as focused; the floating windows always show.",
                        state.settings.overlays_with_game,
                        theme,
                        |s, v| s.overlays_with_game = v,
                    ))
                    .into_any_element(),
            );
        }
        page
    }

    // ---- Accounts ----

    /// One character: the floating window's content (status line, bars,
    /// section badges) plus total XP and every craft's progress. Header
    /// buttons: mute sounds, floating window, remove.
    fn card(
        &self,
        i: usize,
        m: &Model,
        muted: bool,
        floating: bool,
        shown: &[Category],
        theme: Theme,
    ) -> impl IntoElement {
        let overall = AppState::display_status(m);
        let (st_mute, st_float, st_remove) =
            (self.state.clone(), self.state.clone(), self.state.clone());
        let (id_mute, id_float, id_remove) =
            (m.user_id.clone(), m.user_id.clone(), m.user_id.clone());
        let header = div()
            .flex()
            .items_center()
            .gap_1p5()
            .child(dot(status_color(overall), 8.0))
            .child(
                div()
                    .flex_1()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_ellipsis()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(m.name()),
            )
            .children(crate::floating::market_icon(m, theme))
            .child(
                toggle_button(
                    ("mute", i),
                    if muted { "Muted" } else { "Mute" },
                    muted,
                    theme,
                )
                .on_click(move |_, _, cx: &mut App| {
                    st_mute.update(cx, |s, cx| s.toggle_muted(&id_mute, cx))
                }),
            )
            .child(
                toggle_button(("float", i), "Floating", floating, theme).on_click(
                    move |_, _, cx: &mut App| crate::floating::toggle(&st_float, &id_float, cx),
                ),
            )
            .child(
                crate::overlay::close_button(("remove", i), theme)
                    .text_xs()
                    .tooltip(move |_, cx| {
                        cx.new(|_| crate::ui::Tooltip {
                            text: "Stop tracking this character".into(),
                            theme,
                        })
                        .into()
                    })
                    .on_click(move |_, _, cx: &mut App| {
                        crate::floating::close(&st_remove, &id_remove, cx);
                        st_remove.update(cx, |s, cx| s.remove_character(&id_remove, cx));
                    }),
            );

        let mut body: Vec<gpui::AnyElement> = vec![header.into_any_element()];
        if m.is_loading {
            body.push(
                div()
                    .text_color(theme.secondary)
                    .child("Loading…")
                    .into_any_element(),
            );
        } else {
            body.push(crate::floating::status_line(m, theme).into_any_element());
            if !m.is_offline {
                body.push(crate::floating::bars(m, theme).into_any_element());
            }
            body.push(
                div()
                    .flex()
                    .gap_2()
                    .child(
                        div()
                            .w(px(crate::floating::LABEL_WIDTH))
                            .flex_none()
                            .text_color(theme.secondary)
                            .child("Total XP"),
                    )
                    .child(m.experience.total.map_or("–".into(), group_thousands))
                    .into_any_element(),
            );
            let crafts = m.crafts.sorted();
            if !crafts.is_empty() {
                body.push(
                    craft_rows(&crafts, m.now, m.crafts.active_window, theme).into_any_element(),
                );
            }
            body.push(crate::floating::summaries(m, shown, theme).into_any_element());
        }
        // Stateful per card: keeps element ids (badges, tooltips) unique
        // between cards.
        div()
            .id(("card", i))
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_lg()
            .border_1()
            .border_color(theme.border)
            .text_size(px(12.0))
            .children(body)
    }

    /// "Accounts" title with an *Add character* button; while adding,
    /// the username search (typed via key events, see `on_key`).
    fn picker(&self, state: &AppState, theme: Theme, cx: &Context<Self>) -> impl IntoElement {
        if !state.picking {
            return div()
                .flex()
                .items_center()
                .gap_2()
                .child(page_title("Accounts").flex_1())
                .child(button("add", "Add character", theme).on_click(cx.listener(
                    |this, _, window, cx| {
                        this.focus.focus(window);
                        this.state.update(cx, |s, cx| {
                            s.picking = true;
                            s.query.clear();
                            s.results.clear();
                            cx.notify();
                        });
                    },
                )))
                .into_any_element();
        }

        let query: SharedString = if state.query.is_empty() {
            "Type a username…".into()
        } else {
            format!("{}▏", state.query).into()
        };
        let hint = if state.query.trim().chars().count() < 2 {
            Some("Type at least 2 characters".to_string())
        } else if let Some(e) = &state.search_error {
            Some(format!("Search failed: {e}"))
        } else if state.searching && state.results.is_empty() {
            Some("Searching…".into())
        } else if state.results.is_empty() {
            Some("No players found".into())
        } else if state.results.len() >= crate::net::api::SEARCH_LIMIT {
            Some(format!(
                "Showing the first {}; type more to narrow it down",
                crate::net::api::SEARCH_LIMIT
            ))
        } else {
            None
        };
        div()
            .flex()
            .flex_col()
            .gap_1p5()
            .child(page_title("Accounts"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .px_2()
                            .py_1()
                            .rounded_md()
                            .border_1()
                            .border_color(status_color(HealthStatus::Warning))
                            .text_color(if state.query.is_empty() {
                                theme.secondary
                            } else {
                                theme.text
                            })
                            .child(query),
                    )
                    .child(button("cancel", "Cancel", theme).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.state.update(cx, |s, cx| {
                                s.picking = false;
                                cx.notify();
                            });
                        },
                    ))),
            )
            .children(hint.map(|h| div().text_xs().text_color(theme.secondary).child(h)))
            .child(
                div()
                    .id("results")
                    .flex()
                    .flex_col()
                    .max_h(px(22.0 * MAX_RESULTS_SHOWN as f32))
                    .overflow_y_scroll()
                    .children(
                        state
                            .results
                            .iter()
                            .cloned()
                            .enumerate()
                            .map(|(i, player)| {
                                // Already tracked: bold (picking it does nothing).
                                let selected = state.character(&player.entity_id).is_some();
                                let label = format!(
                                    "{}{}",
                                    player.username,
                                    if player.signed_in == Some(true) {
                                        "  •"
                                    } else {
                                        ""
                                    }
                                );
                                div()
                                    .id(("result", i))
                                    .h(px(22.0))
                                    .px_2()
                                    .flex()
                                    .items_center()
                                    .rounded_sm()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(theme.hover))
                                    .when(selected, |d| d.font_weight(FontWeight::SEMIBOLD))
                                    .child(label)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let player = player.clone();
                                        this.state.update(cx, |s, cx| s.add_character(player, cx));
                                    }))
                            }),
                    ),
            )
            .into_any_element()
    }

    fn accounts_page(
        &self,
        state: &AppState,
        theme: Theme,
        cx: &Context<Self>,
    ) -> Vec<gpui::AnyElement> {
        let shown = state.settings.shown_sections();
        let cards: Vec<gpui::AnyElement> = state
            .characters
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let muted = state
                    .settings
                    .character(&m.user_id)
                    .is_some_and(|c| c.muted);
                let floating = state.floating.contains_key(&m.user_id);
                self.card(i, m, muted, floating, &shown, theme)
                    .into_any_element()
            })
            .collect();
        let mut body = vec![self.picker(state, theme, cx).into_any_element()];
        if cards.is_empty() {
            body.push(
                div()
                    .text_color(theme.secondary)
                    .child("No characters yet. Add one to start tracking.")
                    .into_any_element(),
            );
        } else {
            body.push(
                div()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .children(cards)
                    .into_any_element(),
            );
        }
        body
    }

    // ---- Prospecting ----

    fn prospecting_page(&self, state: &AppState, theme: Theme) -> Vec<gpui::AnyElement> {
        let settings = &state.settings;
        vec![
            page_title("Prospecting").into_any_element(),
            group("Display")
                .child(self.toggle(
                    "prospect-window",
                    "Enabled",
                    settings.prospect_window,
                    theme,
                    |s, v| s.prospect_window = v,
                ))
                .child(self.toggle(
                    "prospect-turns",
                    "Navigation-map turns with the character",
                    settings.prospect_map_turns,
                    theme,
                    |s, v| s.prospect_map_turns = v,
                ))
                .child(self.toggle_with_note(
                    "prospect-minimap",
                    "Minimap overlay",
                    "Set the Minimap to Locked in the game's settings for the overlay to line up.",
                    settings.minimap_overlay,
                    theme,
                    |s, v| s.minimap_overlay = v,
                ))
                .child(self.toggle(
                    "prospect-timer",
                    "Measure step timing",
                    settings.prospect_timer,
                    theme,
                    |s, v| s.prospect_timer = v,
                ))
                .into_any_element(),
            separator(theme).into_any_element(),
            group("Sounds")
                .child(self.toggle(
                    "snd-prospect-spot",
                    "On the next step's spot (multi-step searches)",
                    settings.sounds.prospect_spot,
                    theme,
                    |s, v| s.sounds.prospect_spot = v,
                ))
                .child(self.toggle(
                    "snd-prospect-found",
                    "Step found",
                    settings.sounds.prospect_found,
                    theme,
                    |s, v| s.sounds.prospect_found = v,
                ))
                .into_any_element(),
        ]
    }

    // ---- Traderun ----

    /// Traderunning (user request): the contract tracker window, which
    /// opens by itself while a shipment is carried (optional, user
    /// request), the minimap's drop-off indicator, and the contract
    /// alerts.
    fn traderun_page(&self, state: &AppState, theme: Theme) -> Vec<gpui::AnyElement> {
        let settings = &state.settings;
        vec![
            page_title("Traderun").into_any_element(),
            group("Display")
                .child(self.toggle_with_note(
                    "traderun-window",
                    "Open the contract tracker when carrying a shipment",
                    "Route, time left on the contract, and an arrow to the nearest drop-off that takes the shipment.",
                    settings.traderun_window,
                    theme,
                    |s, v| s.traderun_window = v,
                ))
                .child(self.toggle_with_note(
                    "traderun-minimap",
                    "Point to the drop-off on the minimap overlay",
                    "Set the Minimap to Locked in the game's settings, and calibrate the overlay (Minimap page, or the button in the tracker window).",
                    settings.traderun_minimap,
                    theme,
                    |s, v| s.traderun_minimap = v,
                ))
                .into_any_element(),
            separator(theme).into_any_element(),
            self.traderun_route(state, theme).into_any_element(),
            separator(theme).into_any_element(),
            group("Notifications")
                .child(self.toggle(
                    "traderun-alerts",
                    "Contract ending (10 minutes left) and expired",
                    settings.traderun_alerts,
                    theme,
                    |s, v| s.traderun_alerts = v,
                ))
                .into_any_element(),
            separator(theme).into_any_element(),
            group("Sounds")
                .child(self.toggle(
                    "snd-traderun-near",
                    "Very close to the drop-off",
                    settings.sounds.traderun_near,
                    theme,
                    |s, v| s.sounds.traderun_near = v,
                ))
                .child(self.toggle_with_note(
                    "snd-traderun-stopped",
                    "When you stop walking with a shipment",
                    "Not when you stop at the drop-off.",
                    settings.sounds.traderun_stopped,
                    theme,
                    |s, v| s.sounds.traderun_stopped = v,
                ))
                .into_any_element(),
        ]
    }

    /// Route planning (user request): on / off, what it optimizes, and
    /// the terrain cache ("clear terrain cache", user request).
    fn traderun_route(&self, state: &AppState, theme: Theme) -> gpui::Div {
        use crate::core::route::Mode;
        let settings = &state.settings;
        let modes: Vec<gpui::Stateful<gpui::Div>> = Mode::ALL
            .into_iter()
            .enumerate()
            .map(|(i, mode)| {
                let st = self.state.clone();
                choice(("route-mode", i), mode.label().to_string(), settings.traderun_route_mode == mode, theme).on_click(
                    move |_, _, cx: &mut App| {
                        st.update(cx, |s, cx| {
                            s.settings.traderun_route_mode = mode;
                            s.settings.save();
                            cx.notify();
                        })
                    },
                )
            })
            .collect();
        group("Route")
            .child(self.toggle_with_note(
                "traderun-route",
                "Plan a route to the drop-off",
                "From the terrain, roads, river platforms and your mount. Horses, birds and Goat (I) can't go through deep water: you're warned when a river can't be avoided.",
                settings.traderun_route,
                theme,
                |s, v| s.traderun_route = v,
            ))
            .child(setting_row("Optimize for", 4.0, modes, None, theme))
            .child(self.terrain_cache_row("clear-terrain", state, theme))
    }

    /// The terrain cache shared by traderun routes and the minimap's
    /// roads: how much is cached, and "Clear terrain cache" (user
    /// request; on both pages).
    fn terrain_cache_row(&self, id: &'static str, state: &AppState, theme: Theme) -> gpui::Div {
        let cached = state.planner.cache.len();
        let st = self.state.clone();
        let clear = small_button(id, "Clear terrain cache", theme).on_click(move |_, _, cx: &mut App| {
            st.update(cx, |s, cx| {
                s.planner.clear();
                cx.notify();
            })
        });
        div()
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(theme.secondary)
            .child(clear)
            .child(format!("{cached} terrain chunk{} cached (kept for a day)", if cached == 1 { "" } else { "s" }))
    }

    // ---- Minimap ----

    /// The minimap overlay on its own (user request): the small window to
    /// place and calibrate it, the roads layer, and the terrain cache
    /// (shared with traderun routes).
    fn minimap_page(&self, state: &AppState, theme: Theme) -> Vec<gpui::AnyElement> {
        let settings = &state.settings;
        let calibrated = match settings.minimap_scale {
            Some(scale) => format!("Calibrated: {scale:.2} px per tile."),
            None => "Not calibrated yet.".to_string(),
        };
        vec![
            page_title("Minimap").into_any_element(),
            group("Overlay")
                .child(self.toggle_with_note(
                    "minimap-controls",
                    "Calibration window",
                    "A small window to move the overlay onto the game's minimap and calibrate its scale (redo after zooming). Set the Minimap to Locked in the game's settings.",
                    settings.minimap_controls,
                    theme,
                    |s, v| s.minimap_controls = v,
                ))
                .child(div().ml(px(22.0)).text_xs().text_color(theme.secondary).child(calibrated))
                .child(self.toggle_with_note(
                    "minimap-roads",
                    "Show roads on minimap",
                    "Paved roads in light stone, river platforms in blue. Outside only; needs the overlay calibrated.",
                    settings.minimap_roads,
                    theme,
                    |s, v| s.minimap_roads = v,
                ))
                .into_any_element(),
            separator(theme).into_any_element(),
            group("Terrain")
                .child(self.terrain_cache_row("clear-terrain-minimap", state, theme))
                .into_any_element(),
        ]
    }

    // ---- Dungeons ----

    /// Nearby dungeons (user request): how far "nearby" is, for the
    /// dungeon list and the respawn alerts (Off disables both), which
    /// tiers, and how early the respawn alert comes.
    fn nearby_dungeons(&self, state: &AppState, theme: Theme) -> impl IntoElement {
        let (range, lead, hidden) = (
            state.settings.dungeon_range,
            state.settings.dungeon_alert_lead,
            &state.settings.dungeon_hidden_tiers,
        );
        let ranges = dungeons::RANGES.into_iter().enumerate().map(|(i, value)| {
            let state = self.state.clone();
            let label = match value {
                0 => "Off".to_string(),
                dungeons::GLOBAL => "Global".to_string(),
                v => group_thousands(v as i64),
            };
            choice(("range", i), label, value == range, theme).on_click(
                move |_, _, cx: &mut App| state.update(cx, |s, cx| s.set_dungeon_range(value, cx)),
            )
        });
        let leads = dungeons::LEADS.into_iter().enumerate().map(|(i, value)| {
            let state = self.state.clone();
            let label = if value == 0 {
                "When it opens".to_string()
            } else {
                format!("{value}s before")
            };
            choice(("lead", i), label, value == lead, theme).on_click(move |_, _, cx: &mut App| {
                state.update(cx, |s, cx| s.set_dungeon_alert_lead(value, cx))
            })
        });
        // Tier filter (user request): the tiers seen so far; unchecked =
        // hidden from the lists and alerts.
        let tiers: Vec<gpui::Stateful<gpui::Div>> = state
            .dungeon_tiers()
            .into_iter()
            .map(|tier| {
                let state = self.state.clone();
                let on = !hidden.contains(&tier);
                div()
                    .id(("dungeon-tier", tier as usize))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .child(checkbox(on, theme))
                    .child(format!("T{tier}"))
                    .on_click(move |_, _, cx: &mut App| {
                        state.update(cx, |s, cx| s.toggle_dungeon_tier(tier, cx))
                    })
            })
            .collect();
        group("Alert")
            .child(setting_row("Range", 4.0, ranges.collect(), Some("tiles"), theme))
            .when(!tiers.is_empty(), |d| {
                d.child(setting_row("Tiers", 16.0, tiers, None, theme))
            })
            .child(setting_row("Alert", 4.0, leads.collect(), None, theme))
    }

    /// T7 boss room alert threshold (user request: configurable number of
    /// players, default 8): minus / plus around the count.
    fn boss_room_setting(&self, state: &AppState, theme: Theme) -> impl IntoElement {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child("Boss room alert when")
            .children(self.stepper("boss-room", state.settings.boss_room_players, theme, |s, v| {
                s.boss_room_players = v
            }))
            .child(
                div()
                    .text_color(theme.secondary)
                    .child("other players are in it"),
            )
            // Its sound on the same line (user request).
            .child(
                self.toggle(
                    "snd-boss-room",
                    "Sound",
                    state.settings.sounds.boss_room,
                    theme,
                    |s, v| s.sounds.boss_room = v,
                )
                .ml_2(),
            )
    }

    /// Threat alert (user request: optional sound when threat reaches a
    /// set percent of the top threat, default 90%): the percent in 5%
    /// steps and the sound switch on one line.
    fn threat_setting(&self, state: &AppState, theme: Theme) -> impl IntoElement {
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child("Threat alert at")
            .children(self.stepper_by("threat-alert", state.settings.threat_alert_percent, (5, 10, 100), "%", theme, |s, v| {
                s.threat_alert_percent = v
            }))
            .child(div().text_color(theme.secondary).child("of the top threat"))
            .child(
                self.toggle("snd-threat", "Sound", state.settings.sounds.threat, theme, |s, v| s.sounds.threat = v)
                    .ml_2(),
            )
    }

    /// − N + around a player count setting (1–99), saved on click.
    fn stepper(
        &self,
        id: &'static str,
        value: u32,
        theme: Theme,
        set: fn(&mut Settings, u32),
    ) -> [gpui::AnyElement; 3] {
        self.stepper_by(id, value, (1, 1, 99), "", theme, set)
    }

    /// − N + with a step and bounds (`(step, min, max)`) and a unit
    /// after the number ("%").
    fn stepper_by(
        &self,
        id: &'static str,
        value: u32,
        (by, min, max): (u32, u32, u32),
        unit: &'static str,
        theme: Theme,
        set: fn(&mut Settings, u32),
    ) -> [gpui::AnyElement; 3] {
        let step = |i: usize, label: &'static str, to: u32| {
            let st = self.state.clone();
            choice((id, i), label.to_string(), false, theme)
                .on_click(move |_, _, cx: &mut App| {
                    st.update(cx, |s, cx| {
                        set(&mut s.settings, to);
                        s.settings.save();
                        cx.notify();
                    })
                })
                .into_any_element()
        };
        [
            step(0, "−", value.saturating_sub(by).max(min)),
            div()
                .min_w(px(20.0))
                .flex()
                .justify_center()
                .font_weight(FontWeight::SEMIBOLD)
                .child(format!("{value}{unit}"))
                .into_any_element(),
            step(1, "+", (value + by).min(max)),
        ]
    }

    /// Dungeon runs (user request: "tracks when dungeons are being done
    /// and how big the group is", tiers selectable, alert for a big
    /// group): the switch; while on, the tiers, the group size that
    /// alerts (+ its sound) and the runs going on now.
    fn dungeon_runs(&self, state: &AppState, theme: Theme) -> impl IntoElement {
        let settings = &state.settings;
        let switch = self.toggle_with_note(
            "dungeon-runs",
            "Track dungeon runs",
            "Dungeons with players inside, in every region, and how many.",
            settings.dungeon_runs,
            theme,
            |s, v| s.dungeon_runs = v,
        );
        let group = group("Dungeon runs").child(switch);
        if !settings.dungeon_runs {
            return group;
        }
        let mut tiers: std::collections::BTreeSet<i64> = state.dungeon_tiers().into_iter().collect();
        tiers.extend(settings.dungeon_run_tiers.iter().copied());
        let tiers = tiers
            .into_iter()
            .map(|tier| {
                let st = self.state.clone();
                div()
                    .id(("run-tier", tier as usize))
                    .flex()
                    .items_center()
                    .gap_2()
                    .cursor_pointer()
                    .child(checkbox(settings.dungeon_run_tiers.contains(&tier), theme))
                    .child(format!("T{tier}"))
                    .on_click(move |_, _, cx: &mut App| {
                        st.update(cx, |s, cx| {
                            let tiers = &mut s.settings.dungeon_run_tiers;
                            match tiers.iter().position(|t| *t == tier) {
                                Some(i) => {
                                    tiers.remove(i);
                                }
                                None => {
                                    tiers.push(tier);
                                    tiers.sort();
                                }
                            }
                            s.settings.save();
                            cx.notify();
                        })
                    })
            })
            .collect();
        let size = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child("Alert when")
            .children(self.stepper("run-players", settings.dungeon_run_players, theme, |s, v| {
                s.dungeon_run_players = v
            }))
            .child(div().text_color(theme.secondary).child("or more players are inside"))
            .child(
                self.toggle("snd-dungeon-run", "Sound", settings.sounds.dungeon_run, theme, |s, v| {
                    s.sounds.dungeon_run = v
                })
                .ml_2(),
            );
        let runs = state.dungeon_runs();
        let list = div()
            .flex()
            .flex_col()
            .gap_1p5()
            .pt_1()
            .when(runs.is_empty(), |d| {
                d.child(div().text_color(theme.secondary).child("No runs in these tiers right now"))
            })
            .children(runs.iter().map(|(d, distance)| {
                let n = d.players.unwrap_or(0);
                let big = n >= settings.dungeon_run_players as i64;
                let details: Vec<String> = d
                    .tier
                    .map(|t| format!("T{t}"))
                    .into_iter()
                    .chain(d.region.map(|r| format!("Region {r}")))
                    .chain(dungeons::distance_string(*distance))
                    .collect();
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(d.name.clone()))
                            .child(
                                div()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .when(big, |d| d.text_color(status_color(HealthStatus::Healthy)))
                                    .child(if n == 1 { "1 player".to_string() } else { format!("{n} players") }),
                            ),
                    )
                    .child(div().text_xs().text_color(theme.secondary).child(details.join(" · ")))
            }));
        group
            .child(setting_row("Tiers", 16.0, tiers, None, theme))
            .child(size)
            .child(list)
    }

    fn dungeons_page(&self, state: &AppState, theme: Theme) -> Vec<gpui::AnyElement> {
        let settings = &state.settings;
        vec![
            page_title("Dungeons").into_any_element(),
            self.nearby_dungeons(state, theme).into_any_element(),
            separator(theme).into_any_element(),
            self.dungeon_runs(state, theme).into_any_element(),
            separator(theme).into_any_element(),
            group("DPS meter")
                .child(self.toggle(
                    "dps-meter",
                    "Show the DPS meter in dungeons",
                    settings.dps_meter,
                    theme,
                    |s, v| s.dps_meter = v,
                ))
                .child(self.toggle_with_note(
                    "cast-bar",
                    "Show cast bar",
                    "Shows when the defenseless ability is ready.",
                    settings.cast_bar,
                    theme,
                    |s, v| s.cast_bar = v,
                ))
                .child(self.toggle(
                    "cast-bar-threat",
                    "Show threat in cast bar",
                    settings.cast_bar_threat,
                    theme,
                    |s, v| s.cast_bar_threat = v,
                ))
                .child(self.threat_setting(state, theme))
                .into_any_element(),
            separator(theme).into_any_element(),
            // T7 dungeon (Araknir Den) only (user request: its own group).
            group(crate::core::dungeon_run::ARAKNIR_DEN.title())
                .child(self.toggle(
                    "snd-boss-weakness",
                    "Alert ~1s before the boss turns defenseless",
                    settings.sounds.boss_weakness,
                    theme,
                    |s, v| s.sounds.boss_weakness = v,
                ))
                .child(self.boss_room_setting(state, theme))
                .into_any_element(),
        ]
    }

    // ---- Drops (Mining, Forestry, Hunting) ----

    /// A page of drop alerts (user request): a note and one card per
    /// kind, like the tracker cards: click = alert on / off, speaker =
    /// its sound.
    fn drops_page(
        &self,
        state: &AppState,
        theme: Theme,
        title: &'static str,
        group_title: &'static str,
        note: &'static str,
        kinds: &[DropKind],
    ) -> Vec<gpui::AnyElement> {
        let alerts = &state.settings.drops;
        let cards = kinds.iter().enumerate().map(|(i, &kind)| {
            let on = alerts.enabled(kind);
            let sounding = alerts.sounds(kind);
            let status = format!(
                "{}{}",
                if on { "On" } else { "Off" },
                if sounding { "" } else { " · muted" }
            );
            let label = kind.label();
            let mute_tip = if sounding {
                format!("Mute the {} sound", label.to_lowercase())
            } else {
                format!("Unmute the {} sound", label.to_lowercase())
            };
            self.toggle_card(
                ("drop", "drop-mute", i),
                label,
                status,
                kind.description(),
                mute_tip,
                (on, sounding),
                theme,
                move |s| s.drops.set(kind, !on),
                move |s| s.drops.set_sound(kind, !sounding),
            )
            .into_any_element()
        });
        vec![
            page_title(title).into_any_element(),
            group(group_title)
                .child(div().text_color(theme.secondary).child(note))
                .child(div().text_xs().text_color(theme.secondary).child(
                    "Click a card to turn its alert on or off. The speaker mutes its sound.",
                ))
                .child(card_grid(cards))
                .into_any_element(),
        ]
    }

    // ---- Fishing ----

    /// Escaped fish alerts (user request): one checkbox per rarity the
    /// fish awards, each switching its notification and sound.
    fn fishing_page(&self, state: &AppState, theme: Theme) -> Vec<gpui::AnyElement> {
        let alerts = &state.settings.escaped_fish;
        let toggles = Rarity::FISH_REWARDS.into_iter().map(|rarity| {
            self.toggle(
                ("fish", rarity as usize),
                rarity.name(),
                alerts.enabled(Some(rarity)),
                theme,
                move |s, v| s.escaped_fish.set(rarity, v),
            )
        });
        vec![
            page_title("Fishing").into_any_element(),
            group("Escaped fish")
                .child(div().text_color(theme.secondary).child(
                    "Ocean fishing: alert when a fish escapes (fleeing fish, scattering swimmers, wandering waterlife, fishy fugitives, the one that got away), by the rarity it awards.",
                ))
                .child(div().flex().flex_wrap().gap_x_4().gap_y_1p5().children(toggles))
                .into_any_element(),
        ]
    }
}

impl MainWindow {
    // ---- Slayer ----

    /// Slayer (user request): the slayer window's switch, then a group per
    /// monster family with a card per variant (dungeon variants left out).
    fn slayer_page(&self, state: &AppState, theme: Theme) -> Vec<gpui::AnyElement> {
        let settings = &state.settings;
        let mut body = vec![
            page_title("Slayer").into_any_element(),
            group("Display")
                .child(self.toggle_with_note(
                    "slayer-window",
                    "Slayer window",
                    "The nearest mob or den of each kind picked below, and the same on the minimap overlay (place and calibrate it on the Minimap page or with the window's button; set the game's minimap to Locked).",
                    settings.slayer_window,
                    theme,
                    |s, v| s.slayer_window = v,
                ))
                .child(setting_row("Max range", 4.0, self.slayer_ranges(settings.slayer_range, theme), None, theme))
                .child(div().text_xs().text_color(theme.secondary).child(
                    "How far the minimap's edge markers point, in the game's distance units (only things in your region).",
                ))
                .child(setting_row("Text size", 4.0, self.slayer_text_sizes(settings.slayer_text_size, theme), Some("px"), theme))
                .into_any_element(),
            separator(theme).into_any_element(),
            group("Mobs")
                .child(div().text_xs().text_color(theme.secondary).child(
                    "Click a card to track its mobs (dots on the minimap). The triangle tracks its dens (triangles); only Jakyls have dens.",
                ))
                .into_any_element(),
        ];
        for (family, kinds) in slayer::families() {
            body.push(
                group(family)
                    .child(card_grid(kinds.into_iter().map(|k| self.slayer_card(k, settings, theme).into_any_element())))
                    .into_any_element(),
            );
        }
        body
    }

    /// The rim arcs' max range choices (user request), game units.
    fn slayer_ranges(&self, range: u32, theme: Theme) -> Vec<gpui::Stateful<gpui::Div>> {
        slayer::RANGES
            .into_iter()
            .enumerate()
            .map(|(i, value)| {
                let state = self.state.clone();
                let label = if value == u32::MAX { "Region".to_string() } else { group_thousands(value as i64) };
                choice(("slayer-range", i), label, value == range, theme).on_click(move |_, _, cx: &mut App| {
                    state.update(cx, |s, cx| {
                        s.settings.slayer_range = value;
                        s.settings.save();
                        cx.notify();
                    })
                })
            })
            .collect()
    }

    /// The minimap labels' text size choices (user request), px.
    fn slayer_text_sizes(&self, size: u32, theme: Theme) -> Vec<gpui::Stateful<gpui::Div>> {
        slayer::TEXT_SIZES
            .into_iter()
            .enumerate()
            .map(|(i, value)| {
                let state = self.state.clone();
                choice(("slayer-text", i), value.to_string(), value == size, theme).on_click(move |_, _, cx: &mut App| {
                    state.update(cx, |s, cx| {
                        s.settings.slayer_text_size = value;
                        s.settings.save();
                        cx.notify();
                    })
                })
            })
            .collect()
    }

    /// A monster variant's card: its color and name; click = its mobs on
    /// / off, the triangle in the corner = its dens on / off (user:
    /// "selected mob and/or den"; only kinds with a den resource).
    fn slayer_card(&self, k: &'static MobKind, settings: &Settings, theme: Theme) -> impl IntoElement {
        let target = settings.slayer_target(k.enemy_type);
        let has_den = k.den.is_some();
        let (mobs, dens) = target.map_or((false, false), |t| (t.mobs, t.dens && has_den));
        let on = mobs || dens;
        let status = match (mobs, dens) {
            (true, true) => "Mobs · dens",
            (true, false) => "Mobs",
            (false, true) => "Dens",
            (false, false) => "Off",
        };
        let color = rgb(k.color);
        let green = status_color(HealthStatus::Healthy);
        let t = k.enemy_type;
        let (st_card, st_den) = (self.state.clone(), self.state.clone());
        let card = div()
            .id(("slayer", t as usize))
            .flex()
            .flex_col()
            .gap_0p5()
            .min_h(px(56.0))
            .pl(px(10.0))
            .pr(px(if has_den { 36.0 } else { 10.0 }))
            .py_2()
            .rounded_lg()
            .border_1()
            .cursor_pointer()
            .when(on, |d| d.border_color(green).bg(rgba(0x34c7591f)))
            .when(!on, |d| d.border_color(theme.border).text_color(theme.secondary).hover(move |s| s.bg(theme.hover)))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1p5()
                    .child(div().size(px(9.0)).flex_none().rounded_full().bg(color))
                    .child(div().font_weight(FontWeight::SEMIBOLD).child(k.variant)),
            )
            .child(div().text_xs().text_color(theme.secondary).child(status))
            .tooltip(crate::floating::tooltip(
                format!("{}: click to {} its mobs", k.name, if mobs { "stop tracking" } else { "track" }),
                theme,
            ))
            .on_click(move |_, _, cx: &mut App| {
                st_card.update(cx, |s, cx| {
                    s.settings.set_slayer_target(t, Some(!mobs), None);
                    s.settings.save();
                    cx.notify();
                })
            });
        let den = div()
            .id(("slayer-den", t as usize))
            .absolute()
            .top_1()
            .right_1()
            .size(px(26.0))
            .flex()
            .items_center()
            .justify_center()
            .rounded_md()
            .cursor_pointer()
            .occlude()
            .hover(move |s| s.bg(theme.selected))
            .text_size(px(13.0))
            .text_color(if dens { color } else { theme.secondary })
            .child(if dens { "▲" } else { "△" })
            .tooltip(crate::floating::tooltip(
                format!("{} {} dens", if dens { "Stop tracking" } else { "Track" }, k.name),
                theme,
            ))
            .on_click(move |_, _, cx: &mut App| {
                cx.stop_propagation();
                st_den.update(cx, |s, cx| {
                    s.settings.set_slayer_target(t, None, Some(!dens));
                    s.settings.save();
                    cx.notify();
                })
            });
        div().flex_1().min_w_0().relative().child(card).when(has_den, |d| d.child(den))
    }
}

impl Render for MainWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::for_appearance(window.appearance());
        let state = self.state.read(cx);
        let body = match self.page {
            Page::General => self.general_page(state, theme),
            Page::Accounts => self.accounts_page(state, theme, cx),
            Page::Minimap => self.minimap_page(state, theme),
            Page::Prospecting => self.prospecting_page(state, theme),
            Page::Dungeons => self.dungeons_page(state, theme),
            Page::Mining => self.drops_page(
                state,
                theme,
                "Mining",
                "Drops",
                "Mining sometimes knocks something loose that you have 2 minutes to mine before it's gone. Alert when one drops.",
                &[DropKind::GemGeode, DropKind::MagneticRock],
            ),
            Page::Forestry => self.drops_page(
                state,
                theme,
                "Forestry",
                "Drops",
                "Chopping sometimes drops a seed or a stash that you have 30 seconds to gather (a gathered stash can turn into a better one). Alert when one drops.",
                &[DropKind::TreeSeed, DropKind::TreeStash],
            ),
            Page::Fishing => self.fishing_page(state, theme),
            Page::Hunting => self.drops_page(
                state,
                theme,
                "Hunting",
                "Animal lures",
                "A lure attracts animals for 2 minutes after you place it. Alert when it runs out.",
                &[DropKind::AnimalLure],
            ),
            Page::Slayer => self.slayer_page(state, theme),
            Page::Traderun => self.traderun_page(state, theme),
        };

        div()
            .id("main")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .bg(theme.bg)
            .text_size(px(13.0))
            .text_color(theme.text)
            .child(self.sidebar(state, theme, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .child(
                        div()
                            .id("page")
                            .size_full()
                            .overflow_y_scroll()
                            // Bottom padding keeps the last row clear of
                            // the version label.
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap_4()
                                    .px_5()
                                    .pt_4()
                                    .pb_8()
                                    .children(body),
                            ),
                    )
                    // The app version, bottom right on every page (user
                    // request); outside the scroll view so it stays put.
                    .child(
                        div()
                            .absolute()
                            .bottom_2()
                            .right_3()
                            .text_xs()
                            .text_color(theme.secondary)
                            .child(concat!("v", env!("CARGO_PKG_VERSION"))),
                    ),
            )
    }
}

/// Rows of `TRACKER_COLUMNS` equal-width cards (GPUI 0.2 has no grid
/// columns); a short last row is padded so the widths stay equal.
fn card_grid(cards: impl IntoIterator<Item = gpui::AnyElement>) -> gpui::Div {
    let mut cards: Vec<gpui::AnyElement> = cards.into_iter().collect();
    let mut rows = Vec::new();
    while !cards.is_empty() {
        let row: Vec<gpui::AnyElement> = cards.drain(..TRACKER_COLUMNS.min(cards.len())).collect();
        let padding = (row.len()..TRACKER_COLUMNS).map(|_| div().flex_1());
        rows.push(div().flex().gap_2().children(row).children(padding));
    }
    div().flex().flex_col().gap_2().children(rows)
}

/// A settings row: a gray label column, then its choices (wrapping)
/// and an optional unit.
fn setting_row(
    label: &'static str,
    gap: f32,
    choices: Vec<gpui::Stateful<gpui::Div>>,
    unit: Option<&'static str>,
    theme: Theme,
) -> gpui::Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(
            div()
                .w(px(ROW_LABEL_WIDTH))
                .flex_none()
                .text_color(theme.secondary)
                .child(label),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(gap))
                .children(choices)
                .children(unit.map(|u| div().ml_1().text_xs().text_color(theme.secondary).child(u))),
        )
}

/// Page heading (15px semibold).
fn page_title(text: &'static str) -> gpui::Div {
    div()
        .text_size(px(15.0))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text)
}

/// A titled group of settings rows.
fn group(title: impl Into<SharedString>) -> gpui::Div {
    let title: SharedString = title.into();
    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
}

fn separator(theme: Theme) -> impl IntoElement {
    div().h(px(1.0)).w_full().flex_none().bg(theme.border)
}

/// A 14px checkbox (green when on).
fn checkbox(on: bool, theme: Theme) -> impl IntoElement {
    let green = status_color(HealthStatus::Healthy);
    div()
        .size(px(14.0))
        .flex_none()
        .rounded_sm()
        .border_1()
        .border_color(if on { green } else { theme.border })
        .when(on, |d| d.bg(green))
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(10.0))
        .text_color(rgb(0xffffff))
        .child(if on { "✓" } else { "" })
}

/// One option of a pick-one row (dungeon range, alert lead time).
fn choice(
    id: (&'static str, usize),
    label: String,
    on: bool,
    theme: Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_2()
        .py_0p5()
        .rounded_md()
        .border_1()
        .border_color(if on { theme.text } else { theme.border })
        .when(on, |d| d.bg(theme.hover).font_weight(FontWeight::MEDIUM))
        .cursor_pointer()
        .hover(move |s| s.bg(theme.hover))
        .child(label)
}

/// A small button (12px text, tight padding).
fn small_button(id: &'static str, label: &'static str, theme: Theme) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_1p5()
        .rounded_md()
        .border_1()
        .border_color(theme.border)
        .text_xs()
        .cursor_pointer()
        .hover(move |s| s.bg(theme.hover))
        .child(label)
}

/// A small header button that shows an on/off state (mute, floating).
fn toggle_button(
    id: (&'static str, usize),
    label: &'static str,
    on: bool,
    theme: Theme,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .px_1p5()
        .rounded_md()
        .border_1()
        .border_color(if on { theme.text } else { theme.border })
        .text_xs()
        .when(on, |d| d.bg(theme.hover).font_weight(FontWeight::MEDIUM))
        .cursor_pointer()
        .hover(move |s| s.bg(theme.hover))
        .child(label)
}
