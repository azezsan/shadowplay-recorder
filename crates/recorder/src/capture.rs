//! OBS's engine, through the libobs bindings. This is the only code that
//! uses them, and it exists on Windows only: `docs/apis/libobs.md` records
//! what it relies on.
//!
//! The engine is set up once, when the process starts: the main screen, the
//! PC's sound and the default microphone in one scene. Each recording
//! writes that scene into a file in the first of the ways the app planned
//! that starts (`recorder_core::encoders::plan`): each way names an
//! encoder, a picture size, a frame rate and what `encoder::settings` turns
//! into the encoder's own settings.
//!
//! The file is OBS's "hybrid MP4": written in fragments, so a crash leaves
//! it playable, and given a normal MP4's index when it stops cleanly.

use std::any::Any;
use std::path::Path;
use std::time::Duration;

use libobs_simple::sources::windows::{MonitorCaptureSourceBuilder, ObsDisplayCaptureMethod};
use libobs_wrapper::capabilities::{EncoderTypeInfo, ObsCapabilities};
use libobs_wrapper::context::ObsContext;
use libobs_wrapper::data::audio::{AudioEncoderSlot, AudioMixIndex, ObsAudioInfo};
use libobs_wrapper::data::object::ObsObjectTrait;
use libobs_wrapper::data::output::{ObsOutputRef, ObsOutputStatisticsExt, ObsOutputTrait};
use libobs_wrapper::data::video::ObsVideoInfoBuilder;
use libobs_wrapper::data::{ObsData, ObsDataSetters};
use libobs_wrapper::encoders::video::ObsVideoEncoder;
use libobs_wrapper::enums::{ObsLogLevel, ObsSamplesPerSecond, ObsSpeakerLayout};
use libobs_wrapper::logger::ObsLogger;
use libobs_wrapper::scenes::ObsSceneRef;
use libobs_wrapper::settings::PropertyValue;
use libobs_wrapper::sources::ObsSourceBuilder;
use libobs_wrapper::utils::{ObsError, ObsPath, StartupInfo};
use recorder_core::recorder_process::protocol::{Attempt, EngineKind, VideoSettings};

use recorder_core::encoders::{in_order, is_hardware};

use crate::encoder::{self, Value};
use crate::{Engine, Started};

/// OBS's writer for the hybrid MP4.
const OUTPUT: &str = "mp4_output";
/// OBS's sources for what the PC plays and for a microphone, and the device
/// name that means "whichever Windows has as its default".
const PC_SOUND: &str = "wasapi_output_capture";
const MICROPHONE: &str = "wasapi_input_capture";
const DEFAULT_DEVICE: &str = "default";
/// The sound's bitrate, in kilobits a second.
const SOUND_KBPS: i64 = 192;
/// The frame rate OBS runs at until the first recording says its own.
const STARTING_FRAMES_PER_SECOND: u32 = 60;
/// How long a stopping recording may take to finish its file.
const STOP_WITHIN: Duration = Duration::from_secs(30);

pub struct Obs {
    context: ObsContext,
    /// The main screen's size, which the scene is drawn at.
    screen: (u32, u32),
    /// The size and frame rate OBS is set to encode: (width, height, frames
    /// a second).
    picture: (u32, u32, u32),
    /// The scene and what is in it. Held so they live as long as the engine.
    _scene: Vec<Box<dyn Any>>,
    /// One per video encoder tried so far. OBS keeps an output for as long
    /// as the engine runs, so each is built once and used again.
    pipelines: Vec<Pipeline>,
    /// The index in `pipelines` of the one recording now.
    recording: Option<usize>,
    /// The encoders the last start tried in vain, each with its reason.
    failures: Vec<(String, String)>,
}

/// A video encoder wired to a file writer.
struct Pipeline {
    kind: EncoderTypeInfo,
    encoder: std::sync::Arc<ObsVideoEncoder>,
    output: ObsOutputRef,
}

/// OBS's own log, onto the process's log.
#[derive(Debug)]
struct EngineLog;

