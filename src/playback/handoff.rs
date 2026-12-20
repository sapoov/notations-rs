//! Bounded playback commands and position reports between the editor and output.

use std::fmt;
use std::num::{NonZeroU16, NonZeroU32};
use std::ops::Range;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU8, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Weak};

use crate::edit::ScorePosition;
use crate::score::{EventId, Score};

use super::instrument::Audition;
use super::transport::{PlaybackStart, Transport, TransportState};
use super::{PlaybackPosition, ScoreClock, SoundingNotes, TempoChange, TimelineError};

/// Maximum pending commands from the controller.
pub const COMMAND_CAPACITY: usize = 32;
const _: () = assert!(COMMAND_CAPACITY.is_power_of_two());

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackCommand {
    Play,
    Pause,
    Stop,
    Seek(u64),
    PlayFrom(PlaybackStart),
    InvalidateScore,
    Audition(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendError {
    Full,
    Disconnected,
    StalePerformance,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PositionReport {
    pub frame: u64,
    pub state: TransportState,
    pub needs_score: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct PlaybackVisuals<'a> {
    pub position: PlaybackPosition,
    pub sounding: SoundingNotes<'a>,
}

/// The editor-side handle. Submit commands from one owner.
pub struct PlaybackController {
    shared: Arc<Handoff>,
    format: (NonZeroU32, NonZeroU16),
    revision: u64,
    replacement_in_flight: bool,
    host_instruments: bool,
    instrument_warnings: Vec<String>,
    clock: ScoreClock,
    clock_id: u64,
}

/// A score prepared on the control thread and ready to start in the callback.
pub struct PreparedPlayback {
    transport: Box<Transport>,
    session: Weak<Handoff>,
    revision: u64,
}

impl fmt::Debug for PreparedPlayback {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("PreparedPlayback").finish_non_exhaustive()
    }
}

/// The callback-side handle. Owns the transport and applies commands before
/// rendering each buffer.
pub struct PlaybackCallback {
    shared: Arc<Handoff>,
    transport: Transport,
    outgoing: Option<Box<Transport>>,
    audition: Audition,
    clock_id: u64,
}

pub fn playback_channel(transport: Transport) -> (PlaybackController, PlaybackCallback) {
    let shared = Arc::new(Handoff {
        commands: std::array::from_fn(|_| CommandSlot::default()),
        read: AtomicUsize::new(0),
        written: AtomicUsize::new(0),
        connected: AtomicBool::new(true),
        report: ReportSlot::default(),
        incoming: TransportSlot::default(),
        retired: TransportSlot::default(),
    });
    shared.report.publish(&transport, 0);
    let (rate, channels) = transport.output_format();
    let controller = PlaybackController {
        shared: Arc::clone(&shared),
        format: (rate, channels),
        revision: 0,
        replacement_in_flight: false,
        host_instruments: transport.host_instruments,
        instrument_warnings: transport.instrument_warnings.clone(),
        clock: transport.clock().clone(),
        clock_id: 0,
    };
    (
        controller,
        PlaybackCallback {
            shared,
            transport,
            outgoing: None,
            audition: Audition::new(rate, channels),
            clock_id: 0,
        },
    )
}

impl PlaybackController {
    /// Enqueue a command in order. If the queue is full, the controller can
    /// retry after a callback. The queue never overwrites an accepted command.
    pub fn try_send(&mut self, command: PlaybackCommand) -> Result<(), SendError> {
        let written = self.vacant_cursor()?;
        if command == PlaybackCommand::InvalidateScore {
            self.revision = self.revision.wrapping_add(1);
        }
        self.shared
            .push_at(written, QueuedCommand::Control(command));
        Ok(())
    }

    /// Build the score at the callback's output format. A missing selection
    /// returns None. Call from the control thread.
    pub fn prepare_score(
        &self,
        score: &Score,
        tempos: &[TempoChange],
        start: Option<PlaybackStart>,
    ) -> Result<Option<PreparedPlayback>, TimelineError> {
        self.prepare_score_with_renderer(score, tempos, start, None)
    }

    /// Prepare a score using an existing instrument session when provided.
    pub fn prepare_score_with_renderer(
        &self,
        score: &Score,
        tempos: &[TempoChange],
        start: Option<PlaybackStart>,
        render_track: Option<&mut super::TrackRender<'_>>,
    ) -> Result<Option<PreparedPlayback>, TimelineError> {
        Ok(Transport::prepare_score(
            score,
            tempos,
            start,
            self.format,
            self.host_instruments,
            render_track,
        )?
        .map(|transport| PreparedPlayback {
            transport: Box::new(transport),
            session: Arc::downgrade(&self.shared),
            revision: self.revision,
        }))
    }

    /// Queue a prepared score in command order. A failed send returns the
    /// preparation. Only one replacement may be in flight at a time.
    pub fn try_play_prepared(
        &mut self,
        prepared: PreparedPlayback,
    ) -> Result<(), (SendError, PreparedPlayback)> {
        self.reclaim_retired();
        if prepared.revision != self.revision
            || !ptr::eq(prepared.session.as_ptr(), Arc::as_ptr(&self.shared))
        {
            return Err((SendError::StalePerformance, prepared));
        }
        let written = match self.vacant_cursor() {
            Ok(written) if !self.replacement_in_flight => written,
            Ok(_) => return Err((SendError::Full, prepared)),
            Err(error) => return Err((error, prepared)),
        };
        self.clock = prepared.transport.clock().clone();
        self.instrument_warnings
            .clone_from(&prepared.transport.instrument_warnings);
        self.clock_id = self.clock_id.wrapping_add(1);
        self.shared.incoming.publish(prepared.transport);
        self.replacement_in_flight = true;
        self.shared.push_at(written, QueuedCommand::Replace);
        Ok(())
    }

    pub fn instrument_warnings(&self) -> &[String] {
        &self.instrument_warnings
    }

    #[cfg(target_os = "macos")]
    pub fn enable_vst3(&mut self) {
        self.host_instruments = true;
    }

    /// Free a retired score on the control thread. Poll alongside position updates.
    pub fn reclaim_retired(&mut self) -> bool {
        let retired = if self.shared.connected.load(Ordering::Acquire) {
            self.shared.retired.take()
        } else {
            self.shared
                .retired
                .take()
                .or_else(|| self.shared.incoming.take())
        };
        if retired.is_some() {
            self.replacement_in_flight = false;
            return true;
        }
        false
    }

    fn vacant_cursor(&self) -> Result<usize, SendError> {
        if !self.shared.connected.load(Ordering::Acquire) {
            return Err(SendError::Disconnected);
        }

        let written = self.shared.written.load(Ordering::Relaxed);
        let read = self.shared.read.load(Ordering::Acquire);
        if written.wrapping_sub(read) >= COMMAND_CAPACITY {
            return Err(SendError::Full);
        }

        Ok(written)
    }

    /// Return the latest complete report. A read during publication can
    /// return None, leaving the editor free to poll again on its next tick.
    pub fn latest_position(&self) -> Option<PositionReport> {
        self.shared.report.load().map(|(report, _)| report)
    }

    /// Map a reported or latency-adjusted frame using the active score clock.
    pub fn written_position(
        &self,
        estimate: impl FnOnce(u64, u64) -> u64,
    ) -> Option<PlaybackPosition> {
        self.visuals(estimate).map(|visuals| visuals.position)
    }

    /// Map the playhead and sounding notes from the same estimated frame.
    pub fn visuals(&self, estimate: impl FnOnce(u64, u64) -> u64) -> Option<PlaybackVisuals<'_>> {
        let (report, id) = self.shared.report.load()?;
        if id != self.clock_id
            || report.needs_score
            || !matches!(
                report.state,
                TransportState::Playing | TransportState::Paused
            )
        {
            return None;
        }
        let frame = if report.state == TransportState::Playing {
            estimate(id, report.frame).min(report.frame)
        } else {
            report.frame
        };
        Some(PlaybackVisuals {
            position: self.clock.position(frame)?,
            sounding: if report.state == TransportState::Playing {
                self.clock.sounding_notes(frame)
            } else {
                SoundingNotes::default()
            },
        })
    }
}

impl PlaybackCallback {
    /// Whether a superseded performance still has a release tail to render.
    pub fn has_outgoing_release(&self) -> bool {
        self.outgoing.is_some()
    }

    /// Whether an audition or a superseded performance still has audio to render.
    pub fn has_auxiliary_audio(&self) -> bool {
        self.has_outgoing_release() || self.audition.active()
    }

    /// Apply waiting commands, fill a buffer, and publish the resulting score
    /// position. The callback does no allocation, locking, or waiting.
    pub fn render_interleaved(&mut self, output: &mut [f32]) -> usize {
        self.render_interleaved_timed(output).0
    }

    /// Also return the score-frame range consumed while playing and its clock ID.
    pub fn render_interleaved_timed(
        &mut self,
        output: &mut [f32],
    ) -> (usize, Option<(u64, Range<u64>)>) {
        self.shared.drain(|queued| match queued {
            QueuedCommand::Replace => {
                debug_assert!(self.outgoing.is_none());
                let mut prepared = self.shared.incoming.take().expect("queued performance");
                self.transport.stop();
                std::mem::swap(&mut self.transport, &mut prepared);
                self.outgoing = Some(prepared);
                self.clock_id = self.clock_id.wrapping_add(1);
            }
            QueuedCommand::Control(command) => match command {
                PlaybackCommand::Play => self.transport.play(),
                PlaybackCommand::Pause => self.transport.pause(),
                PlaybackCommand::Stop => {
                    self.transport.stop();
                    self.audition.release();
                }
                PlaybackCommand::Seek(frame) => self.transport.seek(frame),
                PlaybackCommand::PlayFrom(start) => {
                    self.transport.play_from(start);
                }
                PlaybackCommand::InvalidateScore => {
                    self.transport.invalidate_score();
                    self.audition.release();
                }
                PlaybackCommand::Audition(key) => self.audition.start(key),
            },
        });
        let start =
            (self.transport.state() == TransportState::Playing).then(|| self.transport.position());
        let mut rendered = self.transport.render_interleaved(output);
        if let Some(outgoing) = &mut self.outgoing {
            let paused = self.transport.state() == TransportState::Paused;
            if !paused {
                rendered = rendered.max(outgoing.mix_release(output));
            }
            if paused || outgoing.state() != TransportState::Stopping {
                self.retire_outgoing();
            }
        }
        rendered = rendered.max(self.audition.mix_into(output));
        self.shared.report.publish(&self.transport, self.clock_id);
        (
            rendered,
            start.map(|frame| (self.clock_id, frame..self.transport.position())),
        )
    }

    fn retire_outgoing(&mut self) {
        if let Some(outgoing) = self.outgoing.take() {
            self.shared.retired.publish(outgoing);
        }
    }
}

impl Drop for PlaybackCallback {
    fn drop(&mut self) {
        self.retire_outgoing();
        self.shared.connected.store(false, Ordering::Release);
    }
}

struct Handoff {
    commands: [CommandSlot; COMMAND_CAPACITY],
    read: AtomicUsize,
    written: AtomicUsize,
    connected: AtomicBool,
    report: ReportSlot,
    incoming: TransportSlot,
    retired: TransportSlot,
}

impl Handoff {
    fn push_at(&self, written: usize, command: QueuedCommand) {
        self.commands[written % COMMAND_CAPACITY].store(command);
        self.written
            .store(written.wrapping_add(1), Ordering::Release);
    }

    fn drain(&self, mut apply: impl FnMut(QueuedCommand)) {
        let mut read = self.read.load(Ordering::Relaxed);
        // Snapshot the write cursor once. A fast producer cannot lengthen
        // this callback's batch by adding commands while it drains.
        let end = self.written.load(Ordering::Acquire);
        while read != end {
            let command = self.commands[read % COMMAND_CAPACITY].load();
            read = read.wrapping_add(1);
            self.read.store(read, Ordering::Release);
            apply(command);
        }
    }
}

#[derive(Default)]
struct TransportSlot(AtomicPtr<Transport>);

impl TransportSlot {
    fn publish(&self, transport: Box<Transport>) {
        // The one-in-flight protocol gives each producer an empty slot.
        self.0.store(Box::into_raw(transport), Ordering::Release);
    }

    fn take(&self) -> Option<Box<Transport>> {
        let pointer = self.0.swap(ptr::null_mut(), Ordering::Acquire);
        if pointer.is_null() {
            return None;
        }
        // SAFETY: only publish writes a non-null pointer, by transferring
        // ownership with Box::into_raw. The swap takes that pointer once.
        Some(unsafe { Box::from_raw(pointer) })
    }
}

impl Drop for TransportSlot {
    fn drop(&mut self) {
        drop(self.take());
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum QueuedCommand {
    Control(PlaybackCommand),
    Replace,
}

#[derive(Default)]
struct CommandSlot {
    code: AtomicU8,
    argument: AtomicU64,
    score_slot: AtomicU8,
}

impl CommandSlot {
    const PLAY: u8 = 0;
    const PAUSE: u8 = 1;
    const STOP: u8 = 2;
    const SEEK: u8 = 3;
    const POSITION: u8 = 4;
    const EVENT: u8 = 5;
    const INVALIDATE: u8 = 6;
    const REPLACE: u8 = 7;
    const AUDITION: u8 = 8;

    // The queue's cursors publish a complete slot and signal when it can be
    // reused. The fields themselves require no additional ordering.
    fn store(&self, command: QueuedCommand) {
        let (code, argument, score_slot) = match command {
            QueuedCommand::Replace => (Self::REPLACE, 0, 0),
            QueuedCommand::Control(PlaybackCommand::Play) => (Self::PLAY, 0, 0),
            QueuedCommand::Control(PlaybackCommand::Pause) => (Self::PAUSE, 0, 0),
            QueuedCommand::Control(PlaybackCommand::Stop) => (Self::STOP, 0, 0),
            QueuedCommand::Control(PlaybackCommand::Seek(frame)) => (Self::SEEK, frame, 0),
            QueuedCommand::Control(PlaybackCommand::PlayFrom(PlaybackStart::Position(
                position,
            ))) => (Self::POSITION, position.measure as u64, position.slot),
            QueuedCommand::Control(PlaybackCommand::PlayFrom(PlaybackStart::Event(id))) => {
                (Self::EVENT, u64::from(id.raw()), 0)
            }
            QueuedCommand::Control(PlaybackCommand::InvalidateScore) => (Self::INVALIDATE, 0, 0),
            QueuedCommand::Control(PlaybackCommand::Audition(key)) => {
                (Self::AUDITION, u64::from(key), 0)
            }
        };
        self.code.store(code, Ordering::Relaxed);
        self.argument.store(argument, Ordering::Relaxed);
        self.score_slot.store(score_slot, Ordering::Relaxed);
    }

    fn load(&self) -> QueuedCommand {
        let argument = || self.argument.load(Ordering::Relaxed);
        QueuedCommand::Control(match self.code.load(Ordering::Relaxed) {
            Self::PLAY => PlaybackCommand::Play,
            Self::PAUSE => PlaybackCommand::Pause,
            Self::STOP => PlaybackCommand::Stop,
            Self::SEEK => PlaybackCommand::Seek(argument()),
            Self::POSITION => PlaybackCommand::PlayFrom(PlaybackStart::Position(ScorePosition {
                measure: argument() as usize,
                slot: self.score_slot.load(Ordering::Relaxed),
            })),
            Self::EVENT => PlaybackCommand::PlayFrom(PlaybackStart::Event(EventId::from_raw(
                argument() as u32,
            ))),
            Self::AUDITION => PlaybackCommand::Audition(argument() as u8),
            Self::INVALIDATE => PlaybackCommand::InvalidateScore,
            Self::REPLACE => return QueuedCommand::Replace,
            _ => unreachable!("only the command producer can write a slot"),
        })
    }
}

#[derive(Default)]
struct ReportSlot {
    sequence: AtomicU64,
    frame: AtomicU64,
    status: AtomicU8,
    clock_id: AtomicU64,
}

impl ReportSlot {
    const INVALIDATED: u8 = 0x80;

    fn publish(&self, transport: &Transport, clock_id: u64) {
        let mut status = match transport.state() {
            TransportState::Stopped => 0,
            TransportState::Playing => 1,
            TransportState::Paused => 2,
            TransportState::Stopping => 3,
            TransportState::Finished => 4,
        };
        if transport.needs_score() {
            status |= Self::INVALIDATED;
        }

        // A single writer brackets its update with odd and even sequence
        // numbers. Sequential consistency keeps the fields inside the bracket.
        let sequence = self.sequence.load(Ordering::SeqCst);
        self.sequence
            .store(sequence.wrapping_add(1), Ordering::SeqCst);
        self.frame.store(transport.position(), Ordering::SeqCst);
        self.status.store(status, Ordering::SeqCst);
        self.clock_id.store(clock_id, Ordering::SeqCst);
        self.sequence
            .store(sequence.wrapping_add(2), Ordering::SeqCst);
    }

    fn load(&self) -> Option<(PositionReport, u64)> {
        let sequence = self.sequence.load(Ordering::SeqCst);
        if sequence & 1 != 0 {
            return None;
        }
        let frame = self.frame.load(Ordering::SeqCst);
        let status = self.status.load(Ordering::SeqCst);
        let clock_id = self.clock_id.load(Ordering::SeqCst);
        if self.sequence.load(Ordering::SeqCst) != sequence {
            return None;
        }
        let state = match status & !Self::INVALIDATED {
            0 => TransportState::Stopped,
            1 => TransportState::Playing,
            2 => TransportState::Paused,
            3 => TransportState::Stopping,
            4 => TransportState::Finished,
            _ => unreachable!("only the callback can publish a report"),
        };
        Some((
            PositionReport {
                frame,
                state,
                needs_score: status & Self::INVALIDATED != 0,
            },
            clock_id,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::InsertEvent;
    use crate::playback::Timeline;
    use crate::score::{Duration, EventKind};
    use std::thread;

    fn test_transport(channels: u16) -> Transport {
        let timeline = Timeline::from_score(&Score::example(), &[]).unwrap();
        Transport::new(
            &timeline,
            NonZeroU32::new(48_000).unwrap(),
            NonZeroU16::new(channels).unwrap(),
        )
        .unwrap()
    }

    fn channel() -> (PlaybackController, PlaybackCallback) {
        playback_channel(test_transport(1))
    }

    #[test]
    fn callbacks_apply_commands_in_order_and_publish_the_current_score_frame() {
        let (mut controller, mut callback) = channel();
        let initial = PositionReport {
            frame: 0,
            state: TransportState::Stopped,
            needs_score: false,
        };
        assert_eq!(controller.latest_position(), Some(initial));

        controller.try_send(PlaybackCommand::Play).unwrap();
        controller.try_send(PlaybackCommand::Seek(1_000)).unwrap();
        assert_eq!(controller.latest_position(), Some(initial));

        let mut audio = [0.0; 32];
        for _ in 0..96 {
            assert_eq!(callback.render_interleaved(&mut audio), 32);
        }
        assert_eq!(
            controller.latest_position(),
            Some(PositionReport {
                frame: 4_072,
                state: TransportState::Playing,
                needs_score: false,
            })
        );

        controller.try_send(PlaybackCommand::Pause).unwrap();
        assert_eq!(callback.render_interleaved(&mut audio), 0);
        assert!(audio.iter().all(|&sample| sample == 0.0));
        assert_eq!(
            controller.latest_position(),
            Some(PositionReport {
                frame: 4_072,
                state: TransportState::Paused,
                needs_score: false,
            })
        );

        let position = ScorePosition {
            measure: 1,
            slot: 1,
        };
        controller
            .try_send(PlaybackCommand::PlayFrom(PlaybackStart::Position(position)))
            .unwrap();
        assert_eq!(callback.render_interleaved(&mut audio), 32);
        assert!(audio.iter().any(|&sample| sample != 0.0));
        assert_eq!(controller.latest_position().unwrap().frame, 108_032);

        controller
            .try_send(PlaybackCommand::InvalidateScore)
            .unwrap();
        controller.try_send(PlaybackCommand::Play).unwrap();
        assert_eq!(callback.render_interleaved(&mut audio), 32);
        assert_eq!(
            controller.latest_position(),
            Some(PositionReport {
                frame: 108_032,
                state: TransportState::Stopping,
                needs_score: true,
            })
        );
        let mut tail = [0.0; 2_048];
        callback.render_interleaved(&mut tail);
        assert_eq!(
            controller.latest_position(),
            Some(PositionReport {
                frame: 0,
                state: TransportState::Stopped,
                needs_score: true,
            })
        );
        drop(callback);
        assert_eq!(
            controller.try_send(PlaybackCommand::Stop),
            Err(SendError::Disconnected)
        );
    }

    #[test]
    fn highlights_follow_the_estimated_frame_across_notes_rests_and_pause() {
        let mut score = Score::example();
        let events = &mut score.tracks[0].measures[0].events;
        events[1].kind = events[0].kind;
        events[2].kind = EventKind::Rest;
        let [first, second, rest, fourth] = events[..] else {
            panic!("expected four quarter events");
        };
        let rate = NonZeroU32::new(48_000).unwrap();
        let timeline = Timeline::from_score(&score, &[]).unwrap();
        let transport = Transport::new(&timeline, rate, NonZeroU16::MIN).unwrap();
        let (mut controller, mut callback) = playback_channel(transport);
        controller.try_send(PlaybackCommand::Play).unwrap();
        callback.render_interleaved(&mut [0.0; 80_000]);

        let visuals = |frame| controller.visuals(|_, _| frame).unwrap();
        assert!(visuals(23_999).sounding.contains(first.id));
        let next = visuals(24_000);
        assert_eq!(next.position.slot, 2.0);
        assert!(!next.sounding.contains(first.id));
        assert!(next.sounding.contains(second.id));
        let silence = visuals(48_000);
        assert_eq!(silence.position.slot, 4.0);
        assert!(!silence.sounding.contains(second.id));
        assert!(!silence.sounding.contains(rest.id));
        assert!(!silence.sounding.contains(fourth.id));
        assert!(visuals(72_000).sounding.contains(fourth.id));

        controller.try_send(PlaybackCommand::Pause).unwrap();
        callback.render_interleaved(&mut []);
        let paused = controller
            .visuals(|_, _| panic!("paused clock is fixed"))
            .unwrap();
        assert!(paused.position.slot > 6.0);
        assert!(!paused.sounding.contains(fourth.id));
        let position = paused.position;

        controller.try_send(PlaybackCommand::Play).unwrap();
        callback.render_interleaved(&mut []);
        let resumed = controller.visuals(|_, frame| frame).unwrap();
        assert_eq!(resumed.position, position);
        assert!(resumed.sounding.contains(fourth.id));
    }

    #[test]
    fn auditions_mix_into_the_output_without_seeking_or_starting_the_score() {
        let (mut controller, mut callback) = playback_channel(test_transport(4));
        let stopped = controller.latest_position();
        controller.try_send(PlaybackCommand::Audition(69)).unwrap();
        let mut audio = vec![0.0; 11_000 * 4 + 1];
        let (count, range) = callback.render_interleaved_timed(&mut audio);
        assert_eq!(count, 10_560); // 180 ms held and 40 ms released at 48 kHz.
        assert_eq!(range, None);
        assert_eq!(controller.latest_position(), stopped);
        assert!(!callback.has_auxiliary_audio());
        assert!(
            audio[..count * 4]
                .as_chunks::<4>()
                .0
                .iter()
                .any(|frame| frame[0].abs() > 0.1)
        );
        assert!(
            audio
                .as_chunks::<4>()
                .0
                .iter()
                .all(|frame| frame[0] == frame[1] && frame[2..] == [0.0, 0.0])
        );
        assert!(audio[count * 4..].iter().all(|&sample| sample == 0.0));

        let (mut baseline, mut baseline_callback) = playback_channel(test_transport(4));
        for handle in [&mut controller, &mut baseline] {
            handle.try_send(PlaybackCommand::Play).unwrap();
        }
        controller.try_send(PlaybackCommand::Audition(69)).unwrap();
        let mut with_audition = [0.0; 2_048];
        let mut score_only = [0.0; 2_048];
        assert_eq!(
            callback.render_interleaved_timed(&mut with_audition),
            baseline_callback.render_interleaved_timed(&mut score_only),
        );
        assert_ne!(with_audition, score_only);
        assert_eq!(controller.latest_position(), baseline.latest_position());
    }

    #[test]
    fn a_full_queue_preserves_fifo_order_when_the_cursors_wrap() {
        let (mut controller, callback) = channel();
        let shared = &callback.shared;
        shared.read.store(usize::MAX - 2, Ordering::Relaxed);
        shared.written.store(usize::MAX - 2, Ordering::Relaxed);

        for frame in 0..COMMAND_CAPACITY as u64 {
            controller.try_send(PlaybackCommand::Seek(frame)).unwrap();
        }
        assert_eq!(
            controller.try_send(PlaybackCommand::Pause),
            Err(SendError::Full)
        );

        let mut count = 0;
        shared.drain(|command| {
            assert_eq!(
                command,
                QueuedCommand::Control(PlaybackCommand::Seek(count))
            );
            if count == 0 {
                // This command arrives after the callback took its batch.
                controller.try_send(PlaybackCommand::Pause).unwrap();
            }
            count += 1;
        });
        assert_eq!(count, COMMAND_CAPACITY as u64);
        let mut next = Vec::new();
        shared.drain(|command| next.push(command));
        assert_eq!(next, [QueuedCommand::Control(PlaybackCommand::Pause)]);
    }

    #[test]
    fn concurrent_threads_transfer_complete_commands_in_order() {
        const COUNT: u32 = 8_192;
        let command = |index: u32| match index % 3 {
            0 => PlaybackCommand::Seek(u64::MAX - u64::from(index)),
            1 => PlaybackCommand::PlayFrom(PlaybackStart::Event(EventId::from_raw(index))),
            _ => PlaybackCommand::PlayFrom(PlaybackStart::Position(ScorePosition {
                measure: index as usize,
                slot: (index % 8) as u8,
            })),
        };
        let (mut controller, callback) = channel();
        thread::scope(|scope| {
            scope.spawn(move || {
                let mut index = 0;
                while index < COUNT {
                    callback.shared.drain(|received| {
                        assert_eq!(received, QueuedCommand::Control(command(index)));
                        index += 1;
                    });
                    thread::yield_now();
                }
            });
            for index in 0..COUNT {
                loop {
                    match controller.try_send(command(index)) {
                        Ok(()) => break,
                        Err(SendError::Full) => thread::yield_now(),
                        Err(error) => panic!("unexpected send error: {error:?}"),
                    }
                }
            }
        });
    }

    #[test]
    fn prepared_score_restarts_at_a_callback_boundary_and_retires_after_release() {
        let (mut controller, mut callback) = playback_channel(test_transport(2));
        let mut stopping = test_transport(2);
        controller.try_send(PlaybackCommand::Play).unwrap();
        stopping.play();
        let mut before_edit = vec![0.0; 23_500 * 2];
        assert_eq!(callback.render_interleaved(&mut before_edit), 23_500);
        assert_eq!(stopping.render_interleaved(&mut before_edit), 23_500);
        assert!(controller.visuals(|_, frame| frame).is_some());
        stopping.stop();

        let mut score = Score::example();
        InsertEvent {
            position: ScorePosition {
                measure: 0,
                slot: 0,
            },
            kind: EventKind::Rest,
            duration: Duration::Quarter,
        }
        .apply(&mut score)
        .unwrap();
        controller
            .try_send(PlaybackCommand::InvalidateScore)
            .unwrap();
        let prepared = controller
            .prepare_score(&score, &[], None)
            .unwrap()
            .unwrap();
        controller.try_play_prepared(prepared).unwrap();
        assert!(controller.visuals(|_, frame| frame).is_none());
        let another = controller
            .prepare_score(&score, &[], None)
            .unwrap()
            .unwrap();
        let (status, another) = controller.try_play_prepared(another).unwrap_err();
        assert_eq!(status, SendError::Full);

        let mut actual = [0.0; 2_048 * 2];
        assert_eq!(callback.render_interleaved(&mut actual[..512 * 2]), 512);
        assert!(controller.visuals(|_, frame| frame).is_some());
        assert_eq!(
            controller.latest_position(),
            Some(PositionReport {
                frame: 512,
                state: TransportState::Playing,
                needs_score: false,
            })
        );
        assert!(!controller.reclaim_retired());
        let (status, _) = controller.try_play_prepared(another).unwrap_err();
        assert_eq!(status, SendError::Full);

        thread::scope(|scope| {
            scope.spawn(|| assert_eq!(callback.render_interleaved(&mut actual[512 * 2..]), 1_536));
        });
        let mut expected = [0.0; 2_048 * 2];
        assert_eq!(stopping.render_interleaved(&mut expected), 1_920);
        assert_eq!(actual, expected);
        assert!(controller.reclaim_retired());
        assert!(!controller.reclaim_retired());

        let mut onward = vec![0.0; (24_512 - 2_048) * 2];
        callback.render_interleaved(&mut onward);
        let next_note = (24_000 - 2_048) * 2;
        assert!(onward[..next_note].iter().all(|&sample| sample == 0.0));
        assert!(onward[next_note..].iter().any(|sample| sample.abs() > 0.1));
    }

    #[test]
    fn replacement_obeys_backpressure_and_rejects_preparations_from_old_edits() {
        let (mut controller, mut callback) = channel();
        let score = Score::example();
        let stale = controller
            .prepare_score(&score, &[], None)
            .unwrap()
            .unwrap();
        controller
            .try_send(PlaybackCommand::InvalidateScore)
            .unwrap();
        let (status, _) = controller.try_play_prepared(stale).unwrap_err();
        assert_eq!(status, SendError::StalePerformance);

        for _ in 1..COMMAND_CAPACITY {
            controller.try_send(PlaybackCommand::Play).unwrap();
        }
        let selection = PlaybackStart::Event(score.tracks[0].measures[1].events[0].id);
        let prepared = controller
            .prepare_score(&score, &[], Some(selection))
            .unwrap()
            .unwrap();
        let (status, prepared) = controller.try_play_prepared(prepared).unwrap_err();
        assert_eq!(status, SendError::Full);
        let mut buffer = [0.0; 64];
        assert_eq!(callback.render_interleaved(&mut buffer), 0);
        assert!(controller.latest_position().unwrap().needs_score);

        controller.try_play_prepared(prepared).unwrap();
        controller.try_send(PlaybackCommand::Pause).unwrap();
        assert_eq!(callback.render_interleaved(&mut buffer), 0);
        assert_eq!(
            controller.latest_position(),
            Some(PositionReport {
                frame: 96_000,
                state: TransportState::Paused,
                needs_score: false,
            })
        );
        assert!(controller.reclaim_retired());

        controller.try_send(PlaybackCommand::Play).unwrap();
        assert_eq!(callback.render_interleaved(&mut buffer), 64);
        assert!(buffer.iter().any(|&sample| sample != 0.0));
    }

    #[test]
    fn disconnect_returns_an_unconsumed_preparation_for_control_side_cleanup() {
        let (mut controller, callback) = channel();
        let prepared = controller
            .prepare_score(&Score::example(), &[], None)
            .unwrap()
            .unwrap();
        controller.try_play_prepared(prepared).unwrap();
        assert!(!controller.reclaim_retired());
        drop(callback);
        assert!(controller.reclaim_retired());
        assert!(!controller.reclaim_retired());
    }
}
