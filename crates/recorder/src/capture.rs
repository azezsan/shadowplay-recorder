//! OBS's engine, through the libobs bindings. This is the only code that
//! uses them, and it exists on Windows only: `docs/apis/libobs.md` records
//! what it relies on.
//!
//! The engine is set up once, when the process starts: the main screen, a
//! game capture and an app capture in one scene, which the sound captures
//! join and leave as `capture_sound` decides. Each recording writes that
//! scene into a file in the first of the ways the app planned that starts
//! (`recorder_core::encoders::plan`): each way names an encoder, a picture
//! size, a frame rate and what `encoder::settings` turns into the encoder's
//! own settings. The file has one sound track for the full mix and one for
//! each sound row that has its own.
//!
//! The scene's picture is the screen's, the game capture's or, while apps
//! are chosen, the app capture's: one at a time. `choice` decides which;
//! [`Picture`] only tells it what Windows and OBS say and shows or hides
//! what it asks for, a few times a second.
//!
//! A screenshot is one of those captures drawn once more, by itself and at
//! its own size, and read back off the graphics card ([`still_of`]).
//! Instant replay is OBS's replay buffer: an output that keeps the encoded
//! packets of the last minutes in memory and writes them to a file when
//! asked, without encoding them again. It is attached to the same video
//! and sound encoders as the file writer, so instant replay and a
//! recording are one encode. The shorter save is a second replay buffer on
//! the same encoders.
//!
//! The file is OBS's "hybrid MP4": written in fragments, so a crash leaves
//! it playable, and given a normal MP4's index when it stops cleanly.

use std::ffi::c_void;
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use libobs_simple::sources::windows::monitor_capture::MonitorCaptureSource;
use libobs_simple::sources::windows::{
    GameCaptureSource, GameCaptureSourceBuilder, MonitorCaptureSourceBuilder,
    ObsDisplayCaptureMethod, ObsGameCaptureMode, ObsGameCaptureRgbaSpace, ObsHookRate,
    ObsWindowCaptureMethod, ObsWindowPriority, WindowCaptureSource, WindowCaptureSourceBuilder,
};
use libobs_wrapper::capabilities::{EncoderTypeInfo, ObsCapabilities};
use libobs_wrapper::context::ObsContext;
use libobs_wrapper::data::audio::{AudioEncoderSlot, AudioMixIndex, ObsAudioInfo};
use libobs_wrapper::data::object::ObsObjectTrait;
use libobs_wrapper::data::output::{
    ObsOutputRef, ObsOutputStatisticsExt, ObsOutputTrait, ObsReplayBufferOutputRef,
};
use libobs_wrapper::data::video::{ObsSdrVideoInfo, ObsVideoInfoBuilder};
use libobs_wrapper::data::{ObsData, ObsDataSetters, ObsObjectUpdater};
use libobs_wrapper::encoders::video::ObsVideoEncoder;
use libobs_wrapper::enums::{
    ObsColorspace, ObsLogLevel, ObsSamplesPerSecond, ObsSpeakerLayout, ObsVideoFormat,
    ObsVideoRange,
};
use libobs_wrapper::logger::ObsLogger;
use libobs_wrapper::scenes::{ObsSceneItemRef, ObsSceneRef, SceneItemTrait};
use libobs_wrapper::settings::PropertyValue;
use libobs_wrapper::sources::{ObsSourceBuilder, ObsSourceTrait};
use libobs_wrapper::sys::MAX_AUDIO_MIXES;
use libobs_wrapper::utils::{ObsError, ObsPath, OutputInfo, StartupInfo};
use libobs_wrapper::{run_with_obs, sys};
use recorder_core::encoders::{in_order, is_hardware};
use recorder_core::platform;
use recorder_core::recorder_process::protocol::{
    Attempt, EngineKind, Event, FollowedGame, FrameCounts, Kept, ReplayKeep, VideoSettings,
};
use recorder_core::sound::SoundSettings;

use crate::black;
use crate::capture_sound::SoundSources;
use crate::choice::{
    AppWindow, Chooser, Front, Look, OVERLAY_PROCESSES, ScreenMethod, Seen, Target, Wanted,
    has_wrapper, reason, window_id,
};
use crate::encoder::{self, Value};
use crate::{Engine, Started, screenshot};

// Instant replay on disk (#82).
#[path = "ring_output.rs"]
mod ring_output;

/// OBS's writer for the hybrid MP4.
const OUTPUT: &str = "mp4_output";
/// The bitrate of each sound track, in kilobits a second.
const SOUND_KBPS: i64 = 192;
/// The frame rate OBS runs at until the first recording says its own.
const STARTING_FRAMES_PER_SECOND: u32 = 60;
/// How long a stopping recording may take to finish its file.
const STOP_WITHIN: Duration = Duration::from_secs(30);
// Instant replay (#81).
/// OBS's output that keeps the last minutes in memory.
const REPLAY: &str = "replay_buffer";
/// How long instant replay may take to stop.
const REPLAY_STOPS_WITHIN: Duration = Duration::from_secs(5);
/// How long OBS may take to write a clip.
const CLIP_WITHIN: Duration = Duration::from_secs(110);
/// How long a look waits for OBS to hand over one frame.
const FRAME_WITHIN: Duration = Duration::from_millis(500);
/// After this many looks in a row with no frame, looking stops: each one
/// holds up the commands for [`FRAME_WITHIN`].
const LOOKS_WITHOUT_A_FRAME: u8 = 3;

pub struct Obs {
    context: ObsContext,
    /// The main screen's size, which the scene is drawn at.
    screen: (u32, u32),
    /// The size and frame rate OBS is set to encode: (width, height, frames
    /// a second).
    encoded: (u32, u32, u32),
    /// OBS's video is set up for HDR10 (#88): every picture it hands an
    /// encoder is ten bits in BT.2020 with the PQ curve.
    hdr: bool,
    /// The scene every recording is of.
    scene: ObsSceneRef,
    picture: Picture,
    /// The sound captures in the scene.
    sound: SoundSources,
    /// One per video encoder tried so far. OBS keeps an output for as long
    /// as the engine runs, so each is built once and used again.
    pipelines: Vec<Pipeline>,
    /// The index in `pipelines` of the one recording now.
    recording: Option<usize>,
    /// The encoders the last start tried in vain, each with its reason.
    failures: Vec<(String, String)>,
    /// The recording being started asks for lighter encoder settings (#85).
    lighter: bool,
    /// How many times the capture was built again. It goes into the names
    /// of the encoders and writers, so a rebuild's are new ones.
    rebuilds: u32,
    /// Instant replay, while it is kept.
    replay: Option<Keeping>,
    /// The recording is paused, and so is the encode it shares.
    paused: bool,
    // Instant replay on disk (#82).
    /// The outputs that feed instant replay's ring file.
    ring: ring_output::Rings,
}

// Instant replay (#81).
/// Instant replay being kept.
struct Keeping {
    /// The index in `pipelines` of the encoders it shares.
    index: usize,
    /// How the clip being written went, once OBS says.
    clip: Option<Receiver<Result<(), String>>>,
}

/// Set when OBS says its graphics device went away, until the app is told.
static DEVICE_LOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What OBS's Direct3D code logs when the device was removed or reset
/// (`gs_device::RebuildDevice`, `docs/apis/libobs.md`).
const DEVICE_LOST_LINE: &str = "Device Remove/Reset";

