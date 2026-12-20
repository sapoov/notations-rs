//! Sample-clock playback controls for the built-in instrument.

use std::num::{NonZeroU16, NonZeroU32};

use crate::edit::ScorePosition;
use crate::score::{EventId, Score};

use super::output::AudioOutput;
use super::{FrameTimeline, ScoreClock, TempoChange, Timeline, TimelineError};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransportState {
    Stopped,
    Playing,
    Paused,
    Stopping,
    Finished,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackStart {
    /// A measure start or a particular slot within that measure.
    Position(ScorePosition),
    Event(EventId),
}

impl PlaybackStart {
    fn frame(self, timeline: &FrameTimeline) -> Option<u64> {
        match self {
            Self::Position(position) => timeline.frame_at_position(position),
            Self::Event(event_id) => timeline.frame_for_event(event_id),
        }
    }
}

/// Prepare the transport before playback and apply commands between callbacks.
/// Rendering and commands on a prepared score use no locks or allocation.
pub struct Transport {
    output: AudioOutput,
    state: TransportState,
    score_invalidated: bool,
    pub(super) host_instruments: bool,
    pub(super) instrument_warnings: Vec<String>,
}

impl Transport {
    pub fn new(
        timeline: &Timeline,
        sample_rate: NonZeroU32,
        channels: NonZeroU16,
    ) -> Result<Self, TimelineError> {
        Ok(Self {
            output: AudioOutput::new(timeline, sample_rate, channels)?,
            state: TransportState::Stopped,
            score_invalidated: false,
            host_instruments: false,
            instrument_warnings: Vec::new(),
        })
    }

    pub fn state(&self) -> TransportState {
        self.state
    }

    /// Position in score frames as consumed by the output callback.
    pub fn position(&self) -> u64 {
        self.output.renderer.position()
    }

    pub(super) fn clock(&self) -> &ScoreClock {
        self.output.renderer.timeline().clock()
    }

    /// Whether the next play requires rebuilding from the current score.
    pub fn needs_score(&self) -> bool {
        self.score_invalidated
    }

    /// Notify the transport after a successful score edit. The old score can
    /// finish releasing sounding notes but cannot be resumed or sought.
    pub fn invalidate_score(&mut self) {
        self.stop();
        self.score_invalidated = true;
    }

    /// Prepare the current score and start it, optionally from a selection.
    /// Call on the control side before rendering it. A missing selection
    /// returns false and leaves the transport as it was.
    pub fn play_score(
        &mut self,
        score: &Score,
        tempos: &[TempoChange],
        start: Option<PlaybackStart>,
    ) -> Result<bool, TimelineError> {
        let Some(mut replacement) = Self::prepare_score(
            score,
            tempos,
            start,
            self.output_format(),
            self.host_instruments,
            None,
        )?
        else {
            return Ok(false);
        };
        self.stop();
        replacement
            .output
            .renderer
            .inherit_release_tail(&mut self.output.renderer);
        *self = replacement;
        Ok(true)
    }

    pub(super) fn output_format(&self) -> (NonZeroU32, NonZeroU16) {
        self.output.format()
    }

    pub(super) fn prepare_score(
        score: &Score,
        tempos: &[TempoChange],
        start: Option<PlaybackStart>,
        (sample_rate, channels): (NonZeroU32, NonZeroU16),
        host_instruments: bool,
        _render_track: Option<&mut super::TrackRender<'_>>,
    ) -> Result<Option<Self>, TimelineError> {
        let timeline = Timeline::from_score(score, tempos)?;
        let mut transport = Self::new(&timeline, sample_rate, channels)?;
        transport.host_instruments = host_instruments;
        #[cfg(target_os = "macos")]
        if host_instruments {
            let mut default_renderer = super::vst3_host::render_track;
            let render_track = _render_track.unwrap_or(&mut default_renderer);
            transport.instrument_warnings = transport
                .output
                .renderer
                .prepare_instruments(&timeline.instruments, render_track);
        }
        if let Some(start) = start {
            if !transport.play_from(start) {
                return Ok(None);
            }
        } else {
            transport.play();
        }
        Ok(Some(transport))
    }

    /// Resume from a pause, or restart from the beginning after stopping.
    pub fn play(&mut self) {
        if self.score_invalidated {
            return;
        }
        if matches!(
            self.state,
            TransportState::Stopping | TransportState::Finished
        ) {
            self.output.renderer.rewind();
        }
        self.state = TransportState::Playing;
    }

    pub fn pause(&mut self) {
        if self.state == TransportState::Playing {
            self.state = TransportState::Paused;
        }
    }

    /// Release sounding notes during playback and cancel subsequent attacks.
    /// A paused performance rewinds immediately.
    pub fn stop(&mut self) {
        match self.state {
            TransportState::Playing => {
                self.output.renderer.release_all();
                if self.output.renderer.is_finished() {
                    self.rewind();
                } else {
                    self.state = TransportState::Stopping;
                }
            }
            TransportState::Paused | TransportState::Finished => self.rewind(),
            TransportState::Stopped | TransportState::Stopping => {}
        }
    }

    /// Jump to a score frame, clamped to the score's end. While playing, let
    /// outgoing voices release and give sustained notes at the destination a
    /// fresh attack. While idle, position the transport and wait for play.
    pub fn seek(&mut self, frame: u64) {
        if self.score_invalidated {
            return;
        }
        let playing = self.state == TransportState::Playing;
        self.output.renderer.seek(frame, playing);
        if !playing {
            self.state = TransportState::Paused;
        }
    }

    /// Start at a selected note, rest, or score position. Return false for a
    /// selection outside this score snapshot and leave playback as it was.
    pub fn play_from(&mut self, selection: PlaybackStart) -> bool {
        if self.score_invalidated {
            return false;
        }
        let Some(frame) = selection.frame(self.output.renderer.timeline()) else {
            return false;
        };
        self.seek(frame);
        self.play();
        true
    }

    /// Fill the device buffer and return the number of frames rendered,
    /// including release tails. Idle callbacks fill the buffer with silence.
    pub fn render_interleaved(&mut self, output: &mut [f32]) -> usize {
        if !matches!(
            self.state,
            TransportState::Playing | TransportState::Stopping
        ) {
            output.fill(0.0);
            return 0;
        }

        let rendered = self.output.render_interleaved(output);
        self.finish_render();
        rendered
    }

    pub(super) fn mix_release(&mut self, output: &mut [f32]) -> usize {
        if self.state != TransportState::Stopping {
            return 0;
        }
        let rendered = self.output.mix_release(output);
        self.finish_render();
        rendered
    }

    fn finish_render(&mut self) {
        if self.output.renderer.is_finished() {
            if self.state == TransportState::Stopping {
                self.rewind();
            } else {
                self.state = TransportState::Finished;
            }
        }
    }

    fn rewind(&mut self) {
        self.output.renderer.rewind();
        self.state = TransportState::Stopped;
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use super::*;
    use crate::edit::InsertEvent;
    use crate::score::{Accidental, Duration, EventKind, Measure, Pitch, Score};

    const RATE: NonZeroU32 = NonZeroU32::new(48_000).unwrap();
    const MONO: NonZeroU16 = NonZeroU16::new(1).unwrap();
    const STEREO: NonZeroU16 = NonZeroU16::new(2).unwrap();

    fn performance(score: &Score, micros_per_quarter: u32) -> Timeline {
        let tempo = TempoChange {
            position: ScorePosition {
                measure: 0,
                slot: 0,
            },
            micros_per_quarter: NonZeroU32::new(micros_per_quarter).unwrap(),
        };
        Timeline::from_score(score, &[tempo]).unwrap()
    }

    #[test]
    fn pause_preserves_the_sample_clock_and_resumes_the_same_audio() {
        let timeline = Timeline::from_score(&Score::example(), &[]).unwrap();
        let mut transport = Transport::new(&timeline, RATE, STEREO).unwrap();
        let mut reference = [f32::NAN; 1_600];
        let mut output = AudioOutput::new(&timeline, RATE, STEREO).unwrap();
        assert_eq!(output.render_interleaved(&mut reference), 800);

        let mut buffer = [f32::NAN; 800];
        assert_eq!(transport.render_interleaved(&mut buffer), 0);
        assert!(buffer.iter().all(|&sample| sample == 0.0));
        assert_eq!(transport.state(), TransportState::Stopped);
        transport.play();
        assert_eq!(transport.render_interleaved(&mut buffer), 400);
        assert_eq!(buffer, reference[..800]);
        assert_eq!(transport.position(), 400);

        transport.pause();
        assert_eq!(transport.render_interleaved(&mut buffer), 0);
        assert!(buffer.iter().all(|&sample| sample == 0.0));
        assert_eq!(transport.state(), TransportState::Paused);
        assert_eq!(transport.position(), 400);

        transport.play();
        assert_eq!(transport.render_interleaved(&mut buffer), 400);
        assert_eq!(buffer, reference[800..]);
        assert_eq!(transport.position(), 800);

        transport.pause();
        transport.stop();
        assert_eq!(transport.position(), 0);
        assert_eq!(transport.state(), TransportState::Stopped);
        assert_eq!(transport.render_interleaved(&mut buffer), 0);
        assert!(buffer.iter().all(|&sample| sample == 0.0));
    }

    #[test]
    fn stop_finishes_the_active_release_without_starting_the_next_note() {
        let mut score = Score::example();
        score.tracks[0].measures[0].events[0].kind = EventKind::Note(Pitch::from_key("A").unwrap());
        let timeline = performance(&score, 40_000);
        let mut transport = Transport::new(&timeline, RATE, MONO).unwrap();

        transport.play();
        let mut initial = [0.0; 1_700];
        assert_eq!(transport.render_interleaved(&mut initial), 1_700);
        transport.stop();
        assert_eq!(transport.state(), TransportState::Stopping);
        let mut tail = [f32::NAN; 2_048];
        assert_eq!(transport.render_interleaved(&mut tail[..512]), 512);
        assert_eq!(transport.position(), 1_700);
        transport.stop();
        assert_eq!(transport.render_interleaved(&mut tail[512..]), 1_408);

        // The next attack is scheduled at frame 1920, inside this tail.
        for (offset, sample) in tail[..1_920].iter().enumerate() {
            let frame = (1_700 + offset) as f64;
            let wave = (TAU * 440.0 * frame / f64::from(RATE.get())).sin();
            let expected = 0.2 * wave * (1_920 - offset) as f64 / 1_920.0;
            assert!(
                (f64::from(*sample) - expected).abs() < 1.0e-6,
                "frame {frame}"
            );
        }
        assert!(tail[1_920..].iter().all(|&sample| sample == 0.0));
        assert_eq!(transport.state(), TransportState::Stopped);
        assert_eq!(transport.position(), 0);

        transport.play();
        let mut replay = [f32::NAN; 1_700];
        assert_eq!(transport.render_interleaved(&mut replay), 1_700);
        assert_eq!(replay, initial);
    }

    #[test]
    fn natural_end_includes_the_release_and_replays_from_the_beginning() {
        let timeline = performance(&Score::example(), 20_000);
        let mut transport = Transport::new(&timeline, RATE, MONO).unwrap();
        transport.play();

        let mut audio = vec![f32::NAN; 9_600];
        assert_eq!(transport.render_interleaved(&mut audio), 9_600);
        assert_eq!(transport.position(), 7_680);
        assert_eq!(transport.state(), TransportState::Finished);

        let mut buffer = [f32::NAN; 512];
        assert_eq!(transport.render_interleaved(&mut buffer), 0);
        assert!(buffer.iter().all(|&sample| sample == 0.0));

        transport.play();
        assert_eq!(transport.position(), 0);
        assert_eq!(transport.render_interleaved(&mut buffer), 512);
        assert_eq!(buffer, audio[..512]);
    }

    #[test]
    fn selection_starts_at_notes_rests_and_empty_measures_after_a_tempo_change() {
        let mut score = Score::example();
        score.tracks[0].measures[1].events[0].kind = EventKind::Rest;
        score.tracks[0].measures.push(Measure::default());
        let timeline = Timeline::from_score(
            &score,
            &[TempoChange {
                position: ScorePosition {
                    measure: 1,
                    slot: 0,
                },
                micros_per_quarter: NonZeroU32::new(750_000).unwrap(),
            }],
        )
        .unwrap();
        let mut transport = Transport::new(&timeline, RATE, MONO).unwrap();
        let rest = score.tracks[0].measures[1].events[0].id;
        let note = score.tracks[0].measures[1].events[1].id;
        let mut audio = [f32::NAN; 512];

        assert!(transport.play_from(PlaybackStart::Event(rest)));
        assert_eq!(transport.position(), 96_000);
        assert_eq!(transport.render_interleaved(&mut audio), 512);
        assert!(audio.iter().all(|&sample| sample == 0.0));
        assert!(transport.play_from(PlaybackStart::Event(note)));
        assert_eq!(transport.position(), 168_000);
        assert_eq!(transport.render_interleaved(&mut audio), 512);
        assert!(audio.iter().any(|sample| sample.abs() > 0.1));

        transport.pause();
        assert!(transport.play_from(PlaybackStart::Position(ScorePosition {
            measure: 2,
            slot: 0
        })));
        assert_eq!(transport.position(), 240_000);
        assert!(!transport.play_from(PlaybackStart::Position(ScorePosition {
            measure: 3,
            slot: 0
        })));
        assert!(!transport.play_from(PlaybackStart::Event(EventId::from_raw(99))));
        assert_eq!(transport.state(), TransportState::Playing);
        assert_eq!(transport.position(), 240_000);
        assert_eq!(transport.render_interleaved(&mut audio), 512);
        assert!(audio.iter().all(|&sample| sample == 0.0));
    }

    #[test]
    fn live_seek_releases_outgoing_notes_and_idle_seek_clamps_without_playing() {
        let mut score = Score::example();
        score.tracks[0].measures.push(Measure::default());
        let timeline = performance(&score, 40_000);
        let frames = timeline.at_sample_rate(RATE).unwrap();
        let blank = frames
            .frame_at_position(ScorePosition {
                measure: 2,
                slot: 0,
            })
            .unwrap();
        let mut transport = Transport::new(&timeline, RATE, MONO).unwrap();
        let mut stopping = Transport::new(&timeline, RATE, MONO).unwrap();
        transport.play();
        stopping.play();
        let mut audio = [0.0; 1_700];
        transport.render_interleaved(&mut audio);
        stopping.render_interleaved(&mut audio);
        stopping.stop();

        transport.seek(blank);
        let mut after_seek = [0.0; 2_048];
        transport.render_interleaved(&mut after_seek[..257]);
        transport.seek(blank);
        transport.render_interleaved(&mut after_seek[257..]);
        let mut release = [0.0; 2_048];
        stopping.render_interleaved(&mut release);
        assert_eq!(after_seek, release);
        assert_eq!(transport.position(), blank + 1_791);

        transport.pause();
        transport.seek(u64::MAX);
        assert_eq!(transport.position(), frames.end_frame());
        assert_eq!(transport.state(), TransportState::Paused);
        assert_eq!(transport.render_interleaved(&mut audio), 0);
        assert!(audio.iter().all(|&sample| sample == 0.0));
        transport.play();
        assert_eq!(transport.render_interleaved(&mut audio), 0);
        assert_eq!(transport.state(), TransportState::Finished);
    }

    #[test]
    fn edit_cancels_old_attacks_and_the_rebuilt_score_keeps_the_release_tail() {
        let mut score = Score::example();
        let before = Timeline::from_score(&score, &[]).unwrap();
        let mut edited = Transport::new(&before, RATE, STEREO).unwrap();
        let mut stopping = Transport::new(&before, RATE, STEREO).unwrap();
        let mut before_edit = vec![0.0; 23_500 * 2];
        for transport in [&mut edited, &mut stopping] {
            transport.play();
            assert_eq!(transport.render_interleaved(&mut before_edit), 23_500);
        }

        let edit = InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 0,
            },
            kind: EventKind::Rest,
            duration: Duration::Quarter,
        };
        assert!(edit.apply(&mut score).unwrap().changed());
        edited.invalidate_score();
        assert!(edited.needs_score());
        edited.play();
        edited.seek(0);
        assert!(!edited.play_from(PlaybackStart::Event(
            score.tracks[0].measures[0].events[1].id
        )));
        assert_eq!(edited.state(), TransportState::Stopping);
        assert_eq!(edited.position(), 23_500);

        stopping.stop();
        let mut release = [0.0; 2_048 * 2];
        assert_eq!(stopping.render_interleaved(&mut release), 1_920);
        let mut actual = [0.0; 2_048 * 2];
        assert_eq!(edited.render_interleaved(&mut actual[..512 * 2]), 512);
        assert_eq!(actual[..512 * 2], release[..512 * 2]);

        assert!(edited.play_score(&score, &[], None).unwrap());
        assert!(!edited.needs_score());
        assert_eq!(edited.position(), 0);
        assert_eq!(edited.render_interleaved(&mut actual[512 * 2..]), 1_536);
        // Only the old note's release is audible during the edited opening rest.
        assert_eq!(actual, release);
        assert_eq!(edited.position(), 1_536);

        let mut rendered = vec![0.0; 24_512 * 2];
        let after = Timeline::from_score(&score, &[]).unwrap();
        AudioOutput::new(&after, RATE, STEREO)
            .unwrap()
            .render_interleaved(&mut rendered);
        let mut resumed = vec![0.0; (24_512 - 1_536) * 2];
        edited.render_interleaved(&mut resumed);
        assert_eq!(resumed, rendered[1_536 * 2..]);
        assert!(
            resumed[resumed.len() - 1_024..]
                .iter()
                .any(|sample| sample.abs() > 0.1)
        );
    }

    #[test]
    fn failed_rebuild_cannot_resume_a_stale_score_and_undo_restores_selection_playback() {
        let mut score = Score::example();
        let original = Timeline::from_score(&score, &[]).unwrap();
        let mut transport = Transport::new(&original, RATE, MONO).unwrap();
        transport.play();
        let mut audio = [0.0; 512];
        transport.render_interleaved(&mut audio);
        transport.pause();

        let change = InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 2,
            },
            kind: EventKind::Note(Pitch::from_written(b'C', -2, Accidental::Natural).unwrap()),
            duration: Duration::Quarter,
        }
        .apply(&mut score)
        .unwrap();
        let selection = PlaybackStart::Event(change.event.id);
        transport.invalidate_score();
        assert!(matches!(
            transport.play_score(&score, &[], Some(selection)),
            Err(TimelineError::PitchOutsideMidiRange { .. })
        ));
        assert!(transport.needs_score());
        transport.play();
        assert_eq!(transport.state(), TransportState::Stopped);
        assert_eq!(transport.render_interleaved(&mut audio), 0);
        assert!(audio.iter().all(|&sample| sample == 0.0));

        change.undo(&mut score);
        transport.invalidate_score();
        let missing = PlaybackStart::Event(EventId::from_raw(u32::MAX));
        assert!(!transport.play_score(&score, &[], Some(missing)).unwrap());
        assert!(transport.needs_score());
        assert!(transport.play_score(&score, &[], Some(selection)).unwrap());
        assert_eq!(transport.position(), 24_000);
        assert!(!transport.needs_score());
        assert_eq!(transport.render_interleaved(&mut audio), 512);

        let mut reference = Transport::new(&original, RATE, MONO).unwrap();
        assert!(reference.play_from(selection));
        let mut expected = [0.0; 512];
        reference.render_interleaved(&mut expected);
        assert_eq!(audio, expected);
    }
}
