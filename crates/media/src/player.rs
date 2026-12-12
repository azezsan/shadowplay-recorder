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
//! Playback can run faster or slower than the video was made
//! ([`Player::set_speed`]): the clock then moves that much faster than the
//! sound device takes samples, and the sound is resampled to fit, so its
//! pitch rises and falls with the speed. A video can loop, be stepped one
//! picture at a time ([`Player::step`]), and be turned down or muted.
//!
//! Nothing here opens a device or a window, so tests drive a player by
//! calling its feed the way a device would.

use std::collections::VecDeque;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::{
    DecodeOptions, Decoded, Decoding, Error, Facts, MAX_PICTURE_WIDTH, Picture, SoundFormat,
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
/// One picture's time in a video that does not say its rate.
const UNKNOWN_FRAME_TIME: Duration = Duration::from_nanos(1_000_000_000 / 30);
/// The slowest and fastest a video is played.
const SPEEDS: std::ops::RangeInclusive<f32> = 0.1..=8.0;
/// How far sound may be from where it is expected before it is moved.
const SOUND_SLACK: Duration = Duration::from_millis(5);
/// Look back (#89): how often a player that follows a recording in
/// progress looks for what was written since.
const LOOK_EVERY: Duration = Duration::from_millis(100);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerOptions {
    /// The sound device's format. `None` plays without sound, on the time
    /// that passes.
    pub sound: Option<SoundFormat>,
    /// Pictures wider than this are scaled down.
    pub max_width: u32,
    /// Whether to try decoding on the graphics card.
    pub hardware: bool,
    /// Whether an HDR video's pictures keep their HDR signal, as
    /// [`DecodeOptions::keep_hdr`] says. For a player whose pictures go
    /// through the renderer.
    pub keep_hdr: bool,
    /// Which of the file's sound tracks is heard, counting from zero. A
    /// track the file does not have plays as silence.
    pub sound_track: usize,
}

impl Default for PlayerOptions {
    fn default() -> Self {
        Self {
            sound: None,
            max_width: MAX_PICTURE_WIDTH,
            hardware: true,
            keep_hdr: false,
            sound_track: 0,
        }
    }
}

/// What a player does to each decoded picture before the picture waits its
/// turn: the renderer's place in playback. It runs on the decoder thread,
/// so the window never waits for it. The picture it returns keeps the times
/// of the one it was given.
pub type PictureFinish = Box<dyn FnMut(Picture) -> Picture + Send>;

/// Which way [`Player::step`] moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// To the picture before the one on show.
    Back,
    /// To the picture after it.
    Forward,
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
    /// The video's length in microseconds. It only changes for a recording
    /// in progress, which grows.
    length: AtomicU64,
    /// Look back (#89): the video is a recording in progress. Its end is
    /// not the end of playback: the player waits there for more.
    following: bool,
    has_picture: bool,
    /// How long one picture stays up; a step moves by it.
    frame_time: Duration,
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
    /// How fast the clock runs against the time that passes: 1 is as the
    /// video was made.
    speed: f32,
    /// Start over at the end instead of stopping there.
    looping: bool,
    /// From 0 to 1, as a volume slider shows it.
    volume: f32,
    muted: bool,
    /// When the video first shows the picture last handed to the window.
    shown_at: Option<Duration>,
    /// How far into the sound queue's first frame the device has read, as
    /// a fraction of a frame. Only speeds other than 1 leave one.
    sound_phase: f64,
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
    /// How much of the video goes by for each second that passes.
    rate: f32,
}

impl Clock {
    fn still(at: Duration) -> Self {
        Self {
            at,
            since: None,
            limit: None,
            behind: Duration::ZERO,
            rate: 1.0,
        }
    }

    fn position(&self, now: Instant) -> Duration {
        let Some(since) = self.since else {
            return self.at;
        };
        let run = now.saturating_duration_since(since).mul_f32(self.rate);
        (self.at + self.limit.map_or(run, |limit| run.min(limit)))
            .saturating_sub(self.behind.mul_f32(self.rate))
    }

    fn hold(&mut self, now: Instant) {
        *self = Self::still(self.position(now));
    }
}

impl Player {
    /// Opens a video, paused on its first picture.
    pub fn open(path: &Path, options: PlayerOptions) -> Result<Self, Error> {
        Self::open_through(path, options, Box::new(|picture| picture))
    }

