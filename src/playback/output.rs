//! Adapt the built-in instrument to a device's interleaved PCM buffer.

use std::num::{NonZeroU16, NonZeroU32};

use super::instrument::OfflineRenderer;
use super::{Timeline, TimelineError};

const MONO_BLOCK_FRAMES: usize = 256;

/// Output callback state prepared at the device's rate before playback begins.
pub struct AudioOutput {
    pub(super) renderer: OfflineRenderer,
    channels: NonZeroU16,
}

impl AudioOutput {
    pub fn new(
        timeline: &Timeline,
        sample_rate: NonZeroU32,
        channels: NonZeroU16,
    ) -> Result<Self, TimelineError> {
        let frames = timeline.at_sample_rate(sample_rate)?;
        Ok(Self {
            renderer: OfflineRenderer::new(frames),
            channels,
        })
    }

    pub(super) fn format(&self) -> (NonZeroU32, NonZeroU16) {
        (self.renderer.timeline().sample_rate(), self.channels)
    }

    /// Fill an interleaved f32 buffer without allocating or taking locks.
    /// Mono uses the first channel, and stereo duplicates the signal to the
    /// first two channels. Additional channels and incomplete frames are silent.
    /// Returns the number of complete frames consumed from the performance.
    pub fn render_interleaved(&mut self, output: &mut [f32]) -> usize {
        let channels = usize::from(self.channels.get());
        if channels == 1 {
            return self.renderer.render(output);
        }

        let complete_samples = output.len() / channels * channels;
        let (complete, partial) = output.split_at_mut(complete_samples);
        partial.fill(0.0);

        let mut mono = [0.0; MONO_BLOCK_FRAMES];
        let mut produced = 0;
        for block in complete.chunks_mut(MONO_BLOCK_FRAMES * channels) {
            let source = &mut mono[..block.len() / channels];
            produced += self.renderer.render(source);
            for (frame, &sample) in block.chunks_exact_mut(channels).zip(source.iter()) {
                frame[..2].fill(sample);
                frame[2..].fill(0.0);
            }
        }
        produced
    }

    pub(super) fn mix_release(&mut self, output: &mut [f32]) -> usize {
        let channels = usize::from(self.channels.get());
        let mut mono = [0.0; MONO_BLOCK_FRAMES];
        let mut produced = 0;
        for block in output.chunks_mut(MONO_BLOCK_FRAMES * channels) {
            let frames = block.len() / channels;
            let rendered = self.renderer.render(&mut mono[..frames]);
            for (frame, release) in block.chunks_exact_mut(channels).zip(&mono[..rendered]) {
                for sample in &mut frame[..channels.min(2)] {
                    *sample = (*sample + release).clamp(-1.0, 1.0);
                }
            }
            produced += rendered;
            if rendered < frames {
                break;
            }
        }
        produced
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::edit::ScorePosition;
    use crate::playback::TempoChange;
    use crate::score::Score;

    #[test]
    fn callbacks_route_mono_to_the_first_two_channels_at_the_device_rate() {
        let tempo = TempoChange {
            position: ScorePosition {
                measure: 0,
                slot: 0,
            },
            micros_per_quarter: NonZeroU32::new(20_000).unwrap(),
        };
        let timeline = Timeline::from_score(&Score::example(), &[tempo]).unwrap();
        for rate in [44_100, 48_000] {
            let sample_rate = NonZeroU32::new(rate).unwrap();
            let frames = timeline.at_sample_rate(sample_rate).unwrap();
            let performance_end = frames.end_frame() as usize + (rate / 25) as usize;
            let capacity = performance_end + 37;
            let mut mono = vec![f32::NAN; capacity];
            assert_eq!(
                OfflineRenderer::new(frames).render(&mut mono),
                performance_end
            );

            for channels in [1, 2, 6] {
                let mut player =
                    AudioOutput::new(&timeline, sample_rate, NonZeroU16::new(channels).unwrap())
                        .unwrap();
                let channels = usize::from(channels);
                let mut interleaved = vec![f32::NAN; capacity * channels];
                let produced: usize = interleaved
                    .chunks_mut(513 * channels)
                    .map(|block| player.render_interleaved(block))
                    .sum();
                assert_eq!(produced, performance_end);
                for (frame, sample) in interleaved.chunks_exact(channels).zip(&mono) {
                    assert!(frame[..channels.min(2)].iter().all(|value| value == sample));
                    assert!(frame[channels.min(2)..].iter().all(|&sample| sample == 0.0));
                }
                assert_eq!(player.render_interleaved(&mut interleaved), 0);
                assert!(interleaved.iter().all(|&sample| sample == 0.0));
            }
        }
    }

    #[test]
    fn partial_frames_are_silent_and_do_not_advance_the_renderer() {
        let sample_rate = NonZeroU32::new(48_000).unwrap();
        let channels = NonZeroU16::new(2).unwrap();
        let timeline = Timeline::from_score(&Score::example(), &[]).unwrap();
        let mut player = AudioOutput::new(&timeline, sample_rate, channels).unwrap();
        let mut first = [f32::NAN; 7];
        assert_eq!(player.render_interleaved(&mut []), 0);
        assert_eq!(player.render_interleaved(&mut first), 3);
        assert_eq!(first[6], 0.0);

        let mut second = [f32::NAN; 10];
        assert_eq!(player.render_interleaved(&mut second), 5);

        let mut reference = [f32::NAN; 16];
        let mut fresh = AudioOutput::new(&timeline, sample_rate, channels).unwrap();
        assert_eq!(fresh.render_interleaved(&mut reference), 8);
        assert_eq!(first[..6], reference[..6]);
        assert_eq!(second, reference[6..]);
    }
}
