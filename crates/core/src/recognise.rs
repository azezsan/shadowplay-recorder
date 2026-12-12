//! Telling a game from any other app, and naming it.
//!
//! [`classify`] sorts the app in front into a [`Kind`] from facts `platform`
//! gathered about it: its exe, its window title, the files beside the exe
//! and whether Windows lists it as a game. Nothing is looked up online. An
//! app is a game only by a positive sign, and the not-game signs are checked
//! first. [`name`] picks the game's name and [`clean_name`] makes it safe as
//! a folder or file name. [`recognise`] puts the three together.
//!
//! Everything here is pure. Paths are Windows paths kept as text, so the
//! rules are tested on any OS.

use std::borrow::Cow;

use crate::game::GameIdentity;

/// The app whose window is in front.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FrontApp {
    /// Process id. With `exe` it tells one run of an app from another,
    /// because Windows reuses process ids.
    pub pid: u32,
    /// The exe's file name, such as `eldenring.exe`.
    pub exe: String,
    /// The exe's full path. `None` for a process that cannot be opened,
    /// which is usual under anti-cheat.
    pub path: Option<String>,
    pub window_title: Option<String>,
}

/// What an app's files say about it. Read only when the app in front
/// changes, because it costs a folder listing and a registry search.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppFiles {
    /// The product name in the exe's version details.
    pub product_name: Option<String>,
    /// The names of the files and folders beside the exe.
    pub beside: Vec<String>,
    /// Windows's own list of games has this exe.
    pub windows_lists_it: bool,
}

/// What an app is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A positive sign says it is a game.
    Game,
    /// No sign either way.
    Unknown,
    /// A sign says it is not a game. Checked before any game sign.
    NotGame,
}

/// Exe names of apps that are never games, lowercase: browsers, launchers,
/// players, editors, remote-desktop tools, emulator frontends, and the
/// helper programs games ship beside themselves.
const NOT_GAMES: &[&str] = &[
    // Browsers
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
    "iexplore.exe",
    "arc.exe",
    "zen.exe",
    "librewolf.exe",
    "waterfox.exe",
    "msedgewebview2.exe",
    // Launchers
    "steam.exe",
    "steamwebhelper.exe",
    "epicgameslauncher.exe",
    "epicwebhelper.exe",
    "galaxyclient.exe",
    "galaxyclient helper.exe",
    "eadesktop.exe",
    "ealauncher.exe",
    "origin.exe",
    "ubisoftconnect.exe",
    "upc.exe",
    "battle.net.exe",
    "riotclientservices.exe",
    "riotclientux.exe",
    "riotclientuxrender.exe",
    "leagueclient.exe",
    "leagueclientux.exe",
    "leagueclientuxrender.exe",
    "launcher.exe",
    "socialclubhelper.exe",
    "minecraftlauncher.exe",
    "xboxpcapp.exe",
    "amazon games.exe",
    "itch.exe",
    "heroic.exe",
    "playnite.desktopapp.exe",
    "playnite.fullscreenapp.exe",
    // Players
    "vlc.exe",
    "mpv.exe",
    "mpc-hc.exe",
    "mpc-hc64.exe",
    "mpc-be64.exe",
    "potplayermini64.exe",
    "wmplayer.exe",
    "spotify.exe",
    "itunes.exe",
    "foobar2000.exe",
    "plex.exe",
    "kodi.exe",
    // Editors
    "code.exe",
    "devenv.exe",
    "notepad++.exe",
    "sublime_text.exe",
    "idea64.exe",
    "rider64.exe",
    "blender.exe",
    "photoshop.exe",
    "adobe premiere pro.exe",
    "afterfx.exe",
    "resolve.exe",
    "obs64.exe",
    "unity.exe",
    "unity hub.exe",
    "unrealeditor.exe",
    "ue4editor.exe",
    "winword.exe",
    "excel.exe",
    "powerpnt.exe",
    // Remote-desktop tools
    "mstsc.exe",
    "msrdc.exe",
    "teamviewer.exe",
    "anydesk.exe",
    "parsecd.exe",
    "moonlight.exe",
    "rustdesk.exe",
    "vncviewer.exe",
    "remoting_desktop.exe",
    // Emulator frontends
    "launchbox.exe",
    "bigbox.exe",
    "emulationstation.exe",
    "es-de.exe",
    // Helpers games ship
    "unitycrashhandler64.exe",
    "unitycrashhandler32.exe",
    "crashreportclient.exe",
    "crashpad_handler.exe",
];

