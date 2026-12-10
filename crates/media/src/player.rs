//! Playing a video: which picture belongs on screen right now.
//!
//! A player decodes on its own thread into two short queues, pictures and
//! sound. The sound device pulls samples through a [`SoundFeed`], and the
//! samples it has pulled are the clock: the sound clock is the master. The
//! window asks [`Player::take_picture`] once per refresh and gets the
//! newest picture that is due by that clock; pictures it came too late for
//! are dropped and counted. A file without sound, or a machine without a
//! sound device, runs on the time that passes instead.
//!
//! The queues are what keep memory flat: the decoder waits while they are
//! full, and a picture leaves the player the moment it is taken.
//!
//! Nothing here opens a device or a window, so tests drive a player by
//! calling its feed the way a device would.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{
    DecodeOptions, Decoded, Decoder, Error, Facts, MAX_PICTURE_WIDTH, Picture, SoundFormat,
};

/// Pictures decoded ahead of the clock before the decoder rests.
const PICTURES_AHEAD: usize = 4;
/// Sound decoded ahead of the clock before the decoder rests.
const SOUND_AHEAD: Duration = Duration::from_millis(200);
/// The decoder rests at this many waiting pictures even if sound is still
/// short, so a file that stores its sound far from its pictures cannot
/// fill memory. At 1920 by 1080 a picture is 8 MB.
const MOST_PICTURES: usize = 8;
/// And at this much waiting sound, for the same reason.
const MOST_SOUND: Duration = Duration::from_secs(3);
/// A gap in a sound track shorter than this is filled with silence so the
/// sound after it stays in step. A longer one is not worth the memory.
const LONGEST_GAP: Duration = Duration::from_secs(10);
/// How far sound may be from where it is expected before it is moved.
const SOUND_SLACK: Duration = Duration::from_millis(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerOptions {
    /// The sound device's format. `None` plays without sound, on the time
    /// that passes.
    pub sound: Option<SoundFormat>,
    /// Pictures wider than this are scaled down.
    pub max_width: u32,
    /// Whether to try decoding on the graphics card.
    pub hardware: bool,
}

impl Default for PlayerOptions {
    fn default() -> Self {
        Self {
            sound: None,
            max_width: MAX_PICTURE_WIDTH,
            hardware: true,
        }
    }
}

/// The counts behind the window's readout.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Readout {
    /// Pictures handed to the window.
    pub shown: u64,
    /// Pictures the window was too late for.
    pub dropped: u64,
    /// Pictures decoded and not yet due.
    pub pictures_waiting: usize,
}

/// One video being played. Dropping it stops its decoder thread.
pub struct Player {
    shared: Arc<Shared>,
    facts: Facts,
    decoder_thread: Option<JoinHandle<()>>,
}

/// What a sound device needs from a player: its samples.
#[derive(Clone)]
pub struct SoundFeed(Arc<Shared>);

struct Shared {
    state: Mutex<State>,
    /// Wakes the decoder thread: room in a queue, a seek, or the end.
    changed: Condvar,
    length: Duration,
    has_picture: bool,
    /// The device's format when sound is the clock, `None` when the time
    /// that passes is.
    sound: Option<SoundFormat>,
}

struct State {
    pictures: VecDeque<Picture>,
    /// Interleaved samples waiting for the device.
    sound: VecDeque<f32>,
    /// Where the sound queue's first sample belongs.
    sound_at: Duration,
    clock: Clock,
    playing: bool,
    /// After opening or seeking: the first picture decoded is due at
    /// once, playing or paused, and the clock and the sound wait for it
    /// to be decoded.
    first_due: bool,
    /// A seek the decoder thread has not started yet.
    seek: Option<Duration>,
    /// Counts seeks, so what was decoded for an older position is dropped.
    generation: u64,
    decoded_to_the_end: bool,
    ended: bool,
    stop: bool,
    shown: u64,
    dropped: u64,
    accelerator: Option<&'static str>,
    error: Option<Error>,
}

/// A position that stands still, or runs with time from a known instant.
#[derive(Clone, Copy)]
struct Clock {
    at: Duration,
    /// When `at` was true. `None` while standing still.
    since: Option<Instant>,
    /// How far it may run from `at`: the sound handed to the device.
    limit: Option<Duration>,
    /// How long the device takes to make handed-over sound heard.
    behind: Duration,
}

