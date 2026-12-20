//! Convert a score snapshot into events for a sample-clock transport.

pub mod handoff;
pub mod instrument;
pub mod output;
pub mod transport;
#[cfg(target_os = "macos")]
pub mod vst3_host;

use std::collections::HashMap;
use std::fmt;
use std::num::NonZeroU32;
use std::ops::Range;
use std::sync::Arc;

use crate::edit::ScorePosition;
#[cfg(target_os = "macos")]
use crate::score::Instrument;
use crate::score::{
    Accidental, Dynamic, EventId, EventKind, Pitch, SLOTS_PER_BEAT, SLOTS_PER_MEASURE, Score,
};

const DEFAULT_TEMPO: NonZeroU32 = NonZeroU32::new(500_000).unwrap();
const MICROS_PER_SECOND: u128 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TempoChange {
    pub position: ScorePosition,
    pub micros_per_quarter: NonZeroU32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaybackNote {
    pub event_id: EventId,
    pub position: ScorePosition,
    pub midi_key: u8,
    pub dynamic: Option<Dynamic>,
    pub track: usize,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackEvent {
    Tempo(NonZeroU32),
    NoteOff(PlaybackNote),
    NoteOn(PlaybackNote),
}

impl PlaybackEvent {
    fn order(self) -> u8 {
        match self {
            Self::Tempo(_) => 0,
            Self::NoteOff(_) => 1,
            Self::NoteOn(_) => 2,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TimelineEvent {
    /// Absolute eighth-note slot in the performance.
    pub slot: u64,
    pub event: PlaybackEvent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameEvent {
    pub frame: u64,
    pub event: PlaybackEvent,
}

/// Control-thread renderer for an assigned instrument.
pub type TrackRender<'a> =
    dyn FnMut(&str, &FrameTimeline, usize) -> Result<Vec<f32>, &'static str> + 'a;

#[derive(Debug)]
pub struct FrameTimeline {
    clock: ScoreClock,
    events: Vec<FrameEvent>,
    event_positions: Vec<(EventId, ScorePosition)>,
}

#[derive(Debug, Clone)]
pub(crate) struct ScoreClock {
    sample_rate: NonZeroU32,
    end_frame: u64,
    end_slot: u64,
    tempos: Vec<TempoSegment>,
    notes: Arc<[NoteSpan]>,
}

/// A fractional eighth-note position within a written measure.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PlaybackPosition {
    pub measure: usize,
    pub slot: f32,
}

/// Notes held by the score at a specific output frame.
#[derive(Debug, Default, Clone, Copy)]
pub struct SoundingNotes<'a> {
    notes: &'a [NoteSpan],
    frame: u64,
}

impl SoundingNotes<'_> {
    pub fn contains(self, id: EventId) -> bool {
        self.notes
            .iter()
            .any(|span| span.end > self.frame && span.note.event_id == id)
    }
}

#[derive(Debug)]
struct NoteSpan {
    start: u64,
    end: u64,
    latest_end: u64,
    note: PlaybackNote,
}

fn note_spans(events: &[FrameEvent]) -> Arc<[NoteSpan]> {
    let mut spans: Vec<NoteSpan> = Vec::new();
    let mut held = HashMap::new();
    for event in events {
        match event.event {
            PlaybackEvent::NoteOn(note) => {
                held.insert(note.event_id.raw(), spans.len());
                spans.push(NoteSpan {
                    start: event.frame,
                    end: event.frame,
                    latest_end: event.frame,
                    note,
                });
            }
            PlaybackEvent::NoteOff(note) => {
                if let Some(index) = held.remove(&note.event_id.raw()) {
                    spans[index].end = event.frame;
                }
            }
            PlaybackEvent::Tempo(_) => {}
        }
    }
    let mut latest_end = 0;
    for span in &mut spans {
        latest_end = latest_end.max(span.end);
        span.latest_end = latest_end;
    }
    spans.into()
}

impl FrameTimeline {
    pub fn sample_rate(&self) -> NonZeroU32 {
        self.clock.sample_rate
    }

    pub fn events(&self) -> &[FrameEvent] {
        &self.events
    }

    /// The last measure's end, including any trailing silence.
    pub fn end_frame(&self) -> u64 {
        self.clock.end_frame
    }

    #[cfg(target_os = "macos")]
    fn musical_context(&self, frame: u64) -> (f64, f64) {
        let position = self.clock.position(frame).expect("nonempty score");
        let slot =
            (position.measure * usize::from(SLOTS_PER_MEASURE)) as f64 + f64::from(position.slot);
        let tempo = self.clock.tempos[self
            .clock
            .tempos
            .partition_point(|tempo| tempo.slot as f64 <= slot)
            - 1]
        .tempo;
        (
            slot / f64::from(SLOTS_PER_BEAT),
            60_000_000.0 / f64::from(tempo.get()),
        )
    }

    pub(crate) fn clock(&self) -> &ScoreClock {
        &self.clock
    }

    /// Map a written score position, including silence, to an output frame.
    pub fn frame_at_position(&self, position: ScorePosition) -> Option<u64> {
        if position.measure as u64 >= self.clock.end_slot / u64::from(SLOTS_PER_MEASURE)
            || position.slot >= SLOTS_PER_MEASURE
        {
            return None;
        }
        Some(self.clock.frame_at_slot(absolute_slot(position)))
    }

    /// Return the start frame of a selected note or rest.
    pub fn frame_for_event(&self, event_id: EventId) -> Option<u64> {
        let index = self
            .event_positions
            .binary_search_by_key(&event_id.raw(), |(id, _)| id.raw())
            .ok()?;
        self.frame_at_position(self.event_positions[index].1)
    }
}

impl ScoreClock {
    fn note_range(&self, frame: u64, include_attacks: bool) -> Range<usize> {
        let started = self
            .notes
            .partition_point(|span| span.start < frame || (include_attacks && span.start == frame));
        let first = self.notes[..started].partition_point(|span| span.latest_end <= frame);
        first..started
    }

    fn sounding_notes(&self, frame: u64) -> SoundingNotes<'_> {
        SoundingNotes {
            notes: &self.notes[self.note_range(frame, true)],
            frame,
        }
    }

    fn frame_at_slot(&self, slot: u64) -> u64 {
        let index = self.tempos.partition_point(|tempo| tempo.slot <= slot);
        let tempo = self.tempos[index - 1];
        frame_at_time(tempo.elapsed_at(slot), self.sample_rate).expect("checked score frame range")
    }

    pub(crate) fn position(&self, frame: u64) -> Option<PlaybackPosition> {
        let last_slot = self.end_slot.checked_sub(1)?;
        let slots_per_measure = u64::from(SLOTS_PER_MEASURE);
        let frame = frame.min(self.end_frame);
        // Find the latest slot whose quantized boundary has been reached.
        let (mut low, mut high) = (0, last_slot + 1);
        while high - low > 1 {
            let middle = low + (high - low) / 2;
            if self.frame_at_slot(middle) <= frame {
                low = middle;
            } else {
                high = middle;
            }
        }
        let elapsed = frame - self.frame_at_slot(low);
        let duration = self.frame_at_slot(low + 1) - self.frame_at_slot(low);
        let fraction = if duration == 0 {
            1.0
        } else {
            elapsed as f64 / duration as f64
        };
        Some(PlaybackPosition {
            measure: (low / slots_per_measure) as usize,
            slot: (low % slots_per_measure) as f32 + fraction as f32,
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct TempoSegment {
    slot: u64,
    elapsed: u128,
    tempo: NonZeroU32,
}

impl TempoSegment {
    fn elapsed_at(self, slot: u64) -> u128 {
        self.elapsed + u128::from(slot - self.slot) * u128::from(self.tempo.get())
    }
}

fn frame_at_time(elapsed: u128, sample_rate: NonZeroU32) -> Result<u64, TimelineError> {
    let numerator = elapsed * u128::from(sample_rate.get());
    let denominator = MICROS_PER_SECOND * u128::from(SLOTS_PER_BEAT);
    u64::try_from(numerator / denominator).map_err(|_| TimelineError::FrameOverflow)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TimelineError {
    TempoOutsideScore(ScorePosition),
    DuplicateTempo(ScorePosition),
    NoteCrossesBarline(ScorePosition),
    PitchOutsideMidiRange {
        position: ScorePosition,
        pitch: Pitch,
    },
    FrameOverflow,
}

impl fmt::Display for TimelineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TempoOutsideScore(position) => {
                write!(f, "Tempo position {position:?} is outside the score.")
            }
            Self::DuplicateTempo(position) => {
                write!(f, "Multiple tempo changes at {position:?}.")
            }
            Self::NoteCrossesBarline(position) => {
                write!(f, "The note at {position:?} crosses its barline.")
            }
            Self::PitchOutsideMidiRange { position, pitch } => {
                write!(
                    f,
                    "Pitch {pitch} at {position:?} is outside the MIDI key range."
                )
            }
            Self::FrameOverflow => f.write_str("The score exceeds the playback frame range."),
        }
    }
}

impl std::error::Error for TimelineError {}

#[derive(Debug)]
pub struct Timeline {
    #[cfg(target_os = "macos")]
    instruments: Vec<Instrument>,
    events: Vec<TimelineEvent>,
    end_slot: u64,
    event_positions: Vec<(EventId, ScorePosition)>,
}

impl Timeline {
    /// Interpret the current score in written order. Tempo changes may be
    /// supplied in any order, with 120 BPM at the start unless overridden.
    pub fn from_score(score: &Score, tempos: &[TempoChange]) -> Result<Self, TimelineError> {
        let mut tempos = tempos.to_vec();
        tempos.sort_by_key(|change| (change.position.measure, change.position.slot));

        let mut events = Vec::new();
        let mut previous = None;
        for change in tempos {
            let position = change.position;
            if position.measure >= score.measure_count() || position.slot >= SLOTS_PER_MEASURE {
                return Err(TimelineError::TempoOutsideScore(position));
            }
            if previous == Some(position) {
                return Err(TimelineError::DuplicateTempo(position));
            }
            events.push(TimelineEvent {
                slot: absolute_slot(position),
                event: PlaybackEvent::Tempo(change.micros_per_quarter),
            });
            previous = Some(position);
        }
        if events.first().is_none_or(|event| event.slot != 0) {
            events.push(TimelineEvent {
                slot: 0,
                event: PlaybackEvent::Tempo(DEFAULT_TEMPO),
            });
        }

        let mut event_positions = Vec::new();
        for (track_index, track) in score.tracks.iter().enumerate() {
            let mut dynamic = None;
            for (measure, contents) in track.measures.iter().enumerate() {
                let mut markings = contents.dynamics.iter().peekable();
                for event in &contents.events {
                    while let Some((_, &marking)) =
                        markings.next_if(|&(&slot, _)| slot <= event.start_slot)
                    {
                        dynamic = Some(marking);
                    }
                    let position = ScorePosition {
                        measure,
                        slot: event.start_slot,
                    };
                    event_positions.push((event.id, position));
                    let EventKind::Note(pitch) = event.kind else {
                        continue;
                    };
                    let duration = event.duration.slots();
                    if u16::from(position.slot) + u16::from(duration) > u16::from(SLOTS_PER_MEASURE)
                    {
                        return Err(TimelineError::NoteCrossesBarline(position));
                    }
                    let midi_key = midi_key(pitch)
                        .ok_or(TimelineError::PitchOutsideMidiRange { position, pitch })?;
                    let note = PlaybackNote {
                        event_id: event.id,
                        position,
                        midi_key,
                        track: track_index,
                        dynamic,
                    };
                    let slot = absolute_slot(position);
                    events.extend([
                        TimelineEvent {
                            slot,
                            event: PlaybackEvent::NoteOn(note),
                        },
                        TimelineEvent {
                            slot: slot + u64::from(duration),
                            event: PlaybackEvent::NoteOff(note),
                        },
                    ]);
                }
                if let Some((_, &marking)) = markings.last() {
                    dynamic = Some(marking);
                }
            }
        }
        events.sort_by_key(|event| (event.slot, event.event.order()));
        event_positions.sort_unstable_by_key(|(id, _)| id.raw());

        Ok(Self {
            #[cfg(target_os = "macos")]
            instruments: score
                .tracks
                .iter()
                .map(|track| track.instrument.clone())
                .collect(),
            events,
            end_slot: score.measure_count() as u64 * u64::from(SLOTS_PER_MEASURE),
            event_positions,
        })
    }

    pub fn events(&self) -> &[TimelineEvent] {
        &self.events
    }

    /// Schedule at the preceding whole frame, keeping fractional time through
    /// every tempo segment so rounding cannot accumulate.
    pub fn at_sample_rate(&self, sample_rate: NonZeroU32) -> Result<FrameTimeline, TimelineError> {
        let mut segment = TempoSegment {
            slot: 0,
            elapsed: 0,
            tempo: DEFAULT_TEMPO,
        };
        let mut tempos = Vec::new();
        let mut events = Vec::with_capacity(self.events.len());
        for event in &self.events {
            let elapsed = segment.elapsed_at(event.slot);
            events.push(FrameEvent {
                frame: frame_at_time(elapsed, sample_rate)?,
                event: event.event,
            });
            if let PlaybackEvent::Tempo(tempo) = event.event {
                segment = TempoSegment {
                    slot: event.slot,
                    elapsed,
                    tempo,
                };
                tempos.push(segment);
            }
        }
        Ok(FrameTimeline {
            clock: ScoreClock {
                sample_rate,
                end_frame: frame_at_time(segment.elapsed_at(self.end_slot), sample_rate)?,
                end_slot: self.end_slot,
                tempos,
                notes: note_spans(&events),
            },
            events,
            event_positions: self.event_positions.clone(),
        })
    }
}

fn absolute_slot(position: ScorePosition) -> u64 {
    position.measure as u64 * u64::from(SLOTS_PER_MEASURE) + u64::from(position.slot)
}

pub fn midi_key(pitch: Pitch) -> Option<u8> {
    let (letter, octave) = pitch.written();
    let semitone = match letter {
        'C' => 0,
        'D' => 2,
        'E' => 4,
        'F' => 5,
        'G' => 7,
        'A' => 9,
        'B' => 11,
        _ => unreachable!("Pitch::written returns C through B"),
    };
    let alteration = match pitch.accidental {
        Accidental::Flat => -1,
        Accidental::Natural => 0,
        Accidental::Sharp => 1,
    };
    let key = 12 * (i32::from(octave) + 1) + semitone + alteration;
    (0..=127).contains(&key).then_some(key as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::score::{Duration, Measure, ScoreEvent};

    fn position(measure: usize, slot: u8) -> ScorePosition {
        ScorePosition { measure, slot }
    }

    fn tempo(measure: usize, slot: u8, micros_per_quarter: u32) -> TempoChange {
        TempoChange {
            position: position(measure, slot),
            micros_per_quarter: NonZeroU32::new(micros_per_quarter).unwrap(),
        }
    }

    #[test]
    fn rests_gaps_and_empty_measures_preserve_score_time() {
        let note = ScoreEvent {
            id: EventId::from_raw(1),
            kind: EventKind::Note(Pitch::E4.with_accidental(Accidental::Flat)),
            start_slot: 3,
            duration: Duration::Eighth,
        };
        let score = Score::from_saved_measures(
            vec![
                Measure {
                    events: vec![
                        ScoreEvent {
                            id: EventId::from_raw(0),
                            kind: EventKind::Rest,
                            start_slot: 0,
                            duration: Duration::Quarter,
                        },
                        note,
                    ],
                    ..Measure::default()
                },
                Measure::default(),
            ],
            2,
        )
        .unwrap();
        let performance = Timeline::from_score(&score, &[]).unwrap();
        let source = PlaybackNote {
            track: 0,
            event_id: note.id,
            position: position(0, 3),
            midi_key: 63,
            dynamic: None,
        };
        assert_eq!(
            performance.events(),
            &[
                TimelineEvent {
                    slot: 0,
                    event: PlaybackEvent::Tempo(DEFAULT_TEMPO)
                },
                TimelineEvent {
                    slot: 3,
                    event: PlaybackEvent::NoteOn(source)
                },
                TimelineEvent {
                    slot: 4,
                    event: PlaybackEvent::NoteOff(source)
                },
            ]
        );
        let frames = performance
            .at_sample_rate(NonZeroU32::new(48_000).unwrap())
            .unwrap();
        assert_eq!(frames.events[1].frame, 36_000);
        assert_eq!(frames.events[2].frame, 48_000);
        assert_eq!(frames.end_frame(), 192_000);
    }

    #[test]
    fn tempo_changes_during_a_note_preserve_fractional_frames_at_both_sample_rates() {
        let score = Score::from_saved_measures(
            vec![
                Measure {
                    events: vec![ScoreEvent {
                        id: EventId::from_raw(0),
                        kind: EventKind::Note(Pitch::E4),
                        start_slot: 1,
                        duration: Duration::Half,
                    }],
                    ..Measure::default()
                },
                Measure::default(),
            ],
            1,
        )
        .unwrap();
        let performance =
            Timeline::from_score(&score, &[tempo(0, 4, 333_333), tempo(0, 2, 750_001)]).unwrap();
        for (rate, offsets, next_measure, end_frame) in [
            (44_100, [0, 11_025, 22_050, 55_125, 62_475], 84_525, 143_324),
            (48_000, [0, 12_000, 24_000, 60_000, 68_000], 92_000, 155_999),
        ] {
            let frames = performance
                .at_sample_rate(NonZeroU32::new(rate).unwrap())
                .unwrap();
            assert_eq!(
                frames
                    .events
                    .iter()
                    .map(|event| event.frame)
                    .collect::<Vec<_>>(),
                offsets
            );
            assert_eq!(frames.end_frame(), end_frame);
            assert_eq!(frames.frame_at_position(position(0, 5)), Some(offsets[4]));
            assert_eq!(
                frames.frame_for_event(EventId::from_raw(0)),
                Some(offsets[1])
            );
            assert_eq!(frames.frame_at_position(position(1, 0)), Some(next_measure));
            let from = frames.frame_at_position(position(0, 5)).unwrap();
            let to = frames.frame_at_position(position(0, 6)).unwrap();
            let between = frames.clock().position(from.midpoint(to)).unwrap();
            assert_eq!(between.measure, 0);
            assert!((between.slot - 5.5).abs() < 0.001);
            assert_eq!(
                frames.clock().position(next_measure),
                Some(PlaybackPosition {
                    measure: 1,
                    slot: 0.0
                })
            );
            assert_eq!(
                frames.clock().position(end_frame),
                Some(PlaybackPosition {
                    measure: 1,
                    slot: 8.0
                })
            );
        }
    }

    #[test]
    fn tempo_and_note_off_precede_the_next_attack_at_the_barline() {
        let mut score = Score::example();
        score.tracks[0].measures[1].events[0].kind = score.tracks[0].measures[0].events[3].kind;
        let initial = tempo(0, 0, 400_000);
        let changed = tempo(1, 0, 600_000);
        let timeline = Timeline::from_score(&score, &[initial, changed]).unwrap();
        assert_eq!(
            timeline.events()[0].event,
            PlaybackEvent::Tempo(initial.micros_per_quarter)
        );
        let barline: Vec<_> = timeline
            .events()
            .iter()
            .filter(|event| event.slot == 8)
            .map(|event| event.event)
            .collect();
        assert!(matches!(
            barline.as_slice(),
            [PlaybackEvent::Tempo(tempo), PlaybackEvent::NoteOff(off), PlaybackEvent::NoteOn(on)]
                if *tempo == changed.micros_per_quarter
                    && off.position == position(0, 6)
                    && on.position == position(1, 0)
                    && off.midi_key == on.midi_key
                    && off.event_id != on.event_id
        ));
    }

    #[test]
    fn pitch_spelling_is_retained_while_enharmonics_share_a_midi_key() {
        let pitch =
            |letter, octave, accidental| Pitch::from_written(letter, octave, accidental).unwrap();
        let c_sharp = pitch(b'C', 4, Accidental::Sharp);
        let d_flat = pitch(b'D', 4, Accidental::Flat);
        assert_ne!(c_sharp, d_flat);
        assert_eq!(midi_key(c_sharp), Some(61));
        assert_eq!(midi_key(d_flat), Some(61));
        assert_eq!(midi_key(pitch(b'C', 4, Accidental::Natural)), Some(60));
        assert_eq!(midi_key(pitch(b'A', 4, Accidental::Natural)), Some(69));
        assert_eq!(midi_key(pitch(b'C', 4, Accidental::Flat)), Some(59));
        assert_eq!(midi_key(pitch(b'C', -1, Accidental::Natural)), Some(0));
        assert_eq!(midi_key(pitch(b'G', 9, Accidental::Natural)), Some(127));
        assert_eq!(midi_key(pitch(b'G', 9, Accidental::Sharp)), None);
    }

    #[test]
    fn invalid_tempo_positions_and_unplayable_pitches_report_the_score_location() {
        let mut score = Score::example();
        assert_eq!(
            Timeline::from_score(&score, &[tempo(2, 0, 500_000)]).unwrap_err(),
            TimelineError::TempoOutsideScore(position(2, 0))
        );
        assert_eq!(
            Timeline::from_score(&score, &[tempo(0, 8, 500_000)]).unwrap_err(),
            TimelineError::TempoOutsideScore(position(0, 8))
        );
        assert_eq!(
            Timeline::from_score(&score, &[tempo(0, 0, 500_000), tempo(0, 0, 400_000)])
                .unwrap_err(),
            TimelineError::DuplicateTempo(position(0, 0))
        );
        let pitch = Pitch::from_written(b'C', -2, Accidental::Natural).unwrap();
        score.tracks[0].measures[0].events[0].kind = EventKind::Note(pitch);
        assert_eq!(
            Timeline::from_score(&score, &[]).unwrap_err(),
            TimelineError::PitchOutsideMidiRange {
                position: position(0, 0),
                pitch
            }
        );
    }

    #[test]
    fn a_note_past_the_final_barline_is_rejected_before_scheduling() {
        let mut score = Score::example();
        score.tracks[0].measures[1].events[1].start_slot = 7;
        assert_eq!(
            Timeline::from_score(&score, &[]).unwrap_err(),
            TimelineError::NoteCrossesBarline(position(1, 7))
        );
    }
}
