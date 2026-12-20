use std::collections::HashMap;

use notations::playback::PlaybackPosition;

use crate::edit::ScorePosition;
use crate::score::{
    Accidental, Duration, Dynamic, EventId, EventKind, Measure, Pitch, SLOTS_PER_BEAT,
    SLOTS_PER_MEASURE, Score,
};

const LEFT_MARGIN: f32 = 1.0;
const CLEF_WIDTH: f32 = 3.5;
const MEASURE_WIDTH: f32 = 23.0;
const SLOT_INSET: f32 = 1.5;
const MEASURES_START: f32 = LEFT_MARGIN + CLEF_WIDTH;
const NOTEHEAD_CENTER: f32 = 0.65;
const TOP_MARGIN: f32 = 3.5;
const BOTTOM_MARGIN: f32 = 3.0;

pub const STAFF_TOP: f32 = TOP_MARGIN;
pub const STAFF_BOTTOM: f32 = STAFF_TOP + 4.0;
pub const STAFF_HEIGHT: f32 = STAFF_BOTTOM + BOTTOM_MARGIN;
pub const STAFF_START: f32 = LEFT_MARGIN;
pub const CLEF_X: f32 = STAFF_START + 0.4;
pub const CLEF_Y: f32 = STAFF_BOTTOM - 1.0;
pub const ACCIDENTAL_OFFSET: f32 = 1.15;
pub const STEM_THICKNESS: f32 = 0.12;
const STEM_LENGTH: f32 = 3.5;
pub(crate) const STAFF_MIDDLE: f32 = STAFF_TOP + 2.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StemDirection {
    Up,
    Down,
}

#[derive(Debug, Clone, Copy)]
pub struct Stem {
    pub x: f32,
    pub attachment: f32,
    pub tip: f32,
    pub direction: StemDirection,
    pub flagged: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct Beam {
    pub x: f32,
    pub left_y: f32,
    pub right_y: f32,
    pub width: f32,
}

impl Beam {
    pub fn y_at(self, x: f32) -> f32 {
        self.left_y + (self.right_y - self.left_y) * (x - self.x) / self.width
    }
}

#[derive(Debug, Clone, Copy)]
pub struct PlacedEvent {
    pub id: EventId,
    pub x: f32,
    pub y: f32,
    pub duration: Duration,
    pub kind: EventKind,
    pub accidental: Option<Accidental>,
    beam_stem: Option<(StemDirection, f32)>,
}

impl PlacedEvent {
    fn contains(&self, x: f32, y: f32) -> bool {
        let (width, top, bottom) = match (self.kind, self.duration) {
            (EventKind::Note(_), Duration::Whole) => (1.8, -0.75, 0.75),
            (EventKind::Note(_), _) => (1.6, -0.75, 0.75),
            (EventKind::Rest, Duration::Quarter) => (1.2, -1.7, 1.45),
            (EventKind::Rest, Duration::Eighth) => (1.3, -0.9, 1.1),
            (EventKind::Rest, Duration::Half) => (1.45, -0.65, 0.15),
            (EventKind::Rest, Duration::Whole) => (1.45, -0.15, 0.65),
        };
        let head =
            (self.x - 0.2..=self.x + width).contains(&x) && (top..=bottom).contains(&(y - self.y));
        let accidental = self.accidental.is_some()
            && (self.x - ACCIDENTAL_OFFSET..self.x).contains(&x)
            && (self.y - y).abs() <= 1.4;
        head || accidental
    }

    pub fn ledger_lines(&self) -> impl Iterator<Item = f32> {
        let above = (STAFF_TOP - self.y).floor().max(0.0) as u32;
        let below = (self.y - STAFF_BOTTOM).floor().max(0.0) as u32;

        (1..=above)
            .map(|line| STAFF_TOP - line as f32)
            .chain((1..=below).map(|line| STAFF_BOTTOM + line as f32))
    }

    pub fn stem(&self) -> Option<Stem> {
        if self.kind == EventKind::Rest || self.duration == Duration::Whole {
            return None;
        }

        let (direction, tip) = self.beam_stem.unwrap_or({
            if self.y > STAFF_MIDDLE {
                (StemDirection::Up, self.y - STEM_LENGTH)
            } else {
                (StemDirection::Down, self.y + STEM_LENGTH)
            }
        });
        // The notehead anchor offsets are the Leland metadata values in staff spaces.
        let (x, attachment) = match direction {
            StemDirection::Up => (self.x + 1.3 - STEM_THICKNESS, self.y - 0.16),
            StemDirection::Down => (self.x, self.y + 0.168),
        };
        Some(Stem {
            x,
            attachment,
            tip,
            direction,
            flagged: self.duration == Duration::Eighth && self.beam_stem.is_none(),
        })
    }
}

pub struct StaffLayout {
    pub dynamics: Vec<(f32, Dynamic)>,
    pub dynamic_baseline: f32,
    pub events: Vec<PlacedEvent>,
    pub beams: Vec<Beam>,
    pub barlines: Vec<f32>,
    pub end: f32,
    measure_width: f32,
}

impl StaffLayout {
    pub fn height(&self) -> f32 {
        if self.dynamics.is_empty() {
            STAFF_HEIGHT
        } else {
            STAFF_HEIGHT.max(self.dynamic_baseline + 1.0)
        }
    }

