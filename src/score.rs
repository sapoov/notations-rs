use std::collections::{BTreeMap, HashSet};
use std::fmt;

pub const SLOTS_PER_BEAT: u8 = 2;
pub const SLOTS_PER_MEASURE: u8 = 4 * SLOTS_PER_BEAT;
const PITCH_LETTERS: [u8; 7] = *b"CDEFGAB";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EventId(u32);

impl EventId {
    pub const fn from_raw(id: u32) -> Self {
        Self(id)
    }

    pub const fn raw(self) -> u32 {
        self.0
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Accidental {
    Flat,
    #[default]
    Natural,
    Sharp,
}

impl Accidental {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Flat => "Flat",
            Self::Natural => "Natural",
            Self::Sharp => "Sharp",
        }
    }

    const fn suffix(self) -> &'static str {
        match self {
            Self::Flat => "♭",
            Self::Natural => "",
            Self::Sharp => "♯",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pitch {
    diatonic_index: i16,
    pub accidental: Accidental,
}

impl Pitch {
    const fn natural(step: u8, octave: i8) -> Self {
        assert!(step < 7);
        Self {
            diatonic_index: octave as i16 * 7 + step as i16,
            accidental: Accidental::Natural,
        }
    }

    pub fn steps_above(self, reference: Self) -> i16 {
        self.diatonic_index - reference.diatonic_index
    }

    pub fn offset(self, steps: i16) -> Self {
        Self {
            diatonic_index: self.diatonic_index + steps,
            ..self
        }
    }

    pub const fn with_accidental(self, accidental: Accidental) -> Self {
        Self { accidental, ..self }
    }

    pub fn from_key(key: &str) -> Option<Self> {
        let &[letter] = key.as_bytes() else {
            return None;
        };
        Self::from_written(letter.to_ascii_uppercase(), 4, Accidental::Natural)
    }

    pub fn from_written(letter: u8, octave: i8, accidental: Accidental) -> Option<Self> {
        let step = PITCH_LETTERS
            .iter()
            .position(|&candidate| candidate == letter)?;
        Some(Self::natural(step as u8, octave).with_accidental(accidental))
    }

    pub fn written(self) -> (char, i16) {
        let step = self.diatonic_index.rem_euclid(7) as usize;
        (
            char::from(PITCH_LETTERS[step]),
            self.diatonic_index.div_euclid(7),
        )
    }

    pub const E4: Self = Self::natural(2, 4);
}

impl fmt::Display for Pitch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (letter, octave) = self.written();
        write!(f, "{}{}{octave}", letter, self.accidental.suffix())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Duration {
    Eighth,
    Quarter,
    Half,
    Whole,
}

impl Duration {
    pub const fn name(self) -> &'static str {
        match self {
            Self::Eighth => "Eighth",
            Self::Quarter => "Quarter",
            Self::Half => "Half",
            Self::Whole => "Whole",
        }
    }

    pub const fn slots(self) -> u8 {
        match self {
            Self::Eighth => 1,
            Self::Quarter => 2,
            Self::Half => 4,
            Self::Whole => 8,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Note(Pitch),
    Rest,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScoreEvent {
    pub id: EventId,
    pub kind: EventKind,
    pub start_slot: u8,
    pub duration: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dynamic {
    Pianissimo,
    Piano,
    MezzoPiano,
    MezzoForte,
    Forte,
    Fortissimo,
}

impl Dynamic {
    pub const ALL: [Self; 6] = [
        Self::Pianissimo,
        Self::Piano,
        Self::MezzoPiano,
        Self::MezzoForte,
        Self::Forte,
        Self::Fortissimo,
    ];

    pub const fn marking(self) -> &'static str {
        match self {
            Self::Pianissimo => "pp",
            Self::Piano => "p",
            Self::MezzoPiano => "mp",
            Self::MezzoForte => "mf",
            Self::Forte => "f",
            Self::Fortissimo => "ff",
        }
    }

    pub const fn velocity(self) -> u8 {
        match self {
            Self::Pianissimo => 38,
            Self::Piano => 53,
            Self::MezzoPiano => 67,
            Self::MezzoForte => 80,
            Self::Forte => 96,
            Self::Fortissimo => 112,
        }
    }
}

impl fmt::Display for Dynamic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.marking())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Measure {
    pub events: Vec<ScoreEvent>,
    pub dynamics: BTreeMap<u8, Dynamic>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Instrument {
    #[default]
    BuiltIn,
    Vst3(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Track {
    pub measures: Vec<Measure>,
    pub instrument: Instrument,
}

impl Track {
    pub fn empty(measures: usize) -> Self {
        Self {
            measures: vec![Measure::default(); measures],
            instrument: Instrument::BuiltIn,
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct Score {
    pub tracks: Vec<Track>,
    next_event_id: u32,
}

impl Score {
    pub fn from_saved_measures(
        measures: Vec<Measure>,
        next_event_id: u32,
    ) -> Result<Self, &'static str> {
        Self::from_saved_tracks(
            vec![Track {
                measures,
                instrument: Instrument::BuiltIn,
            }],
            next_event_id,
        )
    }

    pub fn from_saved_tracks(tracks: Vec<Track>, next_event_id: u32) -> Result<Self, &'static str> {
        let count = tracks.first().map_or(0, |track| track.measures.len());
        if count == 0 {
            return Err("A score needs at least one track and one measure.");
        }
        if tracks.iter().any(|track| track.measures.len() != count) {
            return Err("Tracks must have the same number of measures.");
        }

        let mut ids = HashSet::new();
        for measure in tracks.iter().flat_map(|track| &track.measures) {
            if measure
                .dynamics
                .keys()
                .any(|&slot| slot >= SLOTS_PER_MEASURE)
            {
                return Err("A dynamic lies outside its measure.");
            }
            let mut end = 0;
            for event in &measure.events {
                if event.id.raw() >= next_event_id || !ids.insert(event.id.raw()) {
                    return Err("Invalid or duplicate event ID.");
                }
                let next_end = u16::from(event.start_slot) + u16::from(event.duration.slots());
                if event.start_slot < end || next_end > u16::from(SLOTS_PER_MEASURE) {
                    return Err("An event overlaps its neighbor or crosses a barline.");
                }
                end = next_end as u8;
            }
        }

        Ok(Self {
            tracks,
            next_event_id,
        })
    }

    pub fn next_event_id(&self) -> u32 {
        self.next_event_id
    }

    pub fn example() -> Self {
        use Duration::{Half, Quarter};

        let mut next_id = 0;
        let mut measure = |pitches: &[(u8, Duration)]| {
            let mut start_slot = 0;
            let events = pitches
                .iter()
                .map(|&(step, duration)| {
                    let event = ScoreEvent {
                        id: EventId(next_id),
                        kind: EventKind::Note(Pitch::natural(step, 4)),
                        start_slot,
                        duration,
                    };
                    next_id += 1;
                    start_slot += duration.slots();
                    event
                })
                .collect();
            Measure {
                events,
                ..Measure::default()
            }
        };

        Self {
            tracks: vec![Track {
                measures: vec![
                    measure(&[(0, Quarter), (1, Quarter), (2, Quarter), (3, Quarter)]),
                    measure(&[(4, Half), (5, Half)]),
                ],
                instrument: Instrument::BuiltIn,
            }],
            next_event_id: next_id,
        }
    }

    pub fn measure_count(&self) -> usize {
        self.tracks[0].measures.len()
    }

    pub fn event(&self, id: EventId) -> Option<&ScoreEvent> {
        self.tracks
            .iter()
            .flat_map(|track| &track.measures)
            .flat_map(|measure| &measure.events)
            .find(|event| event.id == id)
    }

    pub(crate) fn allocate_event_ids(
        &mut self,
        count: usize,
    ) -> Option<impl Iterator<Item = EventId> + use<>> {
        let first = self.next_event_id;
        self.next_event_id = first.checked_add(u32::try_from(count).ok()?)?;
        Some((first..self.next_event_id).map(EventId))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn example_fills_two_measures_without_gaps_or_overlaps() {
        let score = Score::example();
        assert_eq!(score.tracks[0].measures.len(), 2);
        let mut ids = Vec::new();

        for measure in &score.tracks[0].measures {
            let mut end = 0;
            for event in &measure.events {
                assert_eq!(event.start_slot, end);
                assert!(!ids.contains(&event.id));
                ids.push(event.id);
                end += event.duration.slots();
            }
            assert_eq!(end, SLOTS_PER_MEASURE);
        }

        assert_eq!(ids.len(), 6);
    }
}
