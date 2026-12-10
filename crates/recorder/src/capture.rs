//! OBS's engine, through the libobs bindings. This is the only code that
//! uses them, and it exists on Windows only: `docs/apis/libobs.md` records
//! what it relies on.
//!
//! The engine is set up once, when the process starts: the main screen, the
//! PC's sound and the default microphone in one scene. Each recording
//! writes that scene into a file with the first video encoder that starts,
//! in the order `encoder` gives.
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
use recorder_core::recorder_process::protocol::{EngineKind, VideoSettings};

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
/// How long a stopping recording may take to finish its file.
const STOP_WITHIN: Duration = Duration::from_secs(30);

pub struct Obs {
    context: ObsContext,
    frames_per_second: u32,
    /// The scene and what is in it. Held so they live as long as the engine.
    _scene: Vec<Box<dyn Any>>,
    /// One per video encoder tried so far. OBS keeps an output for as long
    /// as the engine runs, so each is built once and used again.
    pipelines: Vec<Pipeline>,
    /// The index in `pipelines` of the one recording now.
    recording: Option<usize>,
    /// How many times the capture was built again. It goes into the names
    /// of the encoders and writers, so a rebuild's are new ones.
    rebuilds: u32,
}

/// Set when OBS says its graphics device went away, until the app is told.
static DEVICE_LOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// What OBS's Direct3D code logs when the device was removed or reset
/// (`gs_device::RebuildDevice`, `docs/apis/libobs.md`).
const DEVICE_LOST_LINE: &str = "Device Remove/Reset";

/// A video encoder wired to a file writer.
struct Pipeline {
    kind: EncoderTypeInfo,
    encoder: std::sync::Arc<ObsVideoEncoder>,
    output: ObsOutputRef,
    /// Set when it would not start. It is left out until the process is
    /// started again, so one bad encoder costs one attempt, not one a
    /// recording.
    failed: bool,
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
        let video = VideoSettings::default();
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
            .set_video_info(video_info(video.frames_per_second));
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
            frames_per_second: video.frames_per_second,
            _scene: held,
            pipelines: Vec::new(),
            recording: None,
            rebuilds: 0,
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
            encoder,
            output,
            failed: false,
        });
        Ok(self.pipelines.len() - 1)
    }

    /// Points the pipeline at `file`, sets its encoder up and starts it.
    fn start_with(&self, index: usize, file: &Path, video: VideoSettings) -> Result<(), ObsError> {
        let pipeline = &self.pipelines[index];
        let mut settings = pipeline.kind.default_settings_mut()?;
        let schema = pipeline.kind.settings_schema_for(&settings)?;
        for (name, value) in encoder::settings(pipeline.kind.id(), video) {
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

    fn start(&mut self, file: &Path, video: VideoSettings) -> Result<Started, String> {
        if video.frames_per_second != self.frames_per_second {
            self.context
                .reset_video(video_info(video.frames_per_second))
                .map_err(explain("could not change the frame rate"))?;
            self.frames_per_second = video.frames_per_second;
        }
        let capabilities = self
            .context
            .capabilities()
            .map_err(explain("could not list the encoders"))?;
        let found = capabilities.select_video_encoder().codec("h264").matches();
        let order = encoder::in_order(found.iter().map(|kind| kind.id().to_string()).collect());
        log::info!("H.264 encoders, in the order tried: {order:?}");

        let mut failures = Vec::new();
        for id in order {
            let Some(kind) = found.iter().find(|kind| kind.id() == id) else {
                continue;
            };
            let attempt = self.pipeline(kind, &capabilities).and_then(|index| {
                if self.pipelines[index].failed {
                    return Err(ObsError::InvalidOperation(
                        "left out after failing earlier".into(),
                    ));
                }
                self.start_with(index, file, video).inspect_err(|_| {
                    self.pipelines[index].failed = true;
                })?;
                Ok(index)
            });
            match attempt {
                Ok(index) => {
                    self.recording = Some(index);
                    return Ok(Started {
                        hardware: encoder::is_hardware(&id),
                        encoder: id,
                    });
                }
                Err(e) => {
                    log::warn!("{id} did not start: {e}");
                    failures.push(format!("{id}: {e}"));
                }
            }
        }
        Err(match failures.is_empty() {
            true => "OBS found no H.264 encoder".into(),
            false => format!("no encoder started ({})", failures.join("; ")),
        })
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
        let found = capabilities.select_video_encoder().codec("h264").matches();
        encoder::in_order(found.iter().map(|kind| kind.id().to_string()).collect())
    }

    fn frames(&mut self) -> Option<u64> {
        let output = &self.pipelines[self.recording?].output;
        output
            .status_snapshot()
            .inspect_err(|e| log::warn!("could not read the recording's progress: {e}"))
            .ok()
            .map(|status| status.total_output_frames)
    }

    // Recovery (#84).
    /// Forgets every encoder and writer, which also forgets which encoders
    /// failed, and has OBS set its video up again. The bindings keep the
    /// old ones until the process ends; they are no longer used.
    fn rebuild(&mut self) -> Result<(), String> {
        self.recording = None;
        self.pipelines.clear();
        self.rebuilds += 1;
        self.context
            .reset_video(video_info(self.frames_per_second))
            .map_err(explain("OBS could not set its video up again"))
    }

    fn device_lost(&mut self) -> bool {
        DEVICE_LOST.swap(false, std::sync::atomic::Ordering::Relaxed)
    }
}

/// The main screen at its own size, `frames_per_second` times a second.
fn video_info(frames_per_second: u32) -> libobs_wrapper::data::video::ObsVideoInfo {
    // The builder starts from the main screen's size in real pixels.
    ObsVideoInfoBuilder::new()
        .fps_num(frames_per_second)
        .fps_den(1)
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
