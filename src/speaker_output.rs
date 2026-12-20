//! macOS speaker output through CPAL's default Core Audio device.

use std::num::{NonZeroU16, NonZeroU32};
use std::ops::Range;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Instant;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, OutputCallbackInfo, SampleFormat, SizedSample, Stream, StreamConfig};
use notations::playback::handoff::{PlaybackCallback, PlaybackController};
use notations::score::Score;

use crate::editor_playback::playback_for_score;

const NANOS_PER_SECOND: u128 = 1_000_000_000;

#[derive(Default)]
struct Progress {
    buffers: AtomicU64,
    releasing: AtomicBool,
    failed: AtomicBool,
    clock: ClockSlot,
}

pub(crate) struct SpeakerOutput {
    _stream: Stream,
    progress: Arc<Progress>,
    submitted_at: Option<u64>,
    epoch: Instant,
    rate: NonZeroU32,
}

impl SpeakerOutput {
    pub fn open(score: &Score) -> Result<(PlaybackController, Self, NonZeroU32), String> {
        let device = cpal::default_host()
            .default_output_device()
            .ok_or("No default audio output device. Choose an output in macOS Sound settings.")?;
        let supported = device
            .default_output_config()
            .map_err(|error| format!("Could not read the default audio output format. {error}"))?;
        let config = supported.config();
        let rate = NonZeroU32::new(config.sample_rate)
            .ok_or("The audio output reported a zero sample rate.")?;
        let channels =
            NonZeroU16::new(config.channels).ok_or("The audio output reported no channels.")?;
        let (controller, callback) =
            playback_for_score(score, rate, channels).map_err(|error| error.to_string())?;
        let progress = Arc::new(Progress::default());
        let epoch = Instant::now();
        // These are the PCM formats CPAL 0.17's macOS backend selects for
        // default output devices.
        let stream = match supported.sample_format() {
            SampleFormat::F32 => {
                let rendered = Arc::clone(&progress);
                let mut callback = callback;
                let mut clock = ClockWriter::new(epoch, rate);
                device.build_output_stream(
                    &config,
                    move |data: &mut [f32], info| {
                        let playback_at = clock.playback_time(info);
                        let (_, span) = callback.render_interleaved_timed(data);
                        clock.record(span, playback_at, &rendered.clock);
                        report_callback(&callback, &rendered);
                    },
                    on_error(&progress),
                    None,
                )
            }
            SampleFormat::I16 => build_i16(
                &device,
                &config,
                callback,
                &progress,
                ClockWriter::new(epoch, rate),
            ),
            format => {
                return Err(format!(
                    "The default audio output uses an unsupported format ({format})."
                ));
            }
        }
        .map_err(|error| format!("Could not open the default audio output. {error}"))?;
        stream
            .play()
            .map_err(|error| format!("Could not start speaker playback. {error}"))?;
        Ok((
            controller,
            Self {
                _stream: stream,
                progress,
                submitted_at: None,
                epoch,
                rate,
            },
            rate,
        ))
    }

    pub fn submitted(&mut self) {
        self.submitted_at = Some(self.progress.buffers.load(Ordering::Acquire));
    }

    pub fn needs_poll(&self) -> bool {
        self.failed()
            || self.progress.releasing.load(Ordering::Acquire)
            // The callback already in progress when the command was sent may
            // have taken its batch. Observe up to two completed buffers.
            || self.submitted_at.is_some_and(|submitted| {
                self.progress.buffers.load(Ordering::Acquire).wrapping_sub(submitted) < 2
            })
    }

    pub fn failed(&self) -> bool {
        self.progress.failed.load(Ordering::Acquire)
    }

    pub fn audible_frame(&self, id: u64, reported: u64, now: Instant) -> u64 {
        let Some(anchor) = self.progress.clock.load() else {
            return reported;
        };
        if (anchor.id, anchor.end) != (id, reported) {
            return reported;
        }
        anchor.frame_at(nanos_since(self.epoch, now), self.rate)
    }
}

