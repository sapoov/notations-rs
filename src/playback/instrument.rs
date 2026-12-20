//! Render the built-in instrument to mono PCM without opening an audio device.

use std::f64::consts::{PI, TAU};
use std::num::{NonZeroU16, NonZeroU32};

use super::{FrameTimeline, PlaybackEvent, PlaybackNote};

const ATTACK_MS: u64 = 8;
const RELEASE_MS: u64 = 40;
const AUDITION_HOLD_MS: u64 = 180;
const VOICE_GAIN: f64 = 0.2;
const DEFAULT_VELOCITY: u8 = 95;

struct EnvelopeFrames {
    attack: u32,
    release: u32,
}

fn frames_at_rate(rate: u32, millis: u64) -> u32 {
    (u64::from(rate) * millis).div_ceil(1_000) as u32
}

impl EnvelopeFrames {
    fn new(rate: u32) -> Self {
        Self {
            attack: frames_at_rate(rate, ATTACK_MS),
            release: frames_at_rate(rate, RELEASE_MS),
        }
    }
}

fn phase_steps(rate: u32) -> [f64; 128] {
    std::array::from_fn(|key| {
        let frequency = 440.0 * 2.0_f64.powf((key as f64 - 69.0) / 12.0);
        TAU * frequency / f64::from(rate)
    })
}

enum Envelope {
    Held { age: u32 },
    Releasing { level: f64, remaining: u32 },
}

impl Envelope {
    fn level(&self, lengths: &EnvelopeFrames) -> f64 {
        match *self {
            Self::Held { age } => f64::from(age) / f64::from(lengths.attack),
            Self::Releasing { level, remaining } => {
                level * f64::from(remaining) / f64::from(lengths.release)
            }
        }
    }

    /// Returns whether there are frames left to play.
    fn advance(&mut self, lengths: &EnvelopeFrames) -> bool {
        match self {
            Self::Held { age } => {
                *age = (*age + 1).min(lengths.attack);
                true
            }
            Self::Releasing { remaining, .. } => {
                *remaining -= 1;
                *remaining != 0
            }
        }
    }

    fn release(&mut self, lengths: &EnvelopeFrames) -> bool {
        if matches!(self, Self::Releasing { .. }) {
            return true;
        }
        let level = self.level(lengths);
        if level == 0.0 {
            return false;
        }
        *self = Self::Releasing {
            level,
            remaining: lengths.release,
        };
        true
    }
}

struct Voice {
    note: PlaybackNote,
    oscillator: Oscillator,
}

struct Oscillator {
    phase: f64,
    phase_step: f64,
    envelope: Envelope,
}

impl Oscillator {
    fn new(phase_step: f64) -> Self {
        Self {
            phase: 0.0,
            phase_step,
            envelope: Envelope::Held { age: 0 },
        }
    }

    fn sample(&mut self, lengths: &EnvelopeFrames) -> f64 {
        let sample = self.phase.sin() * self.envelope.level(lengths);
        self.phase += self.phase_step;
        if self.phase >= TAU {
            self.phase -= TAU;
        }
        sample
    }
}

fn mix_voices(voices: &mut Vec<Voice>, lengths: &EnvelopeFrames) -> f64 {
    let mut mix = 0.0;
    voices.retain_mut(|voice| {
        let gain = voice.note.dynamic.map_or(1.0, |dynamic| {
            f64::from(dynamic.velocity()) / f64::from(DEFAULT_VELOCITY)
        });
        mix += gain * voice.oscillator.sample(lengths);
        voice.oscillator.envelope.advance(lengths)
    });
    mix
}

/// The editor's short pitch preview shares the instrument and uses fixed
/// storage so retriggering can give the previous voice a release in the callback.
pub(super) struct Audition {
    channels: usize,
    lengths: EnvelopeFrames,
    phase_steps: [f64; 128],
    hold_frames: u32,
    held: Option<(Oscillator, u32)>,
    releasing: Option<Oscillator>,
}

impl Audition {
    pub(super) fn new(rate: NonZeroU32, channels: NonZeroU16) -> Self {
        let rate = rate.get();
        Self {
            channels: usize::from(channels.get()),
            lengths: EnvelopeFrames::new(rate),
            phase_steps: phase_steps(rate),
            hold_frames: frames_at_rate(rate, AUDITION_HOLD_MS),
            held: None,
            releasing: None,
        }
    }

