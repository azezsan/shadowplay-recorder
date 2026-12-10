//! The few values a person can change, stored as one JSON file.
//!
//! Timings, the NVIDIA command names and the recordable-map list are
//! deliberately not here: they are constants, changed by shipping an update.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::game::GameIdentity;
use crate::hotkeys::Hotkeys;
use crate::quality::{CUSTOM_QUALITY, CUSTOM_TOP_MBPS, Codec, Level, Quality, Resolution};
use crate::recorder_process::protocol::MOST_APPS;
use crate::retention::{GIB, gib_to_bytes};
use crate::sound::SoundSettings;

/// The longest stop delay the app honours.
const MAX_STOP_DELAY_SECONDS: u32 = 600;

/// How the app decides when to delete the oldest recordings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum RetentionRule {
    /// Keep the recordings folder under `max_size_gb`.
    #[default]
    SizeCap,
    /// Let recordings use the whole disk except the free-space reserve.
    FillDisk,
}

/// What a recording is a picture of, for the built-in recorder.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub enum CaptureMode {
    /// The game in front, or the main screen.
    #[default]
    FullScreen,
    /// The chosen apps' windows. With none chosen it is the full screen.
    Apps,
}

/// A game the app has seen, and whether it is recorded automatically.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct GameChoice {
    pub name: String,
    /// The game's executable name, which is what tells it from the others.
    /// Compared case-insensitively.
    pub process: String,
    /// Its matches or play sessions are recorded without being asked for.
    pub record: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Where ShadowPlay saves recordings. Nothing is recorded while unset.
    pub recordings_folder: Option<String>,
    pub retention_rule: RetentionRule,
    /// Size cap for the recordings folder, in GB. Kept while fill the disk
    /// is in use, for switching back.
    pub max_size_gb: f64,
    /// Under fill the disk, use `reserve_gb` instead of the automatic
    /// free-space reserve.
    pub manual_reserve: bool,
    /// The manual free-space reserve, in GB. Kept while unused.
    pub reserve_gb: f64,
    /// How long to keep recording after a match ends.
    pub stop_delay_seconds: u32,
    pub focus_on_match_start: bool,
    /// Console log location, set only when it could not be found through
    /// Steam.
    pub console_log: Option<String>,

    // Play sessions (#37).
    /// Games without a detector are recorded, one recording per play
    /// session. Off keeps automatic recording to matches.
    pub record_play_sessions: bool,
    /// The games seen so far, in the order they were first seen. A game not
    /// listed yet is recorded automatically.
    pub games: Vec<GameChoice>,

    // Chosen apps (#86).
    pub capture_mode: CaptureMode,
    /// The chosen apps, by executable name, at most [`MOST_APPS`]. Kept
    /// while the full screen is recorded, for switching back.
    pub chosen_apps: Vec<String>,

    /// The key of every action. Changed on the Hotkeys page, one key at a
    /// time, and not part of the settings page's draft. Only the new app
    /// has hotkeys, so the Tauri window's types leave it out.
    #[specta(skip)]
    pub hotkeys: Hotkeys,
    /// The sound rows the built-in recorder records, and their switches.
    pub sound: SoundSettings,

    // Quality and encoders (#78).
    /// How recordings look and how big they are. The new app's; today's
    /// window does not show it.
    #[specta(skip)]
    pub quality: Quality,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            recordings_folder: None,
            retention_rule: RetentionRule::SizeCap,
            max_size_gb: 200.0,
            manual_reserve: false,
            reserve_gb: 50.0,
            stop_delay_seconds: 10,
            focus_on_match_start: true,
            console_log: None,
            record_play_sessions: true,
            games: Vec::new(),
            capture_mode: CaptureMode::FullScreen,
            chosen_apps: Vec::new(),

            hotkeys: Hotkeys::default(),
            sound: SoundSettings::default(),
            quality: Quality::default(),
        }
    }
}

impl Settings {
    /// Whether the game with this process is recorded automatically. A game
    /// never seen is.
    pub fn records(&self, process: &str) -> bool {
        self.game(process).is_none_or(|game| game.record)
    }

    fn game(&self, process: &str) -> Option<&GameChoice> {
        self.games
            .iter()
            .find(|game| game.process.eq_ignore_ascii_case(process))
    }

    /// Lists a game the app has just seen, recorded automatically. Returns
    /// false, changing nothing, for a game already listed.
    pub fn add_game(&mut self, game: &GameIdentity) -> bool {
        if self.game(&game.process).is_some() {
            return false;
        }
        self.games.push(GameChoice {
            name: game.name.to_string(),
            process: game.process.to_string(),
            record: true,
        });
        true
    }