/// A video encoder wired to a file writer.
struct Pipeline {
    kind: EncoderTypeInfo,
    /// The kind of encoder its sound tracks are made with.
    sound_kind: EncoderTypeInfo,
    encoder: std::sync::Arc<ObsVideoEncoder>,
    output: ObsOutputRef,
    // Instant replay (#81).
    /// Instant replay on this video encoder, and its shorter save: each
    /// built on first use, as the file writer is.
    replay: Option<ObsReplayBufferOutputRef>,
    quick: Option<ObsReplayBufferOutputRef>,
}

/// OBS's own log, onto the process's log.
#[derive(Debug)]
struct EngineLog;

impl ObsLogger for EngineLog {
    fn log(&mut self, level: ObsLogLevel, message: String) {
        if message.contains(DEVICE_LOST_LINE) {
            DEVICE_LOST.store(true, std::sync::atomic::Ordering::Relaxed);
        }
        match level {
            ObsLogLevel::Error => log::error!("obs: {message}"),
            ObsLogLevel::Warning => log::warn!("obs: {message}"),
            ObsLogLevel::Info => log::info!("obs: {message}"),
            ObsLogLevel::Debug => log::debug!("obs: {message}"),
        }
    }
}

impl Obs {
    /// Starts OBS's engine from the OBS runtime beside the exe and builds
    /// the scene every recording is of.
    pub fn start_engine() -> Result<Self, String> {
        // The builder starts from the main screen's size in real pixels.
        let native = ObsVideoInfoBuilder::new().build();
        let size = (native.get_base_width(), native.get_base_height());
        let encoded = (size.0, size.1, STARTING_FRAMES_PER_SECOND);
        let settings_folder = std::env::temp_dir().join("recorder-process-obs");
        let startup = StartupInfo::new()
            .set_logger(Box::new(EngineLog))
            .set_module_config_path(ObsPath::new(&settings_folder.to_string_lossy()))
            .set_audio_info(ObsAudioInfo::new(
                ObsSamplesPerSecond::F48000,
                ObsSpeakerLayout::Stereo,
                0,
                false,
            ))
            .set_video_info(video_info(encoded, None));
        let mut context = startup.start().map_err(explain("OBS did not start"))?;

        let mut scene = context
            .scene("recording", Some(0))
            .map_err(explain("no scene"))?;
        let mut picture = Picture::new(&context, &mut scene)?;
        // The sound captures come with the first tick, and follow the
        // sound rows once the app has sent them.
        let sound = SoundSources::new(&context);
        // Once now, so the first recording does not begin on the method the
        // screen capture is made with.
        picture.tick();

        Ok(Self {
            context,
            screen: size,
            encoded,
            hdr: false,
            scene,
            picture,
            sound,
            pipelines: Vec::new(),
            recording: None,
            failures: Vec::new(),
            lighter: false,
            rebuilds: 0,
            replay: None,
            paused: false,
            ring: ring_output::Rings::default(),
        })
    }

    /// The pipeline for the encoder `kind`, built on first use.
    fn pipeline(
        &mut self,
        kind: &EncoderTypeInfo,
        capabilities: &ObsCapabilities,
    ) -> Result<usize, ObsError> {
        if let Some(index) = self.pipelines.iter().position(|p| p.kind.id() == kind.id()) {
            return Ok(index);
        }
        let output_kind = self
            .context
            .output_type(OUTPUT)?
            .ok_or(ObsError::OutputNotFound)?;
        let sound_kind = capabilities
            .select_audio_encoder()
            .codec("aac")
            .best_available()
            .ok_or(ObsError::NoAvailableEncoders)?;
        let mut sound_settings = sound_kind.default_settings_mut()?;
        sound_settings.set_int("bitrate", SOUND_KBPS)?;
        // A stand-in for track 1, so the output is whole. Each start
        // replaces it with the tracks of that recording.
        let sound_encoder = self.context.create_audio_encoder_for_mix(
            sound_kind,
            format!("sound for {} #{}", kind.id(), self.rebuilds),
            Some(sound_settings),
            AudioMixIndex::new(0)?,
        )?;
        let encoder = self.context.create_video_encoder(
            kind,
            format!("video with {} #{}", kind.id(), self.rebuilds),
            None,
        )?;
        let output = self
            .context
            .output_pipeline(
                &output_kind,
                format!("file with {} #{}", kind.id(), self.rebuilds),
                None,
            )
            .video_encoder(encoder.clone())
            .audio_encoder_at_slot(AudioEncoderSlot::new(0)?, sound_encoder)
            .build()?
            .into_output();
        self.pipelines.push(Pipeline {
            kind: kind.clone(),
            sound_kind: sound_kind.clone(),
            encoder,
            output,
            replay: None,
            quick: None,
        });
        Ok(self.pipelines.len() - 1)
    }

    /// Gives the pipeline's video encoder what `attempt` asks for. Only
    /// while nothing uses the encoder.
    fn set_up_encoder(&self, index: usize, attempt: &Attempt) -> Result<(), ObsError> {
        let pipeline = &self.pipelines[index];
        let mut settings = pipeline.kind.default_settings_mut()?;
        let schema = pipeline.kind.settings_schema_for(&settings)?;
        let mut wanted = encoder::settings(attempt);
        if self.lighter {
            wanted = encoder::lighter(wanted, &attempt.encoder);
        }
        for (name, value) in wanted {
            let value = match value {
                Value::Text(text) => PropertyValue::String(text.into()),
                Value::Number(number) => PropertyValue::Integer(number),
                Value::Flag(flag) => PropertyValue::Boolean(flag),
            };
            // Said in the log either way: a name OBS dropped or a value it
            // refuses would otherwise change the recording silently.
            if schema.property(name).is_none() {
                log::warn!("{} has no setting {name}", pipeline.kind.id());
            } else if let Err(e) = schema.set(&mut settings, name, value.clone()) {
                log::warn!("{} refused {name} = {value:?}: {e}", pipeline.kind.id());
            } else {
                log::info!("{}: {name} = {value:?}", pipeline.kind.id());
            }
        }
        pipeline.encoder.update_settings(settings)
    }

    /// Gives the pipeline's file writer its sound tracks, points it at
    /// `file` and starts it.
    fn start_file(&self, index: usize, file: &Path) -> Result<(), ObsError> {
        let pipeline = &self.pipelines[index];
        self.set_tracks(pipeline, &pipeline.output)?;
        let mut target: ObsData = self.context.data()?;
        target.set_string("path", file.to_string_lossy().as_ref())?;
        pipeline.output.update_settings(target)?;
        pipeline.output.start()
    }

    /// Makes one attempt at recording into `file`: sets the picture's size
    /// and frame rate, then starts the attempt's encoder.
    fn attempt(
        &mut self,
        attempt: &Attempt,
        found: &[&EncoderTypeInfo],
        capabilities: &ObsCapabilities,
        file: &Path,
    ) -> Result<usize, ObsError> {
        let index = self.set_up(attempt, found, capabilities)?;
        self.start_file(index, file)?;
        Ok(index)
    }

