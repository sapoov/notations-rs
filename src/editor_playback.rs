//! Editor controls shared by speaker playback and the silent preview.

use std::num::{NonZeroU16, NonZeroU32};

use iced::time::{Duration, Instant};
use notations::playback::handoff::{
    PlaybackCallback, PlaybackCommand, PlaybackController, PlaybackVisuals, PositionReport,
    PreparedPlayback, SendError, playback_channel,
};
use notations::playback::transport::{PlaybackStart, Transport, TransportState};
use notations::playback::{PlaybackPosition, Timeline, TimelineError, midi_key};
use notations::score::{Instrument, Pitch, Score};

#[cfg(target_os = "macos")]
use crate::speaker_output::SpeakerOutput;

const SAMPLE_RATE: NonZeroU32 = NonZeroU32::new(48_000).unwrap();
const CHANNELS: NonZeroU16 = NonZeroU16::new(1).unwrap();
const NANOS_PER_SECOND: u128 = 1_000_000_000;
// A hidden or suspended window can miss redraws. Limit catch-up work per frame.
const MAX_FRAME_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PlaybackAction {
    Play,
    Pause,
    Stop,
    PlayFromSelection,
    #[cfg(target_os = "macos")]
    SetOutput(OutputMode),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum OutputMode {
    Silent,
    #[cfg(target_os = "macos")]
    Speakers,
}

enum Output {
    Silent(Box<PlaybackCallback>),
    #[cfg(target_os = "macos")]
    Speakers(SpeakerOutput),
}

pub(crate) struct EditorPlayback {
    controller: PlaybackController,
    output: Output,
    rate: NonZeroU32,
    last_report: PositionReport,
    pending: Option<PreparedPlayback>,
    score_changed: bool,
    invalidate_pending: bool,
    last_tick: Option<Instant>,
    fractional_frame: u128,
}

pub(crate) fn playback_for_score(
    score: &Score,
    rate: NonZeroU32,
    channels: NonZeroU16,
) -> Result<(PlaybackController, PlaybackCallback), TimelineError> {
    let timeline = Timeline::from_score(score, &[])?;
    Ok(playback_channel(Transport::new(&timeline, rate, channels)?))
}

impl EditorPlayback {
    pub fn new(score: &Score, mode: OutputMode) -> Result<Self, String> {
        let (controller, output, rate) = match mode {
            OutputMode::Silent => {
                let (controller, callback) = playback_for_score(score, SAMPLE_RATE, CHANNELS)
                    .map_err(|error| error.to_string())?;
                (controller, Output::Silent(Box::new(callback)), SAMPLE_RATE)
            }
            #[cfg(target_os = "macos")]
            OutputMode::Speakers => {
                let (mut controller, output, rate) = SpeakerOutput::open(score)?;
                controller.enable_vst3();
                (controller, Output::Speakers(output), rate)
            }
        };
        let assigned = score
            .tracks
            .iter()
            .any(|track| track.instrument != Instrument::BuiltIn);
        Ok(Self {
            controller,
            output,
            rate,
            last_report: PositionReport {
                frame: 0,
                state: TransportState::Stopped,
                needs_score: false,
            },
            pending: None,
            score_changed: mode != OutputMode::Silent && assigned,
            invalidate_pending: false,
            last_tick: None,
            fractional_frame: 0,
        })
    }

    pub fn instrument_warnings(&self) -> &[String] {
        if self.score_changed {
            &[]
        } else {
            self.controller.instrument_warnings()
        }
    }

    pub fn report(&self) -> PositionReport {
        self.controller
            .latest_position()
            .unwrap_or(self.last_report)
    }

    pub fn playhead(&self, now: Instant) -> Option<PlaybackPosition> {
        self.visuals(now).map(|visuals| visuals.position)
    }

    pub fn visuals(&self, _now: Instant) -> Option<PlaybackVisuals<'_>> {
        if self.score_changed || self.invalidate_pending {
            return None;
        }
        self.controller.visuals(|_id, frame| match &self.output {
            Output::Silent(_) => frame,
            #[cfg(target_os = "macos")]
            Output::Speakers(output) => output.audible_frame(_id, frame, _now),
        })
    }

    pub fn failed(&self) -> bool {
        match &self.output {
            Output::Silent(_) => false,
            #[cfg(target_os = "macos")]
            Output::Speakers(output) => output.failed(),
        }
    }

    pub fn is_active(&self) -> bool {
        self.pending.is_some()
            || self.invalidate_pending
            || match &self.output {
                Output::Silent(callback) => callback.has_auxiliary_audio(),
                #[cfg(target_os = "macos")]
                Output::Speakers(output) => output.needs_poll(),
            }
            || matches!(
                self.report().state,
                TransportState::Playing | TransportState::Stopping
            )
    }

    #[cfg(any(test, not(target_os = "macos")))]
    pub fn start(&mut self, score: &Score, start: Option<PlaybackStart>) -> Result<(), String> {
        self.start_with_renderer(score, start, None)
    }

    pub fn start_with_renderer(
        &mut self,
        score: &Score,
        start: Option<PlaybackStart>,
        renderer: Option<&mut notations::playback::TrackRender<'_>>,
    ) -> Result<(), String> {
        if renderer.is_some()
            && (start.is_some()
                || matches!(
                    self.report().state,
                    TransportState::Stopped | TransportState::Finished
                ))
        {
            self.score_changed = true;
        }
        self.flush_invalidation()?;
        if self.score_changed {
            let prepared = self
                .controller
                .prepare_score_with_renderer(score, &[], start, renderer)
                .map_err(|error| error.to_string())?
                .ok_or("Choose a playback position inside the score.")?;
            self.pending = None;
            self.submit_prepared(prepared)
        } else {
            let was_playing = self.report().state == TransportState::Playing;
            self.send(start.map_or(PlaybackCommand::Play, PlaybackCommand::PlayFrom))?;
            if !was_playing {
                // A pending audition can keep ticks running during a pause.
                self.reset_clock();
            }
            Ok(())
        }
    }

    pub fn audition(&mut self, pitch: Pitch) -> Result<(), String> {
        let key = midi_key(pitch).ok_or("This pitch is outside the playback range.")?;
        self.flush_invalidation()?;
        self.send(PlaybackCommand::Audition(key))
    }

    pub fn pause(&mut self) -> Result<(), String> {
        self.pending = None;
        self.send(PlaybackCommand::Pause)
    }

    pub fn stop(&mut self) -> Result<(), String> {
        self.pending = None;
        self.send(PlaybackCommand::Stop)
    }

    pub fn invalidate(&mut self) -> Result<(), String> {
        self.pending = None;
        self.score_changed = true;
        self.invalidate_pending = true;
        self.flush_invalidation()
    }

    fn flush_invalidation(&mut self) -> Result<(), String> {
        if self.invalidate_pending {
            self.send(PlaybackCommand::InvalidateScore)?;
            self.invalidate_pending = false;
        }
        Ok(())
    }

    pub fn advance(&mut self, now: Instant) -> Result<(), String> {
        if self.failed() {
            return Err("The audio output stopped. Choose an output in macOS Sound settings and press Play again.".to_owned());
        }
        self.controller.reclaim_retired();
        self.last_report = self.report();
        if !self.is_active() {
            self.reset_clock();
            return Ok(());
        }
        match &mut self.output {
            Output::Silent(callback) => {
                advance_silent(
                    callback,
                    &mut self.last_tick,
                    &mut self.fractional_frame,
                    now,
                );
            }
            #[cfg(target_os = "macos")]
            Output::Speakers(_) => {}
        }
        self.flush_invalidation()?;
        if let Some(prepared) = self.pending.take() {
            self.submit_prepared(prepared)?;
        }
        if !self.is_active() {
            self.reset_clock();
        }
        Ok(())
    }

    pub fn status(&self) -> String {
        let report = self.report();
        let label = match report.state {
            TransportState::Stopped if report.needs_score => return "Score changed".to_owned(),
            TransportState::Stopped => return "Stopped".to_owned(),
            TransportState::Playing => "Playing",
            TransportState::Paused => "Paused",
            TransportState::Stopping => "Stopping",
            TransportState::Finished => "Finished",
        };
        let tenths = u128::from(report.frame) * 10 / u128::from(self.rate.get());
        format!(
            "{label} · {}:{:02}.{}",
            tenths / 600,
            tenths / 10 % 60,
            tenths % 10
        )
    }

    fn submit_prepared(&mut self, prepared: PreparedPlayback) -> Result<(), String> {
        match self.controller.try_play_prepared(prepared) {
            Ok(()) => {
                self.score_changed = false;
                self.apply_pending();
                self.reset_clock();
                Ok(())
            }
            Err((SendError::Full, prepared)) => {
                self.pending = Some(prepared);
                Ok(())
            }
            Err((error, _)) => Err(feedback(error)),
        }
    }

    fn send(&mut self, command: PlaybackCommand) -> Result<(), String> {
        self.controller.try_send(command).map_err(feedback)?;
        self.apply_pending();
        if !self.is_active() {
            self.reset_clock();
        }
        Ok(())
    }

    fn apply_pending(&mut self) {
        match &mut self.output {
            Output::Silent(callback) => {
                callback.render_interleaved(&mut []);
            }
            #[cfg(target_os = "macos")]
            Output::Speakers(output) => output.submitted(),
        }
        self.last_report = self.report();
        self.controller.reclaim_retired();
    }

    fn reset_clock(&mut self) {
        self.last_tick = None;
        self.fractional_frame = 0;
    }
}

fn advance_silent(
    callback: &mut PlaybackCallback,
    last_tick: &mut Option<Instant>,
    fractional_frame: &mut u128,
    now: Instant,
) {
    let Some(previous) = *last_tick else {
        *last_tick = Some(now);
        return;
    };
    if now <= previous {
        return;
    }
    *last_tick = Some(now);
    let elapsed = (now - previous).min(MAX_FRAME_INTERVAL);
    let scaled = elapsed.as_nanos() * u128::from(SAMPLE_RATE.get()) + *fractional_frame;
    *fractional_frame = scaled % NANOS_PER_SECOND;
    let mut remaining = (scaled / NANOS_PER_SECOND) as usize;
    let mut scratch = [0.0; 512];
    while remaining != 0 {
        let frames = remaining.min(scratch.len());
        callback.render_interleaved(&mut scratch[..frames]);
        remaining -= frames;
    }
}

fn feedback(error: SendError) -> String {
    match error {
        SendError::Full => "Playback is busy. Try again.".to_owned(),
        SendError::Disconnected => "The playback preview disconnected.".to_owned(),
        SendError::StalePerformance => "The score changed before playback could start.".to_owned(),
    }
}