    /// Clamps values to what the app can honour and drops blank paths.
    pub fn normalized(mut self) -> Self {
        if !self.max_size_gb.is_finite() || self.max_size_gb < 1.0 {
            self.max_size_gb = 1.0;
        }
        if !self.reserve_gb.is_finite() || self.reserve_gb < 1.0 {
            self.reserve_gb = 1.0;
        }
        self.stop_delay_seconds = self.stop_delay_seconds.min(MAX_STOP_DELAY_SECONDS);
        let blank = |p: &Option<String>| p.as_deref().is_some_and(|p| p.trim().is_empty());
        if blank(&self.recordings_folder) {
            self.recordings_folder = None;
        }
        if blank(&self.console_log) {
            self.console_log = None;
        }
        self.chosen_apps = distinct_apps(&self.chosen_apps);
        self.chosen_apps.truncate(MOST_APPS);

        self.sound = self.sound.normalized();
        self.quality = self.quality.normalized();
        self
    }

    /// The apps to record instead of the full screen. None while the full
    /// screen is what is recorded.
    pub fn apps_to_record(&self) -> &[String] {
        match self.capture_mode {
            CaptureMode::FullScreen => &[],
            CaptureMode::Apps => &self.chosen_apps,
        }
    }

    /// ShadowPlay saves each game's recordings in a subfolder named after
    /// the game, so a recordings folder that holds one (such as
    /// `Videos\NVIDIA` instead of `Videos\NVIDIA\Deadlock`) is moved down
    /// into it. The app only looks at the folder itself, so the parent would
    /// never show a recording. Returns whether the folder changed.
    pub fn use_game_subfolder(&mut self, game: &GameIdentity) -> bool {
        let Some(folder) = &self.recordings_folder else {
            return false;
        };
        let subfolder = Path::new(folder).join(&*game.name);
        if !subfolder.is_dir() {
            return false;
        }
        let subfolder = subfolder.to_string_lossy().into_owned();
        log::info!(
            "recordings folder {folder} holds a {} folder; using {subfolder}",
            game.name
        );
        self.recordings_folder = Some(subfolder);
        true
    }

    /// Reads the file, falling back to defaults when it is missing or broken.
    pub fn load(path: &Path) -> Self {
        match fs::read_to_string(path) {
            Ok(text) => serde_json::from_str::<Settings>(&text)
                .inspect_err(|e| log::warn!("settings file is invalid, using defaults: {e}"))
                .unwrap_or_default()
                .normalized(),
            Err(_) => Self::default(),
        }
    }

    /// Like `load`, but on first launch (no file yet) starts from defaults
    /// with the suggested recordings folder, and saves that.
    pub fn load_or_first_launch(
        path: &Path,
        suggested_folder: impl FnOnce() -> Option<PathBuf>,
    ) -> Self {
        if path.exists() {
            return Self::load(path);
        }
        let settings = Self {
            recordings_folder: suggested_folder().map(|f| f.to_string_lossy().into_owned()),
            ..Self::default()
        };
        if let Some(folder) = &settings.recordings_folder {
            log::info!("first launch: using ShadowPlay's usual folder {folder}");
        }
        if let Err(e) = settings.save(path) {
            log::warn!("could not save the settings file: {e}");
        }
        settings
    }

    /// The manual free-space reserve in use, if any. Never more than half
    /// of a disk of `disk_total` bytes, even from a hand-edited file.
    pub fn manual_reserve_bytes(&self, disk_total: u64) -> Option<u64> {
        (self.retention_rule == RetentionRule::FillDisk && self.manual_reserve)
            .then(|| gib_to_bytes(self.reserve_gb).min(disk_total / 2))
    }

    /// Saves settings edited in the window: clamps them, writes them to
    /// `path` (`None` when the OS gave the app no config folder) and returns
    /// what was saved. `disk_total` gives the size of the disk holding a
    /// folder, so a manual reserve over half the disk is refused. The error
    /// is a sentence for the user.
    pub fn save_from_window(
        self,
        path: Option<&Path>,
        disk_total: impl FnOnce(&Path) -> Option<u64>,
    ) -> Result<Self, String> {
        let settings = self.normalized();
        if let Some(refusal) = settings.reserve_refusal(disk_total) {
            return Err(refusal.message);
        }
        let path = path.ok_or("the app has no folder to keep its settings in")?;
        settings
            .save(path)
            .map_err(|e| format!("could not save the settings: {e}"))?;
        log::info!("settings saved");
        Ok(settings)
    }

