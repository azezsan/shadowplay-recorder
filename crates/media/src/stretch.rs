//! Sound made to last longer or shorter without changing its pitch.
//!
//! Playing sound faster by resampling it raises every voice. A
//! [`Stretcher`] instead rebuilds the sound from short windows of the
//! original, each faded into the next: the windows are taken closer
//! together or further apart in the original than they are laid down, so
//! time goes by faster or slower while each window still sounds as it did.
//! To keep a window from cancelling the one before it, its place is moved
//! by a few milliseconds to where the sound best goes on from what was
//! just laid down. (This is the method known as WSOLA.)
//!
//! The caller says where in the original each window belongs, so the
//! stretcher follows any course of speeds exactly: it never drifts from
//! the pictures. Windows that follow each other in the original as they
//! were recorded give the original back, sample for sample.

use crate::SoundFormat;

/// Sound of one track being stretched. Frames are counted from the first
/// one pushed since the last [`reset`](Self::reset).
pub(crate) struct Stretcher {
    channels: usize,
    /// How many frames each call to [`hop`](Self::hop) lays down: half a
    /// window.
    hop: usize,
    /// How far, in frames, a window may be moved from where it belongs to
    /// fit what came before.
    search: usize,
    /// The original, interleaved, from frame `first` on.
    input: Vec<f32>,
    /// The same with its channels mixed to one, for comparing.
    mixed: Vec<f32>,
    first: usize,
    /// The falling half of the last window, waiting for the next to be
    /// faded in over it.
    tail: Vec<f32>,
    /// Where in the original the last window was taken.
    last: Option<usize>,
}

impl Stretcher {
    pub(crate) fn new(format: SoundFormat) -> Self {
        // Windows of 40 ms, moved by up to 10 ms.
        let hop = (format.sample_rate as usize / 50).max(2);
        Self {
            channels: usize::from(format.channels).max(1),
            hop,
            search: hop / 2,
            input: Vec::new(),
            mixed: Vec::new(),
            first: 0,
            tail: Vec::new(),
            last: None,
        }
    }

    /// How many frames one hop lays down.
    pub(crate) fn hop_size(&self) -> usize {
        self.hop
    }

    /// Forgets everything: the next sound pushed is a new stretch, counted
    /// from frame zero.
    pub(crate) fn reset(&mut self) {
        self.input.clear();
        self.mixed.clear();
        self.first = 0;
        self.tail.clear();
        self.last = None;
    }

    /// How many frames of the original have been pushed.
    pub(crate) fn pushed(&self) -> usize {
        self.first + self.mixed.len()
    }

    /// Adds interleaved samples to the end of the original.
    pub(crate) fn push(&mut self, samples: &[f32]) {
        self.input.extend_from_slice(samples);
        let channels = self.channels;
        self.mixed.extend(
            samples
                .chunks_exact(channels)
                .map(|frame| frame.iter().sum::<f32>() / channels as f32),
        );
    }

    /// Whether enough of the original is here to lay down the hop whose
    /// window belongs at frame `at` of the original.
    pub(crate) fn can_hop(&self, at: f64) -> bool {
        let wanted = at.max(0.0).round() as usize;
        let follows = self.last.map_or(0, |last| last + self.hop);
        let needed = (wanted + self.search + 2 * self.hop).max(follows + self.hop);
        self.pushed() >= needed
    }

    /// Lays down the next hop of the result at the end of `out`: the
    /// window that belongs at frame `at` of the original, faded in over
    /// the one before it. Where the original has not been pushed, or is
    /// over, it counts as silence.
    pub(crate) fn hop(&mut self, at: f64, out: &mut Vec<f32>) {
        let wanted = at.max(0.0).round() as usize;
        let place = match self.last {
            None => wanted,
            Some(last) => {
                let follows = last + self.hop;
                // Going on as recorded needs no fitting, and gives the
                // original back exactly.
                if wanted.abs_diff(follows) <= 1 {
                    follows
                } else {
                    self.best_fit(wanted, follows)
                }
            }
        };
        let (hop, channels) = (self.hop, self.channels);
        // A window that goes on from the last one fades in over the very
        // sound it holds: that is the original, and is laid down as it is.
        let fading_in = !self.tail.is_empty() && self.last.map(|last| last + hop) != Some(place);
        for frame in 0..hop {
            // A raised cosine: the two halves of it add up to one.
            let rise = match fading_in {
                true => 0.5 - 0.5 * (std::f32::consts::PI * frame as f32 / hop as f32).cos(),
                false => 1.0,
            };
            for channel in 0..channels {
                let fresh = self.sample(place + frame, channel) * rise;
                let old = self.tail.get(frame * channels + channel).copied();
                out.push(fresh + old.filter(|_| fading_in).unwrap_or(0.0));
            }
        }
        self.tail.clear();
        for frame in 0..hop {
            let fall = 0.5 + 0.5 * (std::f32::consts::PI * frame as f32 / hop as f32).cos();
            for channel in 0..channels {
                self.tail
                    .push(self.sample(place + hop + frame, channel) * fall);
            }
        }
        self.last = Some(place);
        // What no later window can reach is let go. A later window is
        // never taken before this one's place less the search.
        let keep_from = place.saturating_sub(self.search).min(place + hop);
        if keep_from > self.first {
            let gone = (keep_from - self.first).min(self.mixed.len());
            self.mixed.drain(..gone);
            self.input.drain(..gone * channels);
            self.first += gone;
        }
    }

