//! Instant replay kept in a ring file (#82), on OBS's side: an OBS output
//! of the project's own that hands every encoded packet to a
//! [`RingKeeper`] instead of keeping it in memory.
//!
//! It is attached to the same video and sound encoders as the file writer
//! and the replay buffers, so it shares their encode. OBS calls the output
//! back on its own threads, which know nothing of [`Obs`]; what they need
//! is in [`STATE`], and there is one ring at a time.
//!
//! None of this can run on macOS, and none of it was run on Windows when
//! it was written: `docs/apis/libobs.md` says what it relies on and what a
//! Windows PC has to show.

use std::ffi::{CStr, c_char, c_void};
use std::sync::{Arc, Mutex, MutexGuard, Once};

use libobs_wrapper::data::output::{ObsOutputRef, ObsOutputTrait};
use libobs_wrapper::sys::MAX_AUDIO_MIXES;
use libobs_wrapper::utils::{ObsError, OutputInfo};
use libobs_wrapper::{run_with_obs, sys};
use recorder_core::recorder_process::protocol::{ReplayKeep, RingAsk};
use recorder_core::replay_ring::{AccountGuard, Packet, Stream, StreamKind};

use super::{Obs, REPLAY_STOPS_WITHIN};
use crate::ring::RingKeeper;

/// The output's id in OBS.
const ID: &CStr = c"recorder_ring_output";
/// The video codecs a clip can be made of, as OBS names them.
const VIDEO_CODECS: &CStr = c"h264;hevc;av1";
const SOUND_CODECS: &CStr = c"aac";
/// The most sound tracks an output has.
const TRACKS: usize = MAX_AUDIO_MIXES as usize;

/// What the output's callbacks share with [`Obs`].
struct State {
    /// The ring the next start makes.
    asked: Option<Asked>,
    /// Shared, so that nothing waits for the disk under the lock the
    /// encoders' threads take for every packet.
    keeper: Option<Arc<RingKeeper>>,
    /// Why the last start made no ring, until [`Obs`] takes it.
    failure: Option<String>,
    /// The ring's stream for each of the output's sound tracks.
    tracks: [Option<u8>; TRACKS],
}

struct Asked {
    ring: RingAsk,
    seconds: u32,
    frames_per_second: u32,
}

static STATE: Mutex<State> = Mutex::new(State {
    asked: None,
    keeper: None,
    failure: None,
    tracks: [None; TRACKS],
});

/// A callback that panicked while it held the state leaves it as it was.
fn state() -> MutexGuard<'static, State> {
    STATE
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The ring being fed, if one is.
fn kept() -> Option<Arc<RingKeeper>> {
    state().keeper.clone()
}

/// What [`Obs`] keeps for the ring.
#[derive(Default)]
pub(super) struct Rings {
    /// The ring output of each pipeline that had one: (the pipeline's
    /// index, the output). Built on first use, as the file writer is.
    outputs: Vec<(usize, ObsOutputRef)>,
    /// The output that feeds the ring now.
    kept: Option<ObsOutputRef>,
    /// Why the ring asked for is not kept, until the app is told.
    failure: Option<String>,
}

impl Obs {
    /// Starts feeding a ring file from the pipeline's encoders. A ring
    /// that cannot be made is not an error here: [`Obs::ring_failure`]
    /// says why, so that the app keeps instant replay in memory instead.
    pub(super) fn keep_in_ring(
        &mut self,
        index: usize,
        keep: &ReplayKeep,
        ring: &RingAsk,
    ) -> Result<(), ObsError> {
        static REGISTERED: Once = Once::new();
        let mut registered = Ok(());
        REGISTERED.call_once(|| {
            registered = run_with_obs!(self.context.runtime(), (), move || unsafe {
                // SAFETY: OBS copies the description; the texts it points
                // at are constants.
                let info = description();
                sys::obs_register_output_s(&info, size_of::<sys::obs_output_info>());
            });
        });
        registered?;

        let existing = self
            .ring
            .outputs
            .iter()
            .find(|(of, _)| *of == index)
            .map(|(_, output)| output.clone());
        let output = match existing {
            Some(output) => output,
            None => {
                let name = format!(
                    "the ring with {} #{}",
                    self.pipelines[index].kind.id(),
                    self.rebuilds
                );
                let output = self.context.output(OutputInfo::new(
                    ID.to_string_lossy().as_ref(),
                    name,
                    None,
                    None,
                ))?;
                output.set_video_encoder(self.pipelines[index].encoder.clone())?;
                self.ring.outputs.push((index, output.clone()));
                output
            }
        };
        self.set_tracks(&self.pipelines[index], &output)?;

        {
            let mut state = state();
            state.keeper = None;
            state.failure = None;
            state.asked = Some(Asked {
                ring: ring.clone(),
                seconds: keep.full.seconds,
                frames_per_second: self.encoded.2,
            });
        }
        let started = output.start();
        let failure = {
            let mut state = state();
            state.asked = None;
            state.failure.take()
        };
        match (started, failure) {
            (Ok(()), _) => {
                log::info!(
                    "instant replay keeps {} s in a ring file of {} MB",
                    keep.full.seconds,
                    ring.megabytes
                );
                self.ring.kept = Some(output);
                Ok(())
            }
            // The encoders are not to blame, so no other is tried.
            (Err(_), Some(reason)) => {
                self.ring.failure = Some(reason);
                Ok(())
            }
            (Err(e), None) => Err(e),
        }
    }