    pub(super) fn start(&mut self, key: u8) {
        if let Some(&step) = self
            .phase_steps
            .get(usize::from(key))
            .filter(|&&step| step < PI)
        {
            self.release();
            self.held = Some((Oscillator::new(step), self.hold_frames));
        }
    }

    pub(super) fn release(&mut self) {
        if let Some((mut voice, _)) = self.held.take()
            && voice.envelope.release(&self.lengths)
        {
            self.releasing = Some(voice);
        }
    }

    pub(super) fn active(&self) -> bool {
        self.held.is_some() || self.releasing.is_some()
    }

    pub(super) fn mix_into(&mut self, output: &mut [f32]) -> usize {
        for (index, frame) in output.chunks_exact_mut(self.channels).enumerate() {
            if !self.active() {
                return index;
            }
            let mut mix = 0.0;
            if let Some(voice) = &mut self.releasing {
                mix += voice.sample(&self.lengths);
                if !voice.envelope.advance(&self.lengths) {
                    self.releasing = None;
                }
            }
            if let Some((voice, remaining)) = &mut self.held {
                mix += voice.sample(&self.lengths);
                voice.envelope.advance(&self.lengths);
                *remaining -= 1;
                if *remaining == 0 {
                    self.release();
                }
            }
            for sample in frame.iter_mut().take(2) {
                *sample = (*sample + (mix * VOICE_GAIN) as f32).clamp(-1.0, 1.0);
            }
        }
        output.len() / self.channels
    }
}

#[derive(Default)]
struct Recordings {
    rendered: Vec<bool>,
    samples: Vec<f32>,
    stopped: bool,
    last_sample: f32,
    release: Option<(f32, u32)>,
}

impl Recordings {
    #[cfg(target_os = "macos")]
    fn prepare(
        &mut self,
        timeline: &FrameTimeline,
        instruments: &[crate::score::Instrument],
        render_track: &mut super::TrackRender<'_>,
    ) -> Vec<String> {
        use super::vst3_host::installed_bundles;
        use crate::score::Instrument;

        if instruments
            .iter()
            .all(|instrument| *instrument == Instrument::BuiltIn)
        {
            return Vec::new();
        }
        let installed = installed_bundles();
        let mut warnings = Vec::new();
        self.rendered.resize(instruments.len(), false);
        for (track, instrument) in instruments.iter().enumerate() {
            let Instrument::Vst3(path) = instrument else {
                continue;
            };
            let result = if installed.contains(path) {
                render_track(path, timeline, track).and_then(|samples| self.add(samples))
            } else {
                Err("The VST3 bundle is missing from the installed plug-ins.")
            };
            match result {
                Ok(()) => self.rendered[track] = true,
                Err(error) => warnings.push(format!(
                    "Track {} uses the built-in sound. {error}",
                    track + 1
                )),
            }
        }
        warnings
    }

    #[cfg(target_os = "macos")]
    fn add(&mut self, samples: Vec<f32>) -> Result<(), &'static str> {
        if self.samples.is_empty() {
            self.samples = samples;
            return Ok(());
        }
        if let Some(additional) = samples.len().checked_sub(self.samples.len()) {
            self.samples
                .try_reserve(additional)
                .map_err(|_| "Not enough memory to mix this track.")?;
            self.samples.resize(samples.len(), 0.0);
        }
        for (destination, sample) in self.samples.iter_mut().zip(samples) {
            *destination += sample;
        }
        Ok(())
    }

    fn release(&mut self, frames: u32) {
        let sample = std::mem::take(&mut self.last_sample);
        if sample != 0.0 {
            self.release = Some((sample, frames));
        }
    }

    fn sample(&mut self, frame: u128, frames: u32) -> f32 {
        self.last_sample = if self.stopped {
            0.0
        } else {
            usize::try_from(frame)
                .ok()
                .and_then(|frame| self.samples.get(frame))
                .copied()
                .unwrap_or_default()
        };
        let mut sample = self.last_sample;
        if let Some((level, remaining)) = &mut self.release {
            sample += *level * (*remaining as f32 / frames as f32);
            *remaining -= 1;
            if *remaining == 0 {
                self.release = None;
            }
        }
        sample
    }

    fn finished(&self, frame: u128) -> bool {
        self.release.is_none() && (self.stopped || frame >= self.samples.len() as u128)
    }
}

/// Stateful renderer for one performance. Its output is independent of how
/// the caller splits the output buffer. Frequencies at or above half the
/// sample rate are silent.
pub struct OfflineRenderer {
    timeline: FrameTimeline,
    frame: u128,
    end_frame: u128,
    next_event: usize,
    lengths: EnvelopeFrames,
    phase_steps: [f64; 128],
    voices: Vec<Voice>,
    seek_tail: Vec<Voice>,
    recordings: Recordings,
}