    /// Opens a video as [`open`](Self::open) does, with every picture
    /// passed through `finish` on its way to the queue.
    pub fn open_through(
        path: &Path,
        options: PlayerOptions,
        finish: PictureFinish,
    ) -> Result<Self, Error> {
        let media = crate::open(path)?;
        let facts = media.facts().clone();
        // Sound is the clock only when there is sound to hear.
        let sound = options.sound.filter(|_| !facts.sound_tracks.is_empty());
        let decoder = media.decoder(DecodeOptions {
            max_width: options.max_width,
            sound,
            sound_track: options.sound_track,
            hardware: options.hardware,
            keep_hdr: options.keep_hdr,
        })?;
        Self::open_over(Box::new(decoder), facts, sound, finish)
    }

    /// Plays whatever `decoding` gives: a video, or parts of one. `facts`
    /// are what the player says of it, with the length it plays for, and
    /// `sound` the device's format when there is sound to be the clock.
    pub fn open_over(
        decoder: Box<dyn Decoding>,
        facts: Facts,
        sound: Option<SoundFormat>,
        finish: PictureFinish,
    ) -> Result<Self, Error> {
        Self::over(decoder, facts, sound, finish, false)
    }

    /// Look back (#89): opens a recording that is still being written,
    /// paused on its first picture. Its [`length`](Self::length) grows as
    /// the recorder writes, and playback that reaches the end of what is
    /// written waits there for more instead of ending. The file is only
    /// read. Fails for a video that is not written in pieces.
    pub fn follow(
        path: &Path,
        options: PlayerOptions,
        finish: PictureFinish,
    ) -> Result<Self, Error> {
        let mut decoder = crate::Decoder::follow(
            path,
            DecodeOptions {
                max_width: options.max_width,
                sound: options.sound,
                sound_track: 0,
                hardware: options.hardware,
                keep_hdr: options.keep_hdr,
            },
        )?;
        let facts = decoder.facts();
        let sound = options.sound.filter(|_| !facts.sound_tracks.is_empty());
        Self::over(Box::new(decoder), facts, sound, finish, true)
    }

