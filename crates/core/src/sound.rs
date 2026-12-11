//! What sound a recording holds: the sound rows a person sets up, and which
//! of them get a sound track of their own.
//!
//! A sound row is one thing to record: the microphone, the game, voice
//! chat, every other sound, or an app or a device the person added. Each has
//! a name, a level and a mute. Track 1 of a recording is the full mix of
//! every row; the first [`OWN_TRACKS`] rows are also written to a track of
//! their own, named after the row, so they can be balanced or muted later.
//!
//! These types are settings and also travel to the recorder process, which
//! holds the rules for capturing each row (`recorder_process::sound` in
//! `crates/recorder`). What is here needs no recorder: the rows themselves,
//! the track each gets, and which microphone stands for "the microphone".

use serde::{Deserialize, Serialize};

/// The highest level of a sound row, in percent. 100 is the sound as it is.
pub const MOST_LEVEL: u16 = 200;

/// How many sound rows get a track of their own. With the full mix that is
/// the six tracks OBS's engine can write.
pub const OWN_TRACKS: usize = 5;

/// The name of track 1 in a recording.
pub const FULL_MIX: &str = "Full mix";

/// What a sound row records.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum SoundSource {
    /// The default microphone, or a real one in its place when the default
    /// is a Bluetooth hands-free device.
    Microphone,
    /// The game being recorded.
    Game,
    /// The voice chat apps the app knows, such as Discord.
    VoiceChat,
    /// Every app that plays sound and belongs to no other row.
    Other,
    /// One app, by its executable name.
    App { exe: String },
    /// One recording device, such as a second microphone, by Windows's id
    /// for it.
    Device { id: String },
}

impl SoundSource {
    /// The four rows every PC has, in the order they are shown.
    pub const STANDARD: [SoundSource; 4] = [
        SoundSource::Microphone,
        SoundSource::Game,
        SoundSource::VoiceChat,
        SoundSource::Other,
    ];

    /// The name a row of this source starts with.
    pub fn usual_name(&self) -> String {
        match self {
            SoundSource::Microphone => "Microphone".into(),
            SoundSource::Game => "Game".into(),
            SoundSource::VoiceChat => "Voice chat".into(),
            SoundSource::Other => "Other sounds".into(),
            SoundSource::App { exe } => exe
                .strip_suffix(".exe")
                .or(exe.strip_suffix(".EXE"))
                .unwrap_or(exe)
                .to_string(),
            SoundSource::Device { .. } => "Device".into(),
        }
    }

    /// Whether the row was added by the person and can be removed again.
    pub fn is_added(&self) -> bool {
        matches!(self, SoundSource::App { .. } | SoundSource::Device { .. })
    }

    /// Whether the row records what the PC plays, as opposed to what a
    /// microphone or another recording device hears.
    pub fn is_pc_sound(&self) -> bool {
        !matches!(self, SoundSource::Microphone | SoundSource::Device { .. })
    }
}

/// One thing to record, with how loud.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase")]
pub struct SoundRow {
    pub source: SoundSource,
    /// Shown in the window, and written into the file as the name of the
    /// row's track.
    pub name: String,
    /// In percent, from 0 to [`MOST_LEVEL`].
    pub level: u16,
    pub muted: bool,
}

impl SoundRow {
    pub fn new(source: SoundSource) -> Self {
        Self {
            name: source.usual_name(),
            source,
            level: 100,
            muted: false,
        }
    }
}

/// The sound rows and the switches that go with them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "camelCase", default)]
pub struct SoundSettings {
    /// In the order shown. The first [`OWN_TRACKS`] get a track of their
    /// own; the four standard rows are always among the rows.
    pub rows: Vec<SoundRow>,
    /// Removes background noise from the microphone row.
    pub remove_microphone_noise: bool,
}

impl Default for SoundSettings {
    fn default() -> Self {
        Self {
            rows: SoundSource::STANDARD
                .into_iter()
                .map(SoundRow::new)
                .collect(),
            remove_microphone_noise: false,
        }
    }
}

impl SoundSettings {
    /// Makes the rows ones the app can honour: a level within range, a
    /// name on every row, each source once, and the four standard rows
    /// present (a missing one is put back at the end).
    pub fn normalized(mut self) -> Self {
        let mut seen: Vec<SoundSource> = Vec::new();
        self.rows.retain_mut(|row| {
            if let SoundSource::App { exe } = &mut row.source {
                *exe = exe.trim().to_lowercase();
            }
            let blank = match &row.source {
                SoundSource::App { exe } => exe.is_empty(),
                SoundSource::Device { id } => id.trim().is_empty(),
                _ => false,
            };
            if blank || seen.contains(&row.source) {
                return false;
            }
            seen.push(row.source.clone());
            row.level = row.level.min(MOST_LEVEL);
            row.name = row.name.trim().to_string();
            if row.name.is_empty() {
                row.name = row.source.usual_name();
            }
            true
        });
        for source in SoundSource::STANDARD {
            if !seen.contains(&source) {
                self.rows.push(SoundRow::new(source));
            }
        }
        self
    }

