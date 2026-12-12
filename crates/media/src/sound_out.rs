//! The system's sound output.
//!
//! One output stays open for as long as its owner wants sound, and plays
//! whichever player's feed it was last given. `cpal` is used directly
//! rather than through a mixer, because the player needs to know exactly
//! which samples the device has taken: that is its clock.
//!
//! This is the one part of playback that tests do not cover: it needs a
//! real device.

use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};

use crate::{Error, SoundFeed, SoundFormat};

pub struct SoundOut {
    // Dropping the stream closes the device.
    _stream: cpal::Stream,
    format: SoundFormat,
    playing: Arc<Mutex<Option<SoundFeed>>>,
}

impl SoundOut {
    /// Opens the default output device in its own preferred format. Fails
    /// on a machine with no sound device; a player then runs without sound.
    pub fn open() -> Result<Self, Error> {
        let failed = |e: cpal::Error| Error::new("could not open the sound output", e);
        let device = cpal::default_host()
            .default_output_device()
            .ok_or_else(|| Error::new("could not open the sound output", "no device"))?;
        let supported = device.default_output_config().map_err(failed)?;
        if supported.sample_format() != cpal::SampleFormat::F32 {
            // Windows's shared mode and macOS both mix in 32-bit floats.
            return Err(Error::new(
                "could not open the sound output",
                format!("its format is {}", supported.sample_format()),
            ));
        }
        let config = supported.config();
        let format = SoundFormat {
            sample_rate: config.sample_rate,
            channels: config.channels,
        };
        let playing = Arc::new(Mutex::new(None::<SoundFeed>));
        let stream = device
            .build_output_stream(
                config,
                {
                    let playing = playing.clone();
                    move |out: &mut [f32], info: &cpal::OutputCallbackInfo| {
                        let feed = playing.lock().ok().and_then(|feed| feed.clone());
                        match feed {
                            Some(feed) => {
                                let timestamp = info.timestamp();
                                feed.fill(
                                    out,
                                    timestamp.playback.duration_since(timestamp.callback),
                                );
                            }
                            None => out.fill(0.0),
                        }
                    }
                },
                |e| log::warn!("sound output: {e}"),
                None,
            )
            .map_err(failed)?;
        stream.play().map_err(failed)?;
        Ok(Self {
            _stream: stream,
            format,
            playing,
        })
    }

    /// The format a player must decode sound into for this output.
    pub fn format(&self) -> SoundFormat {
        self.format
    }

    /// Plays this feed from now on, in place of any other. `None` is
    /// silence.
    pub fn play(&self, feed: Option<SoundFeed>) {
        if let Ok(mut playing) = self.playing.lock() {
            *playing = feed;
        }
    }
}

/// How long a sound played once may take before its output is closed
/// anyway.
const ONCE_WITHIN: Duration = Duration::from_secs(2);
/// How long the output stays open after the last sample was handed over,
/// for the device to play what it holds.
const DEVICE_HOLDS: Duration = Duration::from_millis(200);

/// Plays one short sound on the default output device, through an output
/// of its own, and returns when it has played. `sound` makes the samples
/// of one channel at the device's sample rate; every channel plays them.
pub(crate) fn play_once(sound: impl FnOnce(u32) -> Vec<f32>) -> Result<(), Error> {
    let failed = |e: cpal::Error| Error::new("could not open the sound output", e);
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| Error::new("could not open the sound output", "no device"))?;
    let supported = device.default_output_config().map_err(failed)?;
    if supported.sample_format() != cpal::SampleFormat::F32 {
        return Err(Error::new(
            "could not open the sound output",
            format!("its format is {}", supported.sample_format()),
        ));
    }
    let config = supported.config();
    let channels = usize::from(config.channels).max(1);
    let samples = sound(config.sample_rate);
    let (done, played) = mpsc::channel();
    let mut at = 0;
    let stream = device
        .build_output_stream(
            config,
            move |out: &mut [f32], _: &cpal::OutputCallbackInfo| {
                for frame in out.chunks_mut(channels) {
                    frame.fill(samples.get(at).copied().unwrap_or(0.0));
                    at += 1;
                }
                if at >= samples.len() {
                    // Nobody listens after the first.
                    let _ = done.send(());
                }
            },
            |e| log::warn!("sound output: {e}"),
            None,
        )
        .map_err(failed)?;
    stream.play().map_err(failed)?;
    if played.recv_timeout(ONCE_WITHIN).is_ok() {
        std::thread::sleep(DEVICE_HOLDS);
    }
    Ok(())
}
