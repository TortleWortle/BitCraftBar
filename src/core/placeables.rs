//! Placeables other than crops (user request: lobster traps, sifters,
//! trees, animals, …): which category each belongs to, what stage it's
//! in (growing / needs action / ready), and "ready" notifications.
//!
//! The stage comes from the catalog, not from names: a stage with a
//! growth timer (`placeable_growth_desc`) is growing; an interaction that
//! turns it into another stage without giving items (Bait, Feed, Water,
//! Charge, …) means the player has to act; an interaction that gives
//! items (Collect, Chop, Harvest) means it's ready. See docs/placeables.md
//! "Placeables".

use std::collections::{BTreeMap, HashSet};

use crate::core::drops::{Drop, DropKind};
use crate::core::trackers::PASSIVE_BATCH_GAP;
use crate::core::types::{EscapedFish, Plant};

/// A section of the floating window (compact: a column of tier chips;
/// normal: a badge row). Plants, Crafts and Passive existed first; the
/// rest are placeables. Order = display order.
#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// Crops ([`crate::core::trackers::PlantTracker`]) and rice.
    Plants,
    Crafts,
    Passive,
    /// Planted trees (saplings → mature) and coconut trees.
    Trees,
    /// Tameable animals (Sagi Bird, Nubi Goat).
    Animals,
    /// Tamer traps, hermit crab traps, snap traps.
    Traps,
    /// Lobster traps and fishing nets.
    Fishing,
    /// Sift collectors.
    Sifters,
    /// Scholar's surveyors.
    Surveyors,
    /// Drying boots, brick piles, silk cocoons, shipwreck planks.
    Other,
}

/// Everything about a section that's just text or a switch, one row per
/// [`Category`] (in `Category::ALL` order).
struct Info {
    /// Key in `settings.json`.
    key: &'static str,
    /// Title in the floating windows, also used as element id (user:
    /// "Schol" for surveyors, the columns are narrow; it's the scholar's).
    short_label: &'static str,
    /// Element id of the compact layout's chips.
    chip_id: &'static str,
    /// What's in it, for the settings ("Lobster traps, fishing nets").
    description: &'static str,
    /// Notification title when its placeables are ready.
    ready_title: &'static str,
    /// "next … in 5m" in the floating window.
    next_verb: &'static str,
    /// Shown even when empty ("–"), as before the placeable categories
    /// existed; the others only when the character has any.
    always_shown: bool,
    /// Notification title when its placeables need action; Some = needing
    /// action alerts too (user request: hungry, thirsty or sick animals).
    /// Others only alert when ready.
    needs_title: Option<&'static str>,
}

const INFO: [Info; 10] = [
    Info {
        key: "plants",
        short_label: "Plants",
        chip_id: "chip-plants",
        description: "Crops and rice",
        ready_title: "Plants grown",
        next_verb: "grown",
        always_shown: true,
        needs_title: None,
    },
    Info {
        key: "crafts",
        short_label: "Crafts",
        chip_id: "chip-crafts",
        description: "Crafts at stations",
        ready_title: "Ready to collect",
        next_verb: "done",
        always_shown: true,
        needs_title: None,
    },
    Info {
        key: "passive",
        short_label: "Passive",
        chip_id: "chip-passive",
        description: "Passive crafts",
        ready_title: "Ready to collect",
        next_verb: "done",
        always_shown: true,
        needs_title: None,
    },
    Info {
        key: "trees",
        short_label: "Trees",
        chip_id: "chip-trees",
        description: "Planted trees (alerts when mature)",
        ready_title: "Trees mature",
        next_verb: "mature",
        always_shown: false,
        needs_title: None,
    },
    Info {
        key: "animals",
        short_label: "Animals",
        chip_id: "chip-animals",
        description: "Sagi birds, Nubi goats",
        ready_title: "Animals ready",
        next_verb: "ready",
        always_shown: false,
        needs_title: Some("Animals need care"),
    },
    Info {
        key: "traps",
        short_label: "Traps",
        chip_id: "chip-traps",
        description: "Animal traps, snap traps",
        ready_title: "Traps ready",
        next_verb: "ready",
        always_shown: false,
        needs_title: None,
    },
    Info {
        key: "fishing",
        short_label: "Fishing",
        chip_id: "chip-fishing",
        description: "Lobster traps, fishing nets",
        ready_title: "Fishing traps ready",
        next_verb: "ready",
        always_shown: false,
        needs_title: None,
    },
    Info {
        key: "sifters",
        short_label: "Sifters",
        chip_id: "chip-sifters",
        description: "Sift collectors",
        ready_title: "Sifters full",
        next_verb: "ready",
        always_shown: false,
        needs_title: None,
    },
    Info {
        key: "surveyors",
        short_label: "Schol",
        chip_id: "chip-surveyors",
        description: "Scholar's surveyors",
        ready_title: "Surveyors full",
        next_verb: "ready",
        always_shown: false,
        needs_title: None,
    },
    Info {
        key: "other",
        short_label: "Other",
        chip_id: "chip-other",
        description: "Drying boots, bricks, cocoons, planks",
        ready_title: "Ready to collect",
        next_verb: "ready",
        always_shown: false,
        needs_title: None,
    },
];