    /// Why the manual reserve in use cannot be honoured, if it cannot: it
    /// is over half the disk holding the recordings folder.
    fn reserve_refusal(&self, disk_total: impl FnOnce(&Path) -> Option<u64>) -> Option<Refusal> {
        if self.retention_rule != RetentionRule::FillDisk || !self.manual_reserve {
            return None;
        }
        let total = disk_total(Path::new(self.recordings_folder.as_deref()?))?;
        (gib_to_bytes(self.reserve_gb) > total / 2).then(|| Refusal {
            field: Field::ReserveGb,
            message: format!(
                "The reserve can be at most half the disk, {} GB.",
                total / 2 / GIB
            ),
        })
    }

    /// Like `load_or_first_launch`, but a first launch starts from the
    /// settings file of the app this one replaces, when there is one. That
    /// file is only read.
    pub fn load_or_import(
        path: &Path,
        replaced: Option<&Path>,
        suggested_folder: impl FnOnce() -> Option<PathBuf>,
    ) -> Self {
        match replaced.filter(|replaced| !path.exists() && replaced.exists()) {
            Some(replaced) => {
                let settings = Self::load(replaced);
                log::info!(
                    "first launch: took the settings from {}",
                    replaced.display()
                );
                if let Err(e) = settings.save(path) {
                    log::warn!("could not save the settings file: {e}");
                }
                settings
            }
            None => Self::load_or_first_launch(path, suggested_folder),
        }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, serde_json::to_string_pretty(self)?)
    }
}

/// A setting typed as a number in the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    MaxSizeGb,
    ReserveGb,
    StopDelaySeconds,

    // Quality and encoders (#78).
    CustomQuality,
    CustomTopMbps,
}

/// Why a value in the window was not accepted. The message is a sentence
/// for the user, shown beside the field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    pub field: Field,
    pub message: String,
}

/// The settings as the window's controls hold them while they are edited:
/// a number that is typed is still text. [`Draft::check`] turns it back into
/// settings or says which fields it refuses.
///
/// A new setting gets a field here, a line in `of` and a line in `check`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Draft {
    pub recordings_folder: Option<String>,
    pub retention_rule: RetentionRule,
    pub max_size_gb: String,
    pub manual_reserve: bool,
    pub reserve_gb: String,
    pub stop_delay_seconds: String,
    pub focus_on_match_start: bool,
    pub console_log: Option<String>,

    /// The sound rows. Nothing in them is typed as a number, so nothing in
    /// them is refused.
    pub sound: SoundSettings,

    // Quality and encoders (#78).
    pub quality: QualityDraft,
}

/// The quality settings as the Quality page's controls hold them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QualityDraft {
    pub level: Level,
    pub codec: Codec,
    pub resolution: Resolution,
    pub frames_per_second: u32,
    pub custom_quality: String,
    pub custom_top_mbps: String,
}

impl QualityDraft {
    pub fn of(quality: &Quality) -> Self {
        Self {
            level: quality.level,
            codec: quality.codec,
            resolution: quality.resolution,
            frames_per_second: quality.frames_per_second,
            custom_quality: quality.custom_quality.to_string(),
            custom_top_mbps: quality.custom_top_mbps.to_string(),
        }
    }

    /// The quality this draft asks for. Custom's two numbers are only
    /// remembered under another level, so one that cannot be read then
    /// keeps its value from `saved` instead of being refused.
    fn check(&self, saved: &Quality, mut refuse: impl FnMut(Field, &str)) -> Quality {
        let custom = self.level == Level::Custom;
        let mut custom_quality = saved.custom_quality;
        match self.custom_quality.trim().parse::<u8>() {
            Ok(quality) if CUSTOM_QUALITY.contains(&quality) => custom_quality = quality,
            _ if !custom => {}
            _ => refuse(
                Field::CustomQuality,
                "Enter a whole number from 12 (sharpest) to 45.",
            ),
        }
        let mut custom_top_mbps = saved.custom_top_mbps;
        match self.custom_top_mbps.trim().parse::<u32>() {
            Ok(mbps) if CUSTOM_TOP_MBPS.contains(&mbps) => custom_top_mbps = mbps,
            _ if !custom => {}
            _ => refuse(
                Field::CustomTopMbps,
                "Enter a whole number of Mbps, from 5 to 200.",
            ),
        }
        Quality {
            level: self.level,
            codec: self.codec,
            resolution: self.resolution,
            frames_per_second: self.frames_per_second,
            custom_quality,
            custom_top_mbps,
        }
    }
}

impl Draft {
    pub fn of(settings: &Settings) -> Self {
        Self {
            recordings_folder: settings.recordings_folder.clone(),
            retention_rule: settings.retention_rule,
            max_size_gb: settings.max_size_gb.to_string(),
            manual_reserve: settings.manual_reserve,
            reserve_gb: settings.reserve_gb.to_string(),
            stop_delay_seconds: settings.stop_delay_seconds.to_string(),
            focus_on_match_start: settings.focus_on_match_start,
            console_log: settings.console_log.clone(),

            sound: settings.sound.clone(),

            quality: QualityDraft::of(&settings.quality),
        }
    }

