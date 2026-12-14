//! Alerts: what a character's model (or the app itself) wants to tell the
//! user, and which of them become a sound or a desktop notification. No
//! GPUI, no I/O: `AppState::flush` hands each batch to the [`Dispatcher`]
//! and carries out the [`Effect`]s it returns.

use std::collections::HashMap;

use crate::core::drops::DropKind;
use crate::core::placeables::Category;
use crate::core::types::Rarity;
use crate::settings::Settings;
use crate::sound::Sound;

/// Several characters near the same dungeon show its respawn once: a
/// respawn alert for a dungeon alerted within this many seconds (counted
/// from its last alert, repeats included) is dropped.
const DUNGEON_ALERT_DEDUP: f64 = 60.0;

/// One thing to tell the user about a character: a desktop notification,
/// a sound, or both. Whether each goes out is decided in one place,
/// [`AlertKind::allowed`] (then the character's Mute for the sound).
#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    /// (title "<name>: <event>", body); None: a sound only.
    pub notification: Option<(String, String)>,
    pub sound: Option<Sound>,
    pub kind: AlertKind,
}

/// Which setting switches an alert.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum AlertKind {
    /// Always shown; its sound has its own checkbox (`SoundSettings`).
    #[default]
    Always,
    /// A fish escaped from an ocean school (user request): shown, with
    /// its sound, only when alerts for the rarity it awards are on
    /// (`Settings::escaped_fish`); None = reward not known.
    EscapedFish(Option<Rarity>),
    /// A drop (geode, tree stash, …) appeared, or an animal lure expired
    /// (user request): shown, with its sound, when that kind's alert is
    /// on (`Settings::drops`).
    Drop(DropKind),
    /// A nearby dungeon respawned (dungeon id): its sound plays with it,
    /// and several characters near the same dungeon show it once.
    DungeonRespawned(String),
    /// Something in a floating window section finished or is ready
    /// (craft, passive craft, plants, trees, traps, …): shown, with its
    /// sound, when that section's notifications are on
    /// (`Settings::notifies`; the speaker on its card).
    Section(Category),
    /// A traderun contract is ending / expired: shown when
    /// `Settings::traderun_alerts` is on.
    Traderun,
}

impl AlertKind {
    /// (show the notification, play the sound) for these settings, before
    /// the character's Mute. A sound goes with its notification: an alert
    /// switched off is silent too.
    pub fn allowed(&self, settings: &Settings, sound: Option<Sound>) -> (bool, bool) {
        let on = match self {
            AlertKind::Always | AlertKind::DungeonRespawned(_) => true,
            AlertKind::EscapedFish(reward) => settings.escaped_fish.enabled(*reward),
            AlertKind::Drop(kind) => settings.drops.enabled(*kind),
            AlertKind::Section(section) => settings.notifies(*section),
            AlertKind::Traderun => settings.traderun_alerts,
        };
        let sound_on = match (self, sound) {
            (_, None) => false,
            (AlertKind::Drop(kind), Some(_)) => settings.drops.sounds(*kind),
            (_, Some(s)) => settings.sounds.enabled(s),
        };
        (on, on && sound_on)
    }
}

/// Who raised a batch of alerts: decides which Mute applies.
#[derive(Clone, Copy, Debug)]
pub enum Origin<'a> {
    /// A character (entity id): its own Mute.
    Character(&'a str),
    /// The app, not one character's news (dungeon runs): silent only when
    /// every character is muted.
    App,
}

/// What to actually do for an alert.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// Play this sound at this volume.
    Play(Sound, f32),
    /// Show a desktop notification (title, body).
    Notify(String, String),
}

/// Decides, for every alert, whether its sound plays and its notification
/// shows: its kind's setting ([`AlertKind::allowed`]), then Mute (sounds
/// only; notifications still show), and the dungeon dedupe across
/// characters.
#[derive(Default)]
pub struct Dispatcher {
    /// Dungeon id → when it last alerted (or was dropped as a repeat).
    dungeon_alerts: HashMap<String, f64>,
}