fn report_callback(callback: &PlaybackCallback, progress: &Progress) {
    progress
        .releasing
        .store(callback.has_auxiliary_audio(), Ordering::Release);
    progress.buffers.fetch_add(1, Ordering::Release);
}

fn build_i16(
    device: &cpal::Device,
    config: &StreamConfig,
    mut callback: PlaybackCallback,
    progress: &Arc<Progress>,
    mut clock: ClockWriter,
) -> Result<Stream, cpal::BuildStreamError> {
    let channels = usize::from(config.channels);
    let mut scratch = vec![0.0; 256 * channels];
    let rendered = Arc::clone(progress);
    device.build_output_stream(
        config,
        move |data: &mut [i16], info| {
            let playback_at = clock.playback_time(info);
            render_converted(&mut callback, data, &mut scratch, |offset, span| {
                let offset_ns =
                    (offset / channels) as u128 * NANOS_PER_SECOND / u128::from(clock.rate.get());
                clock.record(
                    span,
                    playback_at.saturating_add(offset_ns as u64),
                    &rendered.clock,
                );
            });
            report_callback(&callback, &rendered);
        },
        on_error(progress),
        None,
    )
}

fn render_converted<T: SizedSample + FromSample<f32>>(
    callback: &mut PlaybackCallback,
    output: &mut [T],
    scratch: &mut [f32],
    mut track: impl FnMut(usize, Option<(u64, Range<u64>)>),
) {
    let chunk_size = scratch.len();
    for (index, chunk) in output.chunks_mut(chunk_size).enumerate() {
        let samples = &mut scratch[..chunk.len()];
        let (_, span) = callback.render_interleaved_timed(samples);
        track(index * chunk_size, span);
        for (target, &sample) in chunk.iter_mut().zip(samples.iter()) {
            *target = T::from_sample(sample);
        }
    }
}

fn nanos_since(epoch: Instant, now: Instant) -> u64 {
    now.saturating_duration_since(epoch).as_nanos() as u64
}

struct ClockWriter {
    epoch: Instant,
    rate: NonZeroU32,
    last: Option<ClockAnchor>,
}

impl ClockWriter {
    fn new(epoch: Instant, rate: NonZeroU32) -> Self {
        Self {
            epoch,
            rate,
            last: None,
        }
    }

    fn playback_time(&self, info: &OutputCallbackInfo) -> u64 {
        let timestamp = info.timestamp();
        let lag = timestamp
            .playback
            .duration_since(&timestamp.callback)
            .unwrap_or_default();
        nanos_since(self.epoch, Instant::now()).saturating_add(lag.as_nanos() as u64)
    }

    fn record(&mut self, span: Option<(u64, Range<u64>)>, playback_at: u64, slot: &ClockSlot) {
        let Some((id, span)) = span else {
            self.last = None;
            return;
        };
        let floor = match self.last {
            Some(last) if last.id == id && last.end == span.start => last.floor,
            _ => span.start,
        };
        let anchor = ClockAnchor {
            id,
            start: span.start,
            end: span.end,
            floor,
            playback_at,
        };
        slot.store(anchor);
        self.last = Some(anchor);
    }
}

#[derive(Clone, Copy)]
struct ClockAnchor {
    id: u64,
    start: u64,
    end: u64,
    floor: u64,
    playback_at: u64,
}

impl ClockAnchor {
    fn frame_at(self, now: u64, rate: NonZeroU32) -> u64 {
        let delta = i128::from(now) - i128::from(self.playback_at);
        let frames = (delta * i128::from(rate.get())).div_euclid(NANOS_PER_SECOND as i128);
        (i128::from(self.start) + frames).clamp(i128::from(self.floor), i128::from(self.end)) as u64
    }
}

#[derive(Default)]
struct ClockSlot {
    sequence: AtomicU64,
    fields: [AtomicU64; 5],
}