    pub fn new(score: &Score) -> Self {
        Self::for_track(score, 0)
    }

    pub fn for_track(score: &Score, track: usize) -> Self {
        Self::from_measures(&score.tracks[track].measures, MEASURE_WIDTH)
    }

    pub fn system_capacity(available_spaces: f32) -> usize {
        (((available_spaces - MEASURES_START - LEFT_MARGIN) / MEASURE_WIDTH).floor() as usize)
            .max(1)
    }

    pub fn system(measures: &[Measure], available_spaces: f32, justify: bool) -> Self {
        let measure_width = if justify && !measures.is_empty() {
            (available_spaces - MEASURES_START - LEFT_MARGIN) / measures.len() as f32
        } else {
            MEASURE_WIDTH
        };
        Self::from_measures(measures, measure_width)
    }

    fn from_measures(measures: &[Measure], measure_width: f32) -> Self {
        let mut events = Vec::new();
        let mut dynamics = Vec::new();
        let mut beams = Vec::new();
        let mut barlines = Vec::new();

        for (index, measure) in measures.iter().enumerate() {
            let start = MEASURES_START + index as f32 * measure_width;
            let mut alterations = HashMap::new();
            dynamics.extend(measure.dynamics.iter().map(|(&slot, &dynamic)| {
                (
                    slot_x_with_width(
                        ScorePosition {
                            measure: index,
                            slot,
                        },
                        measure_width,
                    ),
                    dynamic,
                )
            }));
            let event_start = events.len();
            events.extend(measure.events.iter().map(|event| {
                let (y, accidental) = match event.kind {
                    EventKind::Note(pitch) => {
                        let step = pitch.steps_above(Pitch::E4);
                        let previous = alterations
                            .insert(step, pitch.accidental)
                            .unwrap_or_default();
                        let sign = (previous != pitch.accidental).then_some(pitch.accidental);
                        (STAFF_BOTTOM - f32::from(step) / 2.0, sign)
                    }
                    EventKind::Rest if event.duration == Duration::Whole => (STAFF_TOP + 1.0, None),
                    EventKind::Rest => (STAFF_TOP + 2.0, None),
                };
                PlacedEvent {
                    id: event.id,
                    x: slot_x_with_width(
                        ScorePosition {
                            measure: index,
                            slot: event.start_slot,
                        },
                        measure_width,
                    ),
                    y,
                    duration: event.duration,
                    kind: event.kind,
                    accidental,
                    beam_stem: None,
                }
            }));
            for (i, pair) in measure.events.windows(2).enumerate() {
                let [left, right] = pair else {
                    continue;
                };
                if left.start_slot % SLOTS_PER_BEAT == 0
                    && right.start_slot == left.start_slot + 1
                    && left.duration == Duration::Eighth
                    && right.duration == Duration::Eighth
                    && matches!(left.kind, EventKind::Note(_))
                    && matches!(right.kind, EventKind::Note(_))
                {
                    let [first, second] = &mut events[event_start + i..=event_start + i + 1] else {
                        unreachable!("placed events match score order");
                    };
                    beams.push(beam_pair(first, second));
                }
            }
            barlines.push(start + measure_width);
        }

        let end = barlines.last().copied().unwrap_or(MEASURES_START);
        let dynamic_baseline = events.iter().fold(STAFF_BOTTOM + 2.1, |baseline, event| {
            baseline.max(event.y.min(STAFF_BOTTOM + 10.0) + 2.1)
        });
        Self {
            dynamics,
            dynamic_baseline,
            events,
            beams,
            barlines,
            end,
            measure_width,
        }
    }

    pub fn width(&self) -> f32 {
        self.end + LEFT_MARGIN
    }

    pub fn slot_x(&self, position: ScorePosition) -> f32 {
        slot_x_with_width(position, self.measure_width)
    }

