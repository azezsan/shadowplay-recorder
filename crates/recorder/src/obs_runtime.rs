//! The OBS runtime: which official OBS Studio build the recorder process
//! runs on, and which of its files ship with the app.
//!
//! The build script (`build.rs`) includes this file, downloads the build,
//! checks it against the checksum here and places the files beside the
//! recorder process's exe. The files are placed exactly as OBS published
//! them, never rebuilt or patched: anti-cheat acceptance rests on OBS's
//! signature (`docs/adr/0004-built-in-recorder-only.md`).

/// The OBS Studio release. It must be the release the `libobs` crate's
/// bindings were generated for, the part after the plus in its version.
pub const VERSION: &str = "32.1.0";

/// The official Windows build of that release.
pub const URL: &str = "https://github.com/obsproject/obs-studio/releases/download/32.1.0/OBS-Studio-32.1.0-Windows-x64.zip";

/// The SHA-256 of the file at [`URL`], as published with the release.
pub const SHA256: &str = "7c742f250dc1355ca4a7ccfbcd07a1b63f53ea46f4e052bce2426d8d324ee90d";

/// The file the build script writes beside the exe, listing every file of
/// the OBS runtime it placed there, one path a line. The packaging script
/// (`scripts/app-package.ts`) ships exactly those.
pub const PLACED_LIST: &str = "obs-runtime.txt";

/// The OBS modules the recorder needs: capture of the screen and of games,
/// the PC's sound and the microphone, the three cards' encoders with the
/// processor's, the MP4 writer, and the sound filters (the limiter and the
/// microphone's noise removal).
pub const MODULES: [&str; 8] = [
    "obs-ffmpeg",
    "obs-nvenc",
    "obs-outputs",
    "obs-qsv11",
    "obs-x264",
    "win-capture",
    "win-wasapi",
    "obs-filters",
];

/// Files of OBS's own program folder that only OBS Studio's window needs.
const PROGRAM_ONLY: [&str; 4] = [
    "lua51.dll",
    "obs-frontend-api.dll",
    "obs-scripting.dll",
    "obs64.exe",
];

/// Where a file of the OBS build goes, relative to the recorder process's
/// exe, or `None` if it does not ship. `file` is its path inside the build,
/// with forward slashes.
///
/// OBS's engine and its helper programs sit beside the exe, which is where
/// Windows and OBS look for them. Modules and data keep OBS's own layout.
pub fn placement(file: &str) -> Option<String> {
    // Debug symbols, which only a debugger reads.
    if file.ends_with(".pdb") {
        return None;
    }
    if let Some(name) = file.strip_prefix("bin/64bit/") {
        let ships =
            !name.contains('/') && !name.starts_with("Qt6") && !PROGRAM_ONLY.contains(&name);
        return ships.then(|| name.to_string());
    }
    if let Some(name) = file.strip_prefix("obs-plugins/64bit/") {
        let module = name.strip_suffix(".dll")?;
        return MODULES.contains(&module).then(|| file.to_string());
    }
    if let Some(rest) = file.strip_prefix("data/obs-plugins/") {
        let (module, _) = rest.split_once('/')?;
        return MODULES.contains(&module).then(|| file.to_string());
    }
    let ships = file.starts_with("data/libobs/") || file == "data/obs-studio/license/gplv2.txt";
    ships.then(|| file.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_and_its_helpers_sit_beside_the_exe() {
        for name in [
            "obs.dll",
            "libobs-d3d11.dll",
            "avcodec-61.dll",
            "obs-ffmpeg-mux.exe",
        ] {
            assert_eq!(
                placement(&format!("bin/64bit/{name}")).as_deref(),
                Some(name)
            );
        }
    }

    #[test]
    fn obs_studio_s_own_window_does_not_ship() {
        for file in [
            "bin/64bit/obs64.exe",
            "bin/64bit/Qt6Widgets.dll",
            "bin/64bit/platforms/qwindows.dll",
            "bin/64bit/obs-frontend-api.dll",
            "bin/64bit/obs.pdb",
            "obs-plugins/64bit/frontend-tools.dll",
            "obs-plugins/64bit/obs-browser.dll",
            "obs-plugins/64bit/libcef.dll",
            "data/obs-plugins/obs-browser/locale/en-US.ini",
            "data/obs-studio/themes/Yami.obt",
        ] {
            assert_eq!(placement(file), None, "{file}");
        }
    }

    #[test]
    fn the_recorder_s_modules_ship_with_their_data_in_obs_s_layout() {
        for file in [
            "obs-plugins/64bit/win-capture.dll",
            "obs-plugins/64bit/obs-nvenc.dll",
            "data/obs-plugins/win-capture/graphics-hook64.dll",
            "data/obs-plugins/win-capture/inject-helper64.exe",
            "data/obs-plugins/obs-ffmpeg/locale/en-US.ini",
            "data/libobs/default.effect",
            "obs-plugins/64bit/obs-filters.dll",
            "data/obs-plugins/obs-filters/locale/en-US.ini",
        ] {
            assert_eq!(placement(file).as_deref(), Some(file));
        }
    }

    #[test]
    fn obs_s_licence_ships_with_it() {
        let licence = "data/obs-studio/license/gplv2.txt";

        assert_eq!(placement(licence).as_deref(), Some(licence));
    }

    #[test]
    fn the_download_is_the_pinned_version_s() {
        assert!(URL.ends_with(&format!("/{VERSION}/OBS-Studio-{VERSION}-Windows-x64.zip")));
        assert_eq!(SHA256.len(), 64);
    }
}