    /// Sets the picture's size and frame rate and the encoder up for
    /// `attempt`, and says which pipeline is the attempt's. Only while
    /// nothing is being written or kept: OBS refuses to change its video
    /// under an output.
    fn set_up(
        &mut self,
        attempt: &Attempt,
        found: &[&EncoderTypeInfo],
        capabilities: &ObsCapabilities,
    ) -> Result<usize, ObsError> {
        let kind = found
            .iter()
            .find(|kind| kind.id() == attempt.encoder)
            .ok_or_else(|| ObsError::InvalidOperation("OBS has no such encoder".into()))?;
        let (width, height) = encoder::output_size(self.screen.0, self.screen.1, attempt);
        let encoded = (width, height, attempt.frames_per_second);
        let hdr = encoder::records_hdr(attempt);
        if encoded != self.encoded || hdr != self.hdr {
            self.set_video(encoded, hdr)?;
            log::info!(
                "recording at {width}×{height}, {} frames a second{}",
                encoded.2,
                if hdr { ", in HDR10" } else { "" }
            );
        }
        let index = self.pipeline(kind, capabilities)?;
        self.set_up_encoder(index, attempt)?;
        Ok(index)
    }

    /// The ways to try for `video`: the app's plan, or with none a new
    /// install's quality on this screen.
    fn ways(&self, video: &VideoSettings, found: &[&EncoderTypeInfo]) -> Vec<Attempt> {
        if video.attempts.is_empty() {
            let ids: Vec<String> = found.iter().map(|kind| kind.id().to_string()).collect();
            encoder::default_plan(self.screen.0, self.screen.1, &ids)
        } else {
            video.attempts.clone()
        }
    }

    // Instant replay (#81).
    /// The replay buffer of the pipeline for one kind of save, built on
    /// first use and attached to the pipeline's video encoder, with sound
    /// tracks as a recording's and set to keep `kept`. OBS reads how much
    /// to keep when the output starts.
    fn replay_output(
        &mut self,
        index: usize,
        quick: bool,
        kept: Kept,
    ) -> Result<ObsReplayBufferOutputRef, ObsError> {
        let existing = match quick {
            true => self.pipelines[index].quick.clone(),
            false => self.pipelines[index].replay.clone(),
        };
        let output = match existing {
            Some(output) => output,
            None => {
                let which = if quick {
                    "the shorter save"
                } else {
                    "instant replay"
                };
                let name = format!(
                    "{which} with {} #{}",
                    self.pipelines[index].kind.id(),
                    self.rebuilds
                );
                let output = self
                    .context
                    .replay_buffer(OutputInfo::new(REPLAY, name, None, None))?;
                let pipeline = &mut self.pipelines[index];
                output.set_video_encoder(pipeline.encoder.clone())?;
                match quick {
                    true => pipeline.quick = Some(output.clone()),
                    false => pipeline.replay = Some(output.clone()),
                }
                output
            }
        };
        self.set_tracks(&self.pipelines[index], &output)?;
        let mut settings: ObsData = self.context.data()?;
        settings.set_int("max_time_sec", i64::from(kept.seconds))?;
        settings.set_int("max_size_mb", i64::from(kept.megabytes))?;
        output.update_settings(settings)?;
        Ok(output)
    }

    /// Starts instant replay on the pipeline, and its shorter save.
    fn keep_on(&mut self, index: usize, keep: &ReplayKeep) -> Result<(), ObsError> {
        // On disk (#82): the ring's output in place of the replay buffers.
        if let Some(ring) = &keep.ring {
            return self.keep_in_ring(index, keep, ring);
        }
        let full = self.replay_output(index, false, keep.full)?;
        full.start()?;
        if let Some(kept) = keep.quick {
            let started = self
                .replay_output(index, true, kept)
                .and_then(|quick| quick.start());
            if let Err(e) = started {
                // Not left half kept.
                let _ = full.stop_with_timeout(REPLAY_STOPS_WITHIN);
                return Err(e);
            }
        }
        Ok(())
    }

    /// The replay buffers that are kept now: instant replay's and, if it
    /// is kept, the shorter save's.
    fn kept_outputs(&self) -> Vec<ObsReplayBufferOutputRef> {
        let Some(keeping) = &self.replay else {
            return Vec::new();
        };
        let pipeline = &self.pipelines[keeping.index];
        let kept = |output: &Option<ObsReplayBufferOutputRef>| {
            output
                .clone()
                .filter(|output| output.is_active().unwrap_or(false))
        };
        kept(&pipeline.replay)
            .into_iter()
            .chain(kept(&pipeline.quick))
            .collect()
    }
}

// HDR recordings (#88).
impl Obs {
    /// Sets OBS's video up for this size and frame rate, as HDR10 or as a
    /// normal picture. Only while nothing records: OBS refuses otherwise.
    fn set_video(&mut self, encoded: (u32, u32, u32), hdr: bool) -> Result<(), ObsError> {
        // How bright Windows draws normal white on the HDR screen now. It
        // is where OBS puts whatever is not HDR itself: the desktop, a
        // game that does not use HDR.
        let white = hdr.then(|| {
            platform::main_screen_hdr()
                .map_or(platform::SDR_WHITE_NITS, |screen| screen.sdr_white_nits)
        });
        self.context.reset_video(video_info(encoded, white))?;
        self.encoded = encoded;
        self.hdr = hdr;
        // The bindings set the levels only when OBS starts.
        if let Some(white) = white {
            log::info!(
                "HDR10: normal white at {white} nits, the peak at {} nits",
                encoder::HDR_PEAK_NITS
            );
            let levels = (white as f32, encoder::HDR_PEAK_NITS as f32);
            run_with_obs!(self.context.runtime(), (levels), move || unsafe {
                // SAFETY: two numbers, set on OBS's own thread after its
                // video was set up.
                sys::obs_set_video_levels(levels.0, levels.1);
            })?;
        }
        self.picture.video_changed(hdr);
        Ok(())
    }
}

impl Obs {
    /// Gives `output`, the pipeline's file writer or one of its replay
    /// buffers, one sound track for the full mix and one for each sound
    /// row with a track of its own, as the rows are now. A track's encoder
    /// carries the track's name, which OBS writes into the file. Tracks of
    /// an earlier recording that are no longer wanted are taken off.
    fn set_tracks(
        &self,
        pipeline: &Pipeline,
        output: &impl ObsOutputTrait,
    ) -> Result<(), ObsError> {
        let names = self.sound.track_names();
        log::info!("sound tracks: {names:?}");
        for slot in 0..MAX_AUDIO_MIXES as usize {
            let at = AudioEncoderSlot::new(slot)?;
            let Some(name) = names.get(slot) else {
                if output.attached_audio_encoder_at_slot(at)?.is_some() {
                    output.clear_audio_encoder_at_slot(at)?;
                }
                continue;
            };
            let mut settings = pipeline.sound_kind.default_settings_mut()?;
            settings.set_int("bitrate", SOUND_KBPS)?;
            // Track n reads mix n, which is where the sound rules send
            // that track's captures.
            let encoder = self.context.create_audio_encoder_for_mix(
                &pipeline.sound_kind,
                name.as_str(),
                Some(settings),
                AudioMixIndex::new(slot)?,
            )?;
            output.set_audio_encoder_at_slot(encoder, at)?;
        }
        Ok(())
    }
}

impl Engine for Obs {
    fn kind(&self) -> EngineKind {
        EngineKind::Obs
    }

    fn version(&self) -> String {
        self.context
            .get_version()
            .unwrap_or_else(|e| format!("unknown ({e})"))
    }