/// Files that mean a browser engine sits beside the exe, lowercase.
const BROWSER_ENGINE_FILES: &[&str] = &[
    "libcef.dll",
    "chrome_elf.dll",
    "chrome_100_percent.pak",
    "v8_context_snapshot.bin",
    "nw.dll",
    "qtwebengineprocess.exe",
    "cefsharp.browsersubprocess.exe",
];

/// Folders the game stores install into, lowercase, as the run of folder
/// names that ends each. A game sits in a folder of its own below one.
const LIBRARY_FOLDERS: &[&[&str]] = &[
    &["steamapps", "common"],
    &["epic games"],
    &["gog galaxy", "games"],
    &["gog games"],
    &["ea games"],
    &["origin games"],
    &["ubisoft game launcher", "games"],
    &["xboxgames"],
    &["riot games"],
    &["rockstar games"],
    &["amazon games", "library"],
];

/// Exe names of games that install outside every library folder and carry
/// no engine sign, lowercase.
const KNOWN_GAME_EXES: &[&str] = &[
    "minecraft.windows.exe",
    "robloxplayerbeta.exe",
    "osu!.exe",
    "wow.exe",
    "wowclassic.exe",
    "overwatch.exe",
    "diablo iv.exe",
    "hearthstone.exe",
    "starcraft ii.exe",
    "sc2_x64.exe",
    "genshinimpact.exe",
    "starrail.exe",
    "zenlesszonezero.exe",
    "escapefromtarkov.exe",
    "starcitizen.exe",
    "runelite.exe",
    "pathofexile.exe",
    "worldoftanks.exe",
];

/// Product names that say nothing about the game: Windows's own, a game
/// engine's and Java's. Lowercase; a product name containing one is ignored.
const GENERIC_PRODUCT_NAMES: &[&str] = &[
    "windows® operating system",
    "windows operating system",
    "unreal engine",
    "ue4game",
    "bootstrappackagedgame",
    "unityplayer",
    "java(tm) platform",
    "openjdk platform",
    "electron",
];

/// Folder names that are part of a game's layout, not its name. Lowercase.
const LAYOUT_FOLDERS: &[&str] = &[
    "bin", "binaries", "win64", "win32", "wingdk", "x64", "x86", "x86_64", "game", "data",
    "retail", "_retail_", "shipping", "release", "client", "content", "live",
];

/// Folder names that hold games rather than being one. Lowercase.
const HOLDING_FOLDERS: &[&str] = &[
    "common",
    "steamapps",
    "games",
    "library",
    "epic games",
    "gog games",
    "ea games",
    "origin games",
    "xboxgames",
    "riot games",
    "rockstar games",
    "program files",
    "program files (x86)",
    "windowsapps",
    "desktop",
    "downloads",
    "documents",
];

/// The longest a game's name may be, in characters.
pub const NAME_LIMIT: usize = 60;

/// The folder names of a Windows path, lowercase, without the exe.
fn folders(path: &str) -> Vec<String> {
    let mut parts: Vec<String> = path
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .map(str::to_lowercase)
        .collect();
    parts.pop();
    parts
}

/// The file name without its extension.
fn stem(exe: &str) -> &str {
    let lower = exe.to_ascii_lowercase();
    if lower.ends_with(".exe") {
        &exe[..exe.len() - 4]
    } else {
        exe
    }
}

fn has_beside(files: &AppFiles, name: &str) -> bool {
    files.beside.iter().any(|f| f.eq_ignore_ascii_case(name))
}

