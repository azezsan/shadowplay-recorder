//! The player's seek bar: what a place on it means.
//!
//! A place is a fraction of the bar's width, 0 at its left end and 1 at
//! its right. The pointer over the bar shows the time there and a small
//! picture of the video at that time; marked moments show as ticks.

use std::time::Duration;

/// How many different pictures the bar's preview shows across its width.
/// The pointer's place is rounded to one of them, so that moving it a
/// pixel does not ask for another picture.
pub const PREVIEW_STEPS: u32 = 100;
/// How wide the preview's picture is decoded, in pixels.
pub const PREVIEW_WIDTH: u32 = 160;

/// The time at `place` on the bar of a video `length` long.
pub fn time_at(place: f32, length: Duration) -> Duration {
    let place = if place.is_finite() { place } else { 0.0 };
    length.mul_f32(place.clamp(0.0, 1.0))
}

/// Which of the preview's pictures belongs at `place`: 0 to
/// [`PREVIEW_STEPS`].
pub fn preview_step(place: f32) -> u32 {
    let place = if place.is_finite() { place } else { 0.0 };
    (place.clamp(0.0, 1.0) * PREVIEW_STEPS as f32).round() as u32
}

/// The time in the video of the preview's picture number `step`.
pub fn preview_time(step: u32, length: Duration) -> Duration {
    length.mul_f64(f64::from(step.min(PREVIEW_STEPS)) / f64::from(PREVIEW_STEPS))
}

/// Where the ticks of `marks` go on the bar of a video `length` long, as
/// places from 0 to 1. A mark past the end of the video has no tick.
pub fn mark_places(marks: &[Duration], length: Duration) -> Vec<f32> {
    if length.is_zero() {
        return Vec::new();
    }
    marks
        .iter()
        .filter(|mark| **mark <= length)
        .map(|mark| (mark.as_secs_f64() / length.as_secs_f64()) as f32)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MINUTE: Duration = Duration::from_secs(60);

    #[test]
    fn a_place_on_the_bar_is_that_share_of_the_video() {
        assert_eq!(time_at(0.0, MINUTE), Duration::ZERO);
        assert_eq!(time_at(0.5, MINUTE), Duration::from_secs(30));
        assert_eq!(time_at(1.0, MINUTE), MINUTE);
        // Past either end is the end.
        assert_eq!(time_at(-0.2, MINUTE), Duration::ZERO);
        assert_eq!(time_at(1.7, MINUTE), MINUTE);
        assert_eq!(time_at(f32::NAN, MINUTE), Duration::ZERO);
    }

    #[test]
    fn the_preview_has_a_hundred_pictures_across_the_bar() {
        assert_eq!(preview_step(0.0), 0);
        assert_eq!(preview_step(0.502), 50);
        assert_eq!(preview_step(0.506), 51);
        assert_eq!(preview_step(3.0), 100);
        assert_eq!(preview_time(50, MINUTE), Duration::from_secs(30));
        assert_eq!(preview_time(100, MINUTE), MINUTE);
        assert_eq!(preview_time(250, MINUTE), MINUTE);
    }

    #[test]
    fn marks_are_ticks_at_their_share_of_the_video() {
        let marks = [
            Duration::from_secs(15),
            Duration::from_secs(60),
            Duration::from_secs(61),
        ];
        assert_eq!(mark_places(&marks, MINUTE), [0.25, 1.0]);
        assert_eq!(mark_places(&marks, Duration::ZERO), [] as [f32; 0]);
    }
}