    /// Why the ring cannot be used, if it cannot.
    pub(super) fn ring_failure(&mut self) -> Option<String> {
        self.ring
            .failure
            .take()
            .or_else(|| kept().and_then(|keeper| keeper.failure()))
    }

    pub(super) fn seal_ring(&mut self) -> Result<(), String> {
        match kept() {
            Some(keeper) => keeper.seal(),
            None => Err("no ring file is kept".into()),
        }
    }

    /// The ring and its key stay on disk from now on.
    pub(super) fn leave_the_ring(&mut self) {
        if let Some(keeper) = kept() {
            keeper.leave();
        }
    }

    /// Stops feeding the ring and removes it, unless it was left.
    pub(super) fn drop_ring(&mut self) {
        if let Some(output) = self.ring.kept.take()
            && output.is_active().unwrap_or(false)
            && let Err(e) = output.stop_with_timeout(REPLAY_STOPS_WITHIN)
        {
            log::warn!("the ring's output did not stop cleanly: {e}");
        }
        let keeper = state().keeper.take();
        // Dropped outside the lock: it waits for the writer's thread.
        drop(keeper);
    }

    /// Forgets the outputs of pipelines that are gone.
    pub(super) fn forget_rings(&mut self) {
        self.drop_ring();
        self.ring.outputs.clear();
        self.ring.failure = None;
    }

    /// How many pictures the ring took, while one is kept.
    pub(super) fn ring_frames(&self) -> Option<u64> {
        self.ring.kept.as_ref()?;
        kept().map(|keeper| keeper.pictures())
    }

    /// While a ring is kept: why OBS stopped feeding it, if it did.
    pub(super) fn ring_ended(&self) -> Option<Option<String>> {
        let output = self.ring.kept.as_ref()?;
        Some(match output.is_active() {
            Ok(true) => None,
            Ok(false) => Some("OBS stopped keeping it, as it does when the encoder fails".into()),
            Err(e) => Some(format!("OBS does not say whether it is kept: {e}")),
        })
    }
}

/// What OBS is told the output is.
fn description() -> sys::obs_output_info {
    // SAFETY: the struct is made of pointers and optional functions, for
    // which all zeroes means "none".
    let mut info: sys::obs_output_info = unsafe { std::mem::zeroed() };
    info.id = ID.as_ptr();
    info.flags = sys::OBS_OUTPUT_AV | sys::OBS_OUTPUT_ENCODED | sys::OBS_OUTPUT_MULTI_TRACK;
    info.get_name = Some(name);
    info.create = Some(create);
    info.destroy = Some(destroy);
    info.start = Some(start);
    info.stop = Some(stop);
    info.encoded_packet = Some(encoded_packet);
    info.encoded_video_codecs = VIDEO_CODECS.as_ptr();
    info.encoded_audio_codecs = SOUND_CODECS.as_ptr();
    info
}

unsafe extern "C" fn name(_type_data: *mut c_void) -> *const c_char {
    c"Instant replay's ring file".as_ptr()
}

/// The output's own data is the output: its state is in [`STATE`].
unsafe extern "C" fn create(
    _settings: *mut sys::obs_data_t,
    output: *mut sys::obs_output_t,
) -> *mut c_void {
    output.cast()
}

unsafe extern "C" fn destroy(_data: *mut c_void) {}

/// OBS starts the output: the encoders are started first, because the
/// ring begins with what they say about their streams.
unsafe extern "C" fn start(data: *mut c_void) -> bool {
    let output: *mut sys::obs_output_t = data.cast();
    // SAFETY: OBS hands back the pointer `create` gave it, for an output
    // that lives through this call.
    unsafe {
        if !sys::obs_output_can_begin_data_capture(output, 0)
            || !sys::obs_output_initialize_encoders(output, 0)
        {
            return false;
        }
    }
    {
        let mut state = state();
        let Some(asked) = state.asked.take() else {
            state.failure = Some("OBS started the ring's output unasked".into());
            return false;
        };
        // SAFETY: as above, and the encoders were just started.
        let (streams, tracks) = unsafe { streams(output, asked.frames_per_second) };
        match RingKeeper::start(&asked.ring, asked.seconds, &streams, &AccountGuard) {
            Ok(keeper) => {
                state.keeper = Some(Arc::new(keeper));
                state.tracks = tracks;
            }
            Err(reason) => {
                state.failure = Some(reason);
                return false;
            }
        }
    }
    // SAFETY: as above. The lock is not held: packets may come at once.
    let begun = unsafe { sys::obs_output_begin_data_capture(output, 0) };
    if !begun {
        let keeper = state().keeper.take();
        drop(keeper);
    }
    begun
}