impl ObsLogger for EngineLog {
    fn log(&mut self, level: ObsLogLevel, message: String) {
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
        let picture = (size.0, size.1, STARTING_FRAMES_PER_SECOND);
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
            .set_video_info(video_info(picture));
        let mut context = startup.start().map_err(explain("OBS did not start"))?;

        let mut scene = context
            .scene("recording", Some(0))
            .map_err(explain("no scene"))?;
        let mut held: Vec<Box<dyn Any>> = Vec::new();
        held.push(Box::new(screen(&context, &mut scene)?));
        for (kind, name) in [(PC_SOUND, "PC sound"), (MICROPHONE, "Microphone")] {
            // A PC with no speakers or no microphone still records.
            match sound(&context, &mut scene, kind, name) {
                Ok(item) => held.push(item),
                Err(e) => log::warn!("recording without {name}: {e}"),
            }
        }
        held.push(Box::new(scene));

        Ok(Self {
            context,
            screen: size,
            picture,
            _scene: held,
            pipelines: Vec::new(),
            recording: None,
            failures: Vec::new(),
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
        let sound_encoder = self.context.create_audio_encoder_for_mix(
            sound_kind,
            format!("sound for {}", kind.id()),
            Some(sound_settings),
            AudioMixIndex::new(0)?,
        )?;
        let encoder =
            self.context
                .create_video_encoder(kind, format!("video with {}", kind.id()), None)?;
        let output = self
            .context
            .output_pipeline(&output_kind, format!("file with {}", kind.id()), None)
            .video_encoder(encoder.clone())
            .audio_encoder_at_slot(AudioEncoderSlot::new(0)?, sound_encoder)
            .build()?
            .into_output();
        self.pipelines.push(Pipeline {
            kind: kind.clone(),
            encoder,
            output,
        });
        Ok(self.pipelines.len() - 1)
    }

    /// Points the pipeline at `file`, sets its encoder up and starts it.
    fn start_with(&self, index: usize, file: &Path, attempt: &Attempt) -> Result<(), ObsError> {
        let pipeline = &self.pipelines[index];
        let mut settings = pipeline.kind.default_settings_mut()?;
        let schema = pipeline.kind.settings_schema_for(&settings)?;
        for (name, value) in encoder::settings(attempt) {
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
        pipeline.encoder.update_settings(settings)?;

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
        let kind = found
            .iter()
            .find(|kind| kind.id() == attempt.encoder)
            .ok_or_else(|| ObsError::InvalidOperation("OBS has no such encoder".into()))?;
        let (width, height) = encoder::output_size(self.screen.0, self.screen.1, attempt);
        let picture = (width, height, attempt.frames_per_second);
        if picture != self.picture {
            self.context.reset_video(video_info(picture))?;
            self.picture = picture;
            log::info!("recording at {width}×{height}, {} frames a second", picture.2);
        }
        let index = self.pipeline(kind, capabilities)?;
        self.start_with(index, file, attempt)?;
        Ok(index)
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
        let capabilities = self
            .context
            .capabilities()
            .map_err(explain("could not list the encoders"))?;
        let found = capabilities.select_video_encoder().matches();
        let attempts = if video.attempts.is_empty() {
            let ids: Vec<String> = found.iter().map(|kind| kind.id().to_string()).collect();
            encoder::default_plan(self.screen.0, self.screen.1, &ids)
        } else {
            video.attempts.clone()
        };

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
}

/// The main screen drawn at its own size and encoded at `width`×`height`,
/// `frames_per_second` times a second.
fn video_info(
    (width, height, frames_per_second): (u32, u32, u32),
) -> libobs_wrapper::data::video::ObsVideoInfo {
    // The builder starts from the main screen's size in real pixels.
    ObsVideoInfoBuilder::new()
        .fps_num(frames_per_second)
        .fps_den(1)
        .output_width(width)
        .output_height(height)
        .build()
}

fn screen(context: &ObsContext, scene: &mut ObsSceneRef) -> Result<impl Any + use<>, String> {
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
        .set_capture_method(ObsDisplayCaptureMethod::MethodAuto)
        .add_to_scene(scene)
        .map_err(explain("the screen capture did not start"))
}

fn sound(
    context: &ObsContext,
    scene: &mut ObsSceneRef,
    kind: &str,
    name: &str,
) -> Result<Box<dyn Any>, ObsError> {
    let kind = context
        .source_type(kind)?
        .ok_or(ObsError::InvalidOperation(format!("OBS has no {kind}")))?;
    let mut settings = kind.default_settings_mut()?;
    settings.set_string("device_id", DEFAULT_DEVICE)?;
    let source = context.create_source(&kind, name, Some(settings))?;
    Ok(Box::new(scene.add(source)?))
}

/// Turns an error of the bindings into a sentence for the app.
fn explain<E: std::fmt::Display>(what: &'static str) -> impl Fn(E) -> String {
    move |e| format!("{what}: {e}")
}