impl Dispatcher {
    pub fn dispatch(&mut self, origin: Origin, alerts: Vec<Alert>, settings: &Settings, now: f64) -> Vec<Effect> {
        self.dungeon_alerts.retain(|_, at| now - *at < DUNGEON_ALERT_DEDUP);
        let muted = match origin {
            Origin::Character(user) => settings.character(user).is_some_and(|c| c.muted),
            Origin::App => settings.characters.iter().all(|c| c.muted),
        };
        let mut effects = Vec::new();
        for alert in alerts {
            // Once for every character near it (even when switched off).
            if let AlertKind::DungeonRespawned(id) = &alert.kind
                && self.dungeon_alerts.insert(id.clone(), now).is_some()
            {
                continue;
            }
            let (show, sound) = alert.kind.allowed(settings, alert.sound);
            if let Some(s) = alert.sound.filter(|_| sound && !muted) {
                effects.push(Effect::Play(s, settings.sounds.volume));
            }
            if let Some((title, body)) = alert.notification.filter(|_| show) {
                effects.push(Effect::Notify(title, body));
            }
        }
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::CharacterSettings;

    fn settings(characters: &[(&str, bool)]) -> Settings {
        let mut s = Settings::default();
        s.characters = characters.iter().map(|(id, muted)| CharacterSettings { user_id: id.to_string(), muted: *muted, ..Default::default() }).collect();
        s.sounds.volume = 0.5;
        s.sounds.trade_request = true;
        s.sounds.dungeon_run = true;
        s
    }

    fn alert(kind: AlertKind, sound: Sound) -> Alert {
        Alert { notification: Some(("title".into(), "body".into())), sound: Some(sound), kind }
    }

    fn respawn(id: &str) -> Alert {
        alert(AlertKind::DungeonRespawned(id.into()), Sound::DungeonRespawned)
    }

    fn notify() -> Effect {
        Effect::Notify("title".into(), "body".into())
    }

    #[test]
    fn alerts_switched_with_their_sound() {
        let mut s = Settings::default();
        s.sounds.craft_finished = true;
        let crafts = AlertKind::Section(Category::Crafts);
        assert_eq!(crafts.allowed(&s, Some(Sound::CraftFinished)), (true, true));
        // The section's speaker silences the notification and its sound.
        s.set_notifies(Category::Crafts, false);
        assert_eq!(crafts.allowed(&s, Some(Sound::CraftFinished)), (false, false));
        // A sound's own checkbox.
        assert_eq!(AlertKind::Always.allowed(&s, Some(Sound::TradeRequest)), (true, false));
        assert_eq!(AlertKind::Always.allowed(&s, None), (true, false));
        // Drops: per kind, the card's speaker for the sound.
        let geode = AlertKind::Drop(DropKind::GemGeode);
        assert_eq!(geode.allowed(&s, Some(Sound::Drop)), (false, false));
        s.drops.set(DropKind::GemGeode, true);
        assert_eq!(geode.allowed(&s, Some(Sound::Drop)), (true, true));
        s.drops.set_sound(DropKind::GemGeode, false);
        assert_eq!(geode.allowed(&s, Some(Sound::Drop)), (true, false));
        // Escaped fish and dungeon respawns: with their notification.
        assert_eq!(AlertKind::EscapedFish(None).allowed(&s, Some(Sound::EscapedFish)), (true, true));
        assert_eq!(AlertKind::DungeonRespawned("1".into()).allowed(&s, Some(Sound::DungeonRespawned)), (true, true));
    }

    #[test]
    fn plays_and_notifies_at_the_set_volume() {
        let s = settings(&[("1", false)]);
        let effects = Dispatcher::default().dispatch(Origin::Character("1"), vec![alert(AlertKind::Always, Sound::TradeRequest)], &s, 0.0);
        assert_eq!(effects, [Effect::Play(Sound::TradeRequest, 0.5), notify()]);
    }

    #[test]
    fn mute_silences_the_sound_but_keeps_the_notification() {
        let s = settings(&[("1", true), ("2", false)]);
        let mut d = Dispatcher::default();
        assert_eq!(d.dispatch(Origin::Character("1"), vec![alert(AlertKind::Always, Sound::TradeRequest)], &s, 0.0), [notify()]);
        // Only that character.
        assert_eq!(d.dispatch(Origin::Character("2"), vec![alert(AlertKind::Always, Sound::TradeRequest)], &s, 0.0).len(), 2);
    }

    #[test]
    fn a_switched_off_kind_is_dropped_whole() {
        let mut s = settings(&[("1", false)]);
        s.traderun_alerts = false;
        let effects = Dispatcher::default().dispatch(Origin::Character("1"), vec![alert(AlertKind::Traderun, Sound::TradeRequest)], &s, 0.0);
        assert!(effects.is_empty());
    }

    #[test]
    fn a_dungeon_respawn_alerts_once_across_characters() {
        let s = settings(&[("1", false), ("2", false)]);
        let mut d = Dispatcher::default();
        assert_eq!(d.dispatch(Origin::Character("1"), vec![respawn("7")], &s, 0.0).len(), 2);
        assert!(d.dispatch(Origin::Character("2"), vec![respawn("7")], &s, 30.0).is_empty());
        // Another dungeon isn't held back.
        assert_eq!(d.dispatch(Origin::Character("2"), vec![respawn("8")], &s, 30.0).len(), 2);
        // The window counts from the last repeat (30s), not the first.
        assert!(d.dispatch(Origin::Character("1"), vec![respawn("7")], &s, 80.0).is_empty());
        assert_eq!(d.dispatch(Origin::Character("1"), vec![respawn("7")], &s, 141.0).len(), 2);
    }

    #[test]
    fn app_alerts_are_silent_only_when_every_character_is_muted() {
        let run = || vec![alert(AlertKind::Always, Sound::DungeonRun)];
        let mut d = Dispatcher::default();
        let some = settings(&[("1", true), ("2", false)]);
        assert_eq!(d.dispatch(Origin::App, run(), &some, 0.0), [Effect::Play(Sound::DungeonRun, 0.5), notify()]);
        let all = settings(&[("1", true), ("2", true)]);
        assert_eq!(d.dispatch(Origin::App, run(), &all, 0.0), [notify()]);
    }
}