impl Category {
    pub const ALL: [Category; 10] = [
        Category::Plants,
        Category::Crafts,
        Category::Passive,
        Category::Trees,
        Category::Animals,
        Category::Traps,
        Category::Fishing,
        Category::Sifters,
        Category::Surveyors,
        Category::Other,
    ];

    fn info(self) -> &'static Info {
        &INFO[self as usize]
    }

    /// Title in the floating windows, where columns are narrow.
    pub fn short_label(self) -> &'static str {
        self.info().short_label
    }

    /// Needing action alerts too (only animals so far).
    pub fn alerts_needs(self) -> bool {
        self.info().needs_title.is_some()
    }

    /// Notification title when its placeables need action.
    pub fn needs_title(self) -> &'static str {
        self.info().needs_title.unwrap_or("Needs attention")
    }

    /// Key in `settings.json`.
    pub fn key(self) -> &'static str {
        self.info().key
    }

    /// Element id of the compact layout's chips.
    pub fn chip_id(self) -> &'static str {
        self.info().chip_id
    }

    /// Shown even when empty ("–"); the others only when the character
    /// has any.
    pub fn always_shown(self) -> bool {
        self.info().always_shown
    }

    /// What's in it, for the settings.
    pub fn description(self) -> &'static str {
        self.info().description
    }

    /// Notification title when its placeables are ready.
    pub fn ready_title(self) -> &'static str {
        self.info().ready_title
    }

    /// "next mature in 5m", "next ready in 5m" (floating window).
    pub fn next_verb(self) -> &'static str {
        self.info().next_verb
    }

    /// Section of a `placeable_desc` tag (see [`Owned::from_tag`] for
    /// everything else).
    pub fn from_tag(tag: &str) -> Option<Category> {
        Some(match tag {
            "Rice Farming" => Category::Plants,
            "Plantable Tree" | "Planted Tree" => Category::Trees,
            "Tameable Animal" => Category::Animals,
            "Traps" | "Snap Trap" => Category::Traps,
            "Fishing Trap" | "Fishing Net" => Category::Fishing,
            "Sift" => Category::Sifters,
            "Scholar's Surveyor" => Category::Surveyors,
            "Leather" | "Bricks" | "Uncharted Tailoring" | "Uncharted Carpentry" => Category::Other,
            _ => return None,
        })
    }
}

/// `placeable_desc` tag of a fish escaped from an ocean fish school.
pub const ESCAPED_FISH_TAG: &str = "Ocean Fishing Fish";

/// What an owned placeable is, by its `placeable_desc` tag: the one place
/// tags are sorted out (each kind has its own list and tracker).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owned {
    /// Trees, animals, traps, rice, … ([`PlaceableTracker`]).
    Section(Category),
    /// Geodes, tree stashes, animal lures, … ([`crate::core::drops`]).
    Drop(DropKind),
    /// Escaped from an ocean fish school (its own alert).
    EscapedFish,
    /// Everything else goes to the crops' tracker
    /// ([`crate::core::trackers::PlantTracker`]), which keeps the ones
    /// named like a crop stage. Untracked things that spawn on their own
    /// (shells, trophy fish, wild horses, …) end up there and are ignored.
    Crop,
}