impl ClockSlot {
    fn store(&self, anchor: ClockAnchor) {
        let sequence = self.sequence.load(Ordering::SeqCst);
        self.sequence
            .store(sequence.wrapping_add(1), Ordering::SeqCst);
        for (cell, value) in self.fields.iter().zip([
            anchor.id,
            anchor.start,
            anchor.end,
            anchor.floor,
            anchor.playback_at,
        ]) {
            cell.store(value, Ordering::SeqCst);
        }
        self.sequence
            .store(sequence.wrapping_add(2), Ordering::SeqCst);
    }

    fn load(&self) -> Option<ClockAnchor> {
        let sequence = self.sequence.load(Ordering::SeqCst);
        if sequence == 0 || sequence & 1 != 0 {
            return None;
        }
        let [id, start, end, floor, playback_at] =
            std::array::from_fn(|i| self.fields[i].load(Ordering::SeqCst));
        (self.sequence.load(Ordering::SeqCst) == sequence).then_some(ClockAnchor {
            id,
            start,
            end,
            floor,
            playback_at,
        })
    }
}

fn on_error(progress: &Arc<Progress>) -> impl FnMut(cpal::StreamError) + Send + 'static {
    let progress = Arc::clone(progress);
    move |_| progress.failed.store(true, Ordering::Release)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cpal::Sample;
    use notations::playback::handoff::PlaybackCommand;

    #[test]
    fn integer_output_matches_float_playback_across_stereo_buffer_chunks() {
        let score = Score::example();
        let rate = NonZeroU32::new(44_100).unwrap();
        let stereo = NonZeroU16::new(2).unwrap();
        let (mut float_control, mut float) = playback_for_score(&score, rate, stereo).unwrap();
        let (mut integer_control, mut integer) = playback_for_score(&score, rate, stereo).unwrap();
        float_control.try_send(PlaybackCommand::Play).unwrap();
        integer_control.try_send(PlaybackCommand::Play).unwrap();

        let mut expected = [f32::NAN; 1_025];
        let mut actual = [i16::MAX; 1_025];
        let mut scratch = [0.0; 128];
        assert_eq!(float.render_interleaved(&mut expected), 512);
        render_converted(&mut integer, &mut actual, &mut scratch, |_, _| {});
        assert!(actual[..1_024].iter().any(|&sample| sample != 0));
        assert!(
            actual
                .into_iter()
                .zip(expected)
                .all(|(actual, sample)| actual == i16::from_sample(sample))
        );
        assert_eq!(
            integer_control.latest_position(),
            float_control.latest_position()
        );
    }

    #[test]
    fn speaker_clock_accounts_for_output_delay_and_keeps_a_seek_at_its_destination() {
        let rate = NonZeroU32::new(48_000).unwrap();
        let mut writer = ClockWriter::new(Instant::now(), rate);
        let slot = ClockSlot::default();
        writer.record(Some((0, 0..480)), 20_000_000, &slot);
        writer.record(Some((0, 480..960)), 30_000_000, &slot);
        let audible = slot.load().unwrap();
        assert_eq!(audible.frame_at(25_000_000, rate), 240);
        assert_eq!(audible.frame_at(35_000_000, rate), 720);
        assert_eq!(audible.frame_at(45_000_000, rate), 960);

        writer.record(Some((0, 24_000..24_480)), 40_000_000, &slot);
        let after_seek = slot.load().unwrap();
        assert_eq!(after_seek.frame_at(35_000_000, rate), 24_000);
        assert_eq!(after_seek.frame_at(45_000_000, rate), 24_240);
    }

    #[test]
    #[ignore = "plays a short passage on the default macOS output"]
    fn default_output_stream_renders_the_example_score() {
        use std::time::{Duration, Instant};

        let (mut controller, output, rate) = SpeakerOutput::open(&Score::example()).unwrap();
        controller.try_send(PlaybackCommand::Play).unwrap();
        let deadline = Instant::now() + Duration::from_secs(3);
        while Instant::now() < deadline {
            assert!(!output.failed(), "CPAL reported an output stream error");
            if controller
                .latest_position()
                .is_some_and(|report| report.frame >= u64::from(rate.get()) / 2)
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("the default output stream did not render half a second of score audio");
    }
}