unsafe extern "C" fn stop(data: *mut c_void, _at: u64) {
    // SAFETY: the pointer `create` gave, for an output that lives through
    // this call.
    unsafe { sys::obs_output_end_data_capture(data.cast()) }
}

/// One packet from an encoder, on that encoder's thread. OBS has already
/// put the streams' packets in the order of their decoding and made their
/// times start together.
unsafe extern "C" fn encoded_packet(_data: *mut c_void, packet: *mut sys::encoder_packet) {
    // SAFETY: OBS hands over a packet that lives through this call.
    let Some(packet) = (unsafe { packet.as_ref() }) else {
        return;
    };
    if packet.data.is_null() || packet.timebase_den == 0 {
        return;
    }
    let (keeper, tracks) = {
        let state = state();
        match &state.keeper {
            Some(keeper) => (keeper.clone(), state.tracks),
            None => return,
        }
    };
    let video = packet.type_ == sys::obs_encoder_type_OBS_ENCODER_VIDEO;
    let stream = match video {
        true => 0,
        false => match tracks.get(packet.track_idx).copied().flatten() {
            Some(stream) => stream,
            None => return,
        },
    };
    let microseconds = |ticks: i64| {
        (i128::from(ticks) * 1_000_000 * i128::from(packet.timebase_num)
            / i128::from(packet.timebase_den)) as i64
    };
    // SAFETY: `data` points at `size` bytes for as long as the packet.
    let data = unsafe { std::slice::from_raw_parts(packet.data, packet.size) }.to_vec();
    keeper.push(Packet {
        stream,
        // Every stretch of sound stands by itself.
        key: packet.keyframe || !video,
        pts: microseconds(packet.pts),
        dts: microseconds(packet.dts),
        data,
    });
}

/// The streams of the output's encoders: the picture first, then each
/// sound track in order, with the ring's stream for each track.
///
/// # Safety
/// `output` is a live output whose encoders were started.
unsafe fn streams(
    output: *mut sys::obs_output_t,
    frames_per_second: u32,
) -> (Vec<Stream>, [Option<u8>; TRACKS]) {
    let mut streams = Vec::new();
    let mut tracks = [None; TRACKS];
    // SAFETY: the caller's promise; every call only reads.
    unsafe {
        let video = sys::obs_output_get_video_encoder(output);
        streams.push(Stream {
            kind: StreamKind::Video {
                width: sys::obs_encoder_get_width(video),
                height: sys::obs_encoder_get_height(video),
                fps_num: frames_per_second,
                fps_den: 1,
            },
            codec: codec(video),
            extradata: extradata(video),
        });
        let channels = sys::audio_output_get_channels(sys::obs_get_audio()) as u32;
        for (track, stream) in tracks.iter_mut().enumerate() {
            let sound = sys::obs_output_get_audio_encoder(output, track);
            if sound.is_null() {
                continue;
            }
            *stream = Some(streams.len() as u8);
            streams.push(Stream {
                kind: StreamKind::Sound {
                    sample_rate: sys::obs_encoder_get_sample_rate(sound),
                    channels,
                },
                codec: codec(sound),
                extradata: extradata(sound),
            });
        }
    }
    (streams, tracks)
}

/// # Safety
/// `encoder` is a live encoder.
unsafe fn codec(encoder: *const sys::obs_encoder_t) -> String {
    // SAFETY: OBS gives a text that lives as long as the encoder's kind.
    unsafe {
        let codec = sys::obs_encoder_get_codec(encoder);
        match codec.is_null() {
            true => String::new(),
            false => CStr::from_ptr(codec).to_string_lossy().into_owned(),
        }
    }
}

/// The codec's own header, empty when the encoder has none.
///
/// # Safety
/// `encoder` is a live encoder that was started.
unsafe fn extradata(encoder: *const sys::obs_encoder_t) -> Vec<u8> {
    let mut data: *mut u8 = std::ptr::null_mut();
    let mut size = 0usize;
    // SAFETY: OBS fills in a pointer into the encoder's own memory, which
    // is copied before anything else touches the encoder.
    unsafe {
        if !sys::obs_encoder_get_extra_data(encoder, &mut data, &mut size) || data.is_null() {
            return Vec::new();
        }
        std::slice::from_raw_parts(data, size).to_vec()
    }
}