impl Clock {
    fn still(at: Duration) -> Self {
        Self {
            at,
            since: None,
            limit: None,
            behind: Duration::ZERO,
        }
    }

    fn position(&self, now: Instant) -> Duration {
        let Some(since) = self.since else {
            return self.at;
        };
        let run = now.saturating_duration_since(since);
        (self.at + self.limit.map_or(run, |limit| run.min(limit))).saturating_sub(self.behind)
    }

    fn hold(&mut self, now: Instant) {
        *self = Self::still(self.position(now));
    }
}

impl Player {
    /// Opens a video, paused on its first picture.
    pub fn open(path: &Path, options: PlayerOptions) -> Result<Self, Error> {
        let media = crate::open(path)?;
        let facts = media.facts().clone();
        // Sound is the clock only when there is sound to hear.
        let sound = options.sound.filter(|_| !facts.sound_tracks.is_empty());
        let decoder = media.decoder(DecodeOptions {
            max_width: options.max_width,
            sound,
            sound_track: 0,
            hardware: options.hardware,
        })?;
        let has_picture = facts.picture.is_some();
        let shared = Arc::new(Shared {
            state: Mutex::new(State {
                pictures: VecDeque::new(),
                sound: VecDeque::new(),
                sound_at: Duration::ZERO,
                clock: Clock::still(Duration::ZERO),
                playing: false,
                first_due: has_picture,
                seek: None,
                generation: 0,
                decoded_to_the_end: false,
                ended: false,
                stop: false,
                shown: 0,
                dropped: 0,
                accelerator: None,
                error: None,
            }),
            changed: Condvar::new(),
            length: facts.length,
            has_picture,
            sound,
        });
        let decoder_thread = std::thread::Builder::new()
            .name("video decoder".into())
            .spawn({
                let shared = shared.clone();
                move || shared.decode(decoder)
            })
            .map_err(|e| Error::new("could not start the decoder thread", e))?;
        Ok(Self {
            shared,
            facts,
            decoder_thread: Some(decoder_thread),
        })
    }

    pub fn facts(&self) -> &Facts {
        &self.facts
    }

    /// Starts or resumes. After the end it starts over.
    pub fn play(&self) {
        let now = Instant::now();
        let mut state = self.shared.settled(now);
        if state.ended {
            self.shared.seek(&mut state, Duration::ZERO);
        }
        state.playing = true;
        self.shared.run_clock(&mut state, now);
    }

    pub fn pause(&self) {
        let now = Instant::now();
        let mut state = self.shared.settled(now);
        state.clock.hold(now);
        state.playing = false;
    }

    pub fn is_playing(&self) -> bool {
        self.shared.settled(Instant::now()).playing
    }

    /// Jumps to `to`, playing or paused as before. The picture at that
    /// time is the next one [`take_picture`](Self::take_picture) returns.
    pub fn seek(&self, to: Duration) {
        let mut state = self.shared.settled(Instant::now());
        self.shared.seek(&mut state, to);
    }

    /// Where playback is: the time of the sound being heard.
    pub fn position(&self) -> Duration {
        let now = Instant::now();
        let state = self.shared.settled(now);
        self.shared.position(&state, now)
    }

    /// Whether the video played to its end. Playing or seeking clears it.
    pub fn ended(&self) -> bool {
        self.shared.settled(Instant::now()).ended
    }

    /// The picture to show now, if it is not the one already taken. The
    /// window calls this once per refresh.
    pub fn take_picture(&self) -> Option<Picture> {
        let now = Instant::now();
        let mut state = self.shared.settled(now);
        if !state.first_due && !state.playing {
            return None;
        }
        // The first picture after opening or seeking is due whatever the
        // clock says. After that, the newest one the clock has reached.
        let mut due = if state.first_due {
            state.pictures.pop_front()
        } else {
            None
        };
        if state.playing {
            let position = state.clock.position(now);
            while state.pictures.front().is_some_and(|p| p.at <= position) {
                if due.replace(state.pictures.pop_front()?).is_some() {
                    state.dropped += 1;
                }
            }
        }
        let picture = due?;
        state.first_due = false;
        state.shown += 1;
        self.shared.changed.notify_all();
        Some(picture)
    }