    pub fn playhead_x(&self, position: PlaybackPosition) -> Option<f32> {
        let barline = *self.barlines.get(position.measure)?;
        let slot = position.slot.clamp(0.0, f32::from(SLOTS_PER_MEASURE));
        let lower = (slot as u8).min(SLOTS_PER_MEASURE - 1);
        let at = |slot| {
            self.slot_x(ScorePosition {
                measure: position.measure,
                slot,
            })
        };
        let left = at(lower);
        let right = if lower + 1 == SLOTS_PER_MEASURE {
            barline
        } else {
            at(lower + 1)
        };
        Some(left + (right - left) * (slot - f32::from(lower)))
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<EventId> {
        self.events
            .iter()
            .find(|event| event.contains(x, y))
            .map(|event| event.id)
    }

    pub fn entry_at(&self, x: f32, y: f32) -> Option<(ScorePosition, Pitch)> {
        if !(MEASURES_START..self.end).contains(&x)
            || !(STAFF_TOP - 1.5..=STAFF_BOTTOM + 1.5).contains(&y)
        {
            return None;
        }

        let measure = ((x - MEASURES_START) / self.measure_width).floor() as usize;
        let first_slot = ScorePosition { measure, slot: 0 };
        let slot_width = (self.measure_width - 2.0 * SLOT_INSET) / f32::from(SLOTS_PER_MEASURE);
        let slot = ((x - self.slot_x(first_slot) - NOTEHEAD_CENTER) / slot_width)
            .round()
            .clamp(0.0, f32::from(SLOTS_PER_MEASURE - 1)) as u8;
        let steps = ((STAFF_BOTTOM - y) * 2.0).round() as i16;
        Some((ScorePosition { measure, slot }, Pitch::E4.offset(steps)))
    }
}

fn beam_pair(first: &mut PlacedEvent, second: &mut PlacedEvent) -> Beam {
    let slant = (second.y - first.y).clamp(-1.0, 1.0);
    let (direction, left_y) = if (first.y + second.y) / 2.0 > STAFF_MIDDLE {
        (
            StemDirection::Up,
            first.y.min(second.y - slant) - STEM_LENGTH,
        )
    } else {
        (
            StemDirection::Down,
            first.y.max(second.y - slant) + STEM_LENGTH,
        )
    };
    first.beam_stem = Some((direction, left_y));
    second.beam_stem = Some((direction, left_y + slant));
    let x = first.stem().expect("beamed first stem").x;
    let stem_span = second.stem().expect("beamed second stem").x - x;
    let width = stem_span + STEM_THICKNESS;
    Beam {
        x,
        left_y,
        right_y: left_y + slant * width / stem_span,
        width,
    }
}

pub fn slot_x(position: ScorePosition) -> f32 {
    slot_x_with_width(position, MEASURE_WIDTH)
}

fn slot_x_with_width(position: ScorePosition, measure_width: f32) -> f32 {
    let slot_width = (measure_width - 2.0 * SLOT_INSET) / f32::from(SLOTS_PER_MEASURE);
    MEASURES_START
        + position.measure as f32 * measure_width
        + SLOT_INSET
        + f32::from(position.slot) * slot_width
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::InsertEvent;
    use crate::score::Measure;

    #[test]
    fn treble_pitches_use_half_space_steps_and_ledger_lines() {
        let layout = StaffLayout::new(&Score::example());
        let [c, d, e, f, ..] = layout.events.as_slice() else {
            panic!("expected the example's first four notes");
        };

        assert_eq!(c.y, STAFF_BOTTOM + 1.0);
        assert_eq!(d.y, STAFF_BOTTOM + 0.5);
        assert_eq!(e.y, STAFF_BOTTOM);
        assert_eq!(f.y, STAFF_BOTTOM - 0.5);
        assert_eq!(c.ledger_lines().collect::<Vec<_>>(), vec![c.y]);
        assert_eq!(d.ledger_lines().count(), 0);
    }

    #[test]
    fn note_spacing_respects_beats_and_measure_boundaries() {
        let layout = StaffLayout::new(&Score::example());
        let quarter_spacing = layout.events[1].x - layout.events[0].x;
        let half_spacing = layout.events[5].x - layout.events[4].x;

        assert_eq!(half_spacing, 2.0 * quarter_spacing);
        assert!(layout.events[3].x < layout.barlines[0]);
        assert!(layout.events[4].x > layout.barlines[0]);
        assert_eq!(layout.barlines.len(), 2);
    }

    #[test]
    fn staff_entry_snaps_to_an_eighth_note_position_and_pitch() {
        let layout = StaffLayout::new(&Score::example());
        let position = ScorePosition {
            measure: 1,
            slot: 3,
        };
        let x = slot_x(position) + NOTEHEAD_CENTER;

        assert_eq!(
            layout.entry_at(x, STAFF_BOTTOM + 1.1),
            Some((position, Pitch::from_key("c").unwrap()))
        );
        assert_eq!(layout.entry_at(CLEF_X, STAFF_BOTTOM), None);
        assert_eq!(layout.entry_at(x, STAFF_BOTTOM + 2.0), None);
    }

    #[test]
    fn accidental_marks_follow_pitch_spelling_within_each_measure_and_octave() {
        let mut score = Score::example();
        score.tracks[0].measures = vec![Measure::default(), Measure::default()];
        let sharp = Pitch::E4.with_accidental(Accidental::Sharp);
        let flat = Pitch::E4.with_accidental(Accidental::Flat);
        for (measure, slot, pitch) in [
            (0, 0, sharp),
            (0, 1, sharp),
            (0, 2, Pitch::E4.offset(7)),
            (0, 3, Pitch::E4),
            (0, 4, flat),
            (1, 0, flat),
            (1, 1, flat),
        ] {
            InsertEvent {
                position: ScorePosition { measure, slot },
                kind: EventKind::Note(pitch),
                duration: Duration::Eighth,
            }
            .apply(&mut score)
            .unwrap();
        }

        let layout = StaffLayout::new(&score);
        assert_eq!(
            layout
                .events
                .iter()
                .map(|event| event.accidental)
                .collect::<Vec<_>>(),
            [
                Some(Accidental::Sharp),
                None,
                None,
                Some(Accidental::Natural),
                Some(Accidental::Flat),
                Some(Accidental::Flat),
                None,
            ]
        );
        assert_eq!(layout.events[0].y, layout.events[3].y);
        assert_eq!(sharp.to_string(), "E♯4");
        assert_eq!(flat.to_string(), "E♭4");
    }

    #[test]
    fn beams_pair_eighth_notes_within_beats_and_stop_at_rests_gaps_and_barlines() {
        let mut score = Score::example();
        score.tracks[0].measures = vec![Measure::default(), Measure::default()];
        let low = EventKind::Note(Pitch::E4);
        let high = EventKind::Note(Pitch::E4.offset(6));
        for (measure, slot, duration, kind) in [
            (0, 0, Duration::Eighth, low),
            (0, 1, Duration::Eighth, low),
            (0, 2, Duration::Eighth, EventKind::Rest),
            (0, 3, Duration::Eighth, low),
            (0, 4, Duration::Quarter, low),
            (0, 6, Duration::Eighth, high),
            (0, 7, Duration::Eighth, high),
            (1, 0, Duration::Eighth, low),
            (1, 3, Duration::Eighth, low),
            (1, 4, Duration::Eighth, low),
        ] {
            InsertEvent {
                position: ScorePosition { measure, slot },
                kind,
                duration,
            }
            .apply(&mut score)
            .unwrap();
        }

        let layout = StaffLayout::new(&score);
        assert_eq!(layout.beams.len(), 2);
        for (left, right, beam, direction) in [
            (0, 1, layout.beams[0], StemDirection::Up),
            (5, 6, layout.beams[1], StemDirection::Down),
        ] {
            for i in [left, right] {
                let stem = layout.events[i].stem().unwrap();
                assert!((stem.tip - beam.y_at(stem.x)).abs() < 0.001);
                assert_eq!(stem.direction, direction);
                assert!(!stem.flagged);
                assert!((beam.x..beam.x + beam.width).contains(&stem.x));
            }
        }
        assert!(layout.events[2].stem().is_none());
        for (measure, slot) in [(0, 3), (1, 0), (1, 3), (1, 4)] {
            let event = score.tracks[0].measures[measure]
                .events
                .iter()
                .find(|event| event.start_slot == slot)
                .unwrap();
            let placed = layout
                .events
                .iter()
                .find(|placed| placed.id == event.id)
                .unwrap();
            assert!(placed.stem().unwrap().flagged);
        }
    }

    #[test]
    fn beam_slant_follows_the_pitch_and_keeps_stems_long_enough() {
        let mut score = Score::example();
        score.tracks[0].measures = vec![Measure::default()];
        let low = Pitch::E4;
        let high = Pitch::E4.offset(6);
        for (slot, pitch) in [low, high, high, low, low, low].into_iter().enumerate() {
            InsertEvent {
                position: ScorePosition {
                    measure: 0,
                    slot: slot as u8,
                },
                kind: EventKind::Note(pitch),
                duration: Duration::Eighth,
            }
            .apply(&mut score)
            .unwrap();
        }
        let layout = StaffLayout::new(&score);
        assert_eq!(layout.beams.len(), 3);
        for ((beam, pair), expected_slant) in layout
            .beams
            .iter()
            .zip(layout.events.as_chunks::<2>().0.iter())
            .zip([-1.0, 1.0, 0.0])
        {
            let first = pair[0].stem().unwrap();
            let last = pair[1].stem().unwrap();
            assert!((last.tip - first.tip - expected_slant).abs() < 0.001);
            for (note, stem) in pair.iter().zip([first, last]) {
                assert!((stem.tip - note.y).abs() >= STEM_LENGTH);
                assert!((stem.tip - beam.y_at(stem.x)).abs() < 0.001);
            }
        }
    }
}