    /// The track the row at `index` has to itself, counted as players
    /// count them: track 1 is the full mix, so the first row's is 2.
    /// `None` for a row past the fifth, which is in the full mix only.
    pub fn track_of(&self, index: usize) -> Option<usize> {
        (index < OWN_TRACKS && index < self.rows.len()).then_some(index + 2)
    }

    /// The names of a recording's sound tracks, in order: the full mix,
    /// then each row that has a track of its own.
    pub fn track_names(&self) -> Vec<String> {
        std::iter::once(FULL_MIX.to_string())
            .chain(self.rows.iter().take(OWN_TRACKS).map(|r| r.name.clone()))
            .collect()
    }

    /// Adds a row for the app `exe`, at the end. Returns whether a row was
    /// added: an app is given one row, and a blank name none.
    pub fn add_app(&mut self, exe: &str) -> bool {
        let exe = exe.trim().to_lowercase();
        // A person may type the app's name without its ending.
        let exe = match exe.is_empty() || exe.ends_with(".exe") {
            true => exe,
            false => format!("{exe}.exe"),
        };
        self.add(SoundRow::new(SoundSource::App { exe }))
    }

    /// Adds a row for a recording device, named as Windows names it.
    pub fn add_device(&mut self, device: &SoundDevice) -> bool {
        self.add(SoundRow {
            name: device.name.clone(),
            ..SoundRow::new(SoundSource::Device {
                id: device.id.clone(),
            })
        })
    }

    fn add(&mut self, row: SoundRow) -> bool {
        let before = self.rows.len();
        self.rows.push(row);
        *self = std::mem::take(self).normalized();
        self.rows.len() > before
    }

    /// Removes the row at `index`, if it is one the person added.
    pub fn remove(&mut self, index: usize) -> bool {
        let added = self
            .rows
            .get(index)
            .is_some_and(|row| row.source.is_added());
        if added {
            self.rows.remove(index);
        }
        added
    }
}

/// A recording device, as Windows lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SoundDevice {
    /// Windows's id for the device, which is what OBS's engine is given.
    pub id: String,
    pub name: String,
    /// Whether it is the device Windows records from by default.
    pub is_default: bool,
    /// The name of the driver family that lists the device, such as
    /// `BTHHFENUM` for a Bluetooth hands-free device. Empty when unknown.
    pub enumerator: String,
}

impl SoundDevice {
    /// Whether this is the microphone of a Bluetooth headset in its
    /// hands-free mode. Recording from it switches the headset to phone
    /// quality, in both directions, for as long as the recording runs.
    pub fn is_hands_free(&self) -> bool {
        self.enumerator.eq_ignore_ascii_case(HANDS_FREE_ENUMERATOR)
            || self.name.to_lowercase().contains("hands-free")
    }
}

/// The driver family of Bluetooth hands-free devices.
const HANDS_FREE_ENUMERATOR: &str = "BTHHFENUM";

