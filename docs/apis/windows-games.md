# Windows: telling a game from any other app

What `recorder-core` relies on from Windows and from the game stores to recognise a game. The calls are in `crates/core/src/platform/windows.rs`; the rules that use them are in `crates/core/src/recognise.rs`. Nothing is looked up online.

None of this is a documented contract except the Win32 calls. The folder names, file names and registry key were not checked on a Windows machine when written (2026-12-10): the owner's check of the rewrite confirms them.

## The app in front

- `GetForegroundWindow` and `GetWindowThreadProcessId` give the process, `GetWindowTextW` its window title.
- `OpenProcess` with `PROCESS_QUERY_LIMITED_INFORMATION`, then `QueryFullProcessImageNameW`, gives the exe's full path. A game under anti-cheat often refuses the open. The app then has only its exe name, from the process snapshot, and its window title.
- The product name is the `ProductName` string in the exe's version details (`GetFileVersionInfoW`, `VerQueryValueW`), read in the first language of `\VarFileInfo\Translation`.
- The Windows folder is the `SystemRoot` environment variable.

## Windows's own list of games

Windows keeps the games it has seen, for Game Bar and Game Mode, under `HKEY_CURRENT_USER\System\GameConfigStore\Children`. Each child key is a GUID and holds `MatchedExeFullPath`, the exe's full path. An exe listed there is taken as a game.

Microsoft does not document the key. Its layout is known from other programs that read and write it, among them [Special K](https://github.com/SpecialKO/SpecialK/blob/main/src/wgc/wgc_registrar.cpp). If the key is missing or changes shape, the sign is simply absent and the other signs still work.

## Signs in the files

- **Library folders**: Steam installs a game to `steamapps\common\<game>` in each of its libraries. The other stores are matched by their usual folder names (`Epic Games`, `GOG Games`, `GOG Galaxy\Games`, `EA Games`, `Origin Games`, `Ubisoft Game Launcher\games`, `XboxGames`, `Riot Games`, `Rockstar Games`, `Amazon Games\Library`). A game installed to a folder the player named is not matched this way.
- **Unreal**: a shipping build's exe is named `<Game>-Win64-Shipping.exe` (also `Win32`, `WinGDK`).
- **Unity**: `UnityPlayer.dll` sits beside the exe.
- **Minecraft's Java edition**: the process is `javaw.exe` and the window title starts with `Minecraft`.
- **Browser engines**, which mean the app is not a game: `libcef.dll`, `chrome_elf.dll`, `chrome_100_percent.pak`, `v8_context_snapshot.bin`, `nw.dll`, `QtWebEngineProcess.exe` or `CefSharp.BrowserSubprocess.exe` beside the exe.