    fn start(&mut self, file: &Path, video: &VideoSettings) -> Result<Started, String> {
        // Instant replay (#81): its encode is the one a recording shares,
        // as it is.
        if let Some(index) = self.replay.as_ref().map(|keeping| keeping.index) {
            self.failures.clear();
            self.start_file(index, file)
                .map_err(explain("the recording did not start beside instant replay"))?;
            self.recording = Some(index);
            let id = self.pipelines[index].kind.id().to_string();
            return Ok(Started {
                hardware: is_hardware(&id),
                encoder: id,
                // As instant replay set OBS's video up.
                hdr: self.hdr,
            });
        }
        let capabilities = self
            .context
            .capabilities()
            .map_err(explain("could not list the encoders"))?;
        let found = capabilities.select_video_encoder().matches();
        self.lighter = video.lighter;
        if self.lighter {
            log::info!("recording with lighter encoder settings");
        }
        let attempts = self.ways(video, &found);

        let mut outcomes = Vec::new();
        let mut started = None;
        for attempt in &attempts {
            match self.attempt(attempt, &found, &capabilities, file) {
                Ok(index) => {
                    outcomes.push(Ok(()));
                    started = Some((index, attempt));
                    break;
                }
                Err(e) => {
                    log::warn!(
                        "{} with {} B-frames did not start: {e}",
                        attempt.encoder,
                        attempt.b_frames
                    );
                    outcomes.push(Err(e.to_string()));
                }
            }
        }
        self.failures = encoder::failed_encoders(&attempts, &outcomes);
        match started {
            Some((index, attempt)) => {
                self.recording = Some(index);
                Ok(Started {
                    hardware: is_hardware(&attempt.encoder),
                    encoder: attempt.encoder.clone(),
                    hdr: encoder::records_hdr(attempt),
                })
            }
            None if attempts.is_empty() => Err("OBS found no video encoder the app uses".into()),
            None => Err(format!(
                "no encoder started ({})",
                self.failures
                    .iter()
                    .map(|(encoder, reason)| format!("{encoder}: {reason}"))
                    .collect::<Vec<_>>()
                    .join("; ")
            )),
        }
    }

    fn failed_encoders(&mut self) -> Vec<(String, String)> {
        std::mem::take(&mut self.failures)
    }

    fn stop(&mut self) -> Result<(), String> {
        let Some(index) = self.recording.take() else {
            return Ok(());
        };
        self.paused = false;
        self.pipelines[index]
            .output
            .stop_with_timeout(STOP_WITHIN)
            .map_err(explain("the recording did not stop cleanly"))
    }

    fn encoders(&mut self) -> Vec<String> {
        let capabilities = match self.context.capabilities() {
            Ok(capabilities) => capabilities,
            Err(e) => {
                log::warn!("could not list the encoders: {e}");
                return Vec::new();
            }
        };
        let found = capabilities.select_video_encoder().matches();
        let ids: Vec<String> = found.iter().map(|kind| kind.id().to_string()).collect();
        in_order(&ids)
    }

    fn frames(&mut self) -> Option<u64> {
        let output = &self.pipelines[self.recording?].output;
        output
            .status_snapshot()
            .inspect_err(|e| log::warn!("could not read the recording's progress: {e}"))
            .ok()
            .map(|status| status.total_output_frames)
    }

    // Recording lighter (#85).
    /// OBS's own counters, the ones its Stats window shows as "frames
    /// missed due to rendering lag" and "skipped frames due to encoding
    /// lag". They start from nothing whenever OBS's video is set up again.
    fn frame_counts(&mut self) -> Option<FrameCounts> {
        // SAFETY: each call only reads counters OBS keeps atomically for
        // any thread to read, and OBS's video exists for as long as its
        // context, which `self` holds.
        let counts = unsafe {
            let video = sys::obs_get_video();
            if video.is_null() {
                return None;
            }
            FrameCounts {
                rendered: sys::obs_get_total_frames().into(),
                lagged: sys::obs_get_lagged_frames().into(),
                encoded: sys::video_output_get_total_frames(video).into(),
                skipped: sys::video_output_get_skipped_frames(video).into(),
            }
        };
        Some(counts)
    }

    // Hotkeys (#80).
    /// OBS pauses the output: the encoders stop getting pictures and sound,
    /// and the file goes on from the same point when it is resumed.
    fn pause(&mut self, paused: bool) -> Result<(), String> {
        let Some(index) = self.recording else {
            return Err("nothing is recording".into());
        };
        let output = &self.pipelines[index].output;
        match paused {
            true => output.pause(),
            false => output.unpause(),
        }
        .map_err(explain("the recording could not be paused or resumed"))?;
        self.paused = paused;
        Ok(())
    }

    // Recovery (#84).
    /// Forgets every encoder and writer, which also forgets which encoders
    /// failed, and has OBS set its video up again. The bindings keep the
    /// old ones until the process ends; they are no longer used.
    fn rebuild(&mut self) -> Result<(), String> {
        self.recording = None;
        self.replay = None;
        self.paused = false;
        // On disk (#82).
        self.forget_rings();
        self.pipelines.clear();
        self.rebuilds += 1;
        self.set_video(self.encoded, self.hdr)
            .map_err(explain("OBS could not set its video up again"))
    }

    fn device_lost(&mut self) -> bool {
        DEVICE_LOST.swap(false, std::sync::atomic::Ordering::Relaxed)
    }

    fn follow(&mut self, game: Option<FollowedGame>) {
        log::info!("following {game:?}");
        self.picture.chooser.follow(game);
    }

    fn tick(&mut self) -> Vec<Event> {
        self.sound.tick(&self.context, &mut self.scene);
        self.picture.tick().into_iter().collect()
    }

    fn sound(&mut self, sound: SoundSettings, game: Option<String>) {
        self.sound.set(&self.context, &mut self.scene, sound, game);
    }

    fn choose_apps(&mut self, apps: Vec<String>) {
        log::info!("the chosen apps are {apps:?}");
        self.picture.chooser.choose_apps(&apps);
    }

    // Screenshots (#83).
    fn picture(&mut self) -> Result<screenshot::Picture, String> {
        self.picture.still()
    }

    fn hears_the_app(&self) -> bool {
        self.sound.hears_the_app()
    }
    // Instant replay (#81).
    /// Starts the replay buffers on the recording's encoders or, with no
    /// recording, on the first encoder that starts, set up as a recording
    /// would set it up.
    fn keep_replay(&mut self, keep: &ReplayKeep) -> Result<(), String> {
        if let Some(index) = self.recording {
            self.keep_on(index, keep)
                .map_err(explain("instant replay did not start beside the recording"))?;
            self.replay = Some(Keeping { index, clip: None });
            return Ok(());
        }
        let capabilities = self
            .context
            .capabilities()
            .map_err(explain("could not list the encoders"))?;
        let found = capabilities.select_video_encoder().matches();
        self.lighter = keep.video.lighter;
        let mut failures = Vec::new();
        for attempt in &self.ways(&keep.video, &found) {
            let kept = self
                .set_up(attempt, &found, &capabilities)
                .and_then(|index| self.keep_on(index, keep).map(|()| index));
            match kept {
                Ok(index) => {
                    log::info!(
                        "instant replay keeps {} s in at most {} MB, encoding with {}",
                        keep.full.seconds,
                        keep.full.megabytes,
                        attempt.encoder
                    );
                    self.replay = Some(Keeping { index, clip: None });
                    return Ok(());
                }
                Err(e) => {
                    log::warn!(
                        "instant replay did not start with {} and {} B-frames: {e}",
                        attempt.encoder,
                        attempt.b_frames
                    );
                    failures.push(format!("{}: {e}", attempt.encoder));
                }
            }
        }
        Err(match failures.is_empty() {
            true => "OBS found no video encoder the app uses".into(),
            false => format!("no encoder started ({})", failures.join("; ")),
        })
    }