    /// The place near `wanted` where the original best goes on from what
    /// would have followed the last window, at `follows`.
    fn best_fit(&self, wanted: usize, follows: usize) -> usize {
        let from = wanted.saturating_sub(self.search);
        let to = wanted + self.search;
        let mut best = (wanted, f32::MIN);
        // Every other place and every other frame: close enough to hear
        // no difference, at a quarter of the work.
        for place in (from..=to).step_by(2) {
            let mut alike = 0.0;
            for frame in (0..self.hop).step_by(2) {
                alike += self.mix(place + frame) * self.mix(follows + frame);
            }
            if alike > best.1 {
                best = (place, alike);
            }
        }
        best.0
    }

    fn mix(&self, frame: usize) -> f32 {
        frame
            .checked_sub(self.first)
            .and_then(|at| self.mixed.get(at))
            .copied()
            .unwrap_or(0.0)
    }

    fn sample(&self, frame: usize, channel: usize) -> f32 {
        frame
            .checked_sub(self.first)
            .and_then(|at| self.input.get(at * self.channels + channel))
            .copied()
            .unwrap_or(0.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RATE: u32 = 48_000;
    const MONO: SoundFormat = SoundFormat {
        sample_rate: RATE,
        channels: 1,
    };

    fn tone(frequency: f32, frames: usize) -> Vec<f32> {
        (0..frames)
            .map(|frame| {
                (frame as f32 * frequency * std::f32::consts::TAU / RATE as f32).sin() * 0.5
            })
            .collect()
    }

    /// `original` played at `speed`: the windows are taken `speed` hops
    /// apart.
    fn stretched(original: &[f32], format: SoundFormat, speed: f64) -> Vec<f32> {
        let mut stretcher = Stretcher::new(format);
        stretcher.push(original);
        let channels = usize::from(format.channels);
        let frames = ((original.len() / channels) as f64 / speed) as usize;
        let mut out = Vec::new();
        let mut hops = 0;
        while out.len() / channels < frames {
            stretcher.hop(hops as f64 * stretcher.hop_size() as f64 * speed, &mut out);
            hops += 1;
        }
        out.truncate(frames * channels);
        out
    }

    /// How many times a second the sound swings: twice its pitch, for a
    /// pure tone.
    fn pitch(samples: &[f32]) -> f32 {
        let crossings = samples
            .windows(2)
            .filter(|pair| pair[0] <= 0.0 && pair[1] > 0.0)
            .count();
        crossings as f32 * RATE as f32 / samples.len() as f32
    }

    fn loudness(samples: &[f32]) -> f32 {
        (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt()
    }

    #[test]
    fn sound_played_as_recorded_comes_back_sample_for_sample() {
        let original = tone(440.0, RATE as usize);

        let same = stretched(&original, MONO, 1.0);

        assert_eq!(same, original);
    }

    #[test]
    fn faster_and_slower_sound_keeps_its_pitch_and_its_loudness() {
        let original = tone(440.0, 2 * RATE as usize);

        for speed in [0.25, 0.5, 1.5, 2.0, 3.0, 4.0] {
            let result = stretched(&original, MONO, speed);

            let expected = (original.len() as f64 / speed) as usize;
            assert_eq!(result.len(), expected, "at {speed}");
            // Away from the two ends, where the sound fades in and out.
            let middle = &result[result.len() / 8..result.len() * 7 / 8];
            assert!(
                (pitch(middle) - 440.0).abs() < 6.0,
                "at {speed}: {}",
                pitch(middle)
            );
            let (was, is) = (loudness(&original), loudness(middle));
            assert!(
                (is / was - 1.0).abs() < 0.15,
                "at {speed}: {was} became {is}"
            );
        }
    }

    #[test]
    fn two_channels_stay_apart() {
        // A tone on the left and silence on the right.
        let stereo = SoundFormat {
            sample_rate: RATE,
            channels: 2,
        };
        let original: Vec<f32> = tone(440.0, RATE as usize)
            .into_iter()
            .flat_map(|sample| [sample, 0.0])
            .collect();

        let result = stretched(&original, stereo, 2.0);

        assert_eq!(result.len(), original.len() / 2);
        assert!(
            result
                .as_chunks::<2>()
                .0
                .iter()
                .all(|frame| frame[1] == 0.0)
        );
        let left: Vec<f32> = result
            .as_chunks::<2>()
            .0
            .iter()
            .map(|frame| frame[0])
            .collect();
        assert!((pitch(&left[2000..20_000]) - 440.0).abs() < 6.0);
    }

    #[test]
    fn it_waits_for_the_sound_a_window_needs() {
        let mut stretcher = Stretcher::new(MONO);
        let hop = stretcher.hop_size();
        assert_eq!(hop, 960);

        assert!(!stretcher.can_hop(0.0));
        stretcher.push(&tone(440.0, 2 * hop + hop / 2 - 1));
        assert!(!stretcher.can_hop(0.0));
        stretcher.push(&[0.0]);
        assert!(stretcher.can_hop(0.0));
        assert!(!stretcher.can_hop(1.0));
        assert_eq!(stretcher.pushed(), 2 * hop + hop / 2);
    }

    #[test]
    fn it_keeps_only_the_sound_a_later_window_can_reach() {
        let mut stretcher = Stretcher::new(MONO);
        let mut out = Vec::new();
        let second = tone(440.0, RATE as usize);
        for _ in 0..60 {
            stretcher.push(&second);
        }
        let mut at = 0.0;
        while stretcher.can_hop(at) {
            stretcher.hop(at, &mut out);
            out.clear();
            at += stretcher.hop_size() as f64 * 2.0;
        }

        assert!(
            stretcher.input.len() < RATE as usize,
            "{}",
            stretcher.input.len()
        );
        stretcher.reset();
        assert_eq!(stretcher.pushed(), 0);
    }
}