    /// The settings this draft asks for, or every refusal, one per field at
    /// most. Nothing is clamped: a value the app cannot honour is refused.
    ///
    /// A size that is not in use (the size cap under fill the disk, the
    /// manual reserve under the automatic one) is only remembered, so one
    /// that cannot be read keeps its value from `saved` instead of being
    /// refused. `disk_total` gives the size of the disk holding a folder.
    pub fn check(
        &self,
        saved: &Settings,
        disk_total: impl FnOnce(&Path) -> Option<u64>,
    ) -> Result<Settings, Vec<Refusal>> {
        let mut refusals = Vec::new();
        let mut refuse = |field, message: &str| {
            refusals.push(Refusal {
                field,
                message: message.into(),
            });
        };
        let fill_disk = self.retention_rule == RetentionRule::FillDisk;

        let mut max_size_gb = saved.max_size_gb;
        match size_in_gb(&self.max_size_gb) {
            Some(size) => max_size_gb = size,
            None if fill_disk => {}
            None => refuse(Field::MaxSizeGb, "Enter a size of 1 GB or more."),
        }
        let mut reserve_gb = saved.reserve_gb;
        match size_in_gb(&self.reserve_gb) {
            Some(size) => reserve_gb = size,
            None if !(fill_disk && self.manual_reserve) => {}
            None => refuse(Field::ReserveGb, "Enter a reserve of 1 GB or more."),
        }
        let stop_delay_seconds = match self.stop_delay_seconds.trim().parse::<u32>() {
            Ok(seconds) if seconds <= MAX_STOP_DELAY_SECONDS => seconds,
            _ => {
                refuse(
                    Field::StopDelaySeconds,
                    "Enter a whole number of seconds, from 0 to 600.",
                );
                saved.stop_delay_seconds
            }
        };
        let quality = self.quality.check(&saved.quality, &mut refuse);

        let settings = Settings {
            recordings_folder: self.recordings_folder.clone(),
            retention_rule: self.retention_rule,
            max_size_gb,
            manual_reserve: self.manual_reserve,
            reserve_gb,
            stop_delay_seconds,
            focus_on_match_start: self.focus_on_match_start,
            console_log: self.console_log.clone(),
            // Not part of the draft: the Games page changes these as
            // they are flipped, and games are listed as they are seen.
            record_play_sessions: saved.record_play_sessions,
            games: saved.games.clone(),
            // Not part of the draft either: the Capture page saves these
            // as they are changed.
            capture_mode: saved.capture_mode,
            chosen_apps: saved.chosen_apps.clone(),

            // Not the draft's: see the field.
            hotkeys: saved.hotkeys.clone(),
            sound: self.sound.clone(),
            quality,
        }
        .normalized();
        if !refusals.iter().any(|r| r.field == Field::ReserveGb) {
            refusals.extend(settings.reserve_refusal(disk_total));
        }
        if refusals.is_empty() {
            Ok(settings)
        } else {
            Err(refusals)
        }
    }
}

/// The apps named in `apps`, each once. Windows does not tell `Code.exe`
/// from `code.exe`, so neither does this.
fn distinct_apps(apps: &[String]) -> Vec<String> {
    let mut distinct: Vec<String> = Vec::new();
    for app in apps.iter().map(|app| app.trim()) {
        if !app.is_empty() && !distinct.iter().any(|had| had.eq_ignore_ascii_case(app)) {
            distinct.push(app.to_string());
        }
    }
    distinct
}

