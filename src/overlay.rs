//! What the always-on-top windows (floating, prospecting, DPS meter, cast
//! bar, minimap overlay) share: how they're opened (on top, never taking
//! focus), where they first appear, remembering where the user moved them,
//! opening / closing one per character, the card they're drawn in, sizing
//! the window to that card, and the ✕ button. Also hiding the game-only
//! ones while another app is in front (`set_hidden`).

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gpui::{
    AnyWindowHandle, App, Bounds, Global, Context, Div, ElementId, Entity, MouseButton, Pixels, Point, Render, Stateful, Subscription, Task,
    Window, WindowBackgroundAppearance, WindowBounds, WindowHandle, WindowKind, WindowOptions, div, point, prelude::*,
    px,
};

use crate::model::Model;
use crate::settings::Settings;
use crate::ui::{AppState, Theme};

/// Wait this long after the last move before saving the position (a drag
/// sends many updates).
const SAVE_AFTER: Duration = Duration::from_millis(500);

/// Which overlays hide while neither the game nor this app is in front
/// (user request): all but the floating windows.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Shown {
    /// The floating windows: always visible.
    Always,
    /// Prospecting, minimap, slayer, DPS meter, cast bar.
    WithGame,
}

/// Whether the `WithGame` overlays are hidden right now (set by the
/// focus watcher, `set_hidden`).
#[derive(Default)]
struct OverlaysHidden(bool);

impl Global for OverlaysHidden {}

fn hidden(cx: &App) -> bool {
    cx.try_global::<OverlaysHidden>().is_some_and(|h| h.0)
}

/// Hide / show every open `WithGame` overlay (`AppState::game_overlays`);
/// ones opened while hidden open hidden (`open`). Nothing when it's
/// already so.
pub fn set_hidden(state: &Entity<AppState>, hide: bool, cx: &mut App) {
    if hidden(cx) == hide {
        return;
    }
    cx.set_global(OverlaysHidden(hide));
    let windows: Vec<AnyWindowHandle> = state.read(cx).game_overlays();
    for handle in windows {
        let _ = handle.update(cx, |_, window, cx| crate::platform::set_window_visible(window, !hide, cx));
    }
}

/// Open an overlay window at `bounds`: no title bar, never takes focus
/// from the game, on top of it. macOS: a non-activating panel at popup
/// level, on all Spaces and next to fullscreen apps (`PopUp`; `Floating`
/// is normal level there). Windows: made topmost and no-activate
/// (`platform::make_overlay`). `what` names it in the error log. A
/// `WithGame` overlay opens hidden while the game isn't in front.
pub fn open<V: Render>(
    bounds: Bounds<Pixels>,
    what: &str,
    shown: Shown,
    cx: &mut App,
    build: impl FnOnce(&mut Window, &mut App) -> Entity<V> + 'static,
) -> Option<WindowHandle<V>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(crate::platform::open_bounds(bounds))),
        titlebar: None,
        focus: false,
        show: shown == Shown::Always || !hidden(cx),
        kind: WindowKind::PopUp,
        is_movable: true,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        app_id: Some("bitcraft-tracker".into()),
        ..Default::default()
    };
    match cx.open_window(options, move |window, cx| {
        crate::platform::make_overlay(window);
        build(window, cx)
    }) {
        Ok(handle) => Some(handle),
        Err(e) => {
            eprintln!("failed to open the {what}: {e}");
            None
        }
    }
}

/// Close a window through its handle. Not from inside one of the window's
/// own handlers (the handle can't be updated while the window is): use
/// that handler's `window.remove_window()` there.
pub fn close<V: 'static>(handle: WindowHandle<V>, cx: &mut App) {
    let _ = handle.update(cx, |_, window, _| window.remove_window());
}

/// Where to open a window: its saved position, unless that's on a display
/// that's gone (unplugged monitor: it would be off screen); else
/// `default`, given the main display's bounds.
pub fn origin(
    saved: Option<(f32, f32)>,
    default: impl FnOnce(Bounds<Pixels>) -> Point<Pixels>,
    cx: &App,
) -> Point<Pixels> {
    if let Some((x, y)) = saved {
        let p = point(px(x), px(y));
        if cx.displays().iter().any(|d| d.bounds().contains(&p)) {
            return p;
        }
    }
    match cx.primary_display() {
        Some(d) => default(d.bounds()),
        None => point(px(100.0), px(100.0)),
    }
}

