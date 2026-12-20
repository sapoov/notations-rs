use std::fmt;

use crate::score::{
    Duration, Dynamic, EventId, EventKind, Instrument, Measure, SLOTS_PER_MEASURE, Score,
    ScoreEvent, Track,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScorePosition {
    pub measure: usize,
    pub slot: u8,
}

impl ScorePosition {
    pub fn advance(self, duration: Duration, measure_count: usize) -> Option<Self> {
        let end = self.slot + duration.slots();
        if end < SLOTS_PER_MEASURE {
            Some(Self { slot: end, ..self })
        } else if self.measure + 1 < measure_count {
            Some(Self {
                measure: self.measure + 1,
                slot: 0,
            })
        } else {
            None
        }
    }

    pub fn previous_slot(self) -> Option<Self> {
        if self.slot > 0 {
            Some(Self {
                slot: self.slot - 1,
                ..self
            })
        } else {
            Some(Self {
                measure: self.measure.checked_sub(1)?,
                slot: SLOTS_PER_MEASURE - 1,
            })
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InsertEvent {
    pub position: ScorePosition,
    pub kind: EventKind,
    pub duration: Duration,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertError {
    OutsideScore,
    CrossesBarline,
    Overlap,
    EventIdExhausted,
}

impl fmt::Display for InsertError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::OutsideScore => "Choose a position inside the score.",
            Self::CrossesBarline => "That duration would cross the barline. Choose a shorter value or an earlier position.",
            Self::Overlap => "That duration overlaps an existing note. Choose a free position or replace a note of the same duration.",
            Self::EventIdExhausted => "The score has run out of event IDs.",
        })
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct AppliedEdit {
    track: usize,
    measure: usize,
    before: Vec<ScoreEvent>,
    after: Vec<ScoreEvent>,
    pub event: ScoreEvent,
}

impl AppliedEdit {
    pub fn changed(&self) -> bool {
        self.before != self.after
    }

    pub fn undo(&self, score: &mut Score) {
        score.tracks[self.track].measures[self.measure]
            .events
            .clone_from(&self.before);
    }

    pub fn redo(&self, score: &mut Score) {
        score.tracks[self.track].measures[self.measure]
            .events
            .clone_from(&self.after);
    }
}

pub enum ScoreChange {
    Event(AppliedEdit),
    AppendMeasure,
    AppendTrack,
    SetDynamic {
        track: usize,
        position: ScorePosition,
        before: Option<Dynamic>,
        after: Option<Dynamic>,
    },
    SetInstrument {
        track: usize,
        before: Instrument,
        after: Instrument,
    },
}

impl ScoreChange {
    pub fn undo(&self, score: &mut Score) {
        match self {
            Self::Event(edit) => edit.undo(score),
            Self::AppendMeasure => {
                // Later edits in the appended measure have already been undone.
                for track in &mut score.tracks {
                    track.measures.pop();
                }
            }
            Self::AppendTrack => {
                score.tracks.pop();
            }
            Self::SetDynamic {
                track,
                position,
                before,
                ..
            } => {
                set_dynamic(score, *track, *position, *before);
            }
            Self::SetInstrument { track, before, .. } => {
                score.tracks[*track].instrument = before.clone();
            }
        }
    }

    pub fn redo(&self, score: &mut Score) {
        match self {
            Self::Event(edit) => edit.redo(score),
            Self::AppendMeasure => {
                for track in &mut score.tracks {
                    track.measures.push(Measure::default());
                }
            }
            Self::AppendTrack => score.tracks.push(Track::empty(score.measure_count())),
            Self::SetDynamic {
                track,
                position,
                after,
                ..
            } => {
                set_dynamic(score, *track, *position, *after);
            }
            Self::SetInstrument { track, after, .. } => {
                score.tracks[*track].instrument = after.clone();
            }
        }
    }
}

fn set_dynamic(score: &mut Score, track: usize, position: ScorePosition, value: Option<Dynamic>) {
    let dynamics = &mut score.tracks[track].measures[position.measure].dynamics;
    if let Some(value) = value {
        dynamics.insert(position.slot, value);
    } else {
        dynamics.remove(&position.slot);
    }
}

impl InsertEvent {
    pub fn apply(self, score: &mut Score) -> Result<AppliedEdit, InsertError> {
        self.apply_to(score, 0)
    }

    pub fn apply_to(self, score: &mut Score, track: usize) -> Result<AppliedEdit, InsertError> {
        let ScorePosition { measure, slot } = self.position;
        let events = &score
            .tracks
            .get(track)
            .and_then(|track| track.measures.get(measure))
            .ok_or(InsertError::OutsideScore)?
            .events;
        if slot >= SLOTS_PER_MEASURE {
            return Err(InsertError::OutsideScore);
        }

        let end = slot + self.duration.slots();
        if end > SLOTS_PER_MEASURE {
            return Err(InsertError::CrossesBarline);
        }

        let first = events.partition_point(|event| event_end(event) <= slot);
        let last = events.partition_point(|event| event.start_slot < end);
        let overlapping = &events[first..last];
        let exact = overlapping
            .first()
            .filter(|event| event.start_slot == slot && event.duration == self.duration);
        if exact.is_none()
            && overlapping
                .iter()
                .any(|event| event.kind != EventKind::Rest)
        {
            return Err(InsertError::Overlap);
        }

        let mut planned = Vec::new();
        let mut cursor = 0;
        for &event in &events[..first] {
            fill_rests(&mut planned, cursor, event.start_slot, None);
            planned.push(event.into());
            cursor = event_end(&event);
        }

        let left = overlapping.first().filter(|event| event.start_slot < slot);
        if let Some(rest) = left {
            fill_rests(&mut planned, cursor, rest.start_slot, None);
            fill_rests(&mut planned, rest.start_slot, slot, Some(rest.id));
        } else {
            fill_rests(&mut planned, cursor, slot, None);
        }
        let inserted = planned.len();
        planned.push(PlannedEvent {
            id: exact.map(|event| event.id),
            kind: self.kind,
            start_slot: slot,
            duration: self.duration,
        });

        if let Some(rest) = overlapping.last().filter(|event| event_end(event) > end) {
            let id = Some(rest.id).filter(|id| left.is_none_or(|event| event.id != *id));
            fill_rests(&mut planned, end, event_end(rest), id);
        }
        planned.extend(events[last..].iter().copied().map(PlannedEvent::from));

        let before = events.clone();
        let count = planned.iter().filter(|event| event.id.is_none()).count();
        let mut ids = score
            .allocate_event_ids(count)
            .ok_or(InsertError::EventIdExhausted)?;
        let after: Vec<_> = planned
            .into_iter()
            .map(|event| ScoreEvent {
                id: event
                    .id
                    .unwrap_or_else(|| ids.next().expect("one ID per planned event")),
                kind: event.kind,
                start_slot: event.start_slot,
                duration: event.duration,
            })
            .collect();
        let applied = AppliedEdit {
            track,
            measure,
            before,
            event: after[inserted],
            after,
        };
        applied.redo(score);
        Ok(applied)
    }
}

struct PlannedEvent {
    id: Option<EventId>,
    kind: EventKind,
    start_slot: u8,
    duration: Duration,
}

impl From<ScoreEvent> for PlannedEvent {
    fn from(event: ScoreEvent) -> Self {
        Self {
            id: Some(event.id),
            kind: event.kind,
            start_slot: event.start_slot,
            duration: event.duration,
        }
    }
}

fn event_end(event: &ScoreEvent) -> u8 {
    event.start_slot + event.duration.slots()
}

fn fill_rests(events: &mut Vec<PlannedEvent>, mut start: u8, end: u8, mut id: Option<EventId>) {
    while start < end {
        // Split at beat boundaries, and use a half rest only at the start of a half measure.
        let duration = [
            Duration::Whole,
            Duration::Half,
            Duration::Quarter,
            Duration::Eighth,
        ]
        .into_iter()
        .find(|&duration| start.is_multiple_of(duration.slots()) && duration.slots() <= end - start)
        .expect("an eighth rest always fits an eighth-slot gap");
        events.push(PlannedEvent {
            id: id.take(),
            kind: EventKind::Rest,
            start_slot: start,
            duration,
        });
        start += duration.slots();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::{Measure, Pitch};

    #[test]
    fn rests_and_notes_at_eighth_note_offsets_keep_score_order() {
        let mut score = Score::example();
        score.tracks[0].measures.push(Measure::default());
        let mut edit = InsertEvent {
            position: ScorePosition {
                measure: 2,
                slot: 1,
            },
            kind: EventKind::Note(Pitch::E4),
            duration: Duration::Eighth,
        };

        let later = edit.apply(&mut score).unwrap().event;
        edit.position.slot = 0;
        edit.kind = EventKind::Rest;
        let earlier = edit.apply(&mut score).unwrap().event;

        assert_ne!(earlier.id, later.id);
        assert_eq!(score.tracks[0].measures[2].events, [earlier, later]);
        assert_eq!(earlier.kind, EventKind::Rest);
    }

    #[test]
    fn replacing_with_a_rest_preserves_identity_and_can_be_undone() {
        let mut score = Score::example();
        let original = score.tracks[0].measures[0].events[0];
        let edit = InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 0,
            },
            kind: EventKind::Rest,
            duration: Duration::Quarter,
        };

        let applied = edit.apply(&mut score).unwrap();
        assert_eq!(applied.event.id, original.id);
        assert_eq!(score.event(original.id).unwrap().kind, EventKind::Rest);
        applied.undo(&mut score);
        assert_eq!(score.event(original.id), Some(&original));
        applied.redo(&mut score);
        assert_eq!(score.event(original.id), Some(&applied.event));
    }

    #[test]
    fn invalid_edits_leave_the_score_and_id_sequence_unchanged() {
        let mut score = Score::example();
        let original = score.tracks[0].measures[1].events.clone();
        let mut edit = InsertEvent {
            position: ScorePosition {
                measure: 1,
                slot: 1,
            },
            kind: EventKind::Note(Pitch::E4),
            duration: Duration::Eighth,
        };

        assert_eq!(edit.apply(&mut score), Err(InsertError::Overlap));
        edit.position.slot = SLOTS_PER_MEASURE - 1;
        edit.duration = Duration::Quarter;
        assert_eq!(edit.apply(&mut score), Err(InsertError::CrossesBarline));
        edit.position.measure = 2;
        assert_eq!(edit.apply(&mut score), Err(InsertError::OutsideScore));
        assert_eq!(score.tracks[0].measures[1].events, original);

        score.tracks[0].measures.push(Measure::default());
        edit.position.slot = 0;
        let id = edit.apply(&mut score).unwrap().event.id;
        let mut untouched = Score::example();
        untouched.tracks[0].measures.push(Measure::default());
        assert_eq!(edit.apply(&mut untouched).unwrap().event.id, id);
    }

    #[test]
    fn exact_measure_end_advances_to_next_measure_or_end_of_score() {
        let position = ScorePosition {
            measure: 0,
            slot: 7,
        };
        let next = ScorePosition {
            measure: 1,
            slot: 0,
        };
        assert_eq!(position.advance(Duration::Eighth, 2), Some(next));
        assert_eq!(position.advance(Duration::Eighth, 1), None);
    }

    #[test]
    fn later_entry_fills_only_preceding_gaps_and_undo_removes_the_whole_edit() {
        let mut score = Score::example();
        score.tracks[0]
            .measures
            .extend([Measure::default(), Measure::default()]);
        let edit = InsertEvent {
            position: ScorePosition {
                measure: 3,
                slot: 7,
            },
            kind: EventKind::Note(Pitch::E4),
            duration: Duration::Eighth,
        };
        let applied = edit.apply(&mut score).unwrap();
        let events = score.tracks[0].measures[3].events.clone();
        assert_eq!(
            events
                .iter()
                .map(|event| (event.start_slot, event.duration))
                .collect::<Vec<_>>(),
            [
                (0, Duration::Half),
                (4, Duration::Quarter),
                (6, Duration::Eighth),
                (7, Duration::Eighth)
            ]
        );
        assert!(
            events[..3]
                .iter()
                .all(|event| event.kind == EventKind::Rest)
        );
        assert!(score.tracks[0].measures[2].events.is_empty());
        applied.undo(&mut score);
        assert!(score.tracks[0].measures[3].events.is_empty());
        applied.redo(&mut score);
        assert_eq!(score.tracks[0].measures[3].events, events);
    }

    #[test]
    fn replacing_part_of_a_filled_rest_keeps_the_other_intervals_and_the_later_note() {
        let mut score = Score::example();
        score.tracks[0].measures.push(Measure::default());
        let edit = InsertEvent {
            position: ScorePosition {
                measure: 2,
                slot: 6,
            },
            kind: EventKind::Note(Pitch::E4),
            duration: Duration::Quarter,
        };
        let later = edit.apply(&mut score).unwrap().event;
        let original = score.tracks[0].measures[2].events.clone();
        let applied = InsertEvent {
            position: ScorePosition {
                measure: 2,
                slot: 1,
            },
            duration: Duration::Eighth,
            ..edit
        }
        .apply(&mut score)
        .unwrap();
        let events = &score.tracks[0].measures[2].events;
        assert_eq!(
            events
                .iter()
                .map(|event| (event.start_slot, event.duration))
                .collect::<Vec<_>>(),
            [
                (0, Duration::Eighth),
                (1, Duration::Eighth),
                (2, Duration::Quarter),
                (4, Duration::Quarter),
                (6, Duration::Quarter)
            ]
        );
        assert_eq!(events[0].id, original[0].id);
        assert_eq!(events[1], applied.event);
        assert_eq!(events[3], original[1]);
        assert_eq!(events[4], later);
        applied.undo(&mut score);
        assert_eq!(score.tracks[0].measures[2].events, original);
    }

    #[test]
    fn failed_id_reservation_does_not_insert_a_partial_gap() {
        let mut score = Score::from_saved_measures(vec![Measure::default()], u32::MAX - 1).unwrap();
        let edit = InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 3,
            },
            kind: EventKind::Note(Pitch::E4),
            duration: Duration::Eighth,
        };
        assert_eq!(edit.apply(&mut score), Err(InsertError::EventIdExhausted));
        assert!(score.tracks[0].measures[0].events.is_empty());
        assert_eq!(score.next_event_id(), u32::MAX - 1);
    }

    #[test]
    fn later_entry_fills_both_gaps_around_a_note_from_an_older_file() {
        let existing = ScoreEvent {
            id: EventId::from_raw(0),
            kind: EventKind::Note(Pitch::E4),
            start_slot: 2,
            duration: Duration::Quarter,
        };
        let mut score = Score::from_saved_measures(
            vec![Measure {
                events: vec![existing],
                ..Measure::default()
            }],
            1,
        )
        .unwrap();
        let applied = InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 6,
            },
            kind: EventKind::Note(Pitch::E4),
            duration: Duration::Eighth,
        }
        .apply(&mut score)
        .unwrap();
        let events = &score.tracks[0].measures[0].events;
        assert_eq!(events[0].start_slot, 0);
        assert_eq!(events[0].duration, Duration::Quarter);
        assert_eq!(events[1], existing);
        assert_eq!(events[2].start_slot, 4);
        assert_eq!(events[2].duration, Duration::Quarter);
        assert_eq!(events[3], applied.event);
        assert_eq!(event_end(&events[3]), 7);
    }
}