    /// Whether a picture is owed to the window even though nothing is
    /// playing: the first one after opening or seeking, which may still
    /// be on its way through the decoder.
    pub fn picture_due(&self) -> bool {
        self.shared.settled(Instant::now()).first_due
    }

    pub fn readout(&self) -> Readout {
        let state = self.shared.lock();
        Readout {
            shown: state.shown,
            dropped: state.dropped,
            pictures_waiting: state.pictures.len(),
        }
    }

    /// The graphics-card decoder in use, or `None` for the processor.
    pub fn accelerator(&self) -> Option<&'static str> {
        self.shared.lock().accelerator
    }

    /// Whether the decoder has reached the end of the file. Playback ends
    /// later, when what it decoded has been shown and heard.
    pub fn decoded_to_the_end(&self) -> bool {
        self.shared.lock().decoded_to_the_end
    }

    /// Why decoding stopped early, if it did.
    pub fn error(&self) -> Option<Error> {
        self.shared.lock().error.clone()
    }

    /// The samples for a sound device in the format given when opening.
    pub fn sound_feed(&self) -> SoundFeed {
        SoundFeed(self.shared.clone())
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        self.shared.lock().stop = true;
        self.shared.changed.notify_all();
        if let Some(thread) = self.decoder_thread.take() {
            let _ = thread.join();
        }
    }
}

impl SoundFeed {
    /// Fills `out` with the next samples to be heard, or silence when the
    /// player is paused or has none. A device calls this from its own
    /// thread each time it wants more, saying how long it takes
    /// (`latency`) before what it is given now is heard.
    pub fn fill(&self, out: &mut [f32], latency: Duration) {
        let shared = &self.0;
        let now = Instant::now();
        let mut state = shared.settled(now);
        let waiting = shared.waiting_for_first_picture(&state);
        let Some(format) = shared.sound.filter(|_| state.playing && !waiting) else {
            out.fill(0.0);
            return;
        };
        let channels = usize::from(format.channels).max(1);
        let wanted = out.len() / channels;
        let from_queue = wanted.min(state.sound.len() / channels);
        for (sample, queued) in out
            .iter_mut()
            .zip(state.sound.drain(..from_queue * channels))
        {
            *sample = queued;
        }
        out[from_queue * channels..].fill(0.0);
        // Silence counts as heard when no more sound is coming for now:
        // past the end of the sound track, or in a hole in it. Otherwise
        // the queue is only short for a moment and the clock waits.
        let hole = state.decoded_to_the_end || state.pictures.len() >= MOST_PICTURES;
        let heard = if from_queue < wanted && hole {
            wanted
        } else {
            from_queue
        };
        if heard == 0 {
            state.clock.hold(now);
            return;
        }
        let time = frames_time(heard, format.sample_rate);
        state.clock = Clock {
            at: state.sound_at,
            since: Some(now),
            limit: Some(time),
            behind: latency,
        };
        state.sound_at += time;
        shared.changed.notify_all();
    }
}