impl Owned {
    pub fn from_tag(tag: &str) -> Owned {
        if tag == ESCAPED_FISH_TAG {
            Owned::EscapedFish
        } else if let Some(kind) = DropKind::from_tag(tag) {
            Owned::Drop(kind)
        } else if let Some(category) = Category::from_tag(tag) {
            Owned::Section(category)
        } else {
            Owned::Crop
        }
    }
}

/// Everything the character owns, by kind: one relay pass over
/// `placeable_state`, one event.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OwnedPlaceables {
    pub plants: Vec<Plant>,
    pub placeables: Vec<Placeable>,
    pub drops: Vec<Drop>,
    pub escaped_fish: Vec<EscapedFish>,
}

/// Where a placeable is in its cycle.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Stage {
    /// On a timer (growing, filling, waiting for a catch).
    Growing,
    /// The player has to do this (interaction verb: "Bait", "Feed").
    Needs(String),
    /// Ready; the verb that collects it ("Collect", "Chop", "Harvest").
    Ready(String),
    /// Nothing to do, nothing running.
    Idle,
}

/// One `placeable_interaction_desc` row, as far as the stage goes.
#[derive(Clone, Debug, PartialEq)]
pub struct Interaction {
    pub verb: String,
    /// It gives items (`output_item_stacks`).
    pub gives_items: bool,
    /// Placeables it turns into (`on_destroy_outcomes`), despawn (0) left out.
    pub turns_into: Vec<i64>,
}

/// The stage, from the catalog. `growth`: the stage's timer outcomes
/// (`placeable_growth_desc.outcomes_v_2` placeable ids) if it has a timer.
///
/// - An interaction that turns it into something else without giving items
///   is needed, unless the timer leads there anyway: a sick rice seedling
///   withers without "Treat", a young one turns healthy or sick by itself
///   (treating it is optional); dried-out / infested coconut trees grow,
///   but slowly, without "Water" / "Clear Out Bugs".
/// - Else a timer means growing (a growing oak can be chopped early: only
///   the mature one is ready, user request).
/// - Else an interaction that gives items means ready.
pub fn classify(growth: Option<&[i64]>, interactions: &[Interaction]) -> Stage {
    let needed = interactions.iter().find(|i| {
        !i.gives_items && !i.turns_into.is_empty() && growth.is_none_or(|g| i.turns_into.iter().any(|t| !g.contains(t)))
    });
    if let Some(i) = needed {
        return Stage::Needs(i.verb.clone());
    }
    if growth.is_some() {
        return Stage::Growing;
    }
    match interactions.iter().find(|i| i.gives_items) {
        Some(i) => Stage::Ready(i.verb.clone()),
        None => Stage::Idle,
    }
}

/// Badge name: the species for trees ("Oak", "Coconut"), animals and
/// animal traps ("Sagi Bird"), else what it is ("Lobster Trap",
/// "Sifter"). Names are `<stage> <quality> <thing>`, in some order:
/// "Fertile Mature Oak Tree", "Rough Baited Lobster Trap", "Trapped Sagi
/// Bird", "Dried Out Tropical Coconut Sproutling".
pub fn kind(category: Category, tag: &str, name: &str) -> String {
    let words: Vec<&str> = name.split_whitespace().collect();
    let rest = || words.get(1..).map(|w| w.join(" ")).filter(|s| !s.is_empty()).unwrap_or_else(|| name.to_string());
    match (category, tag) {
        (Category::Trees, _) => words
            .iter()
            .position(|w| matches!(*w, "Tree" | "Sapling" | "Sprouting" | "Sproutling"))
            .filter(|i| *i > 0)
            .map(|i| words[i - 1].to_string())
            .unwrap_or_else(|| name.to_string()),
        // "Growing Sagi Bird" → "Sagi Bird".
        (Category::Animals, _) => rest(),
        (_, "Snap Trap") => "Snap Trap".into(),
        // "Baited Sagi Bird Trap", "Trapped Sagi Bird" → "Sagi Bird".
        (Category::Traps, _) => rest().trim_end_matches(" Trap").to_string(),
        (_, "Fishing Trap") => "Lobster Trap".into(),
        (_, "Fishing Net") => "Fishing Net".into(),
        (Category::Sifters, _) => "Sifter".into(),
        (Category::Surveyors, _) => "Surveyor".into(),
        (Category::Plants, _) => "Rice".into(),
        (_, "Leather") => "Boots".into(),
        (_, "Bricks") => "Bricks".into(),
        (_, "Uncharted Tailoring") => "Cocoon".into(),
        (_, "Uncharted Carpentry") if name.contains("Plank") => "Planks".into(),
        _ => words.last().copied().unwrap_or(name).to_string(),
    }
}