    fn drop_replay(&mut self) {
        // On disk (#82).
        self.drop_ring();
        for output in self.kept_outputs() {
            if let Err(e) = output.stop_with_timeout(REPLAY_STOPS_WITHIN) {
                log::warn!("instant replay did not stop cleanly: {e}");
            }
        }
        self.replay = None;
    }

    fn replay_frames(&mut self) -> Option<u64> {
        // On disk (#82).
        if let Some(frames) = self.ring_frames() {
            return Some(frames);
        }
        let keeping = self.replay.as_ref()?;
        let output = self.pipelines[keeping.index].replay.as_ref()?;
        output
            .status_snapshot()
            .inspect_err(|e| log::warn!("could not read instant replay's progress: {e}"))
            .ok()
            .map(|status| status.total_output_frames)
    }

    /// OBS stops an output by itself when its encoder fails.
    fn replay_ended(&mut self) -> Option<String> {
        // On disk (#82).
        if let Some(ended) = self.ring_ended() {
            return ended;
        }
        let keeping = self.replay.as_ref()?;
        let output = self.pipelines[keeping.index].replay.as_ref()?;
        match output.is_active() {
            Ok(true) => None,
            Ok(false) => Some("OBS stopped keeping it, as it does when the encoder fails".into()),
            Err(e) => Some(format!("OBS does not say whether it is kept: {e}")),
        }
    }

    /// Tells the replay buffer where to write and has it save on a thread
    /// of its own, because OBS's answer comes when the file is whole.
    fn save_replay(&mut self, file: &Path, quick: bool) -> Result<(), String> {
        // OBS drops a save without a word while the encoders are paused.
        if self.paused {
            return Err("the recording is paused, and instant replay with it".into());
        }
        let keeping = self.replay.as_ref().ok_or("instant replay is not kept")?;
        let pipeline = &self.pipelines[keeping.index];
        let output = match quick {
            true => pipeline.quick.clone(),
            false => pipeline.replay.clone(),
        }
        .ok_or("that save is not kept")?;
        let (Some(folder), Some(name), Some(extension)) =
            (file.parent(), file.file_stem(), file.extension())
        else {
            return Err(format!("{} is no file name", file.display()));
        };
        let target = || -> Result<ObsData, ObsError> {
            let mut target: ObsData = self.context.data()?;
            target.set_string("directory", folder.to_string_lossy().as_ref())?;
            // OBS reads a per cent sign as the start of a date.
            target.set_string("format", name.to_string_lossy().replace('%', "%%").as_str())?;
            target.set_string("extension", extension.to_string_lossy().as_ref())?;
            target.set_bool("allow_spaces", true)?;
            Ok(target)
        };
        output
            .update_settings(target().map_err(explain("the clip could not be given its name"))?)
            .map_err(explain("the clip could not be given its name"))?;

        let (done, clip) = mpsc::channel();
        let expected = file.to_path_buf();
        thread::Builder::new()
            .name("clip".into())
            .spawn(move || {
                let saved = match output.save_buffer_with_timeout(CLIP_WITHIN) {
                    Ok(written) if same_file(&written, &expected) => Ok(()),
                    Ok(written) => Err(format!(
                        "OBS wrote {} and not {}",
                        written.display(),
                        expected.display()
                    )),
                    Err(e) => Err(format!("OBS did not write the clip: {e}")),
                };
                // Nobody listens once instant replay was dropped.
                let _ = done.send(saved);
            })
            .map_err(explain("the clip's thread did not start"))?;
        if let Some(keeping) = &mut self.replay {
            keeping.clip = Some(clip);
        }
        Ok(())
    }

    fn saved_replay(&mut self) -> Option<Result<(), String>> {
        let keeping = self.replay.as_mut()?;
        let saved = match keeping.clip.as_ref()?.try_recv() {
            Ok(saved) => saved,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Err("the clip's thread ended without a word".into()),
        };
        keeping.clip = None;
        Some(saved)
    }

    // Instant replay on disk (#82).
    fn ring_failed(&mut self) -> Option<String> {
        self.ring_failure()
    }

    fn seal_replay(&mut self) -> Result<(), String> {
        self.seal_ring()
    }

    fn leave_ring(&mut self) {
        self.leave_the_ring();
    }
}

/// Whether OBS's path for a file it wrote is `expected`. OBS writes every
/// separator as a forward slash.
fn same_file(written: &Path, expected: &Path) -> bool {
    let plain = |path: &Path| path.to_string_lossy().replace('\\', "/").to_lowercase();
    plain(written) == plain(expected)
}

/// The scene's captures, and what chooses between them.
struct Picture {
    chooser: Chooser,
    /// The chooser's clock starts here.
    began: Instant,
    screen: ObsSceneItemRef<MonitorCaptureSource>,
    screen_method: ScreenMethod,
    screen_shown: bool,
    /// `None` when OBS would not make one. The screen is recorded then.
    game: Option<Game>,
    /// `None` when OBS would not make one. The screen is recorded then.
    app: Option<AppCapture>,
    looker: Looker,
    /// The look the chooser asked for last, for its next step.
    look: Option<Look>,
    /// The last game process whose surroundings were read, and what they
    /// were: a program that draws inside games, a wrapper beside the exe.
    weighed: Option<(u32, String, bool, bool)>,
}

/// OBS's window capture, for the chosen apps.
struct AppCapture {
    item: ObsSceneItemRef<WindowCaptureSource>,
    /// The window the capture is aimed at, by Windows's number for it.
    aimed: Option<u64>,
    shown: bool,
}

struct Game {
    item: ObsSceneItemRef<GameCaptureSource>,
    /// The process the capture is aimed at: its id and exe.
    aimed: Option<(u32, String)>,
    shown: bool,
    /// It reads a ten-bit game as HDR10 (#88).
    hdr: bool,
}

impl Picture {
    fn new(context: &ObsContext, scene: &mut ObsSceneRef) -> Result<Self, String> {
        let screen = screen(context, scene)?;
        // Added after the screen, so it is drawn over it.
        let game = game_capture(context, scene)
            .inspect_err(|e| {
                log::warn!("no game capture, so games are recorded from the screen: {e}")
            })
            .ok();
        let app = app_capture(context, scene)
            .inspect_err(|e| {
                log::warn!("no app capture, so chosen apps are recorded from the screen: {e}")
            })
            .ok();
        Ok(Self {
            chooser: Chooser::new(),
            began: Instant::now(),
            screen,
            // What `screen` makes it with.
            screen_method: ScreenMethod::GraphicsCapture,
            screen_shown: true,
            game,
            app,
            looker: Looker::new(),
            look: None,
            weighed: None,
        })
    }

