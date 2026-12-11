//! Sound in OBS's engine: keeps the captures the sound rules ask for
//! running, each at its row's level, on its row's tracks. The rules are
//! `sound`'s; this file only asks Windows what the PC is doing, and builds,
//! adjusts and removes OBS sources. `docs/apis/libobs.md` records what it
//! relies on.

use std::time::{Duration, Instant};

use libobs_wrapper::context::ObsContext;
use libobs_wrapper::data::audio::{AudioMixMask, LinearVolume};
use libobs_wrapper::data::object::ObsObjectTrait;
use libobs_wrapper::data::{ObsData, ObsDataSetters};
use libobs_wrapper::scenes::{ObsSceneItemRef, ObsSceneRef};
use libobs_wrapper::sources::{ObsFilterRef, ObsSourceAudioExt, ObsSourceRef, ObsSourceTrait};
use libobs_wrapper::utils::ObsError;
use recorder_core::platform;
use recorder_core::sound::SoundSettings;

use crate::sound::{self, Mixer, Pc, Plan, Wanted, What};

/// OBS's sources for everything the PC plays, for one app's sound, and for
/// a recording device.
const PC_SOUND: &str = "wasapi_output_capture";
const APP_SOUND: &str = "wasapi_process_output_capture";
const RECORDING_DEVICE: &str = "wasapi_input_capture";
/// OBS's limiter, and its noise removal under the id of each of its two
/// versions, newest first.
const LIMITER: &str = "limiter_filter";
const NOISE_REMOVAL: [&str; 2] = ["noise_suppress_filter_v2", "noise_suppress_filter"];
/// The app's own programs, whose sounds are not recorded.
const OWN_PROGRAMS: [&str; 2] = ["recorder-app.exe", "recorder-process.exe"];

pub struct SoundSources {
    mixer: Mixer,
    live: Vec<Live>,
    /// When the engine came up: the mixer's clock counts from here.
    since: Instant,
    /// Whether OBS has its app sound source, which Windows before
    /// Windows 10 2004 does not give it.
    app_capture: bool,
    /// What the log was last told, so it is told changes only.
    told: (bool, Vec<String>),
    /// The captures OBS last refused, so each is logged once.
    refused: Vec<What>,
}

/// A capture that is running.
struct Live {
    wanted: Wanted,
    source: ObsSourceRef,
    item: ObsSceneItemRef<ObsSourceRef>,
    /// Held so they stay on the source.
    _filters: Vec<ObsFilterRef>,
}

impl SoundSources {
    pub fn new(context: &ObsContext) -> Self {
        let app_capture = matches!(context.source_type(APP_SOUND), Ok(Some(_)));
        if !app_capture {
            log::warn!(
                "OBS has no app sound capture on this Windows: recording all PC sound in one piece"
            );
        }
        Self {
            mixer: Mixer::new(&OWN_PROGRAMS),
            live: Vec::new(),
            since: Instant::now(),
            app_capture,
            told: (false, Vec::new()),
            refused: Vec::new(),
        }
    }

    /// The names of the sound tracks a recording started now would have.
    pub fn track_names(&self) -> Vec<String> {
        self.mixer.settings().track_names()
    }

    /// Takes new sound rows into use at once.
    pub fn set(
        &mut self,
        context: &ObsContext,
        scene: &mut ObsSceneRef,
        settings: SoundSettings,
        game: Option<String>,
    ) {
        self.mixer.set(settings, game.as_deref());
        self.apply(context, scene);
    }

    /// Whether all PC sound stands in just now. The app's own sounds are in
    /// it, which no app capture can leave out.
    pub fn hears_the_app(&self) -> bool {
        self.told.0
    }

    /// Looks at the PC when that is due, and follows what it finds.
    pub fn tick(&mut self, context: &ObsContext, scene: &mut ObsSceneRef) {
        let now = self.now();
        if !self.mixer.look_due(now) {
            return;
        }
        self.mixer.look(
            Pc {
                playing: platform::apps_playing_sound(),
                windows: platform::apps_with_a_window(),
                microphones: platform::microphones(),
                app_capture: self.app_capture,
            },
            now,
        );
        self.apply(context, scene);
    }

    fn now(&self) -> Duration {
        self.since.elapsed()
    }

    /// Makes the running captures the ones the plan asks for.
    fn apply(&mut self, context: &ObsContext, scene: &mut ObsSceneRef) {
        // A capture OBS refuses changes the plan, once: all-PC sound may
        // then stand in for it.
        let mut plan = self.mixer.plan();
        if self.build(context, scene, &plan) {
            plan = self.mixer.plan();
            self.build(context, scene, &plan);
        }
        let telling = (plan.standing_in, plan.missing);
        if telling != self.told {
            match (&telling.1[..], telling.0) {
                ([], _) => log::info!("every app's sound is captured by itself again"),
                (missing, true) => log::warn!(
                    "cannot capture the sound of {missing:?} by itself: all PC sound stands in"
                ),
                (missing, false) => log::warn!(
                    "cannot capture the sound of {missing:?}, and a row is muted, so all PC \
                     sound may not stand in: it is not recorded until a retry works"
                ),
            }
            self.told = telling;
        }
    }