impl Shared {
    fn lock(&self) -> MutexGuard<'_, State> {
        // A panic while holding the lock leaves nothing half-written that
        // matters more than going on.
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Locks the state and brings it up to `now`: gives up waiting for a
    /// first picture that will never come, and ends playback at the end.
    fn settled(&self, now: Instant) -> MutexGuard<'_, State> {
        let mut state = self.lock();
        let drained = state.decoded_to_the_end && state.pictures.is_empty();
        if state.first_due && drained {
            state.first_due = false;
        }
        self.run_clock(&mut state, now);
        if state.playing
            && drained
            && state.sound.is_empty()
            && state.clock.position(now) >= self.length
        {
            state.playing = false;
            state.ended = true;
            state.clock = Clock::still(self.length);
        }
        state
    }

    /// Whether playback is held until the decoder has the first picture
    /// after opening or seeking, so sound and picture start together.
    fn waiting_for_first_picture(&self, state: &State) -> bool {
        state.first_due && state.pictures.is_empty() && !state.decoded_to_the_end
    }

    /// Without sound the clock is the time that passes: this starts it
    /// when playback may run. With sound, the feed moves the clock.
    fn run_clock(&self, state: &mut State, now: Instant) {
        if self.sound.is_none()
            && state.playing
            && state.clock.since.is_none()
            && !self.waiting_for_first_picture(state)
        {
            state.clock.since = Some(now);
        }
    }

    fn position(&self, state: &State, now: Instant) -> Duration {
        state.clock.position(now).min(self.length)
    }

    fn seek(&self, state: &mut State, to: Duration) {
        let to = to.min(self.length);
        state.generation += 1;
        state.seek = Some(to);
        state.pictures.clear();
        state.sound.clear();
        state.sound_at = to;
        state.clock = Clock::still(to);
        state.first_due = self.has_picture;
        state.decoded_to_the_end = false;
        state.ended = false;
        self.changed.notify_all();
    }

    /// Whether the decoder should rest: enough is waiting to be shown and
    /// heard.
    fn full(&self, state: &State) -> bool {
        let sound_waiting = self.sound.map(|format| {
            let frames = state.sound.len() / usize::from(format.channels).max(1);
            frames_time(frames, format.sample_rate)
        });
        let enough_pictures = !self.has_picture || state.pictures.len() >= PICTURES_AHEAD;
        let enough_sound = sound_waiting.is_none_or(|waiting| waiting >= SOUND_AHEAD);
        (enough_pictures && enough_sound)
            || state.pictures.len() >= MOST_PICTURES
            || sound_waiting.is_some_and(|waiting| waiting >= MOST_SOUND)
    }

    /// The decoder thread: keeps the queues topped up until the player is
    /// dropped.
    fn decode(&self, mut decoder: Decoder) {
        let mut generation = 0;
        loop {
            {
                let mut state = self.lock();
                while !state.stop
                    && state.seek.is_none()
                    && (state.decoded_to_the_end || self.full(&state))
                {
                    state = self
                        .changed
                        .wait(state)
                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                }
                if state.stop {
                    return;
                }
                if let Some(to) = state.seek.take() {
                    generation = state.generation;
                    drop(state);
                    if let Err(e) = decoder.seek(to) {
                        self.fail(generation, e);
                    }
                    continue;
                }
            }
            let decoded = decoder.next();
            let mut state = self.lock();
            if state.generation != generation {
                // A seek came while this was being decoded.
                continue;
            }
            match decoded {
                Ok(Some(Decoded::Picture(picture))) => {
                    state.accelerator = decoder.accelerator();
                    state.pictures.push_back(picture);
                }
                Ok(Some(Decoded::Sound(sound))) => self.queue_sound(&mut state, sound),
                Ok(None) => state.decoded_to_the_end = true,
                Err(e) => {
                    drop(state);
                    self.fail(generation, e);
                }
            }
        }
    }

    fn fail(&self, generation: u64, error: Error) {
        log::error!("playback stopped: {error}");
        let mut state = self.lock();
        if state.generation == generation {
            state.error = Some(error);
            state.decoded_to_the_end = true;
        }
    }

    /// Adds decoded sound to the queue where it belongs in time: after a
    /// hole in the track it is preceded by silence, and sound for a time
    /// the clock already passed in silence is cut.
    fn queue_sound(&self, state: &mut State, mut sound: crate::Sound) {
        let Some(format) = self.sound else {
            return;
        };
        let channels = usize::from(format.channels).max(1);
        let rate = format.sample_rate;
        let expected = state.sound_at + frames_time(state.sound.len() / channels, rate);
        if sound.at > expected + SOUND_SLACK {
            let gap = (sound.at - expected).min(LONGEST_GAP);
            let frames = (gap.as_secs_f64() * f64::from(rate)) as usize;
            let silence = std::iter::repeat_n(0.0, frames * channels);
            state.sound.extend(silence);
        } else if sound.at + SOUND_SLACK < expected {
            let late = ((expected - sound.at).as_secs_f64() * f64::from(rate)) as usize;
            sound
                .samples
                .drain(..(late * channels).min(sound.samples.len()));
        }
        state.sound.extend(sound.samples);
    }
}

fn frames_time(frames: usize, sample_rate: u32) -> Duration {
    Duration::from_nanos(frames as u64 * 1_000_000_000 / u64::from(sample_rate.max(1)))
}
