//! Plays a video's sound with no window, to check the sound clock against
//! the time that passes: `cargo run -p recorder-media --example play -- <video>`.
//!
//! Pictures are taken as a window would take them, but more often than any
//! screen refreshes, and thrown away. Each second it prints the clock, how far it is from
//! the time that passed, and the picture counts.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use recorder_media::{Player, PlayerOptions, SoundOut};

fn main() -> Result<(), recorder_media::Error> {
    let path = PathBuf::from(std::env::args().nth(1).expect("usage: play <video>"));
    let sound_out = SoundOut::open()
        .inspect_err(|e| println!("{e}; playing without sound"))
        .ok();
    let player = Player::open(
        &path,
        PlayerOptions {
            sound: sound_out.as_ref().map(SoundOut::format),
            ..PlayerOptions::default()
        },
    )?;
    if let Some(sound_out) = &sound_out {
        println!("sound output: {:?}", sound_out.format());
        sound_out.play(Some(player.sound_feed()));
    }
    player.play();
    let started = Instant::now();
    let mut last_print = 0;
    let mut furthest = Duration::ZERO;
    while !player.ended() {
        if let Some(picture) = player.take_picture() {
            let late = player.position().saturating_sub(picture.at);
            furthest = furthest.max(late);
        }
        let seconds = started.elapsed().as_secs();
        if seconds > last_print {
            last_print = seconds;
            let clock = player.position();
            println!(
                "clock {clock:.3?}, {:+.3} s from the time passed, picture at most {furthest:.1?} behind, {:?}, decoded by {}",
                clock.as_secs_f64() - started.elapsed().as_secs_f64(),
                player.readout(),
                player.accelerator().unwrap_or("the processor"),
            );
            furthest = Duration::ZERO;
        }
        std::thread::sleep(Duration::from_millis(4));
    }
    Ok(())
}
