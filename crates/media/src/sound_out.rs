//! The system's sound output.
//!
//! One output stays open for as long as its owner wants sound, and plays
//! whichever player's feed it was last given. `cpal` is used directly
//! rather than through a mixer, because the player needs to know exactly
//! which samples the device has taken: that is its clock.
//!
//! This is the one part of playback that tests do not cover: it needs a
//! real device.

use std::sync::{Arc, Mutex};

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