    // HDR recordings (#88).
    /// OBS's video was set up again, as HDR10 or not. Frames have another
    /// size or layout now, so looking starts over; and the game capture is
    /// told how to read a game that draws in ten bits.
    fn video_changed(&mut self, hdr: bool) {
        self.looker = Looker::new();
        let Some(game) = &mut self.game else {
            return;
        };
        if game.hdr == hdr {
            return;
        }
        game.hdr = hdr;
        // A ten-bit picture from a game on an HDR screen is HDR10; OBS
        // takes it for a normal one unless told. A game drawing in sixteen
        // bits is read rightly either way.
        let space = match hdr {
            true => ObsGameCaptureRgbaSpace::RGBA2100pq,
            false => ObsGameCaptureRgbaSpace::SRgb,
        };
        let told = game
            .item
            .inner_source_mut()
            .create_updater()
            .and_then(|updater| updater.set_rgb10a2_space(space).update());
        if let Err(e) = told {
            log::warn!("the game capture was not told how to read ten-bit games: {e}");
        }
    }

    /// Tells the chooser what there is to see and does what it asks.
    fn tick(&mut self) -> Option<Event> {
        let seen = Seen {
            front: self.front(),
            hooked: self.game.as_ref().is_some_and(Game::has_the_game),
            look: self.look.take(),
            // Every window is listed only while apps are chosen.
            open: match self.chooser.has_apps() {
                true => platform::open_windows(),
                false => Vec::new(),
            },
            app_pictured: self.app.as_ref().is_some_and(AppCapture::has_a_picture),
        };
        let wanted = self.chooser.step(self.began.elapsed(), &seen);
        self.show(&wanted);
        if wanted.look {
            self.look = self.looker.look();
        }
        wanted.news.map(|news| {
            log::info!("capturing the {:?}: {}", news.capture, news.why);
            Event::Capture {
                capture: news.capture,
                reason: reason(news.why, wanted.app.as_ref()),
                gave_up: matches!(news.why, crate::choice::Why::GaveUp(_)),
            }
        })
    }

    /// The window in front, as the chooser wants it described.
    fn front(&mut self) -> Option<Front> {
        if !self.chooser.is_following() {
            return None;
        }
        let app = platform::front_app()?;
        let (pid, class) = platform::front_window_class()?;
        if pid != app.pid {
            // The window in front changed between the two questions.
            return None;
        }
        let mut front = Front {
            pid,
            title: app.window_title.unwrap_or_default(),
            class,
            can_open: platform::process_can_be_opened(pid),
            overlays: false,
            wrapper: false,
            exe: app.exe,
        };
        if self.chooser.follows(&front.exe) && self.chooser.is_new(&front) {
            // A process list and a folder listing: read once a process.
            let known = self
                .weighed
                .as_ref()
                .filter(|(pid, exe, ..)| *pid == front.pid && *exe == front.exe);
            let (overlays, wrapper) = match known {
                Some((.., overlays, wrapper)) => (*overlays, *wrapper),
                None => {
                    let overlays = OVERLAY_PROCESSES
                        .iter()
                        .any(|name| platform::is_process_running(name));
                    let wrapper = app
                        .path
                        .is_some_and(|path| has_wrapper(&platform::app_files(&path).beside));
                    log::info!(
                        "{} ({pid}) is new: overlays {overlays}, wrapper {wrapper}, can be opened {}",
                        front.exe,
                        front.can_open
                    );
                    self.weighed = Some((front.pid, front.exe.clone(), overlays, wrapper));
                    (overlays, wrapper)
                }
            };
            front.overlays = overlays;
            front.wrapper = wrapper;
        }
        Some(front)
    }

    /// Makes the scene show what is wanted. Whatever is to go is hidden
    /// before anything is shown.
    fn show(&mut self, wanted: &Wanted) {
        if let Some(game) = &mut self.game
            && wanted.game.is_none()
            && game.shown
        {
            // Hidden, OBS lets go of the game and stops trying to attach.
            // Its hook stays loaded in the game.
            game.shown = set_visible(&game.item, false, game.shown);
        }
        if let Some(app) = &mut self.app
            && wanted.app.is_none()
            && app.shown
        {
            // Hidden, OBS stops capturing the window.
            app.shown = set_visible(&app.item, false, app.shown);
        }
        if wanted.screen.is_none() && self.screen_shown {
            self.screen_shown = set_visible(&self.screen, false, self.screen_shown);
        }

        if let Some(method) = wanted.screen {
            if method != self.screen_method {
                log::info!("the screen is captured with {method:?} from now on");
                // Noted even if OBS refuses, so it is asked once and not
                // four times a second.
                self.screen_method = method;
                if let Err(e) = set_screen_method(&mut self.screen, method) {
                    log::warn!("the screen capture did not change to {method:?}: {e}");
                }
            }
            if !self.screen_shown {
                self.screen_shown = set_visible(&self.screen, true, self.screen_shown);
            }
        }
        if let (Some(game), Some(target)) = (&mut self.game, &wanted.game) {
            let aim = (target.pid, target.exe.clone());
            // Aimed again each time it is shown, not only at a new process:
            // the window's title may have changed, and OBS stops trying for
            // good after a helper that failed until its settings are set.
            if !game.shown || game.aimed.as_ref() != Some(&aim) {
                log::info!("the game capture is aimed at {}", target.window_id());
                game.aimed = Some(aim);
                if let Err(e) = game.aim(target) {
                    log::warn!("the game capture could not be aimed: {e}");
                }
            }
            if !game.shown {
                game.shown = set_visible(&game.item, true, game.shown);
            }
        }
        if let (Some(app), Some(window)) = (&mut self.app, &wanted.app) {
            // Aimed when the window changes, not when its title does: with
            // the exe as priority OBS keeps to the window it has.
            if app.aimed != Some(window.id) {
                log::info!(
                    "the app capture is aimed at {}",
                    window_id(&window.title, &window.class, &window.exe)
                );
                app.aimed = Some(window.id);
                if let Err(e) = app.aim(window) {
                    log::warn!("the app capture could not be aimed: {e}");
                }
            }
            if !app.shown {
                app.shown = set_visible(&app.item, true, app.shown);
            }
        }
    }
}

// Screenshots (#83).
impl Picture {
    /// A still of whichever capture gives the picture just now, at that
    /// capture's own size: the game as it draws itself, a chosen app's
    /// window, or else the screen. Nothing is shown, hidden or aimed for
    /// it, so a game is never attached to for a screenshot.
    fn still(&self) -> Result<screenshot::Picture, String> {
        if let Some(game) = &self.game
            && game.shown
            && game.has_the_game()
        {
            return still_of(game.item.inner_source());
        }
        if let Some(app) = &self.app
            && app.has_a_picture()
        {
            return still_of(app.item.inner_source());
        }
        still_of(self.screen.inner_source())
    }
}

/// One still of `source`, drawn by itself at its own size.
fn still_of(source: &impl ObsSourceTrait) -> Result<screenshot::Picture, String> {
    let handle = source.__native_handle();
    let (rows, stride, width, height) = run_with_obs!(source.runtime(), (handle), move || unsafe {
        // SAFETY: `handle` keeps the source alive through this call on
        // OBS's own thread.
        grab(handle.raw_ptr_unchecked())
    })
    .map_err(explain("OBS could not be asked for the picture"))??;
    screenshot::Picture::from_rgbx(&rows, stride, width, height)
        .ok_or_else(|| "the graphics card handed over less than the picture".into())
}