fn under_windows_folder(path: &str, windows_folder: &str) -> bool {
    let windows = folders(&format!("{windows_folder}\\x"));
    !windows.is_empty() && folders(path).starts_with(&windows)
}

/// True if the exe sits in a folder of its own below a library folder.
fn in_library_folder(path: &str) -> bool {
    let folders = folders(path);
    LIBRARY_FOLDERS.iter().any(|library| {
        folders
            .windows(library.len())
            .position(|run| run.iter().map(String::as_str).eq(library.iter().copied()))
            .is_some_and(|at| folders.len() > at + library.len())
    })
}

/// The exe name without Unreal's build words, if it has them: a shipping
/// build is named `<Game>-Win64-Shipping.exe`.
fn unreal_game(exe: &str) -> Option<&str> {
    let stem = stem(exe);
    let lower = stem.to_ascii_lowercase();
    let rest = lower.strip_suffix("-shipping")?;
    let platform = rest.rfind('-')?;
    matches!(&rest[platform + 1..], "win64" | "win32" | "wingdk").then(|| &stem[..platform])
}

/// Minecraft's Java edition runs as Java itself, so only its window says so.
fn is_minecraft_java(app: &FrontApp) -> bool {
    matches!(
        app.exe.to_ascii_lowercase().as_str(),
        "javaw.exe" | "java.exe"
    ) && app
        .window_title
        .as_deref()
        .is_some_and(|title| title.starts_with("Minecraft"))
}

/// Sorts an app. `windows_folder` is where Windows is installed, such as
/// `C:\Windows`.
pub fn classify(app: &FrontApp, files: &AppFiles, windows_folder: Option<&str>) -> Kind {
    let exe = app.exe.to_lowercase();
    let path = app.path.as_deref();

    let not_game = NOT_GAMES.contains(&exe.as_str())
        || path
            .zip(windows_folder)
            .is_some_and(|(path, windows)| under_windows_folder(path, windows))
        || BROWSER_ENGINE_FILES
            .iter()
            .any(|file| has_beside(files, file));
    if not_game {
        return Kind::NotGame;
    }

    let game = path.is_some_and(in_library_folder)
        || KNOWN_GAME_EXES.contains(&exe.as_str())
        || unreal_game(&app.exe).is_some()
        || has_beside(files, "UnityPlayer.dll")
        || is_minecraft_java(app)
        || files.windows_lists_it;
    if game { Kind::Game } else { Kind::Unknown }
}

/// Makes a name safe as a Windows folder or file name: illegal characters
/// become spaces, it is cut to [`NAME_LIMIT`] characters, trailing dots are
/// trimmed, and a reserved device name gets a `_`. May return nothing.
pub fn clean_name(raw: &str) -> String {
    let spaced: String = raw
        .chars()
        .map(|c| {
            if c.is_control() || r#"<>:"/\|?*"#.contains(c) {
                ' '
            } else {
                c
            }
        })
        .collect();
    let words: Vec<&str> = spaced.split_whitespace().collect();
    let cut: String = words.join(" ").chars().take(NAME_LIMIT).collect();
    let name = cut.trim_end_matches(['.', ' ']);
    if is_device_name(name) {
        format!("{name}_")
    } else {
        name.to_string()
    }
}