    /// Removes, adjusts and adds captures to match `plan`. Returns whether
    /// an app capture was refused, which the mixer has been told.
    fn build(&mut self, context: &ObsContext, scene: &mut ObsSceneRef, plan: &Plan) -> bool {
        let same = |a: &Wanted, b: &Wanted| {
            a.what == b.what && a.limiter == b.limiter && a.remove_noise == b.remove_noise
        };
        // A capture that is not wanted as it is built goes; one whose
        // filters changed is built again.
        let (kept, gone): (Vec<Live>, Vec<Live>) = std::mem::take(&mut self.live)
            .into_iter()
            .partition(|live| plan.sources.iter().any(|w| same(w, &live.wanted)));
        self.live = kept;
        for live in gone {
            log::info!("no longer capturing {}", live.wanted.name);
            if let Err(e) = scene.remove_item(&live.item) {
                log::warn!("could not remove {}: {e}", live.wanted.name);
            }
        }

        let mut app_refused = false;
        for wanted in &plan.sources {
            if let Some(live) = self.live.iter_mut().find(|l| same(wanted, &l.wanted)) {
                if live.wanted != *wanted {
                    if let Err(e) = adjust(&live.source, wanted) {
                        log::warn!("could not adjust {}: {e}", wanted.name);
                    }
                    live.wanted = wanted.clone();
                }
                continue;
            }
            match capture(context, scene, wanted) {
                Ok(live) => {
                    log::info!(
                        "capturing {} at {}%{}, to mixes {:#b}",
                        wanted.name,
                        wanted.level,
                        if wanted.muted { ", muted" } else { "" },
                        wanted.mixes
                    );
                    self.refused.retain(|what| *what != wanted.what);
                    self.live.push(live);
                }
                Err(e) => {
                    if !self.refused.contains(&wanted.what) {
                        log::warn!("OBS would not capture {}: {e}", wanted.name);
                        self.refused.push(wanted.what.clone());
                    }
                    if let What::App(app) = &wanted.what {
                        self.mixer.failed(app, self.since.elapsed());
                        app_refused = true;
                    }
                }
            }
        }
        app_refused
    }
}

/// Builds the capture `wanted` and puts it in the scene, which is what
/// makes OBS mix it.
fn capture(
    context: &ObsContext,
    scene: &mut ObsSceneRef,
    wanted: &Wanted,
) -> Result<Live, ObsError> {
    let id = match wanted.what {
        What::AllPc => PC_SOUND,
        What::App(_) => APP_SOUND,
        What::Input(_) => RECORDING_DEVICE,
    };
    let kind = context
        .source_type(id)?
        .ok_or(ObsError::InvalidOperation(format!("OBS has no {id}")))?;
    let mut settings = kind.default_settings_mut()?;
    match &wanted.what {
        What::AllPc => {
            settings.set_string("device_id", sound::DEFAULT_DEVICE)?;
        }
        What::Input(device) => {
            settings.set_string("device_id", device.as_str())?;
        }
        What::App(app) => {
            settings.set_string("window", sound::window_of(app))?;
            settings.set_int("priority", sound::MATCH_BY_EXE)?;
        }
    }
    let source = context.create_source(&kind, wanted.name.as_str(), Some(settings))?;

    let mut filters = Vec::new();
    if wanted.limiter {
        let mut settings = context.data()?;
        settings.set_double("threshold", sound::LIMIT_AT_DB)?;
        filters.extend(filter(context, &source, &[LIMITER], settings));
    }
    if wanted.remove_noise {
        let mut settings = context.data()?;
        settings.set_string("method", "rnnoise")?;
        filters.extend(filter(context, &source, &NOISE_REMOVAL, settings));
    }
    adjust(&source, wanted)?;
    let item = scene.add(source.clone())?;
    Ok(Live {
        wanted: wanted.clone(),
        source,
        item,
        _filters: filters,
    })
}

/// Puts the first of the filters `ids` that OBS has on `source`. A capture
/// goes on without a filter OBS does not have or refuses; the log says so.
fn filter(
    context: &ObsContext,
    source: &ObsSourceRef,
    ids: &[&str],
    settings: ObsData,
) -> Option<ObsFilterRef> {
    let known = context.filter_types().unwrap_or_default();
    let Some(id) = ids
        .iter()
        .find(|id| known.iter().any(|kind| kind.id() == **id))
    else {
        log::warn!("OBS has no {}: {} goes without", ids[0], source.name());
        return None;
    };
    let made = ObsFilterRef::new(
        *id,
        format!("{id} on {}", source.name()),
        Some(settings.into_immutable()),
        None,
        context.runtime().clone(),
    )
    .and_then(|filter| source.apply_filter(&filter).map(|()| filter));
    made.inspect_err(|e| log::warn!("{id} could not be put on {}: {e}", source.name()))
        .ok()
}

/// Sets what can change while a capture runs: its level, its mute and the
/// mixes it goes to.
fn adjust(source: &ObsSourceRef, wanted: &Wanted) -> Result<(), ObsError> {
    source.set_volume(LinearVolume::new(f32::from(wanted.level) / 100.0)?)?;
    source.set_muted(wanted.muted)?;
    source.set_audio_mixes(AudioMixMask::from_bits(u32::from(wanted.mixes))?)
}