/// The device the microphone row records from: the default one, unless it
/// is a Bluetooth hands-free device and another, real one is there, which
/// then takes its place. `None` when Windows lists no recording device.
pub fn microphone(devices: &[SoundDevice]) -> Option<&SoundDevice> {
    let usual = devices
        .iter()
        .find(|device| device.is_default)
        .or(devices.first())?;
    if !usual.is_hands_free() {
        return Some(usual);
    }
    Some(
        devices
            .iter()
            .find(|device| !device.is_hands_free())
            .unwrap_or(usual),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(exe: &str) -> SoundSource {
        SoundSource::App { exe: exe.into() }
    }

    fn device(id: &str, name: &str, is_default: bool, enumerator: &str) -> SoundDevice {
        SoundDevice {
            id: id.into(),
            name: name.into(),
            is_default,
            enumerator: enumerator.into(),
        }
    }

    fn names(settings: &SoundSettings) -> Vec<&str> {
        settings.rows.iter().map(|r| r.name.as_str()).collect()
    }

    #[test]
    fn a_new_install_has_the_four_standard_rows_at_full_level() {
        let settings = SoundSettings::default();

        assert_eq!(
            names(&settings),
            ["Microphone", "Game", "Voice chat", "Other sounds"]
        );
        assert!(settings.rows.iter().all(|r| r.level == 100 && !r.muted));
        assert!(!settings.remove_microphone_noise);
    }

    #[test]
    fn track_one_is_the_full_mix_and_the_first_five_rows_follow() {
        let mut settings = SoundSettings::default();
        settings.add_app("spotify.exe");
        settings.add_app("chrome.exe");
        settings.rows[1].name = "Deadlock".into();

        assert_eq!(
            settings.track_names(),
            [
                "Full mix",
                "Microphone",
                "Deadlock",
                "Voice chat",
                "Other sounds",
                "spotify"
            ]
        );
        assert_eq!(settings.track_of(0), Some(2));
        assert_eq!(settings.track_of(4), Some(6));
        assert_eq!(settings.track_of(5), None, "the sixth row is mix only");
        assert_eq!(settings.track_of(9), None, "there is no such row");
    }

    #[test]
    fn a_hand_edited_file_is_brought_back_into_range() {
        let settings = SoundSettings {
            rows: vec![
                SoundRow {
                    level: 900,
                    name: "  ".into(),
                    ..SoundRow::new(SoundSource::Game)
                },
                SoundRow::new(app(" Spotify.EXE ")),
                SoundRow::new(app("spotify.exe")),
                SoundRow::new(app("")),
                SoundRow::new(SoundSource::Device { id: " ".into() }),
                SoundRow::new(SoundSource::Game),
            ],
            remove_microphone_noise: true,
        }
        .normalized();

        assert_eq!(
            settings.rows.iter().map(|r| &r.source).collect::<Vec<_>>(),
            [
                &SoundSource::Game,
                &app("spotify.exe"),
                &SoundSource::Microphone,
                &SoundSource::VoiceChat,
                &SoundSource::Other,
            ]
        );
        assert_eq!(settings.rows[0].level, 200);
        assert_eq!(settings.rows[0].name, "Game");
        assert!(settings.remove_microphone_noise);
    }

    #[test]
    fn an_app_is_added_once_with_or_without_its_ending() {
        let mut settings = SoundSettings::default();

        assert!(settings.add_app("Spotify"));
        assert!(!settings.add_app("spotify.exe"), "it has a row already");
        assert!(!settings.add_app("   "));

        assert_eq!(settings.rows.len(), 5);
        assert_eq!(settings.rows[4].source, app("spotify.exe"));
        assert_eq!(settings.rows[4].name, "spotify");
    }

    #[test]
    fn a_device_is_added_under_windows_s_name_for_it() {
        let mut settings = SoundSettings::default();
        let line_in = device("{1}", "Line In (Scarlett)", false, "USB");

        assert!(settings.add_device(&line_in));
        assert!(!settings.add_device(&line_in));

        assert_eq!(settings.rows[4].name, "Line In (Scarlett)");
        assert_eq!(
            settings.rows[4].source,
            SoundSource::Device { id: "{1}".into() }
        );
    }

    #[test]
    fn only_an_added_row_can_be_removed() {
        let mut settings = SoundSettings::default();
        settings.add_app("spotify.exe");

        assert!(!settings.remove(0), "the microphone row stays");
        assert!(settings.remove(4));
        assert!(!settings.remove(4), "nothing is there any more");

        assert_eq!(settings, SoundSettings::default());
    }

    #[test]
    fn sound_settings_from_before_a_field_existed_take_its_default() {
        let settings: SoundSettings = serde_json::from_str("{}").unwrap();

        assert_eq!(settings, SoundSettings::default());
    }

    #[test]
    fn a_row_is_stored_under_plain_names() {
        let row = SoundRow::new(app("spotify.exe"));

        assert_eq!(
            serde_json::to_string(&row).unwrap(),
            "{\"source\":{\"kind\":\"app\",\"exe\":\"spotify.exe\"},\
             \"name\":\"spotify\",\"level\":100,\"muted\":false}"
        );
    }

    #[test]
    fn the_microphone_is_the_default_device() {
        let devices = [
            device("a", "Microphone (Webcam)", false, "USB"),
            device("b", "Microphone (Yeti)", true, "USB"),
        ];

        assert_eq!(microphone(&devices).unwrap().id, "b");
    }

    #[test]
    fn a_hands_free_default_is_swapped_for_a_real_microphone() {
        // Told by the driver family, and by the name where that is unknown.
        for hands_free in [
            device("bt", "Headset (WH-1000XM5)", true, "BTHHFENUM"),
            device("bt", "Headset (WH-1000XM5 Hands-Free AG Audio)", true, ""),
        ] {
            let devices = [
                hands_free,
                device("other-bt", "Headset (Buds Hands-Free)", false, "bthhfenum"),
                device("yeti", "Microphone (Yeti)", false, "USB"),
            ];

            assert_eq!(microphone(&devices).unwrap().id, "yeti");
        }
    }

    #[test]
    fn a_hands_free_device_is_kept_when_it_is_the_only_microphone() {
        let devices = [device("bt", "Headset (WH-1000XM5)", true, "BTHHFENUM")];

        assert_eq!(microphone(&devices).unwrap().id, "bt");
        assert_eq!(microphone(&[]), None);
    }

    #[test]
    fn with_no_default_the_first_device_is_the_microphone() {
        let devices = [
            device("a", "Microphone (Webcam)", false, "USB"),
            device("b", "Microphone (Yeti)", false, "USB"),
        ];

        assert_eq!(microphone(&devices).unwrap().id, "a");
    }
}