/// Save the window's position to `slot` (a field of the settings) when the
/// user moves it, debounced.
pub fn remember_origin<V: 'static>(
    state: &Entity<AppState>,
    slot: impl Fn(&mut Settings) -> Option<&mut Option<(f32, f32)>> + Clone + 'static,
    window: &mut Window,
    cx: &mut Context<V>,
) -> Subscription {
    let state = state.clone();
    let mut pending: Option<Task<()>> = None;
    cx.observe_window_bounds(window, move |_, window, cx| {
        let origin = window.bounds().origin;
        let origin = (f32::from(origin.x), f32::from(origin.y));
        let state = state.clone();
        let slot = slot.clone();
        let task = cx.spawn(async move |_, cx| {
            cx.background_executor().timer(SAVE_AFTER).await;
            let _ = state.update(cx, |s, _| {
                if let Some(saved) = slot(&mut s.settings)
                    && *saved != Some(origin)
                {
                    *saved = Some(origin);
                    s.settings.save();
                }
            });
        });
        // Dropping the previous task cancels its wait.
        drop(pending.replace(task));
    })
}

/// Open / close each character's window to match `wanted(state, character,
/// is_open)`; a removed character's window closes too. `windows` picks the
/// open ones out of the state.
pub fn sync_per_character<V: 'static>(
    state: &Entity<AppState>,
    cx: &mut App,
    windows: fn(&mut AppState) -> &mut HashMap<String, WindowHandle<V>>,
    wanted: impl Fn(&AppState, &Model, bool) -> bool,
    open: fn(&Entity<AppState>, &str, &mut App),
) {
    let (to_open, to_close) = state.update(cx, |s, _| {
        let open_now: Vec<String> = windows(s).keys().cloned().collect();
        let s = &*s;
        let mut to_open = Vec::new();
        let mut to_close: Vec<String> = open_now.iter().filter(|id| s.character(id).is_none()).cloned().collect();
        for m in &s.characters {
            let is_open = open_now.contains(&m.user_id);
            match (wanted(s, m, is_open), is_open) {
                (true, false) => to_open.push(m.user_id.clone()),
                (false, true) => to_close.push(m.user_id.clone()),
                _ => {}
            }
        }
        (to_open, to_close)
    });
    for user_id in to_close {
        if let Some(handle) = state.update(cx, |s, _| windows(s).remove(&user_id)) {
            close(handle, cx);
        }
    }
    for user_id in to_open {
        open(state, &user_id, cx);
    }
}

/// The window's content: `card` at its top, the window resized to fit it
/// (GPUI has no size-to-content: measured after layout).
pub fn sized_to_card(card: impl IntoElement, fit: Fit) -> Div {
    div()
        .size_full()
        .flex()
        .flex_col()
        .on_children_prepainted(move |bounds, window, cx| {
            if let Some(card) = bounds.first() {
                fit.apply(card.size.height, window, cx);
            }
        })
        .child(card)
}

/// Resizes the window to the card, keeping its top-left corner. Remembers
/// the size it last asked for, so a pending resize isn't asked for again
/// every frame (resize loops). One per window view, cloned into each
/// render.
#[derive(Clone, Default)]
pub struct Fit {
    last: Rc<Cell<Option<gpui::Size<Pixels>>>>,
    width: Option<Pixels>,
}

impl Fit {
    /// This render's width (it can change, e.g. the floating window's
    /// compact layout).
    pub fn width(&self, width: f32) -> Fit {
        Fit { last: self.last.clone(), width: Some(px(width)) }
    }

    fn apply(&self, height: Pixels, window: &mut Window, cx: &mut App) {
        let current = self.last.get().unwrap_or(window.bounds().size);
        let wanted = gpui::size(self.width.unwrap_or(current.width), height.ceil());
        if (wanted.height - current.height).abs() < px(1.0) && (wanted.width - current.width).abs() < px(1.0) {
            return;
        }
        self.last.set(Some(wanted));
        crate::platform::resize_keeping_top_left(window, wanted, cx);
    }
}

/// The card an overlay is drawn in: background, border, rounded corners;
/// drag anywhere to move it (macOS / Linux; Windows drags via a header
/// with `WindowControlArea::Drag`). Callers add layout and padding.
pub fn card(theme: Theme) -> Div {
    div()
        .w_full()
        .flex_none()
        .flex()
        .flex_col()
        .bg(theme.bg)
        .border_1()
        .border_color(theme.border)
        .rounded_lg()
        .text_size(px(12.0))
        .text_color(theme.text)
        .cursor_move()
        .on_mouse_down(MouseButton::Left, |_, window, _| crate::platform::start_window_drag(window))
}

/// A small ✕ button. Doesn't start a window drag. In an overlay, close
/// with the click handler's own `window.remove_window()` (see [`close`]).
pub fn close_button(id: impl Into<ElementId>, theme: Theme) -> Stateful<Div> {
    div()
        .id(id)
        .px_1()
        .rounded_sm()
        .cursor_pointer()
        .text_color(theme.secondary)
        .hover(move |s| s.bg(theme.hover))
        .child("✕")
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}