/// A typed size in GB the app can honour: a number, 1 or more.
fn size_in_gb(text: &str) -> Option<f64> {
    text.trim()
        .parse::<f64>()
        .ok()
        .filter(|size| size.is_finite() && *size >= 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::DEADLOCK;

    fn no_disk(_: &Path) -> Option<u64> {
        None
    }

    fn refusals(draft: &Draft) -> Vec<(Field, String)> {
        draft
            .check(&Settings::default(), no_disk)
            .unwrap_err()
            .into_iter()
            .map(|r| (r.field, r.message))
            .collect()
    }

    #[test]
    fn a_draft_of_settings_checks_back_to_the_same_settings() {
        let settings = Settings {
            recordings_folder: Some(r"D:\Videos".into()),
            retention_rule: RetentionRule::FillDisk,
            max_size_gb: 120.5,
            manual_reserve: true,
            reserve_gb: 30.0,
            stop_delay_seconds: 45,
            focus_on_match_start: false,
            console_log: Some(r"D:\console.log".into()),
            quality: Quality {
                level: Level::Custom,
                codec: Codec::Av1,
                resolution: Resolution::P1080,
                frames_per_second: 120,
                custom_quality: 18,
                custom_top_mbps: 75,
            },
            ..Settings::default()
        };
        let draft = Draft::of(&settings);
        assert_eq!(draft.max_size_gb, "120.5");
        assert_eq!(draft.reserve_gb, "30");
        assert_eq!(draft.check(&Settings::default(), no_disk), Ok(settings));
    }

    fn mole() -> GameIdentity {
        GameIdentity {
            name: "Hollow Mole".into(),
            process: "mole.exe".into(),
            steam_app_id: None,
        }
    }

    #[test]
    fn a_game_never_seen_is_recorded_and_a_listed_one_follows_its_switch() {
        let mut settings = Settings::default();
        assert!(settings.record_play_sessions);
        assert!(settings.records("mole.exe"));

        assert!(settings.add_game(&mole()));
        assert!(settings.records("mole.exe"), "on when first seen");
        settings.games[0].record = false;
        assert!(!settings.records("Mole.EXE"));
        assert!(settings.records("other.exe"));
    }

    #[test]
    fn a_game_is_listed_once() {
        let mut settings = Settings::default();
        settings.add_game(&mole());
        settings.games[0].record = false;

        assert!(!settings.add_game(&mole()));

        assert_eq!(settings.games.len(), 1);
        assert!(!settings.games[0].record, "its switch is kept");
    }

    #[test]
    fn a_settings_file_from_before_play_sessions_records_them() {
        let settings: Settings = serde_json::from_str(r#"{"stopDelaySeconds": 3}"#).unwrap();
        assert!(settings.record_play_sessions);
        assert!(settings.games.is_empty());
    }

    #[test]
    fn saving_a_draft_keeps_the_games_seen_and_switched_since_it_was_made() {
        let mut saved = Settings::default();
        let draft = Draft {
            stop_delay_seconds: "3".into(),
            ..Draft::of(&saved)
        };
        // While the settings page is being edited a game is seen and
        // switched off, and play sessions are turned off.
        saved.add_game(&mole());
        saved.games[0].record = false;
        saved.record_play_sessions = false;

        let settings = draft.check(&saved, no_disk).unwrap();

        assert_eq!(settings.stop_delay_seconds, 3);
        assert!(!settings.record_play_sessions);
        assert!(!settings.records("mole.exe"));
    }

    #[test]
    fn the_chosen_apps_are_recorded_only_in_apps_mode() {
        let mut settings = Settings {
            chosen_apps: vec!["notepad.exe".into()],
            ..Settings::default()
        };
        assert_eq!(settings.apps_to_record(), [] as [String; 0]);

        settings.capture_mode = CaptureMode::Apps;
        assert_eq!(settings.apps_to_record(), ["notepad.exe"]);
    }

    #[test]
    fn an_app_is_chosen_once_whatever_the_case_of_its_letters() {
        let settings = Settings {
            chosen_apps: vec![
                "Code.exe".into(),
                " code.EXE ".into(),
                "".into(),
                "notepad.exe".into(),
            ],
            ..Settings::default()
        }
        .normalized();

        assert_eq!(settings.chosen_apps, ["Code.exe", "notepad.exe"]);
    }

    #[test]
    fn saving_a_draft_keeps_what_the_capture_page_saved_since_it_was_made() {
        let mut saved = Settings::default();
        let draft = Draft {
            stop_delay_seconds: "3".into(),
            ..Draft::of(&saved)
        };
        saved.capture_mode = CaptureMode::Apps;
        saved.chosen_apps = vec!["notepad.exe".into()];

        let settings = draft.check(&saved, no_disk).unwrap();

        assert_eq!(settings.stop_delay_seconds, 3);
        assert_eq!(settings.apps_to_record(), ["notepad.exe"]);
    }

    #[test]
    fn a_settings_file_with_too_many_apps_keeps_the_first_five() {
        let file = tempfile::tempdir().unwrap().path().join("settings.json");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            r#"{"captureMode":"apps","chosenApps":["a.exe","b.exe","c.exe","d.exe","e.exe","f.exe"]}"#,
        )
        .unwrap();

        let settings = Settings::load(&file);

        assert_eq!(settings.capture_mode, CaptureMode::Apps);
        assert_eq!(settings.chosen_apps.len(), 5);
        assert_eq!(settings.chosen_apps.last().unwrap(), "e.exe");
    }

    #[test]
    fn typed_numbers_are_read_with_spaces_around_them() {
        let draft = Draft {
            max_size_gb: " 80 ".into(),
            stop_delay_seconds: " 0 ".into(),
            ..Draft::of(&Settings::default())
        };
        let settings = draft.check(&Settings::default(), no_disk).unwrap();
        assert_eq!(settings.max_size_gb, 80.0);
        assert_eq!(settings.stop_delay_seconds, 0);
    }

    #[test]
    fn each_refused_number_is_named_with_its_field() {
        let draft = Draft {
            max_size_gb: "0.5".into(),
            stop_delay_seconds: "601".into(),
            ..Draft::of(&Settings::default())
        };
        assert_eq!(
            refusals(&draft),
            [
                (
                    Field::MaxSizeGb,
                    "Enter a size of 1 GB or more.".to_string()
                ),
                (
                    Field::StopDelaySeconds,
                    "Enter a whole number of seconds, from 0 to 600.".to_string()
                ),
            ]
        );
        for text in ["", "ten", "-1", "1.5"] {
            let draft = Draft {
                stop_delay_seconds: text.into(),
                ..Draft::of(&Settings::default())
            };
            assert_eq!(refusals(&draft)[0].0, Field::StopDelaySeconds, "{text:?}");
        }
        for text in ["", "big", "NaN", "inf", "-3"] {
            let draft = Draft {
                max_size_gb: text.into(),
                ..Draft::of(&Settings::default())
            };
            assert_eq!(refusals(&draft)[0].0, Field::MaxSizeGb, "{text:?}");
        }
    }

    #[test]
    fn a_manual_reserve_in_use_must_be_a_size_within_half_the_disk() {
        let manual = Draft {
            recordings_folder: Some(r"D:\Videos".into()),
            retention_rule: RetentionRule::FillDisk,
            manual_reserve: true,
            reserve_gb: "501".into(),
            ..Draft::of(&Settings::default())
        };
        let disk = |_: &Path| Some(1000 * GIB);
        assert_eq!(
            manual.check(&Settings::default(), disk),
            Err(vec![Refusal {
                field: Field::ReserveGb,
                message: "The reserve can be at most half the disk, 500 GB.".into(),
            }])
        );
        let unreadable = Draft {
            reserve_gb: "lots".into(),
            ..manual.clone()
        };
        assert_eq!(
            unreadable.check(&Settings::default(), disk),
            Err(vec![Refusal {
                field: Field::ReserveGb,
                message: "Enter a reserve of 1 GB or more.".into(),
            }])
        );
        let half = Draft {
            reserve_gb: "500".into(),
            ..manual
        };
        assert_eq!(
            half.check(&Settings::default(), disk).unwrap().reserve_gb,
            500.0
        );
    }

    #[test]
    fn a_size_that_is_not_in_use_keeps_its_saved_value_when_unreadable() {
        let saved = Settings {
            max_size_gb: 150.0,
            reserve_gb: 40.0,
            ..Settings::default()
        };
        // Fill the disk with the automatic reserve uses neither size.
        let draft = Draft {
            retention_rule: RetentionRule::FillDisk,
            max_size_gb: "".into(),
            reserve_gb: "0".into(),
            ..Draft::of(&saved)
        };
        let settings = draft.check(&saved, no_disk).unwrap();
        assert_eq!(settings.max_size_gb, 150.0);
        assert_eq!(settings.reserve_gb, 40.0);

        // Under the size cap the reserve is still only remembered.
        let draft = Draft {
            reserve_gb: "".into(),
            ..Draft::of(&saved)
        };
        assert_eq!(draft.check(&saved, no_disk).unwrap().reserve_gb, 40.0);
    }

    #[test]
    fn custom_s_numbers_are_refused_out_of_range_only_while_custom_is_chosen() {
        let custom = |quality: &str, top: &str, level| Draft {
            quality: QualityDraft {
                level,
                custom_quality: quality.into(),
                custom_top_mbps: top.into(),
                ..QualityDraft::of(&Quality::default())
            },
            ..Draft::of(&Settings::default())
        };
        assert_eq!(
            refusals(&custom("11", "201", Level::Custom)),
            [
                (
                    Field::CustomQuality,
                    "Enter a whole number from 12 (sharpest) to 45.".to_string()
                ),
                (
                    Field::CustomTopMbps,
                    "Enter a whole number of Mbps, from 5 to 200.".to_string()
                ),
            ]
        );
        for (quality, top) in [
            ("46", "40"),
            ("", "40"),
            ("22", "4"),
            ("22", "fast"),
            ("2.5", "40"),
        ] {
            assert_eq!(
                refusals(&custom(quality, top, Level::Custom)).len(),
                1,
                "{quality:?} {top:?}"
            );
        }
        let saved = custom(" 12 ", " 200 ", Level::Custom)
            .check(&Settings::default(), no_disk)
            .unwrap();
        assert_eq!(
            (saved.quality.custom_quality, saved.quality.custom_top_mbps),
            (12, 200)
        );

        // Under another level they are only remembered.
        let kept = custom("", "9000", Level::High)
            .check(&Settings::default(), no_disk)
            .unwrap();
        assert_eq!(kept.quality.level, Level::High);
        assert_eq!(
            (kept.quality.custom_quality, kept.quality.custom_top_mbps),
            (22, 40)
        );
    }

    #[test]
    fn a_settings_file_from_before_quality_gets_the_new_install_s() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, r#"{"maxSizeGb": 20}"#).unwrap();
        assert_eq!(Settings::load(&path).quality, Quality::default());

        fs::write(
            &path,
            r#"{"quality": {"codec": "hevc", "framesPerSecond": 61}}"#,
        )
        .unwrap();
        let quality = Settings::load(&path).quality;
        assert_eq!(quality.codec, Codec::Hevc);
        assert_eq!(quality.frames_per_second, 60);
    }

    #[test]
    fn a_first_launch_takes_the_replaced_apps_settings_and_leaves_its_file_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("new").join("settings.json");
        let replaced = dir.path().join("old").join("settings.json");
        let old = Settings {
            recordings_folder: Some(r"D:\Videos".into()),
            stop_delay_seconds: 25,
            ..Settings::default()
        };
        old.save(&replaced).unwrap();
        let before = fs::read_to_string(&replaced).unwrap();

        let settings = Settings::load_or_import(&path, Some(&replaced), || None);
        assert_eq!(settings, old);
        assert_eq!(Settings::load(&path), old);
        assert_eq!(fs::read_to_string(&replaced).unwrap(), before);

        // Once it has its own file, the replaced app's is not read again.
        let changed = Settings {
            stop_delay_seconds: 5,
            ..old
        };
        changed.save(&path).unwrap();
        Settings::default().save(&replaced).unwrap();
        assert_eq!(
            Settings::load_or_import(&path, Some(&replaced), || None),
            changed
        );
    }

    #[test]
    fn a_first_launch_with_nothing_to_take_over_uses_the_suggested_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let missing = dir.path().join("old").join("settings.json");
        let suggested = dir.path().join("Videos");

        let settings = Settings::load_or_import(&path, Some(&missing), || Some(suggested.clone()));
        assert_eq!(
            settings.recordings_folder,
            Some(suggested.to_string_lossy().into_owned())
        );
    }

    #[test]
    fn round_trips_and_tolerates_missing_or_partial_files() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("nested").join("settings.json");
        assert_eq!(Settings::load(&path), Settings::default());

        let settings = Settings {
            recordings_folder: Some(r"C:\Videos".into()),
            max_size_gb: 50.0,
            ..Settings::default()
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);

        fs::write(&path, r#"{"maxSizeGb": 20}"#).unwrap();
        assert_eq!(Settings::load(&path).max_size_gb, 20.0);
        assert_eq!(Settings::load(&path).stop_delay_seconds, 10);

        fs::write(&path, "not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn first_launch_fills_in_the_suggested_folder_and_saves_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let suggested = dir.path().join("Videos").join("NVIDIA").join("Deadlock");

        let settings = Settings::load_or_first_launch(&path, || Some(suggested.clone()));
        let expected = Some(suggested.to_string_lossy().into_owned());
        assert_eq!(settings.recordings_folder, expected);
        assert_eq!(Settings::load(&path).recordings_folder, expected);
    }

    #[test]
    fn a_later_launch_keeps_the_saved_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        Settings::default().save(&path).unwrap();

        let settings = Settings::load_or_first_launch(&path, || Some(dir.path().to_path_buf()));
        assert_eq!(settings.recordings_folder, None);
    }

    #[test]
    fn saving_from_the_window_stores_what_the_app_will_use() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let edited = Settings {
            console_log: Some(" ".into()),
            max_size_gb: 0.0,
            ..Settings::default()
        };
        let saved = edited.save_from_window(Some(&path), |_| None).unwrap();
        assert_eq!(saved.console_log, None);
        assert_eq!(saved.max_size_gb, 1.0);
        assert_eq!(Settings::load(&path), saved);
    }

    #[test]
    fn a_manual_reserve_over_half_the_disk_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let settings = Settings {
            recordings_folder: Some(r"D:\Videos".into()),
            retention_rule: RetentionRule::FillDisk,
            manual_reserve: true,
            reserve_gb: 501.0,
            ..Settings::default()
        };
        let disk = |_: &Path| Some(1000 * GIB);
        assert_eq!(
            settings.clone().save_from_window(Some(&path), disk),
            Err("The reserve can be at most half the disk, 500 GB.".to_string())
        );
        assert!(!path.exists());

        let half = Settings {
            reserve_gb: 500.0,
            ..settings.clone()
        };
        assert!(half.save_from_window(Some(&path), disk).is_ok());

        // Unused, the value is only remembered and not checked.
        let automatic = Settings {
            manual_reserve: false,
            ..settings
        };
        assert!(automatic.save_from_window(Some(&path), disk).is_ok());
    }

    #[test]
    fn a_hand_edited_manual_reserve_is_held_to_half_the_disk() {
        let settings = Settings {
            retention_rule: RetentionRule::FillDisk,
            manual_reserve: true,
            reserve_gb: 900.0,
            ..Settings::default()
        };
        assert_eq!(settings.manual_reserve_bytes(1000 * GIB), Some(500 * GIB));
        let size_cap = Settings {
            retention_rule: RetentionRule::SizeCap,
            ..settings
        };
        assert_eq!(size_cap.manual_reserve_bytes(1000 * GIB), None);
    }

    #[test]
    fn saving_without_a_settings_folder_is_refused() {
        assert_eq!(
            Settings::default().save_from_window(None, |_| None),
            Err("the app has no folder to keep its settings in".to_string())
        );
    }

    #[test]
    fn a_folder_holding_the_game_subfolder_moves_down_into_it() {
        let dir = tempfile::tempdir().unwrap();
        let nvidia = dir.path().join("NVIDIA");
        let deadlock = nvidia.join("Deadlock");
        fs::create_dir_all(&deadlock).unwrap();
        let folder = |path: &Path| Some(path.to_string_lossy().into_owned());

        let mut settings = Settings {
            recordings_folder: folder(&nvidia),
            ..Settings::default()
        };
        assert!(settings.use_game_subfolder(&DEADLOCK));
        assert_eq!(settings.recordings_folder, folder(&deadlock));

        // Already the game's folder, or no folder: nothing changes.
        assert!(!settings.use_game_subfolder(&DEADLOCK));
        assert_eq!(settings.recordings_folder, folder(&deadlock));
        assert!(!Settings::default().use_game_subfolder(&DEADLOCK));
    }

    #[test]
    fn normalizes_out_of_range_values() {
        let settings = Settings {
            recordings_folder: Some("  ".into()),
            max_size_gb: -5.0,
            reserve_gb: f64::NAN,
            stop_delay_seconds: 100_000,
            ..Settings::default()
        }
        .normalized();
        assert_eq!(settings.recordings_folder, None);
        assert_eq!(settings.max_size_gb, 1.0);
        assert_eq!(settings.reserve_gb, 1.0);
        assert_eq!(settings.stop_delay_seconds, 600);
    }

    #[test]
    fn the_sound_rows_are_saved_with_the_other_settings() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut settings = Settings::default();
        settings.sound.rows[1].level = 140;
        settings.sound.rows[2].muted = true;
        settings.sound.add_app("spotify.exe");
        settings.sound.remove_microphone_noise = true;

        settings.save(&path).unwrap();

        assert_eq!(Settings::load(&path), settings);
    }

    #[test]
    fn a_settings_file_from_before_sound_rows_gets_the_standard_four() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        fs::write(&path, "{\"stopDelaySeconds\": 30}").unwrap();

        let settings = Settings::load(&path);

        assert_eq!(settings.stop_delay_seconds, 30);
        assert_eq!(settings.sound, SoundSettings::default());
    }

    #[test]
    fn a_draft_carries_the_sound_rows_through_a_save() {
        let saved = Settings::default();
        let mut draft = Draft::of(&saved);
        draft.sound.rows[0].level = 999;

        let checked = draft.check(&saved, |_| None).unwrap();

        assert_eq!(checked.sound.rows[0].level, 200, "brought into range");
    }

    #[test]
    fn the_settings_page_s_draft_leaves_the_hotkeys_as_they_are_saved() {
        use crate::hotkeys::Action;

        let mut saved = Settings::default();
        saved
            .hotkeys
            .set(Action::Mark, "Ctrl+F9".parse().ok())
            .unwrap();
        let draft = Draft {
            stop_delay_seconds: "30".into(),
            ..Draft::of(&saved)
        };

        let checked = draft.check(&saved, no_disk).unwrap();

        assert_eq!(checked.stop_delay_seconds, 30);
        assert_eq!(checked.hotkeys, saved.hotkeys);
    }

    #[test]
    fn hotkeys_are_kept_in_the_settings_file() {
        use crate::hotkeys::Action;

        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.json");
        let mut settings = Settings::default();
        settings
            .hotkeys
            .set(Action::Record, "Ctrl+F10".parse().ok())
            .unwrap();
        settings.save(&path).unwrap();

        assert_eq!(Settings::load(&path), settings);
        // A file from before there were hotkeys gets the defaults.
        fs::write(&path, r#"{"stopDelaySeconds": 5}"#).unwrap();
        assert_eq!(
            Settings::load(&path).hotkeys,
            crate::hotkeys::Hotkeys::default()
        );
    }
}
