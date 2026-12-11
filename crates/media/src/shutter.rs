//! The shutter sound: the short click a screenshot is answered with.
//!
//! It is made here from two bursts of noise, the curtain opening and
//! closing, so no sound file ships with the app. [`play`] plays it once on
//! the default output; a PC without one gets no sound.

use std::thread;

use crate::sound_out;

/// How long the sound lasts, in thousandths of a second.
pub const LENGTH_MS: u32 = 110;
/// When each of the two clicks begins, and how fast it fades: the time, in
/// thousandths of a second, it takes to fall to about a third.
const CLICKS_MS: [(u32, f32); 2] = [(0, 4.0), (55, 9.0)];
/// The loudest a sample gets, of a full 1.
const LOUDEST: f32 = 0.25;

/// The sound as samples of one channel at `sample_rate`.
pub fn samples(sample_rate: u32) -> Vec<f32> {
    let per_ms = sample_rate as f32 / 1000.0;
    let length = (LENGTH_MS as f32 * per_ms) as usize;
    // The same noise each time: a small generator, not the PC's.
    let mut state = 0x2545_F491u32;
    let mut noise = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as f32 / u32::MAX as f32 * 2.0 - 1.0
    };
    (0..length)
        .map(|at| {
            let ms = at as f32 / per_ms;
            let level: f32 = CLICKS_MS
                .iter()
                .filter(|(begins, _)| ms >= *begins as f32)
                .map(|(begins, fades)| (-(ms - *begins as f32) / fades).exp())
                .sum();
            // Faded out over the last tenth, so the end makes no click.
            let tail = ((length - at) as f32 / (length as f32 / 10.0)).min(1.0);
            noise() * level.min(1.0) * tail * LOUDEST
        })
        .collect()
}

/// Plays the sound once and returns at once. A sound that cannot play is a
/// line in the log.
pub fn play() {
    let started = thread::Builder::new()
        .name("shutter sound".into())
        .spawn(|| {
            if let Err(e) = sound_out::play_once(samples) {
                log::warn!("the shutter sound did not play: {e}");
            }
        });
    if let Err(e) = started {
        log::warn!("the shutter sound did not play: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_sound_is_as_short_at_every_sample_rate() {
        assert_eq!(samples(48_000).len(), 5_280);
        assert_eq!(samples(44_100).len(), 4_851);
    }

    #[test]
    fn the_sound_is_two_clicks_that_are_never_loud_and_end_in_silence() {
        let sound = samples(48_000);
        let loudest = |from: usize, to: usize| {
            sound[from..to]
                .iter()
                .fold(0f32, |most, s| most.max(s.abs()))
        };

        assert!(loudest(0, sound.len()) <= 0.25);
        // The first click, the quiet before the second, the second.
        assert!(loudest(0, 480) > 0.1);
        assert!(loudest(2_000, 2_600) < 0.01);
        assert!(loudest(2_640, 3_120) > 0.1);
        assert!(loudest(sound.len() - 48, sound.len()) < 0.001);
    }

    #[test]
    #[ignore = "plays the sound on the PC's real output; run it by hand to hear it"]
    fn the_sound_plays_on_a_real_device() {
        sound_out::play_once(samples).unwrap();
    }
}
