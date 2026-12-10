//! Alert sounds (settings → Sounds). Short chimes synthesized in code (no
//! sound files), played with rodio on a background thread.

use std::time::Duration;

use rodio::buffer::SamplesBuffer;
use rodio::{OutputStream, Sink};

const SAMPLE_RATE: u32 = 44_100;

#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub enum Sound {
    /// An active craft completed: rising two-note chime.
    CraftFinished,
    /// Food regen buff ran out: falling two-note chime, twice.
    OutOfFood,
    /// Idle with stamina above 90%: three soft pulses.
    IdleFull,
    /// The resource being gathered is used up: two low knocks, then a
    /// higher note.
    ResourceDepleted,
    /// Another player started a trade: three quick rising notes.
    TradeRequest,
    /// A fish escaped from the ocean fish school: a quick four-note run
    /// up to a high ringing note.
    EscapedFish,
    /// Something dropped to pick up (geode, magnetic chunk, tree seed or
    /// stash): a bright sparkle, two quick high notes falling then up.
    Drop,
    /// An animal lure ran out: a soft two-note fall.
    LureExpired,
    /// A nearby dungeon respawned: a bell up, down, then up an octave.
    DungeonRespawned,
    /// Prospecting: on the estimated spot of the next step (ping here): a
    /// soft sonar-like double ping.
    ProspectSpot,
    /// Prospecting: a step was uncovered: a cheerful major arpeggio up to
    /// a bright high note.
    ProspectFound,
    /// The T7 boss lowers its defenses: three fast, bright, insistent
    /// notes.
    BossWeakness,
    /// T7: people are going into the boss room: a low gong-like call,
    /// up a fifth, twice.
    BossRoom,
    /// A big group is doing a tracked dungeon (dungeon runs): a rally
    /// call, three notes up, then again a step higher.
    DungeonRun,
    /// Threat reached the alert's share of the top threat: a quick
    /// high-low warble, twice.
    Threat,
    /// Traderun: stopped walking with a shipment, away from the drop-off
    /// (user request): a soft two-note "hey?" up, twice.
    TraderunStopped,
    /// Traderun: very close to the drop-off (user request): a bright bell
    /// up a fourth, then up the octave.
    TraderunNear,
}

impl Sound {
    /// (frequency Hz, start s, length s) per note.
    fn notes(self) -> &'static [(f32, f32, f32)] {
        match self {
            Sound::CraftFinished => &[(659.3, 0.0, 0.35), (987.8, 0.12, 0.5)],
            Sound::OutOfFood => &[(784.0, 0.0, 0.25), (523.3, 0.14, 0.35), (784.0, 0.5, 0.25), (523.3, 0.64, 0.4)],
            Sound::IdleFull => &[(587.3, 0.0, 0.18), (587.3, 0.25, 0.18), (880.0, 0.5, 0.35)],
            Sound::ResourceDepleted => &[(440.0, 0.0, 0.12), (440.0, 0.15, 0.12), (659.3, 0.3, 0.45)],
            Sound::TradeRequest => &[(784.0, 0.0, 0.15), (987.8, 0.1, 0.15), (1174.7, 0.2, 0.45)],
            Sound::EscapedFish => &[(659.3, 0.0, 0.1), (784.0, 0.06, 0.1), (987.8, 0.12, 0.1), (1318.5, 0.18, 0.55)],
            Sound::Drop => &[(1568.0, 0.0, 0.1), (1318.5, 0.07, 0.1), (2093.0, 0.14, 0.45)],
            Sound::LureExpired => &[(698.5, 0.0, 0.3), (523.3, 0.22, 0.5)],
            Sound::DungeonRespawned => &[(523.3, 0.0, 0.25), (784.0, 0.18, 0.25), (659.3, 0.36, 0.25), (1046.5, 0.54, 0.6)],
            Sound::ProspectSpot => &[(1046.5, 0.0, 0.3), (1046.5, 0.32, 0.5)],
            Sound::BossRoom => &[(392.0, 0.0, 0.3), (587.3, 0.2, 0.45), (392.0, 0.7, 0.3), (587.3, 0.9, 0.6)],
            Sound::DungeonRun => &[
                (392.0, 0.0, 0.16),
                (523.3, 0.13, 0.16),
                (659.3, 0.26, 0.3),
                (440.0, 0.62, 0.16),
                (587.3, 0.75, 0.16),
                (784.0, 0.88, 0.6),
            ],
            Sound::TraderunNear => &[(784.0, 0.0, 0.2), (1046.5, 0.15, 0.25), (1568.0, 0.32, 0.6)],
            Sound::TraderunStopped => &[(587.3, 0.0, 0.16), (880.0, 0.14, 0.3), (587.3, 0.55, 0.16), (880.0, 0.69, 0.35)],
            Sound::Threat => &[(987.8, 0.0, 0.1), (740.0, 0.1, 0.1), (987.8, 0.2, 0.1), (740.0, 0.3, 0.3)],
            Sound::BossWeakness => &[(1318.5, 0.0, 0.12), (1318.5, 0.13, 0.12), (1760.0, 0.26, 0.45)],
            Sound::ProspectFound => &[
                (523.3, 0.0, 0.14),
                (659.3, 0.08, 0.14),
                (784.0, 0.16, 0.14),
                (1046.5, 0.24, 0.2),
                (1318.5, 0.36, 0.7),
            ],
        }
    }

    /// Mono samples: sine notes with a quick attack and exponential decay,
    /// plus a quiet octave for a bell-like tone.
    fn samples(self) -> Vec<f32> {
        let notes = self.notes();
        let end = notes.iter().map(|(_, s, l)| s + l).fold(0.0, f32::max);
        let len = (end * SAMPLE_RATE as f32) as usize;
        let mut out = vec![0.0f32; len];
        for &(freq, start, length) in notes {
            let first = (start * SAMPLE_RATE as f32) as usize;
            let count = (length * SAMPLE_RATE as f32) as usize;
            for i in 0..count.min(len.saturating_sub(first)) {
                let t = i as f32 / SAMPLE_RATE as f32;
                let attack = (t / 0.005).min(1.0);
                let decay = (-t * 6.0 / length).exp();
                let phase = 2.0 * std::f32::consts::PI * freq * t;
                out[first + i] += 0.35 * attack * decay * (phase.sin() + 0.25 * (2.0 * phase).sin());
            }
        }
        out
    }
}

/// Play `sound` at `volume` (0–1) without blocking. Errors (no audio
/// device) are logged and otherwise ignored.
pub fn play(sound: Sound, volume: f32) {
    if volume <= 0.0 {
        return;
    }
    std::thread::spawn(move || {
        let (_stream, handle) = match OutputStream::try_default() {
            Ok(s) => s,
            Err(e) => return eprintln!("sound: {e}"),
        };
        let sink = match Sink::try_new(&handle) {
            Ok(s) => s,
            Err(e) => return eprintln!("sound: {e}"),
        };
        sink.set_volume(volume.clamp(0.0, 1.0));
        sink.append(SamplesBuffer::new(1, SAMPLE_RATE, sound.samples()));
        sink.sleep_until_end();
        // Let the device drain the last buffer before the stream drops.
        std::thread::sleep(Duration::from_millis(100));
    });
}