/// Windows keeps these names for devices, with any extension.
fn is_device_name(name: &str) -> bool {
    let base = name.split('.').next().unwrap_or(name).trim_end();
    let base = base.to_ascii_uppercase();
    matches!(base.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (base.len() == 4
            && (base.starts_with("COM") || base.starts_with("LPT"))
            && base.ends_with(|c: char| c.is_ascii_digit() && c != '0'))
}

/// The install folder's name: the nearest folder above the exe that is not
/// part of the game's layout. None if that folder holds games or is a disk.
fn install_folder(path: &str) -> Option<String> {
    let parts: Vec<&str> = path
        .split(['\\', '/'])
        .filter(|part| !part.is_empty())
        .collect();
    let (_exe, parents) = parts.split_last()?;
    let folder = parents
        .iter()
        .rev()
        .find(|folder| !LAYOUT_FOLDERS.contains(&folder.to_lowercase().as_str()))?;
    let holds_games = HOLDING_FOLDERS.contains(&folder.to_lowercase().as_str());
    (!holds_games && !folder.ends_with(':')).then(|| folder.to_string())
}

/// The game's name, cleaned. In order: the exe's product name unless it is
/// a generic one, the install folder's name, the exe's name without
/// Unreal's build words, the window title. A process that cannot be opened
/// has only its window title and exe name.
pub fn name(app: &FrontApp, files: &AppFiles) -> String {
    if is_minecraft_java(app) {
        return "Minecraft".to_string();
    }
    let product = files.product_name.as_deref().filter(|product| {
        let lower = product.to_lowercase();
        !GENERIC_PRODUCT_NAMES.iter().any(|g| lower.contains(g))
    });
    let folder = app.path.as_deref().and_then(install_folder);
    let exe = unreal_game(&app.exe).unwrap_or_else(|| stem(&app.exe));
    let title = app.window_title.as_deref();

    let in_order = if app.path.is_some() {
        [product, folder.as_deref(), Some(exe), title]
    } else {
        [title, Some(exe), None, None]
    };
    in_order
        .into_iter()
        .flatten()
        .map(clean_name)
        .find(|name| !name.is_empty())
        .unwrap_or_else(|| "Game".to_string())
}

/// The game an app is, or `None` for an app with no sign of being one.
pub fn recognise(
    app: &FrontApp,
    files: &AppFiles,
    windows_folder: Option<&str>,
) -> Option<GameIdentity> {
    (classify(app, files, windows_folder) == Kind::Game).then(|| GameIdentity {
        name: Cow::Owned(name(app, files)),
        process: Cow::Owned(app.exe.clone()),
        steam_app_id: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOWS: &str = r"C:\Windows";

    /// A made-up app: its path, the files beside it, its product name, its
    /// window title, and whether Windows lists it.
    struct Made {
        path: &'static str,
        beside: &'static [&'static str],
        product: Option<&'static str>,
        title: Option<&'static str>,
        listed: bool,
    }

    const fn made(path: &'static str) -> Made {
        Made {
            path,
            beside: &[],
            product: None,
            title: None,
            listed: false,
        }
    }

    impl Made {
        fn parts(&self) -> (FrontApp, AppFiles) {
            let app = FrontApp {
                pid: 1,
                exe: self.path.rsplit('\\').next().unwrap().to_string(),
                path: Some(self.path.to_string()),
                window_title: self.title.map(str::to_string),
            };
            let files = AppFiles {
                product_name: self.product.map(str::to_string),
                beside: self.beside.iter().map(|f| f.to_string()).collect(),
                windows_lists_it: self.listed,
            };
            (app, files)
        }

        fn kind(&self) -> Kind {
            let (app, files) = self.parts();
            classify(&app, &files, Some(WINDOWS))
        }

        fn name(&self) -> String {
            let (app, files) = self.parts();
            name(&app, &files)
        }
    }

    #[test]
    fn an_app_is_a_game_only_by_a_positive_sign() {
        let table = [
            (
                "a Steam library folder",
                made(r"D:\SteamLibrary\steamapps\common\Hollow Mole\mole.exe"),
                Kind::Game,
            ),
            (
                "an Epic library folder",
                made(r"C:\Program Files\Epic Games\Brickfall\brickfall.exe"),
                Kind::Game,
            ),
            (
                "a GOG library folder",
                made(r"C:\GOG Games\Old Quest\quest.exe"),
                Kind::Game,
            ),
            (
                "an Xbox library folder",
                made(r"E:\XboxGames\Sea of Soup\Content\soup.exe"),
                Kind::Game,
            ),
            (
                "the known-games list",
                made(r"C:\Program Files (x86)\Blizzard\Overwatch\_retail_\Overwatch.exe"),
                Kind::Game,
            ),
            (
                "an Unreal shipping exe",
                made(r"D:\Stuff\Rocket\Binaries\Win64\Rocket-Win64-Shipping.exe"),
                Kind::Game,
            ),
            (
                "a Unity player beside the exe",
                Made {
                    beside: &["unityplayer.dll", "Cards_Data"],
                    ..made(r"D:\Stuff\Cards\Cards.exe")
                },
                Kind::Game,
            ),
            (
                "Minecraft's Java window",
                Made {
                    title: Some("Minecraft 1.21.4"),
                    ..made(r"C:\Users\me\AppData\Local\runtime\bin\javaw.exe")
                },
                Kind::Game,
            ),
            (
                "Windows's own list",
                Made {
                    listed: true,
                    ..made(r"D:\Stuff\Indie\indie.exe")
                },
                Kind::Game,
            ),
            (
                "no sign at all",
                made(r"C:\Program Files\Sums\sums.exe"),
                Kind::Unknown,
            ),
            (
                "Java without a Minecraft window",
                Made {
                    title: Some("Tax Return 2026"),
                    ..made(r"C:\Program Files\Java\bin\javaw.exe")
                },
                Kind::Unknown,
            ),
            (
                "an exe loose in a library folder",
                made(r"C:\Program Files\Epic Games\setup.exe"),
                Kind::Unknown,
            ),
        ];
        for (sign, app, kind) in table {
            assert_eq!(app.kind(), kind, "{sign}");
        }
    }

    #[test]
    fn not_game_signs_are_checked_before_any_game_sign() {
        let table = [
            (
                "a browser, even one Windows lists",
                Made {
                    listed: true,
                    ..made(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
                },
            ),
            (
                "a launcher inside its own library folder",
                made(
                    r"C:\Program Files (x86)\Epic Games\Launcher\Portal\Binaries\Win64\EpicGamesLauncher.exe",
                ),
            ),
            (
                "a launcher inside a Steam library",
                made(r"C:\Program Files (x86)\Steam\steamapps\common\Some Game\Launcher.exe"),
            ),
            ("a player", made(r"C:\Program Files\VideoLAN\VLC\vlc.exe")),
            (
                "an editor",
                made(r"C:\Users\me\AppData\Local\Programs\Microsoft VS Code\Code.exe"),
            ),
            (
                "a remote-desktop tool",
                made(r"C:\Program Files\Parsec\parsecd.exe"),
            ),
            (
                "an emulator frontend",
                made(r"D:\LaunchBox\Core\BigBox.exe"),
            ),
            (
                "anything under the Windows folder",
                Made {
                    listed: true,
                    ..made(r"c:\windows\System32\solitaire.exe")
                },
            ),
            (
                "browser-engine files beside it, in a Steam library",
                Made {
                    beside: &["LIBCEF.DLL", "UnityPlayer.dll"],
                    ..made(r"D:\SteamLibrary\steamapps\common\Wallpaper Thing\ui.exe")
                },
            ),
            (
                "an Electron app",
                Made {
                    beside: &["chrome_100_percent.pak", "resources"],
                    ..made(r"C:\Users\me\AppData\Local\Chatter\app-1.0\Chatter.exe")
                },
            ),
        ];
        for (sign, app) in table {
            assert_eq!(app.kind(), Kind::NotGame, "{sign}");
        }
    }

    #[test]
    fn a_folder_that_only_starts_like_the_windows_folder_is_not_under_it() {
        let app = Made {
            listed: true,
            ..made(r"C:\WindowsGames\Pong\pong.exe")
        };
        assert_eq!(app.kind(), Kind::Game);
    }

    #[test]
    fn the_name_follows_the_order() {
        let table = [
            (
                "the product name comes first",
                Made {
                    product: Some("HOLLOW MOLE™"),
                    title: Some("Hollow Mole - Main Menu"),
                    ..made(r"D:\SteamLibrary\steamapps\common\HollowMole\bin\mole.exe")
                },
                "HOLLOW MOLE™",
            ),
            (
                "a generic Windows product name is ignored for the install folder",
                Made {
                    product: Some("Microsoft® Windows® Operating System"),
                    ..made(r"D:\SteamLibrary\steamapps\common\Hollow Mole\game\bin\win64\mole.exe")
                },
                "Hollow Mole",
            ),
            (
                "an engine's product name is ignored too",
                Made {
                    product: Some("Unreal Engine"),
                    ..made(r"D:\Games\Rocket Rally\Binaries\Win64\Rocket-Win64-Shipping.exe")
                },
                "Rocket Rally",
            ),
            (
                "no install folder to name it by: the exe name without the build words",
                made(r"D:\Games\Binaries\Win64\RocketRally-Win64-Shipping.exe"),
                "RocketRally",
            ),
            (
                "an exe on the disk itself: the exe name",
                Made {
                    listed: true,
                    ..made(r"D:\pong.exe")
                },
                "pong",
            ),
            (
                "Minecraft's Java window",
                Made {
                    product: Some("OpenJDK Platform binary"),
                    title: Some("Minecraft 1.21.4"),
                    ..made(r"C:\Users\me\AppData\Local\runtime\bin\javaw.exe")
                },
                "Minecraft",
            ),
        ];
        for (rule, app, name) in table {
            assert_eq!(app.name(), name, "{rule}");
        }
    }

    #[test]
    fn a_process_that_cannot_be_opened_is_named_by_its_window_title() {
        let app = FrontApp {
            pid: 1,
            exe: "VALORANT-Win64-Shipping.exe".to_string(),
            path: None,
            window_title: Some("VALORANT  ".to_string()),
        };
        assert_eq!(name(&app, &AppFiles::default()), "VALORANT");

        let untitled = FrontApp {
            window_title: None,
            ..app
        };
        assert_eq!(name(&untitled, &AppFiles::default()), "VALORANT");
    }

    #[test]
    fn a_name_is_cleaned() {
        assert_eq!(
            clean_name("Quest: The <Final> Hour? | Part 2/3"),
            "Quest The Final Hour Part 2 3"
        );
        assert_eq!(clean_name("  Dots Inc...  "), "Dots Inc");
        assert_eq!(clean_name("tab\there\u{7}"), "tab here");
        assert_eq!(clean_name("con"), "con_");
        assert_eq!(clean_name("COM1"), "COM1_");
        assert_eq!(clean_name("NUL.exe"), "NUL.exe_");
        assert_eq!(clean_name("Console"), "Console");
        assert_eq!(clean_name("COM0"), "COM0");
        assert_eq!(clean_name("???"), "");
    }

    #[test]
    fn a_name_is_cut_to_sixty_characters() {
        let long = "é".repeat(59) + ". and then some more";
        let name = clean_name(&long);
        assert_eq!(name, "é".repeat(59), "cut, then the trailing dot trimmed");
        assert_eq!(clean_name(&"x".repeat(200)).chars().count(), 60);
    }

    #[test]
    fn a_name_that_cleans_to_nothing_falls_to_the_next_in_order() {
        let app = Made {
            product: Some("???"),
            ..made(r"D:\SteamLibrary\steamapps\common\Riddle\riddle.exe")
        };
        assert_eq!(app.name(), "Riddle");
    }

    #[test]
    fn a_recognised_game_carries_its_name_and_process() {
        let (app, files) = Made {
            product: Some("Hollow Mole"),
            ..made(r"D:\SteamLibrary\steamapps\common\HollowMole\mole.exe")
        }
        .parts();
        let game = recognise(&app, &files, Some(WINDOWS)).unwrap();
        assert_eq!(game.name, "Hollow Mole");
        assert_eq!(game.process, "mole.exe");

        let (app, files) = made(r"C:\Program Files\Sums\sums.exe").parts();
        assert_eq!(recognise(&app, &files, Some(WINDOWS)), None);
    }
}