/// Draws `source` into a texture of its own size and copies that off the
/// graphics card: the rows, the length of a row in bytes, and the size.
/// Each pixel is four bytes, red, green, blue and one to ignore. This is
/// what OBS Studio's own screenshot does, in one go.
///
/// # Safety
/// `source` is a live source, and OBS's video is set up.
unsafe fn grab(source: *mut sys::obs_source_t) -> Result<(Vec<u8>, usize, u32, u32), String> {
    // SAFETY: `source` is live, as the caller promises.
    let (width, height) = unsafe {
        (
            sys::obs_source_get_width(source),
            sys::obs_source_get_height(source),
        )
    };
    if width == 0 || height == 0 {
        return Err("there is no picture to take".into());
    }
    let mut grabbed = Err("the graphics card would not draw the picture".to_string());
    // SAFETY: every graphics call is made between entering and leaving
    // OBS's graphics context, on objects made here and destroyed here.
    // OBS's destroy functions accept null. The mapped rows are read only
    // while mapped: `height - 1` whole rows and one of `width` pixels.
    unsafe {
        sys::obs_enter_graphics();
        let render = sys::gs_texrender_create(
            sys::gs_color_format_GS_RGBA,
            sys::gs_zstencil_format_GS_ZS_NONE,
        );
        let stage = sys::gs_stagesurface_create(width, height, sys::gs_color_format_GS_RGBA);
        if !render.is_null() && !stage.is_null() && sys::gs_texrender_begin(render, width, height) {
            let black = std::mem::zeroed::<sys::vec4>();
            sys::gs_clear(sys::GS_CLEAR_COLOR, &black, 0.0, 0);
            sys::gs_ortho(0.0, width as f32, 0.0, height as f32, -100.0, 100.0);
            sys::gs_blend_state_push();
            sys::gs_blend_function(
                sys::gs_blend_type_GS_BLEND_ONE,
                sys::gs_blend_type_GS_BLEND_ZERO,
            );
            sys::obs_source_inc_showing(source);
            sys::obs_source_video_render(source);
            sys::obs_source_dec_showing(source);
            sys::gs_blend_state_pop();
            sys::gs_texrender_end(render);

            sys::gs_stage_texture(stage, sys::gs_texrender_get_texture(render));
            let (mut rows, mut stride) = (std::ptr::null_mut::<u8>(), 0u32);
            // Waits for the graphics card to finish the copy.
            if sys::gs_stagesurface_map(stage, &mut rows, &mut stride) {
                let (stride, wide) = (stride as usize, width as usize * 4);
                if !rows.is_null() && stride >= wide {
                    let length = stride * (height as usize - 1) + wide;
                    let rows = std::slice::from_raw_parts(rows, length).to_vec();
                    grabbed = Ok((rows, stride, width, height));
                }
                sys::gs_stagesurface_unmap(stage);
            }
        }
        sys::gs_stagesurface_destroy(stage);
        sys::gs_texrender_destroy(render);
        sys::obs_leave_graphics();
    }
    grabbed
}

impl AppCapture {
    /// Points the capture at `window`.
    fn aim(&mut self, window: &AppWindow) -> Result<(), ObsError> {
        self.item
            .inner_source_mut()
            .create_updater()?
            .set_window_raw(window_id(&window.title, &window.class, &window.exe))
            .update()
    }

    /// True while the capture shows and OBS has frames of the window: the
    /// capture has a size then, and none while it has no window.
    fn has_a_picture(&self) -> bool {
        self.shown && width(self.item.inner_source()) > 0
    }
}

impl Game {
    /// Points the capture at `target`'s window and at nothing else.
    fn aim(&mut self, target: &Target) -> Result<(), ObsError> {
        self.item
            .inner_source_mut()
            .create_updater()?
            .set_window_raw(target.window_id())
            .update()
    }

    /// True while OBS's hook gives frames: the capture has a size then, and
    /// none before it attached or after it let go.
    fn has_the_game(&self) -> bool {
        width(self.item.inner_source()) > 0
    }
}

/// The width OBS reports for a source, or zero when it cannot be asked. A
/// capture has no width while it has nothing to show.
fn width(source: &impl ObsSourceTrait) -> u32 {
    let handle = source.__native_handle();
    run_with_obs!(source.runtime(), (handle), move || unsafe {
        // SAFETY: `handle` keeps the source alive through this call on
        // OBS's own thread.
        sys::obs_source_get_width(handle.raw_ptr_unchecked())
    })
    .unwrap_or(0)
}

/// Shows or hides a scene item and returns whether it shows now: `shown`
/// when OBS refused.
fn set_visible(item: &impl SceneItemTrait, visible: bool, shown: bool) -> bool {
    match item.set_visible(visible) {
        Ok(()) => visible,
        Err(e) => {
            log::warn!("a capture could not be shown or hidden: {e}");
            shown
        }
    }
}

fn set_screen_method(
    screen: &mut ObsSceneItemRef<MonitorCaptureSource>,
    method: ScreenMethod,
) -> Result<(), ObsError> {
    screen
        .inner_source_mut()
        .create_updater()?
        // Asking for duplication also makes the process see real pixels,
        // which duplication needs.
        .set_capture_method(match method {
            ScreenMethod::Duplication => ObsDisplayCaptureMethod::MethodDXGI,
            ScreenMethod::GraphicsCapture => ObsDisplayCaptureMethod::MethodWgc,
        })?
        .update()
}

/// OBS's game capture, hidden and aimed at nothing. It attaches to a game
/// only while it is shown and aimed.
fn game_capture(context: &ObsContext, scene: &mut ObsSceneRef) -> Result<Game, ObsError> {
    let item = context
        .source_builder::<GameCaptureSourceBuilder, _>("Game")?
        // One named window. Never "any fullscreen application".
        .set_capture_mode(ObsGameCaptureMode::CaptureSpecificWindow)
        .set_priority(ObsWindowPriority::Executable)
        // The mode anti-cheats accept.
        .set_anti_cheat_hook(true)
        // The slowest retry: `choice::TRY_LENGTH` counts on it.
        .set_hook_rate(ObsHookRate::Slow)
        .set_capture_cursor(true)
        .add_to_scene(scene)?;
    item.set_visible(false)?;
    // A game smaller than the screen fills it, keeping its shape.
    item.fit_source_to_screen()?;
    Ok(Game {
        item,
        aimed: None,
        shown: false,
        hdr: false,
    })
}

/// OBS's window capture, hidden and aimed at nothing. It captures a window
/// only while it is shown and aimed.
fn app_capture(context: &ObsContext, scene: &mut ObsSceneRef) -> Result<AppCapture, ObsError> {
    let item = context
        .source_builder::<WindowCaptureSourceBuilder, _>("App")?
        // The window of the same exe whose title is nearest.
        .set_priority(ObsWindowPriority::Executable)
        // Windows Graphics Capture: it gets windows drawn by the graphics
        // card, which the older way (BitBlt) shows black, and it gets a
        // window that another one covers.
        .set_capture_method(ObsWindowCaptureMethod::MethodWgc)
        .set_cursor(true)
        // The window's own content, without its title bar and borders.
        .set_client_area(true)
        .add_to_scene(scene)?;
    item.set_visible(false)?;
    // A window smaller than the screen fills it, keeping its shape.
    item.fit_source_to_screen()?;
    Ok(AppCapture {
        item,
        aimed: None,
        shown: false,
    })
}