/// "Needs …" text for an interaction verb: "Feed" → "food", "Give
/// Medicine" → "medicine", "Clear Out Bugs" → "bugs cleared".
pub fn need_text(verb: &str) -> String {
    match verb {
        "Feed" => "food".into(),
        "Bait" => "bait".into(),
        "Charge" => "charging".into(),
        "Treat" => "treatment".into(),
        "Brush" => "brushing".into(),
        "Clear Out Bugs" => "bugs cleared".into(),
        "Douse Bricks" => "dousing".into(),
        v => v.strip_prefix("Give ").unwrap_or(v).to_lowercase(),
    }
}

/// "Ready to …" text for the verb that collects it.
pub fn ready_note(verb: &str) -> &'static str {
    match verb {
        "Chop" => "Ready to chop",
        "Harvest" => "Ready to harvest",
        "Chisel Bricks" => "Ready to chisel",
        "Collect" | "Pickup" | "Pick Up" | "Gather" => "Ready to collect",
        _ => "Ready",
    }
}

/// One placeable the character owns (relay `placeable_state`).
#[derive(Clone, Debug, PartialEq)]
pub struct Placeable {
    /// Entity id.
    pub id: String,
    pub name: String,
    /// Badge name ([`kind`]).
    pub kind: String,
    /// None for untiered (≤ 0) ones.
    pub tier: Option<i64>,
    pub category: Category,
    pub stage: Stage,
    /// End of the current timer (`placeable_growth_timer`), if growing.
    pub ends_at: Option<f64>,
    /// When this stage was seen starting (live only), for the estimate.
    pub started_at: Option<f64>,
    /// Catalog timer duration (max of its random range).
    pub duration: Option<f64>,
}

impl Placeable {
    /// Timer end, else seen start + catalog duration (estimate). The bool
    /// says it's an estimate.
    pub fn end(&self) -> Option<(f64, bool)> {
        if self.stage != Stage::Growing {
            return None;
        }
        match (self.ends_at, self.started_at, self.duration) {
            (Some(end), _, _) => Some((end, false)),
            (None, Some(start), Some(d)) => Some((start + d, true)),
            _ => None,
        }
    }

    /// "Oak T1".
    pub fn label(&self) -> String {
        match self.tier {
            Some(t) => format!("{} T{t}", self.kind),
            None => self.kind.clone(),
        }
    }
}

/// The character's placeables (every category but crops), and which just
/// became ready, or started needing action in a category that alerts on
/// that ([`Category::alerts_needs`]). Bulks (lobster traps baited
/// together) finish within seconds of each other: a category's news waits
/// while another of that category is about to finish (like passive
/// crafts), so it's one notification.
#[derive(Default)]
pub struct PlaceableTracker {
    pub items: Vec<Placeable>,
    pub has_loaded: bool,
    /// (id, stage) of what's ready or needs action right now (alerted, or
    /// so in the first list).
    current: HashSet<(String, Stage)>,
    pending: Vec<Placeable>,
    finished: Vec<Placeable>,
}

/// Ready, or needs action in a category that alerts on it.
fn is_news(p: &Placeable) -> bool {
    match p.stage {
        Stage::Ready(_) => true,
        Stage::Needs(_) => p.category.alerts_needs(),
        Stage::Growing | Stage::Idle => false,
    }
}