impl OfflineRenderer {
    pub fn new(timeline: FrameTimeline) -> Self {
        let rate = timeline.sample_rate().get();
        let attacks = timeline.clock().notes.len();
        Self {
            end_frame: u128::from(timeline.end_frame()),
            timeline,
            frame: 0,
            next_event: 0,
            lengths: EnvelopeFrames::new(rate),
            phase_steps: phase_steps(rate),
            voices: Vec::with_capacity(attacks),
            seek_tail: Vec::with_capacity(attacks),
            recordings: Recordings::default(),
        }
    }

    /// Fill a mono buffer with samples in [-1, 1]. Return the number of frames
    /// through the score's end and any remaining release tails. The rest of the
    /// buffer is set to silence.
    pub fn render(&mut self, output: &mut [f32]) -> usize {
        for (index, sample) in output.iter_mut().enumerate() {
            self.apply_frame_events();
            if self.is_finished() {
                output[index..].fill(0.0);
                return index;
            }

            let mix = mix_voices(&mut self.voices, &self.lengths)
                + mix_voices(&mut self.seek_tail, &self.lengths);
            let recorded = f64::from(self.recordings.sample(self.frame, self.lengths.release));
            *sample = (mix * VOICE_GAIN + recorded).clamp(-1.0, 1.0) as f32;
            self.frame += 1;
        }
        output.len()
    }

    #[cfg(target_os = "macos")]
    pub(super) fn prepare_instruments(
        &mut self,
        instruments: &[crate::score::Instrument],
        render_track: &mut super::TrackRender<'_>,
    ) -> Vec<String> {
        self.recordings
            .prepare(&self.timeline, instruments, render_track)
    }

    pub(super) fn position(&self) -> u64 {
        // The score position stays at the boundary while its release tail plays.
        self.frame.min(self.end_frame) as u64
    }

    pub(super) fn timeline(&self) -> &FrameTimeline {
        &self.timeline
    }

    pub(super) fn is_finished(&self) -> bool {
        self.frame >= self.end_frame
            && self.voices.is_empty()
            && self.seek_tail.is_empty()
            && self.recordings.finished(self.frame)
    }

    pub(super) fn rewind(&mut self) {
        self.recordings.stopped = false;
        self.recordings.last_sample = 0.0;
        self.recordings.release = None;
        self.frame = 0;
        self.end_frame = u128::from(self.timeline.end_frame());
        self.next_event = 0;
        self.voices.clear();
        self.seek_tail.clear();
    }

    pub(super) fn seek(&mut self, frame: u64, audible: bool) {
        self.recordings.stopped = false;
        if audible {
            self.recordings.release(self.lengths.release);
        } else {
            self.recordings.last_sample = 0.0;
            self.recordings.release = None;
        }
        if audible {
            self.voices
                .retain_mut(|voice| voice.oscillator.envelope.release(&self.lengths));
            if !self.voices.is_empty() {
                // Keep one outgoing set of voices even during repeated scrubbing.
                self.seek_tail.clear();
                std::mem::swap(&mut self.voices, &mut self.seek_tail);
            }
        } else {
            self.voices.clear();
            self.seek_tail.clear();
        }

        let frame = frame.min(self.timeline.end_frame());
        self.frame = u128::from(frame);
        self.end_frame = u128::from(self.timeline.end_frame());
        self.next_event = self
            .timeline
            .events()
            .partition_point(|event| event.frame < frame);

        // A note at the exact destination is handled by the normal event loop.
        for index in self.timeline.clock().note_range(frame, false) {
            let span = &self.timeline.clock().notes[index];
            if span.end > frame {
                self.attack(span.note);
            }
        }
    }

    pub(super) fn release_all(&mut self) {
        self.recordings.stopped = true;
        self.recordings.release(self.lengths.release);
        self.end_frame = self.end_frame.min(self.frame);
        self.next_event = self.timeline.events().len();
        self.voices
            .retain_mut(|voice| voice.oscillator.envelope.release(&self.lengths));
    }

    pub(super) fn inherit_release_tail(&mut self, outgoing: &mut Self) {
        // The new performance advances while both outgoing sets finish releasing.
        self.seek_tail.append(&mut outgoing.voices);
        self.seek_tail.append(&mut outgoing.seek_tail);
        if outgoing.recordings.release.is_some() {
            self.recordings.release = outgoing.recordings.release.take();
        }
    }