/// Takes looks at the picture being recorded: one frame as OBS hands it to
/// an encoder, sampled by `black`.
struct Looker {
    slot: Arc<Slot>,
    /// Looks in a row that got no frame.
    missed: u8,
}

/// Where OBS's video thread leaves a sample.
struct Slot {
    sample: Mutex<Option<Vec<u8>>>,
    /// The frame's size, or zero when frames are not in a layout whose
    /// first plane is brightness.
    width: usize,
    height: usize,
    /// The brightness plane has two bytes a pixel, as HDR frames do (#88).
    ten_bit: bool,
}

impl Looker {
    fn new() -> Self {
        let mut info = std::mem::MaybeUninit::<sys::obs_video_info>::uninit();
        // SAFETY: OBS fills the struct when it returns true, and it is read
        // only then.
        let info =
            unsafe { sys::obs_get_video_info(info.as_mut_ptr()).then(|| info.assume_init()) };
        let ten_bit = info
            .as_ref()
            .is_some_and(|info| info.output_format == sys::video_format_VIDEO_FORMAT_P010);
        let size = info
            .filter(|info| {
                [
                    sys::video_format_VIDEO_FORMAT_NV12,
                    sys::video_format_VIDEO_FORMAT_I420,
                    sys::video_format_VIDEO_FORMAT_P010,
                ]
                .contains(&info.output_format)
            })
            .map(|info| (info.output_width as usize, info.output_height as usize));
        if size.is_none() {
            log::warn!("frames cannot be looked at, so a black picture goes unnoticed");
        }
        let (width, height) = size.unwrap_or_default();
        Self {
            slot: Arc::new(Slot {
                sample: Mutex::new(None),
                width,
                height,
                ten_bit,
            }),
            missed: 0,
        }
    }

    /// One look, or `None` when no frame could be had.
    fn look(&mut self) -> Option<Look> {
        if self.slot.width == 0 || self.missed >= LOOKS_WITHOUT_A_FRAME {
            return None;
        }
        let slot = Arc::as_ptr(&self.slot).cast_mut().cast::<c_void>();
        *self.slot.sample.lock().ok()? = None;
        // SAFETY: `slot` points into an `Arc` this struct holds, and the
        // callback is removed before this function returns. OBS does not
        // call it again once the removal has returned.
        unsafe { sys::obs_add_raw_video_callback(std::ptr::null(), Some(frame), slot) };
        let waited = Instant::now();
        let sample = loop {
            if let Some(sample) = self
                .slot
                .sample
                .lock()
                .ok()
                .and_then(|mut held| held.take())
            {
                break Some(sample);
            }
            if waited.elapsed() >= FRAME_WITHIN {
                break None;
            }
            thread::sleep(Duration::from_millis(5));
        };
        // SAFETY: the same callback and pointer as were added.
        unsafe { sys::obs_remove_raw_video_callback(Some(frame), slot) };

        let Some(sample) = sample else {
            self.missed += 1;
            log::warn!("OBS handed over no frame to look at");
            if self.missed == LOOKS_WITHOUT_A_FRAME {
                log::error!("looking at frames is given up: a black picture goes unnoticed");
            }
            return None;
        };
        self.missed = 0;
        Some(match black::is_black(&sample) {
            true => Look::Black,
            false => Look::Lit,
        })
    }
}

/// OBS's video thread calls this with each frame while a look is on.
///
/// # Safety
/// `slot` is the `Slot` given to `obs_add_raw_video_callback`, and `frame`
/// is a frame of the size OBS's video was set up with.
unsafe extern "C" fn frame(slot: *mut c_void, frame: *mut sys::video_data) {
    // SAFETY: see above; both are checked for null first.
    let (Some(slot), Some(frame)) = (unsafe { slot.cast::<Slot>().as_ref() }, unsafe {
        frame.as_ref()
    }) else {
        return;
    };
    let (plane, stride) = (frame.data[0], frame.linesize[0] as usize);
    // Bytes in a row of pixels.
    let row = slot.width * if slot.ten_bit { 2 } else { 1 };
    if plane.is_null() || stride < row || slot.height == 0 {
        return;
    }
    let Ok(mut held) = slot.sample.try_lock() else {
        return;
    };
    if held.is_none() {
        // SAFETY: the first plane of an NV12, I420 or P010 frame is
        // `height` rows of `stride` bytes, the last at least `row` long.
        let plane = unsafe { std::slice::from_raw_parts(plane, stride * (slot.height - 1) + row) };
        *held = match slot.ten_bit {
            true => black::sample_ten_bit(plane, stride, slot.width, slot.height),
            false => black::sample(plane, stride, slot.width, slot.height),
        };
    }
}

/// The main screen drawn at its own size and encoded at `width`×`height`,
/// `frames_per_second` times a second. With `hdr_white`, as HDR10: ten
/// bits, BT.2020 colours and the PQ curve, with normal white at that many
/// nits. Without, as the normal picture OBS makes by default.
fn video_info(
    (width, height, frames_per_second): (u32, u32, u32),
    hdr_white: Option<u32>,
) -> libobs_wrapper::data::video::ObsVideoInfo {
    // The builder starts from the main screen's size in real pixels.
    let builder = ObsVideoInfoBuilder::new()
        .fps_num(frames_per_second)
        .fps_den(1)
        .output_width(width)
        .output_height(height);
    let picture = encoder::Picture::of(hdr_white.is_some());
    let builder = match picture.ten_bit {
        true => builder.output_format(ObsVideoFormat::P010),
        false => builder.output_format(ObsVideoFormat::NV12),
    };
    let builder = match picture.colours {
        encoder::Colours::Hdr10 => builder
            .colorspace(ObsColorspace::CS2100PQ)
            // HDR10 is always the narrow range.
            .range(ObsVideoRange::Partial),
        encoder::Colours::Normal => builder.colorspace(ObsColorspace::CS709),
    };
    match hdr_white {
        Some(white) => builder.set_sdr_info(ObsSdrVideoInfo {
            sdr_white_level: white as f32,
            hdr_nominal_peak_level: encoder::HDR_PEAK_NITS as f32,
        }),
        None => builder,
    }
    .build()
}

/// The main screen's capture. `libobs-simple` always makes it with Windows
/// Graphics Capture; the chooser's first step changes it to its own first
/// method.
fn screen(
    context: &ObsContext,
    scene: &mut ObsSceneRef,
) -> Result<ObsSceneItemRef<MonitorCaptureSource>, String> {
    let screens =
        MonitorCaptureSourceBuilder::get_monitors().map_err(explain("could not list screens"))?;
    let main = screens
        .iter()
        .find(|screen| screen.is_primary)
        .or(screens.first())
        .ok_or("Windows reports no screen")?;
    log::info!(
        "recording the screen {} ({}×{})",
        main.friendly_name,
        main.width,
        main.height
    );
    context
        .source_builder::<MonitorCaptureSourceBuilder, _>("Screen")
        .map_err(explain("no screen capture"))?
        .set_monitor(main)
        .add_to_scene(scene)
        .map_err(explain("the screen capture did not start"))
}

/// Turns an error of the bindings into a sentence for the app.
fn explain<E: std::fmt::Display>(what: &'static str) -> impl Fn(E) -> String {
    move |e| format!("{what}: {e}")
}