impl PlaceableTracker {
    /// The first list sets the baseline: what's ready (or needs action)
    /// already isn't news.
    pub fn update(&mut self, items: Vec<Placeable>, now: f64) {
        let current: HashSet<(String, Stage)> =
            items.iter().filter(|p| is_news(p)).map(|p| (p.id.clone(), p.stage.clone())).collect();
        if self.has_loaded {
            let newly = items.iter().filter(|p| is_news(p) && !self.current.contains(&(p.id.clone(), p.stage.clone())));
            self.pending.extend(newly.cloned());
        }
        // Collected / fed meanwhile: not news anymore (alerts again when
        // it comes back).
        self.pending.retain(|p| current.contains(&(p.id.clone(), p.stage.clone())));
        self.current = current;
        self.items = items;
        self.has_loaded = true;
        self.tick(now);
    }

    /// Release a category's news once nothing else in it ends within
    /// `PASSIVE_BATCH_GAP` (an end more than that ago doesn't hold it, in
    /// case the relay never flips it).
    pub fn tick(&mut self, now: f64) {
        if self.pending.is_empty() {
            return;
        }
        let waiting: HashSet<Category> = self
            .items
            .iter()
            .filter(|p| p.end().is_some_and(|(end, _)| (end - now).abs() <= PASSIVE_BATCH_GAP))
            .map(|p| p.category)
            .collect();
        let (hold, release): (Vec<_>, Vec<_>) = std::mem::take(&mut self.pending).into_iter().partition(|p| waiting.contains(&p.category));
        self.pending = hold;
        self.finished.extend(release);
    }

    /// Became ready / started needing action since the last call.
    pub fn take_finished(&mut self) -> Vec<Placeable> {
        std::mem::take(&mut self.finished)
    }

    pub fn in_category(&self, category: Category) -> Vec<Placeable> {
        self.items.iter().filter(|p| p.category == category).cloned().collect()
    }
}

/// "Oak T1 ×3, Birch T2" (sorted by label) and how many there are.
fn label_list(labels: BTreeMap<String, usize>) -> (String, usize) {
    let total = labels.values().sum();
    let items: Vec<String> = labels.into_iter().map(|(l, n)| if n > 1 { format!("{l} ×{n}") } else { l }).collect();
    (items.join(", "), total)
}