    fn apply_frame_events(&mut self) {
        while let Some(event) = self.timeline.events().get(self.next_event).copied() {
            if u128::from(event.frame) != self.frame {
                break;
            }
            self.next_event += 1;
            match event.event {
                PlaybackEvent::NoteOn(note) => self.attack(note),
                PlaybackEvent::NoteOff(note) => self.release(note),
                PlaybackEvent::Tempo(_) => {}
            }
        }
    }

    fn attack(&mut self, note: PlaybackNote) {
        if self.recordings.rendered.get(note.track) == Some(&true) {
            return;
        }
        let phase_step = self.phase_steps[usize::from(note.midi_key)];
        if phase_step < PI {
            self.voices.push(Voice {
                note,
                oscillator: Oscillator::new(phase_step),
            });
        }
    }

    fn release(&mut self, note: PlaybackNote) {
        let Some(index) = self.voices.iter().position(|voice| {
            voice.note == note && matches!(voice.oscillator.envelope, Envelope::Held { .. })
        }) else {
            return;
        };
        if !self.voices[index]
            .oscillator
            .envelope
            .release(&self.lengths)
        {
            // A note whose boundaries quantize to the same frame is silent.
            self.voices.remove(index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::ScorePosition;
    use crate::playback::{FrameEvent, TempoChange, Timeline};
    use crate::score::{Duration, EventId, EventKind, Measure, Pitch, Score, ScoreEvent};

    fn rate(value: u32) -> NonZeroU32 {
        NonZeroU32::new(value).unwrap()
    }

    fn frame_timeline(sample_rate: u32, events: Vec<FrameEvent>, end_frame: u64) -> FrameTimeline {
        FrameTimeline {
            clock: crate::playback::ScoreClock {
                sample_rate: rate(sample_rate),
                end_frame,
                end_slot: 0,
                tempos: Vec::new(),
                notes: crate::playback::note_spans(&events),
            },
            events,
            event_positions: Vec::new(),
        }
    }

    fn scheduled_note(id: u32, key: u8, start: u64, end: u64) -> [FrameEvent; 2] {
        let note = PlaybackNote {
            track: 0,
            event_id: EventId::from_raw(id),
            position: ScorePosition {
                measure: 0,
                slot: 0,
            },
            midi_key: key,
            dynamic: None,
        };
        [
            FrameEvent {
                frame: start,
                event: PlaybackEvent::NoteOn(note),
            },
            FrameEvent {
                frame: end,
                event: PlaybackEvent::NoteOff(note),
            },
        ]
    }

    fn collect(mut renderer: OfflineRenderer, block_size: usize) -> Vec<f32> {
        let mut block = vec![f32::NAN; block_size];
        let mut audio = Vec::new();
        loop {
            let frames = renderer.render(&mut block);
            audio.extend_from_slice(&block[..frames]);
            if frames < block_size {
                assert!(block[frames..].iter().all(|&sample| sample == 0.0));
                return audio;
            }
        }
    }

    #[test]
    fn a4_has_the_expected_waveform_and_releases_from_its_current_attack_level() {
        for sample_rate in [44_100, 48_000] {
            let attack_frames = if sample_rate == 44_100 { 353 } else { 384 };
            let release_frames = if sample_rate == 44_100 { 1764 } else { 1920 };
            let start = 128;
            let end = 256;
            let timeline =
                frame_timeline(sample_rate, scheduled_note(0, 69, start, end).to_vec(), end);
            let audio = collect(OfflineRenderer::new(timeline), 128);
            assert_eq!(audio.len(), (end + release_frames) as usize);
            assert!(audio[..start as usize].iter().all(|&sample| sample == 0.0));
            for (frame, &sample) in audio.iter().enumerate().skip(start as usize) {
                let age = frame as u64 - start;
                let held = end - start;
                let level = if age < held {
                    age as f64 / attack_frames as f64
                } else {
                    held as f64 / attack_frames as f64 * (release_frames - (age - held)) as f64
                        / release_frames as f64
                };
                let expected =
                    (TAU * 440.0 * age as f64 / f64::from(sample_rate)).sin() * level * VOICE_GAIN;
                assert!(
                    (f64::from(sample) - expected).abs() < 1.0e-6,
                    "frame {frame}"
                );
            }
        }
    }

    #[test]
    fn overlapping_instances_of_the_same_key_release_independently() {
        let earlier = scheduled_note(0, 69, 1, 800);
        let later = scheduled_note(1, 69, 127, 2800);
        let render = |events: Vec<_>| {
            collect(
                OfflineRenderer::new(frame_timeline(48_000, events, 5_000)),
                127,
            )
        };
        let solo_earlier = render(earlier.to_vec());
        let solo_later = render(later.to_vec());
        let mixed = render(vec![earlier[0], later[0], earlier[1], later[1]]);
        assert!(mixed[2_730..2_800].iter().any(|sample| sample.abs() > 0.19));
        assert!(mixed[4_720..].iter().all(|&sample| sample == 0.0));
        for (index, ((a, b), mix)) in solo_earlier.iter().zip(&solo_later).zip(&mixed).enumerate() {
            assert!((a + b - mix).abs() < 1.0e-6, "frame {index}");
        }
    }

    #[test]
    fn seek_restarts_overlapping_sustains_and_skips_notes_ending_at_the_destination() {
        let earlier = scheduled_note(0, 69, 20, 3_500);
        let ending = scheduled_note(1, 72, 200, 1_500);
        let later = scheduled_note(2, 69, 300, 2_500);
        let starting = scheduled_note(3, 60, 1_500, 2_100);
        let mut renderer = OfflineRenderer::new(frame_timeline(
            48_000,
            vec![
                earlier[0],
                ending[0],
                later[0],
                ending[1],
                starting[0],
                starting[1],
                later[1],
                earlier[1],
            ],
            5_000,
        ));
        renderer.seek(1_500, false);

        let restarted_early = scheduled_note(0, 69, 0, 2_000);
        let restarted_late = scheduled_note(2, 69, 0, 1_000);
        let at_destination = scheduled_note(3, 60, 0, 600);
        let reference = OfflineRenderer::new(frame_timeline(
            48_000,
            vec![
                restarted_early[0],
                restarted_late[0],
                at_destination[0],
                at_destination[1],
                restarted_late[1],
                restarted_early[1],
            ],
            3_500,
        ));
        assert_eq!(collect(renderer, 127), collect(reference, 512));
    }

    #[test]
    fn rendering_a_score_with_tempo_changes_is_identical_across_block_sizes() {
        let score = Score::from_saved_measures(
            vec![Measure {
                events: vec![
                    ScoreEvent {
                        id: EventId::from_raw(0),
                        start_slot: 0,
                        duration: Duration::Quarter,
                        kind: EventKind::Rest,
                    },
                    ScoreEvent {
                        id: EventId::from_raw(1),
                        start_slot: 3,
                        duration: Duration::Eighth,
                        kind: EventKind::Note(Pitch::E4),
                    },
                    ScoreEvent {
                        id: EventId::from_raw(2),
                        start_slot: 4,
                        duration: Duration::Half,
                        kind: EventKind::Note(Pitch::from_key("A").unwrap()),
                    },
                ],
                ..Measure::default()
            }],
            3,
        )
        .unwrap();
        let change = TempoChange {
            position: ScorePosition {
                measure: 0,
                slot: 3,
            },
            micros_per_quarter: NonZeroU32::new(400_000).unwrap(),
        };
        let timeline = Timeline::from_score(&score, &[change]).unwrap();
        for (sample_rate, onset, end, tail) in [
            (44_100, 33_075, 77_175, 1_764),
            (48_000, 36_000, 84_000, 1_920),
        ] {
            let render = |size| {
                let frames = timeline.at_sample_rate(rate(sample_rate)).unwrap();
                collect(OfflineRenderer::new(frames), size)
            };
            let whole = render(100_000);
            assert_eq!(whole.len(), end + tail);
            assert!(whole[..onset].iter().all(|&sample| sample == 0.0));
            assert!(whole[onset + 1].abs() > 0.0);
            assert!(whole[end..].iter().any(|sample| sample.abs() > 0.0));
            for size in [1, 127, 512, onset] {
                assert_eq!(render(size), whole, "{sample_rate} Hz, block size {size}");
            }
        }
    }

    #[test]
    fn out_of_band_and_zero_frame_notes_do_not_create_audio_or_tails() {
        let zero_length = scheduled_note(0, 60, 0, 0);
        let above_nyquist = scheduled_note(1, 127, 1, 3);
        let timeline = frame_timeline(1_000, [zero_length, above_nyquist].concat(), 3);
        assert_eq!(collect(OfflineRenderer::new(timeline), 4), vec![0.0; 3]);
    }
}