    fn over(
        decoder: Box<dyn Decoding>,
        facts: Facts,
        sound: Option<SoundFormat>,
        finish: PictureFinish,
        following: bool,
    ) -> Result<Self, Error> {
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
                speed: 1.0,
                looping: false,
                volume: 1.0,
                muted: false,
                shown_at: None,
                sound_phase: 0.0,
            }),
            changed: Condvar::new(),
            length: AtomicU64::new(micros(facts.length)),
            following,
            has_picture,
            frame_time: facts
                .picture
                .as_ref()
                .map(|picture| picture.frame_rate.frame_time())
                .filter(|time| !time.is_zero())
                .unwrap_or(UNKNOWN_FRAME_TIME),
            sound,
        });
        let decoder_thread = std::thread::Builder::new()
            .name("video decoder".into())
            .spawn({
                let shared = shared.clone();
                move || shared.decode(decoder, finish)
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

    /// How long the video is. For a recording in progress, how much of it
    /// is written by now.
    pub fn length(&self) -> Duration {
        self.shared.length()
    }

    /// Whether this plays a recording in progress
    /// ([`follow`](Self::follow)).
    pub fn is_following(&self) -> bool {
        self.shared.following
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

    /// Moves one picture back or forward and pauses there. At the first
    /// picture a step back does nothing, as does a step forward at the
    /// last. The picture is the next one
    /// [`take_picture`](Self::take_picture) returns.
    pub fn step(&self, direction: Direction) {
        let now = Instant::now();
        let mut state = self.shared.settled(now);
        state.clock.hold(now);
        state.playing = false;
        // While the picture of an earlier step or seek is still owed, the
        // clock says where that one is.
        let owed = state.first_due;
        let position = state.clock.position(now);
        let frame = self.shared.frame_time;
        match direction {
            Direction::Forward => {
                if owed {
                    if state.pictures.len() < 2 {
                        // The owed picture is still being decoded, so the
                        // one after it cannot be named yet.
                        return;
                    }
                    state.pictures.pop_front();
                }
                match state.pictures.front().map(|picture| picture.at) {
                    // The decoder runs ahead, so the next picture is
                    // usually waiting: no seek is needed.
                    Some(next) => {
                        self.shared.move_to(&mut state, next);
                        state.first_due = true;
                    }
                    None if state.decoded_to_the_end => {}
                    None => {
                        let from = state.shown_at.unwrap_or(position);
                        self.shared.seek(&mut state, from + frame * 3 / 2);
                    }
                }
            }
            Direction::Back => {
                // A time in the middle of the picture wanted, so that a
                // rounded time stamp cannot give its neighbour.
                let to = match state.pictures.front().filter(|_| owed) {
                    Some(owed) => owed.starts.checked_sub(frame / 2),
                    // Still being decoded: the clock is where it was
                    // asked for, which is some way into its stay.
                    None if owed => position.checked_sub(frame),
                    None => {
                        let from = state.shown_at.unwrap_or(position);
                        from.checked_sub(frame / 2)
                    }
                };
                if let Some(to) = to {
                    self.shared.seek(&mut state, to);
                }
            }
        }
    }

    /// Plays this many times as fast as the video was made, from where it
    /// is. Sound keeps in step and changes pitch with the speed.
    pub fn set_speed(&self, speed: f32) {
        let now = Instant::now();
        let mut state = self.shared.settled(now);
        state.clock.hold(now);
        state.speed = speed.clamp(*SPEEDS.start(), *SPEEDS.end());
        self.shared.run_clock(&mut state, now);
    }

    pub fn speed(&self) -> f32 {
        self.shared.lock().speed
    }

    /// Whether the video starts over at its end instead of stopping.
    pub fn set_looping(&self, looping: bool) {
        self.shared.lock().looping = looping;
    }

    pub fn is_looping(&self) -> bool {
        self.shared.lock().looping
    }

    /// How loud the sound is, from 0 to 1 as a volume slider shows it.
    /// What the device is handed is scaled by its square.
    pub fn set_volume(&self, volume: f32) {
        self.shared.lock().volume = volume.clamp(0.0, 1.0);
    }

    pub fn volume(&self) -> f32 {
        self.shared.lock().volume
    }

    /// A muted video plays on in silence; its volume is kept.
    pub fn set_muted(&self, muted: bool) {
        self.shared.lock().muted = muted;
    }

    pub fn is_muted(&self) -> bool {
        self.shared.lock().muted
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
        state.shown_at = Some(picture.starts);
        state.shown += 1;
        self.shared.changed.notify_all();
        Some(picture)
    }

    /// When the video first shows the picture last handed to the window:
    /// the picture on show. `None` before the first one is taken.
    pub fn shown_at(&self) -> Option<Duration> {
        self.shared.lock().shown_at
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
        let speed = f64::from(state.speed);
        // How many frames of `out` were filled, and how many frames of
        // the video's sound that used up.
        let (filled, used) = if state.speed == 1.0 {
            state.sound_phase = 0.0;
            let from_queue = wanted.min(state.sound.len() / channels);
            for (sample, queued) in out
                .iter_mut()
                .zip(state.sound.drain(..from_queue * channels))
            {
                *sample = queued;
            }
            (from_queue, from_queue)
        } else {
            // Faster or slower: each frame handed over is read `speed`
            // frames further on, between the two frames around that place.
            let waiting = state.sound.len() / channels;
            let mut place = state.sound_phase;
            let mut filled = 0;
            while filled < wanted && (place as usize) + 1 < waiting {
                let first = place as usize;
                let between = (place - first as f64) as f32;
                for channel in 0..channels {
                    let a = state.sound[first * channels + channel];
                    let b = state.sound[(first + 1) * channels + channel];
                    out[filled * channels + channel] = a + (b - a) * between;
                }
                filled += 1;
                place += speed;
            }
            // The last frame of a track has no frame after it to read
            // towards, so it goes unheard rather than staying queued.
            let used = if filled < wanted && state.decoded_to_the_end {
                waiting
            } else {
                (place as usize).min(waiting)
            };
            state.sound.drain(..used * channels);
            state.sound_phase = (place - used as f64).max(0.0);
            (filled, used)
        };
        out[filled * channels..].fill(0.0);
        let gain = if state.muted {
            0.0
        } else {
            state.volume * state.volume
        };
        if gain != 1.0 {
            for sample in &mut out[..filled * channels] {
                *sample *= gain;
            }
        }
        // Silence counts as heard when no more sound is coming for now:
        // past the end of the sound track, or in a hole in it. Otherwise
        // the queue is only short for a moment and the clock waits.
        let hole = state.decoded_to_the_end || state.pictures.len() >= MOST_PICTURES;
        let heard = if filled < wanted && hole {
            used + ((wanted - filled) as f64 * speed) as usize
        } else {
            used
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
            rate: state.speed,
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
        let length = self.length();
        // A recording in progress that is played up to what is written:
        // the clock waits there for the recorder.
        if self.following
            && !drained
            && state.playing
            && state.pictures.is_empty()
            && state.sound.is_empty()
            && state.clock.position(now) >= length
        {
            state.clock = Clock::still(length);
        }
        if state.playing && drained && state.sound.is_empty() && state.clock.position(now) >= length
        {
            if state.looping {
                // Starts over and plays on.
                self.seek(&mut state, Duration::ZERO);
                return state;
            }
            state.playing = false;
            state.ended = true;
            state.clock = Clock::still(length);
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
            state.clock.rate = state.speed;
        }
    }

    fn position(&self, state: &State, now: Instant) -> Duration {
        state.clock.position(now).min(self.length())
    }

    fn length(&self) -> Duration {
        Duration::from_micros(self.length.load(Ordering::Relaxed))
    }

    fn seek(&self, state: &mut State, to: Duration) {
        let to = to.min(self.length());
        state.generation += 1;
        state.seek = Some(to);
        state.pictures.clear();
        state.sound.clear();
        state.sound_at = to;
        state.sound_phase = 0.0;
        state.clock = Clock::still(to);
        state.first_due = self.has_picture;
        state.decoded_to_the_end = false;
        state.ended = false;
        self.changed.notify_all();
    }

    /// Moves the clock on to `to`, the time of a picture that is already
    /// decoded, and drops the sound before it so that sound and picture
    /// resume together.
    fn move_to(&self, state: &mut State, to: Duration) {
        if let Some(format) = self.sound.filter(|_| to > state.sound_at) {
            let channels = usize::from(format.channels).max(1);
            let skipped = (to - state.sound_at).as_secs_f64() * f64::from(format.sample_rate);
            let samples = (skipped as usize * channels).min(state.sound.len());
            // Sound still on its way for before `to` is cut when it
            // arrives: it is late by then.
            state.sound.drain(..samples);
            state.sound_phase = 0.0;
        }
        // Sound up to `sound_at` is already with the device; the clock
        // catches up with it when playing resumes.
        state.sound_at = state.sound_at.max(to);
        state.clock = Clock::still(to);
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
    fn decode(&self, mut decoder: Box<dyn Decoding>, mut finish: PictureFinish) {
        let mut generation = 0;
        // Where the last seek went, until a picture comes from there.
        let mut sought: Option<Duration> = None;
        let mut reach = self.frame_time;
        loop {
            {
                let mut state = self.lock();
                while !state.stop
                    && state.seek.is_none()
                    && (state.decoded_to_the_end || self.full(&state))
                {
                    if self.following {
                        // Resting, it still learns how much is written.
                        let (waited, _) = self
                            .changed
                            .wait_timeout(state, LOOK_EVERY)
                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                        drop(waited);
                        self.length
                            .store(micros(decoder.written()), Ordering::Relaxed);
                        state = self.lock();
                        continue;
                    }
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
                    sought = Some(to);
                    reach = self.frame_time;
                    drop(state);
                    if let Err(e) = decoder.seek(to) {
                        self.fail(generation, e);
                    }
                    continue;
                }
            }
            let decoded = match decoder.next() {
                Ok(Some(Decoded::Picture(picture))) => {
                    let (at, starts) = (picture.at, picture.starts);
                    let mut finished = finish(picture);
                    (finished.at, finished.starts) = (at, starts);
                    Ok(Some(Decoded::Picture(finished)))
                }
                other => other,
            };
            let mut state = self.lock();
            if state.generation != generation {
                // A seek came while this was being decoded.
                continue;
            }
            match decoded {
                Ok(Some(Decoded::Picture(picture))) => {
                    sought = None;
                    state.accelerator = decoder.accelerator();
                    state.pictures.push_back(picture);
                }
                Ok(Some(Decoded::Sound(sound))) => self.queue_sound(&mut state, sound),
                Ok(None) => {
                    // A seek to the very end, or past the last picture in
                    // a file whose sound runs longer, finds no picture.
                    // The last one is what belongs on show: look for it
                    // further and further back.
                    if let Some(to) = sought.filter(|to| self.has_picture && !to.is_zero()) {
                        drop(state);
                        let back = to.saturating_sub(reach);
                        sought = Some(back);
                        reach *= 2;
                        if let Err(e) = decoder.seek(back) {
                            self.fail(generation, e);
                        }
                        continue;
                    }
                    if self.following {
                        // The end of what is written: more may come.
                        drop(state);
                        match decoder.grown() {
                            Ok(grown) => {
                                self.length
                                    .store(micros(decoder.written()), Ordering::Relaxed);
                                if !grown {
                                    let state = self.lock();
                                    if !state.stop && state.seek.is_none() {
                                        drop(
                                            self.changed
                                                .wait_timeout(state, LOOK_EVERY)
                                                .unwrap_or_else(std::sync::PoisonError::into_inner),
                                        );
                                    }
                                }
                            }
                            Err(e) => self.fail(generation, e),
                        }
                        continue;
                    }
                    state.decoded_to_the_end = true;
                }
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

fn micros(time: Duration) -> u64 {
    u64::try_from(time.as_micros()).unwrap_or(u64::MAX)
}

fn frames_time(frames: usize, sample_rate: u32) -> Duration {
    Duration::from_nanos(frames as u64 * 1_000_000_000 / u64::from(sample_rate.max(1)))
}