/// Notifications for placeables that became ready or need action: per
/// category, one for the ready ones and one for the needs, (category,
/// title, body), e.g. ("Trees mature", "Oak T1 ×3, Birch T2 ready to
/// chop"), ("Animals need care", "Nubi Goat T2 ×2 need food\nSagi Bird T1
/// needs medicine").
pub fn notifications(list: &[Placeable]) -> Vec<(Category, &'static str, String)> {
    // (category, needs?) → text → label → count.
    let mut groups: BTreeMap<(Category, bool), BTreeMap<String, BTreeMap<String, usize>>> = BTreeMap::new();
    for p in list {
        let (needs, text) = match &p.stage {
            Stage::Ready(verb) => (false, ready_note(verb).to_lowercase()),
            Stage::Needs(verb) => (true, need_text(verb)),
            Stage::Growing | Stage::Idle => continue,
        };
        *groups.entry((p.category, needs)).or_default().entry(text).or_default().entry(p.label()).or_default() += 1;
    }
    groups
        .into_iter()
        .map(|((category, needs), texts)| {
            let lines: Vec<String> = texts
                .into_iter()
                .map(|(text, labels)| {
                    let (items, total) = label_list(labels);
                    if needs {
                        format!("{items} {} {text}", if total > 1 { "need" } else { "needs" })
                    } else {
                        format!("{items} {text}")
                    }
                })
                .collect();
            let title = if needs { category.needs_title() } else { category.ready_title() };
            (category, title, lines.join("\n"))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn act(verb: &str, gives_items: bool, turns_into: &[i64]) -> Interaction {
        Interaction { verb: verb.into(), gives_items, turns_into: turns_into.to_vec() }
    }

    #[test]
    fn owned_by_tag() {
        assert_eq!(Owned::from_tag("Ocean Fishing Fish"), Owned::EscapedFish);
        assert_eq!(Owned::from_tag("Geode"), Owned::Drop(DropKind::GemGeode));
        assert_eq!(Owned::from_tag("Fishing Trap"), Owned::Section(Category::Fishing));
        assert_eq!(Owned::from_tag("Rice Farming"), Owned::Section(Category::Plants));
        assert_eq!(Owned::from_tag("Farmed Crop"), Owned::Crop);
        assert_eq!(Owned::from_tag(""), Owned::Crop);
    }

    #[test]
    fn category_table_matches_all() {
        for (i, c) in Category::ALL.into_iter().enumerate() {
            assert_eq!(c as usize, i);
            assert_eq!(c.chip_id(), format!("chip-{}", c.key()));
        }
        assert!(Category::Animals.alerts_needs() && !Category::Traps.alerts_needs());
        assert_eq!(Category::Surveyors.short_label(), "Schol");
    }

    #[test]
    fn stages_from_the_catalog() {
        // Rows seen in region 14's catalog.
        // Lobster trap: empty (bait it) → baited (24h timer) → full.
        assert_eq!(classify(None, &[act("Bait", false, &[2]), act("Collect", true, &[])]), Stage::Needs("Bait".into()));
        assert_eq!(classify(Some(&[3]), &[]), Stage::Growing);
        assert_eq!(classify(None, &[act("Collect", true, &[1])]), Stage::Ready("Collect".into()));
        // A growing oak can be chopped, but only the mature one is ready.
        assert_eq!(classify(Some(&[10]), &[act("Chop", true, &[])]), Stage::Growing);
        assert_eq!(classify(None, &[act("Chop", true, &[])]), Stage::Ready("Chop".into()));
        // Sick rice withers without treatment; treating a young seedling
        // is optional (it may turn healthy by itself).
        let (healthy, sick, withered) = (20, 21, 22);
        assert_eq!(classify(Some(&[withered]), &[act("Treat", false, &[healthy])]), Stage::Needs("Treat".into()));
        assert_eq!(classify(Some(&[sick, healthy]), &[act("Treat", false, &[healthy])]), Stage::Growing);
        // Hungry animal; a content one waits on its timer.
        assert_eq!(classify(None, &[act("Feed", false, &[30])]), Stage::Needs("Feed".into()));
        // Despawn only (outcome 0 is left out by the parser): nothing to do.
        assert_eq!(classify(None, &[]), Stage::Idle);
    }

    #[test]
    fn kinds() {
        let k = |c, tag, name| kind(c, tag, name);
        assert_eq!(k(Category::Trees, "Plantable Tree", "Fertile Mature Oak Tree"), "Oak");
        assert_eq!(k(Category::Trees, "Plantable Tree", "Fertile Oak Tree Sapling"), "Oak");
        assert_eq!(k(Category::Trees, "Planted Tree", "Dried Out Tropical Coconut Sproutling"), "Coconut");
        assert_eq!(k(Category::Trees, "Planted Tree", "Growing Tropical Coconut Sprouting"), "Coconut");
        assert_eq!(k(Category::Animals, "Tameable Animal", "Domesticated Nubi Goat"), "Nubi Goat");
        assert_eq!(k(Category::Traps, "Traps", "Baited Sagi Bird Trap"), "Sagi Bird");
        assert_eq!(k(Category::Traps, "Traps", "Trapped Hermit Crab"), "Hermit Crab");
        assert_eq!(k(Category::Traps, "Snap Trap", "Snap Trapped Scrofa"), "Snap Trap");
        assert_eq!(k(Category::Fishing, "Fishing Trap", "Rough Baited Lobster Trap"), "Lobster Trap");
        assert_eq!(k(Category::Sifters, "Sift", "Full Sturdy Sift Collector"), "Sifter");
        assert_eq!(k(Category::Plants, "Rice Farming", "Basic Sick Tropical Rice Seedling"), "Rice");
        assert_eq!(Category::from_tag("Farmed Crop"), None);
        assert_eq!(Category::from_tag("Sift"), Some(Category::Sifters));
        assert_eq!(need_text("Give Medicine"), "medicine");
        assert_eq!(need_text("Feed"), "food");
    }

    fn item(id: &str, category: Category, kind: &str, stage: Stage, ends_at: Option<f64>) -> Placeable {
        Placeable {
            id: id.into(),
            name: kind.into(),
            kind: kind.into(),
            tier: Some(1),
            category,
            stage,
            ends_at,
            started_at: None,
            duration: None,
        }
    }

    #[test]
    fn ready_alerts_once_and_batch_bulks() {
        let growing = |id: &str, end: f64| item(id, Category::Fishing, "Lobster Trap", Stage::Growing, Some(end));
        let full = |id: &str| item(id, Category::Fishing, "Lobster Trap", Stage::Ready("Collect".into()), None);
        let mut t = PlaceableTracker::default();
        // Ready at the first list: not news.
        t.update(vec![full("a"), growing("b", 100.0), growing("c", 110.0)], 0.0);
        assert!(t.take_finished().is_empty());
        // b is full, c finishes 10s later: held.
        t.update(vec![full("a"), full("b"), growing("c", 110.0)], 100.0);
        assert!(t.take_finished().is_empty());
        t.update(vec![full("a"), full("b"), full("c")], 110.0);
        let done = t.take_finished();
        assert_eq!(done.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), ["b", "c"]);
        assert_eq!(
            notifications(&done),
            vec![(Category::Fishing, "Fishing traps ready", "Lobster Trap T1 ×2 ready to collect".to_string())]
        );
        // Still full: nothing new. Collected and full again: alerts again.
        t.update(vec![full("a"), full("b"), full("c")], 120.0);
        assert!(t.take_finished().is_empty());
        t.update(vec![full("a"), growing("b", 500.0), full("c")], 130.0);
        t.update(vec![full("a"), full("b"), full("c")], 500.0);
        assert_eq!(t.take_finished().len(), 1);
    }

    #[test]
    fn animals_needing_care_alert() {
        let goat = |id: &str, stage: Stage, end: Option<f64>| Placeable {
            kind: "Nubi Goat".into(),
            tier: Some(2),
            ..item(id, Category::Animals, "Nubi Goat", stage, end)
        };
        let mut t = PlaceableTracker::default();
        // Already hungry at the first list: not news.
        t.update(vec![goat("a", Stage::Needs("Feed".into()), None), goat("b", Stage::Growing, Some(100.0)), goat("c", Stage::Growing, Some(105.0))], 0.0);
        t.update(vec![goat("a", Stage::Needs("Feed".into()), None), goat("b", Stage::Needs("Feed".into()), None), goat("c", Stage::Growing, Some(105.0))], 100.0);
        // c turns 5s later: one notification for both.
        assert!(t.take_finished().is_empty());
        t.update(
            vec![goat("a", Stage::Needs("Feed".into()), None), goat("b", Stage::Needs("Feed".into()), None), goat("c", Stage::Needs("Give Medicine".into()), None)],
            105.0,
        );
        assert_eq!(
            notifications(&t.take_finished()),
            vec![(Category::Animals, "Animals need care", "Nubi Goat T2 needs food\nNubi Goat T2 needs medicine".to_string())]
        );
        // Hungry → thirsty without anything in between: news too.
        t.update(vec![goat("a", Stage::Needs("Give Water".into()), None)], 110.0);
        assert_eq!(notifications(&t.take_finished())[0].2, "Nubi Goat T2 needs water");
        // Traps needing bait don't alert (only animals do).
        t.update(vec![item("t", Category::Traps, "Sagi Bird", Stage::Growing, Some(120.0))], 115.0);
        t.update(vec![item("t", Category::Traps, "Sagi Bird", Stage::Needs("Bait".into()), None)], 120.0);
        assert!(t.take_finished().is_empty());
    }

    #[test]
    fn other_categories_dont_hold_a_release() {
        let mut t = PlaceableTracker::default();
        let tree = |stage| item("t", Category::Trees, "Oak", stage, Some(50.0));
        let sifter = item("s", Category::Sifters, "Sifter", Stage::Growing, Some(105.0));
        t.update(vec![tree(Stage::Growing), sifter.clone()], 0.0);
        t.update(vec![tree(Stage::Ready("Chop".into())), sifter], 100.0);
        let done = t.take_finished();
        assert_eq!(notifications(&done), vec![(Category::Trees, "Trees mature", "Oak T1 ready to chop".to_string())]);
    }
}
