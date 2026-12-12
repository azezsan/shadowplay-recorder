# libobs and its Rust bindings

What the built-in recorder relies on from OBS Studio's engine (libobs) and from the Rust crates that bind it. Checked against crates.io, the crates' published source and OBS's GitHub releases on 2026-12-10. Only `crates/recorder/src/capture.rs` and `capture_sound.rs` use the bindings, the raw ones (`libobs_wrapper::sys`) only for a source's width, the video's size and taking a frame to look at. Everything else talks to the recorder process in the project's own messages.

None of this has run on Windows yet. Each claim below is marked **read** (taken from the crates' or OBS's source) or **checked** (done on the development Mac). The first run of CI's `recorder` job, and then the owner's PC (#77), are what prove the rest.

## Versions

| Part                  | Version        | Licence          | From                                          |
| --------------------- | -------------- | ---------------- | --------------------------------------------- |
| `libobs`              | `6.0.1+32.1.0` | GPL-3.0          | `libobs-rs/libobs-rs`, raw bindings           |
| `libobs-wrapper`      | `=10.0.2`      | GPL-3.0          | same repository, the safe layer               |
| `libobs-simple`       | `=9.0.1`       | GPL-3.0          | same repository, ready-made sources           |
| `libobs-simple-macro` | `8.0.0`        | GPL-3.0          | same repository                               |
| `getters0`            | `0.1.1`        | GPL-2.0          | a derive macro `libobs-wrapper` is built with |
| OBS Studio            | `32.1.0`       | GPL-2.0-or-later | `obsproject/obs-studio`, the official build   |

- **One main author** writes the bindings, and several of each crate's earlier releases were yanked. That is why the recorder sits behind an interface and in its own process (`docs/adr/0004-built-in-recorder-only.md`).
- **The bindings follow OBS 32.1.0**, the part after the plus in each version, while OBS stable is 33.0.3. The Windows bindings are a generated file checked into the `libobs` crate, so the OBS runtime must be 32.1.0 exactly. `libobs-wrapper` only checks the major version at start.
- **`getters0` is GPL-2.0 without "or later"**, which GPL-3.0 code may not be combined with. It is a derive macro that runs while `libobs-wrapper` is compiled and none of its code is in the app. `deny.toml` allows it by name for that reason. The owner should know it is there.
- **`cargo-obs-build` and `libobs-bootstrapper` are not used.** They fetch OBS, but check the download against whatever checksum GitHub reports at that moment, and by default take the newest 32.1.x. The project pins its own checksum instead (below).

**To raise a version:** the three `libobs` crates move together. Change both lines in `crates/recorder/Cargo.toml`, then `VERSION`, `URL` and `SHA256` in `crates/recorder/src/obs_runtime.rs` to the OBS release named after the plus, run `pnpm check`, and read the `recorder` job's summary in CI.

## The OBS runtime

- **Pinned** in `crates/recorder/src/obs_runtime.rs`: OBS Studio 32.1.0, `OBS-Studio-32.1.0-Windows-x64.zip` from OBS's GitHub release, SHA-256 `7c742f250dc1355ca4a7ccfbcd07a1b63f53ea46f4e052bce2426d8d324ee90d`. **Checked**: the file was downloaded and hashed, and the hash is the one GitHub publishes for the release asset.
- **Fetched at build time** by `crates/recorder/build.rs`, for Windows builds on Windows. It downloads with `curl`, refuses a file whose hash differs, unpacks with `tar` (both from `System32`), and copies the files that ship beside the recorder process's exe. The unpacked build is cached in `OBS_RUNTIME_CACHE`, or `obs-runtime` in Cargo's target folder. **Checked** on macOS by setting `OBS_RUNTIME_STAGE`: 512 files, about 60 MB, before `obs-filters` was added, which is about 2 MB more.
- **Shipped in the package.** The build script lists what it placed in `obs-runtime.txt` beside the exe, and `scripts/app-package.ts` puts the recorder process and exactly those files into the Setup, in the same layout.
- **Unmodified.** Files are copied as OBS published them. Anti-cheat acceptance rests on OBS's signature on `graphics-hook64.dll` and its helpers, so nothing is rebuilt, patched or re-signed.
- **A subset ships.** `obs_runtime::placement` decides: everything from OBS's `bin/64bit` except OBS Studio's own window (Qt, `obs64.exe`, scripting) goes beside the exe; eight modules keep OBS's layout under `obs-plugins/64bit` and `data/obs-plugins`; `data/libobs` and OBS's licence text come along. Debug symbols do not.
- **The modules**: `win-capture` (screen, window and game capture, and the hook), `win-wasapi` (sound), `obs-nvenc`, `obs-qsv11`, `obs-x264`, `obs-ffmpeg` (AMD's encoder, AAC, the muxer), `obs-outputs` (the MP4 writer) and `obs-filters` (the limiter and noise removal; see Sound).
- **Linking needs no runtime.** The `libobs` crate carries `obs.lib` and links it; `obs.dll` is only needed to run. **Checked**: the crate and the capture code compile and lint for `x86_64-pc-windows-msvc` from macOS, which is why `pnpm check` lints the recorder process for Windows there.
- **The exe will not start without `obs.dll` beside it**, even with `--stand-in`, because Windows loads it before `main` runs.

## What the project relies on

All **read**, unless marked.

- **Paths are relative to the exe.** `StartupInfo::default()` looks for `data/libobs`, `obs-plugins/64bit` and `data/obs-plugins/%module%` beside the running exe, which is the layout the build script makes. OBS starts its helper programs (`obs-ffmpeg-mux.exe`, the three encoder test programs) from the exe's folder too.
- **`StartupInfo::start()`** makes the `ObsContext`: it starts OBS on a thread of its own, loads every module in the plugin folder, and resets video and sound. Every call afterwards is sent to that thread.
- **`ObsVideoInfoBuilder::new()`** takes the main screen's size in real pixels (from `display-info`, which reads the display mode) and Direct3D 11. The recorder sets 60 frames a second on it.
- **The log** arrives through an `ObsLogger`. The default one prints to standard output, which is the recorder process's event pipe, so the recorder sets its own.
- **The crash handler** with `default-features = false` prints to standard error. The default feature shows a dialog, which a background process must not.
- **Sources**: `MonitorCaptureSourceBuilder` (from `libobs-simple`) for the screen, with `set_monitor` and `add_to_scene`. Any other source by OBS's id: `ObsContext::source_type(id)`, `default_settings_mut()`, `create_source`, then `ObsSceneRef::add`. A sound source is heard only while it is in the scene.
- **OBS's ids** the recorder uses: the sound sources and filters under Sound below; `mp4_output`; and the video encoders in the table under "Video encoders" below.
- **Encoders are discovered, not assumed.** `ObsContext::capabilities()` lists what the loaded modules registered. A module registers its encoder only when its test program says the card can do it, so the list is the PC's cards. `select_video_encoder().matches()` leaves out the encoders OBS marks internal or deprecated, which are each maker's fallbacks and old versions. The bindings sort by name; the app sorts and chooses (`recorder_core::encoders`).
- **Encoder settings** are set through `EncoderTypeInfo::settings_schema_for`, which knows the encoder's own setting names and refuses a value it does not list. The recorder logs each setting it applied, each one the encoder does not have and each one it refused. The names and values are under "Video encoders" below.
- **The picture's size and frame rate** are OBS's, not the encoder's: `ObsVideoInfoBuilder` with `output_width`, `output_height` and `fps_num`, applied with `ObsContext::reset_video`, which refuses while an output is active. The recorder resets only when an attempt's size or rate differs from the last, always before starting. The scene stays at the screen's size (`base_width`, `base_height`); OBS scales it down (Lanczos, the bindings' default).
- **A failed start is reported at once.** `ObsOutputTrait::start` returns OBS's last error when the output or its encoder would not begin, which is what lets the recorder try the next attempt.
- **Encoded pictures are counted.** `ObsOutputStatisticsExt::status_snapshot` gives `total_output_frames`, which is libobs's `obs_output_get_total_frames`: the video packets the output took from its encoder. The recorder process reports it when asked (`Command::Progress`), and the app counts a recording as started only once it is above zero, and as stalled when it stops growing for 10 s. **Not run against a real output yet.** If the count stays at zero on a recording that plays back, no recording will ever count as started: the activity then says "the engine started but encoded no picture for 10 s" at every start. `Engine::frames` returning `None` makes the app take the engine at its word instead.
- **The encoders found are told at the start.** The `ready` event lists the video encoders OBS has, of every codec. The app keeps the ones it uses; none of those is what the setup checklist calls "found no video encoder".
- **`stop_with_timeout`** waits for OBS's stop and deactivate signals, so the file is complete when it returns.
- **A recording is paused in place.** `ObsOutputTrait::pause` and `unpause` call `obs_output_pause` and wait for OBS's `pause` or `unpause` signal. While paused the output takes no pictures and no sound, and the file goes on from the same point afterwards, so it stays one file. `total_output_frames` stops growing meanwhile, which the app does not take for a stall. **Not run against a real output yet**: OBS refuses to pause an output whose encoders it shares with a stream, which the recorder never does.
- **Outputs are never released.** The context keeps every output it made until it is dropped. The recorder therefore builds one output and encoder pair per encoder kind and reuses it, changing its `path` and the encoder's settings.
- **A rebuild makes new outputs and encoders.** Because outputs are never released, `Engine::rebuild` forgets the ones it has, numbers the names of the next ones (`file with obs_x264 #1`) and calls `ObsContext::reset_video`, which is `obs_reset_video` and refuses while an output is active. The old ones stay in the context, unused, until the process ends. **Not run against real OBS.**
- **A lost graphics device is read from OBS's log.** OBS's Direct3D 11 code rebuilds its device itself when Windows reports it removed or reset, and logs `Device Remove/Reset!  Rebuilding all assets...` at warning level first (`gs_device::RebuildDevice` in `libobs-d3d11/d3d11-rebuild.cpp`, read at tag 32.1.0). The recorder's logger looks for `Device Remove/Reset` and the recorder process then says `device_lost`. The bindings have no call for it: `gs_register_loss_callbacks` is in the raw bindings only and must run inside OBS's graphics thread.
- **`mp4_output` is OBS's hybrid MP4**: fragments while recording, and a normal MP4's index written at a clean stop. The crates call it `OutputFormat::HybridMP4` and make it their default.

## Game capture and anti-cheat

- **Deadlock accepted OBS's game capture** in the owner's test on 2026-12-10: OBS Studio recorded Deadlock with its game capture, beside ShadowPlay, for about an hour (spec #21, "Why ShadowPlay was dropped"). That was OBS Studio itself, not the recorder process. The recorder process ships the same files and asks for the same capture, and #77 is where it meets Deadlock.
- **What OBS says about other anti-cheats**, as the spec's stack findings of 2026-12-10 record OBS's own compatibility table: Vanguard and FACEIT work with OBS 31.1 and later, BattlEye works, Easy Anti-Cheat works in part, and some games refuse the hook outright. The table was not found again on obsproject.com when this was written, so re-read it before telling a player a game is safe.
- **Acceptance rests on the signature.** The hook (`graphics-hook64.dll`) and its helpers are signed by OBS Project, and signed twice since OBS 31.1. That is why the OBS runtime ships unmodified, and why the pin must stay at 31.1 or later.
- **The anti-cheat-compatible mode** is the game capture's `anti_cheat_hook` setting, which the recorder always sets. With it OBS's helper gets the hook into the game through the window's own thread (`SetWindowsHookEx`) and does not write into the game's memory.
- **A game the recorder may not open is never tried.** OBS has to open the game's process (`PROCESS_QUERY_INFORMATION | SYNCHRONIZE`) before it attaches. A game run as administrator, or one whose anti-cheat hides it, refuses that. `recorder_core::platform::process_can_be_opened` asks the same question first, and such a game is recorded from the screen.

## Choosing the capture

The rules are in `crates/recorder/src/choice.rs` and tested there against a made-up PC. This is what they rely on from OBS, all **read** from OBS 32.1.0's `plugins/win-capture/game-capture.c`, `duplicator-monitor-capture.c` and `libobs/util/windows/window-helpers.c`.

- **One scene holds both captures**: the screen (`monitor_capture`) and, drawn over it, the game capture (`game_capture`). Which one shows is the scene item's visibility (`SceneItemTrait::set_visible`), and nothing is ever removed.
- **A hidden capture does not run.** Both sources stop capturing on the first frame they are not showing: the game capture lets go of the game (`stop_capture`), the screen capture frees its duplication. So hiding one is how the two never run at once.
- **Letting go does not unload the hook.** The hook stays in the game. When the game capture shows again it finds the hook (`attempt_existing_hook`) and takes the game without starting a helper. That is the return from Alt+Tab.
- **The game capture is aimed at one window**: `capture_mode` = `window`, never `any_fullscreen`, with `window` set to OBS's name for it: title, class and exe joined by colons, `#` written `#22` and `:` written `#3A`. An empty class reads as no window at all. With `priority` set to the exe, OBS takes the window of that exe whose title is nearest.
- **Left alone, OBS tries to attach for ever.** While the game capture shows and has no game it tries at once, then every `2 s × rate`, or `4 s × rate` after a helper that ran and did not attach. Each try that can open the game starts `inject-helper64.exe`. The recorder sets `hook_rate` to slow (`rate` = 2) and shows the game capture for 7 s a try, so a try is one helper; hiding it is what ends the try.
- **A helper that fails stops OBS trying** (`error_acquiring`) until the source's settings are set again. The recorder sets the `window` again each time it shows the game capture.
- **Whether the game capture has the game** is its width: OBS reports the game's size while the hook gives frames and zero otherwise (`game_capture_width`). The recorder asks through `libobs_wrapper::sys::obs_source_get_width`, on OBS's thread. The `hooked` and `unhooked` signals say the same but come on two channels, so their order within a moment is lost.
- **The screen is captured by desktop duplication first** (OBS's "DXGI"), which draws no border on any Windows. Windows Graphics Capture draws a yellow one on Windows 10, so it is only the method tried when duplication gives a black picture. `libobs-simple` makes the source with Windows Graphics Capture and the recorder changes it at once, because of a black-screen bug the crate works round that way.
- **Asking for duplication makes the recorder process DPI aware** (`SetProcessDpiAwarenessContext`, per monitor, by `libobs-simple`), which duplication needs. OBS's own "auto" method would also pick duplication, but without that.
- **A frame to look at** comes from `obs_add_raw_video_callback` with no conversion: OBS's video thread hands over the next frame as it would go to an encoder (NV12, so the first plane is brightness). The recorder adds the callback, takes one frame's 64×36 sample and removes it, so frames are only copied off the graphics card for that moment. `obs_remove_raw_video_callback` does not return while the callback runs.
- **A game smaller than the screen** is scaled to fit, keeping its shape (`fit_source_to_screen`).

## Chosen apps

The rules are in `crates/recorder/src/choice.rs` beside the game capture's, and tested there against a made-up desk of windows. This is what they rely on, all **read** from OBS 32.1.0's `plugins/win-capture/window-capture.c` and the bindings, and none of it run.

- **A third capture sits in the same scene**: OBS's window capture (`window_capture`, `WindowCaptureSourceBuilder` in `libobs-simple`), added last so it is drawn over the screen. Like the other two it is shown or hidden and never removed, and a hidden one does not capture.
- **It is aimed like the game capture**: `window` set to OBS's name for the window (title, class and exe), with `priority` set to the exe. OBS then keeps to a window of that exe when its title changes, so the recorder aims again only when the chooser names another window.
- **The method is Windows Graphics Capture**, set explicitly. OBS's "auto" picks BitBlt for most windows, which shows a window drawn by the graphics card (a browser, an Electron app) as black, and cannot see a window that another covers. Windows Graphics Capture needs Windows 10 1903 and draws a yellow border round the window on Windows 10.
- **`client_area` is on**, OBS's default: the window's content without its title bar and borders.
- **Whether it has a picture is its width**, as for the game capture: `obs_source_get_width` is zero while the capture has no window. The recorder also treats a minimised window as no picture without asking OBS, because OBS may keep the last frame of one.
- **A menu or a dialog is a window of its own** and is not in the picture. That is how Windows Graphics Capture works, not a choice.
- **The windows that are open** come from `recorder_core::platform::open_windows`: visible, titled, with no owner, not tool windows and not cloaked, which is the list Alt+Tab shows. A dialog in front counts as its owner being in front. A Store app's window belongs to `ApplicationFrameHost.exe`, so that is the exe it is chosen and matched by, and all Store apps look like one app.
- **The game capture is not used while apps are chosen.** A game to be recorded this way is chosen like any other app, and is then captured as a window.

## Sound

The rules are in `crates/recorder/src/sound.rs` and have no OBS in them; `capture_sound.rs` builds what they ask for. All **read** from OBS 32.1.0's source (`plugins/win-wasapi/win-wasapi.cpp`, `libobs/util/windows/window-helpers.c`, `plugins/obs-filters`, `plugins/obs-outputs/mp4-mux.c`) and the bindings' source. **None of it has made a sound.**

- **Three sources.** `wasapi_output_capture` is everything an output device plays, and `wasapi_input_capture` a recording device; both take `device_id`, where `default` follows Windows's default device. `wasapi_process_output_capture` is one app's sound, the whole process tree's. It is registered on every Windows, but Windows only gives it sound from Windows 10 2004 on.
- **An app is found through a window.** The app source takes `window` as `title:class:executable` and `priority`. With `priority` 2 (by executable) the title and class may be empty, so the recorder sends `::discord.exe`. OBS looks for a top-level window of that exe that is visible and is neither a tool window nor a child, takes the process that owns it, and captures that process and its children. **An app with no such window cannot be captured**: Discord or Spotify closed to the tray, a service that plays sound. OBS keeps looking by itself every few seconds and says nothing when it does not find one.
- **So the recorder looks first.** It does not ask OBS whether an app capture works, because OBS has no answer to give. Every 2 s it lists the apps with a sound session on the default output device and the apps with a window OBS would accept (`recorder_core::platform`), and treats an app that plays sound and has no such window as a capture that failed. That is what makes all-PC sound stand in.
- **Mixes are tracks.** `obs_source_set_audio_mixers` takes a bit for each of OBS's six mixes, and a sound encoder reads one mix. The recorder sends every capture to mix 0 and a row's captures to the row's own mix as well. A recording gets one AAC encoder per track, made for that start, reading mix n at output slot n, with slots filled from 0 without a gap.
- **Track names are encoder names.** OBS's MP4 writer puts each sound encoder's name into its track as a `name` entry in the track's user data. The recorder names each encoder after its track ("Full mix", then the rows' names). Whether a given player shows that entry as the track's title is not known.
- **The number of tracks is fixed at the start** of a recording, with their names. A row added, removed or renamed while one runs is heard in the full mix at once and gets its track in the next recording.
- **Level and mute** are `obs_source_set_volume`, a multiplier where 1.0 is the sound as it is (200% is 2.0, about 6 dB louder), and `obs_source_set_muted`. Both take effect on a running recording.
- **Filters come from `obs-filters`**, which therefore ships: `limiter_filter` with `threshold` in dB (the recorder sets -1), and `noise_suppress_filter_v2` (falling back to `noise_suppress_filter`) with `method` = `rnnoise`. RNNoise and SpeexDSP are built into the module. A source goes on without a filter OBS does not have; the log says so. A filter is put on when its source is made, so flipping the noise switch makes the microphone's source again, which is a gap of a moment in the microphone.
- **Not relied on**: OBS's own device lists. The recording devices, the default one and whether one is a Bluetooth hands-free device (driver family `BTHHFENUM`) come from Windows directly.

### What the owner's check (#90) must show

Record a match with Discord in a call and a browser playing, then open the file in a player that lists tracks (`ffprobe -show_streams` prints each sound track with its tags).

1. **Five sound tracks** with the default rows, track 1 the full mix. The names "Full mix", "Microphone", "Game", "Voice chat", "Other sounds" are in the file. If a player shows no names, read `ffprobe`'s output and note which tag carries them, or that none does.
2. **Each track holds its row only**: the game on track 3 and not on 4 or 5, Discord on track 4, the browser on track 5, the microphone on track 2. Track 1 has all of them, each once: no echo or doubling of any sound.
3. **The activity says what is captured**: `recorder process: info: capturing Game: deadlock.exe at 100%, to mixes 0b101` and its like for each app, within about 2 s of the app starting to play.
4. **Discord closed to the tray** while in a call: within 2 s the activity says `cannot capture the sound of ["discord.exe"] by itself: all PC sound stands in`. The call is still on track 1, track 4 is silent, and nothing is doubled. Opening Discord's window again brings `every app's sound is captured by itself again` at the next retry.
5. **The same with a row muted** (mute Other sounds, then close Discord to the tray): the activity says all PC sound may not stand in, and the call is missing from the recording until Discord's window is back. The browser is not in the recording at all.
6. **A level or a mute changed while recording** is heard from that moment in the one file, on the full mix and on the row's track. The recording does not restart.
7. **The limiter**: something loud at a row level of 200% does not clip. **The noise switch**: a fan or keyboard is quieter on the microphone track with it on, and `noise_suppress_filter_v2` is not reported missing in the activity.
8. **A Bluetooth headset as the default microphone**, with another microphone plugged in: the activity names the other microphone's device id in `capturing Microphone`, and the headset's sound does not drop to phone quality when a recording starts. With the headset as the only microphone it is used.
9. **An added app** gets its own row and track, and its sound leaves Other sounds. **An added device** is recorded.

## Video encoders

Read from OBS 32.1.0's source (`plugins/obs-nvenc`, `plugins/obs-ffmpeg/texture-amf.cpp`, `plugins/obs-qsv11`, `plugins/obs-x264`) on 2026-12-10. **None of it has met a real card.** `crates/recorder/src/encoder.rs` holds the names; `recorder_core::encoders` tells an encoder's card and codec from its id.

| Card      | H.264                | HEVC                 | AV1                 |
| --------- | -------------------- | -------------------- | ------------------- |
| NVIDIA    | `obs_nvenc_h264_tex` | `obs_nvenc_hevc_tex` | `obs_nvenc_av1_tex` |
| AMD       | `h264_texture_amf`   | `h265_texture_amf`   | `av1_texture_amf`   |
| Intel     | `obs_qsv11_v2`       | `obs_qsv11_hevc`     | `obs_qsv11_av1`     |
| Processor | `obs_x264`           | not used             | not used            |

- **Not used**: each maker's fallback that takes frames from memory (`obs_nvenc_*_soft`, `*_fallback_amf`, `obs_qsv11_*soft*`), which OBS marks internal, the old `obs_qsv11`, and OBS's processor encoders for AV1 (`ffmpeg_svt_av1`, `ffmpeg_aom_av1`).
- **Every encoder is asked for a quality under a top bitrate**, in its maker's way:

| Card      | `rate_control` | The quality's name | The top bitrate's name                   | B-frames  |
| --------- | -------------- | ------------------ | ---------------------------------------- | --------- |
| NVIDIA    | `CQVBR`        | `target_quality`   | `max_bitrate`                            | `bf`      |
| AMD       | `QVBR`         | `cqp`              | none: OBS sets no peak in this mode      | `bf`      |
| Intel     | `ICQ`          | `icq_quality`      | none: the mode has none                  | `bframes` |
| Processor | `VBR`          | `crf`              | `bitrate` (x264's "VBR" is a capped CRF) | `bf`      |

- **`bitrate` is set on all four** to the top bitrate. NVIDIA ignores it under `CQVBR` (OBS sets the average to 0), and AMD and Intel ignore it in their quality modes. It is what an encoder falls back on if it refuses the rate control.
- **NVIDIA**: `preset` = `p5`, `multipass` = `disabled`, `lookahead` = `false`. OBS turns look-ahead on when the setting says so **or the preset's own configuration has it**, which is the case for `p6` and `p7`; so those two are never used. OBS's default for `lookahead` is whatever the card supports, so it is always set.
- **AMD**: `pre_analysis` = `false`. `cqp` is passed to AMF as the QVBR quality level; for AV1 OBS divides it by 4. **Which way AMF's quality level runs was not confirmed**: the app sends the same number as to the others, where lower is sharper.
- **Intel**: OBS stores bitrates as 16-bit numbers of kilobits, so the recorder never sends more than 65,000. `ICQ` is not offered before Haswell; the schema then refuses it and the encoder stays on its default (`CBR` at `bitrate`). In `CBR` and `VBR` OBS's default latency (`normal`) turns Intel's look-ahead on; `ICQ` does not.
- **B-frames**: an encoder without the setting (AMD's AV1) gets it reported in the log as a name it does not have, and both of its attempts are then the same.
- **Two quality scales.** OBS lets NVIDIA's `target_quality` and the `cqp` settings run from 1 to 63 for AV1 and 1 to 51 for H.264 and HEVC; Intel's `icq_quality` and x264's `crf` stop at 51 for every codec. The levels' quality values (22 to 34) and Custom's (12 to 45) are on AV1's scale, as the reference's table is for AV1. For an encoder that counts to 51 the recorder sends the value × 51 ÷ 63, rounded: Balanced's 30 is 24 for H.264. **This conversion is the project's own reading**, not something the reference states; a recorded match shows whether it lands where the comparison did.
- **Lighter settings**, for a game that makes recording fall behind (#85): the encoder's own speed setting, one notch or more towards less work. Names and values **read** from OBS 32.1.0's source on 2026-12-11 (`nvenc-properties.c`, `texture-amf.cpp`, `obs-qsv11.c`, `obs-x264.c`), none tried on a card. `encoder::lighter` holds them.

| Card      | Setting        | Usual                  | Lighter     |
| --------- | -------------- | ---------------------- | ----------- |
| NVIDIA    | `preset`       | `p5`                   | `p3`        |
| AMD       | `preset`       | `quality` (OBS's own)  | `speed`     |
| Intel     | `target_usage` | `TU4` (OBS's own)      | `TU7`       |
| Processor | `preset`       | `veryfast` (OBS's own) | `superfast` |

## Frame counters

What the app watches to tell that a game makes recording fall behind (`recorder_core::lighter`). They are the numbers OBS Studio's Stats window shows. The bindings' `status_snapshot` has none of them (its dropped frames are a stream's network drops), so `capture.rs` reads the raw calls through `libobs_wrapper::sys`. **None has been read from a real engine.**

| Count      | Call                                               | What OBS counts                                                                 |
| ---------- | -------------------------------------------------- | ------------------------------------------------------------------------------- |
| `rendered` | `obs_get_total_frames()`                           | pictures its drawing thread was due to draw                                     |
| `lagged`   | `obs_get_lagged_frames()`                          | those it did not draw in time ("frames missed due to rendering lag")            |
| `encoded`  | `video_output_get_total_frames(obs_get_video())`   | pictures due to go to the encoders                                              |
| `skipped`  | `video_output_get_skipped_frames(obs_get_video())` | those the encoders were too slow to take ("skipped frames due to encoding lag") |

- All four are OBS's own, not one output's, and are kept in atomics, so they are read from the recorder process's own thread.
- They start from nothing when OBS's video is reset (a new size or frame rate, a rebuild). The app only ever uses how much they grew between two readings, and starts its watch over when one goes down.
- They are sent as the `frame_counts` event after each `progress` while a recording runs.
- A game that takes the whole graphics card shows as `lagged`; an encoder that cannot keep up shows as `skipped`. Whether the two stay near zero in a game that runs well is what a real match must show before the tenth that counts as falling behind can be trusted.

## Screenshots

- **A screenshot is one source drawn once more, by itself.** OBS Studio's own screenshot does the same (`ScreenshotObj` in its frontend): inside OBS's graphics context (`obs_enter_graphics`), a render target of the source's own size (`gs_texrender_create`, `gs_texrender_begin`), the source drawn into it (`obs_source_video_render` between `obs_source_inc_showing` and `obs_source_dec_showing`), the result copied to a surface the processor can read (`gs_stage_texture`) and read there (`gs_stagesurface_map`). OBS Studio spreads these over three of its ticks; the recorder does them in one call and relies on the map waiting for the graphics card to finish the copy, as Direct3D 11 does.
- **The source is whichever gives the picture**: the game capture while it has the game, the app capture while it has a window, or else the screen capture. Its size is what `obs_source_get_width` and `obs_source_get_height` report, so a game drawn smaller than the screen is saved at the game's size, not stretched as it is in a recording. A source with no size has no picture and the screenshot fails.
- **Nothing about the scene changes.** No scene item is shown, hidden or aimed, and no output or encoder is involved, so a screenshot works while nothing records and never makes the game capture attach.
- **The pixels** are asked for as `GS_RGBA`, four bytes a pixel. The fourth byte is dropped: a game's own alpha is not meaningful. The PNG is written with the `png` crate (0.18) at its fastest compression.
- **HDR is not handled.** A source in an HDR colour space is drawn into an ordinary 8-bit target as it comes. OBS Studio writes a JPEG XR in that case.
- **The shutter sound** is played by the app, not the recorder process. It stays out of recordings because sound is captured app by app and the app's own programs are left out (see Sound). While all PC sound stands in, the recorder process says so in its answer (`silent`) and the app plays nothing.

### What the owner's check (#90) must show

1. **Alt+F12 over the desktop**, nothing recording: a PNG of the whole screen appears in the recordings folder within a second, at `Desktop\\Desktop <date> <time>.png`, and the click is heard.
2. **Alt+F12 in a game the game capture has**: the PNG is in the game's folder and named as its recordings are, shows the game alone (no other window over it), has the cursor only if the game draws one, and is the game's size when the game runs smaller than the screen.
3. **In a game the game capture does not have** (given up, or not in front): the PNG is of the screen. The activity never says the game capture is aimed because of a screenshot.
4. **During a recording**: the recording has no dropped second around the press, and the click is not in any of its sound tracks.
5. **With a chosen app in front**: the PNG is that window's content at the window's size.
6. **The colours** match what the screen showed: not washed out and not too dark, which would mean the sRGB handling differs from OBS Studio's.
7. **The tray's "Take a screenshot"** and the Status page's button do the same as the key.

## HDR recordings

Read from OBS 32.1.0's source (`libobs/obs.c`, `plugins/obs-nvenc/nvenc.c`, `plugins/obs-ffmpeg/texture-amf.cpp`, `plugins/obs-qsv11/obs-qsv11.c`, `plugins/win-capture/game-capture.c`, `plugins/obs-outputs/mp4-mux.c`) on 2026-12-11. **None of it has run on an HDR screen.**

- **HDR belongs to OBS's video, not to an encoder.** An HDR recording sets `obs_video_info` to `VIDEO_FORMAT_P010`, `VIDEO_CS_2100_PQ` and `VIDEO_RANGE_PARTIAL` through the same `reset_video` a change of size uses, so it only happens between recordings. A normal recording sets `VIDEO_FORMAT_NV12` and `VIDEO_CS_709` again. `crates/recorder/src/encoder.rs` (`Picture`) holds the choice; `capture.rs` (`Obs::set_video`) applies it.
- **The two brightness levels** are set with `obs_set_video_levels(sdr_white, hdr_peak)`, which the bindings call only when OBS starts, so the recorder calls it after each reset to HDR. Normal white is what Windows draws it at on the HDR screen ("SDR content brightness": `DISPLAYCONFIG_SDR_WHITE_LEVEL`, in thousandths of 80 nits), read by `recorder_core::platform::main_screen_hdr`. It is where OBS puts whatever is not HDR itself: the desktop, a game that does not use HDR. The peak is 1000 nits (`encoder::HDR_PEAK_NITS`), OBS's own default.
- **The file says it is HDR10.** For a PQ video `mp4_output` writes a `colr` box with BT.2020 and PQ, and `clli` and `mdcv` boxes from the peak level. FFmpeg then reports the transfer curve `smpte2084`, which is how the app recognises an HDR recording (`docs/apis/ffmpeg.md`).
- **Encoders go by the picture's format.** With P010 active NVIDIA's HEVC forces the Main 10 profile, AMD's HEVC and every AV1 encoder encode ten bits, and Intel's HEVC forces Main 10. The recorder names `profile` = `main10` for NVIDIA's and Intel's HEVC so OBS does not warn. NVIDIA refuses with "10bitUnsupported" on a card that cannot encode ten bits, and Intel's H.264 refuses P010; either makes the start fail, and the plan's next attempt is the same encoder without HDR.
- **H.264 is never asked for HDR.** The plan gives it no HDR attempt (`recorder_core::encoders`), and `encoder::records_hdr` ignores one that names it.
- **The screen capture** reads an HDR screen as HDR by itself, with either method.
- **The game capture** reads a game that draws in sixteen bits (scRGB) rightly by itself. A game that draws in ten bits (`R10G10B10A2`) is taken for normal brightness unless the capture's `rgb10a2_space` is `2100pq`; the recorder sets that while OBS's video is HDR and `srgb` otherwise. **A game that draws ten bits without HDR on an HDR screen would then be read wrongly**; none is known, and only a real game can show it.
- **The look at the recorded picture** (`Looker`) reads P010's first plane: two bytes a pixel, the ten bits at the top, so the high byte is the pixel on the eight-bit scale. Black is 16 on both. A dim HDR picture is "lit" at a lower real brightness than a normal one, because PQ gives dark tones more of the scale; that only makes a black picture harder to claim.

### What the owner's check (#90) must show for HDR

On a PC with an HDR screen, HEVC or AV1 chosen and HDR on:

1. **Windows HDR on**: the activity says `recording at W×H, N frames a second, in HDR10`, `HDR10: normal white at N nits`, and `the recording is HDR10`. The file is ten-bit HEVC or AV1 and a player on the HDR screen shows it as bright as the game was (`ffprobe` says `yuv420p10le`, `bt2020nc`, `smpte2084`).
2. **The normal-white number** is the "SDR content brightness" slider's: at its lowest 80, at its highest 480. The desktop in an HDR recording is as bright as on the screen, not dimmer or blown out.
3. **Windows HDR off** (same settings): the recording is a normal eight-bit one and the Status page says the screen is not in Windows HDR. This proves `main_screen_hdr` reads the real screen.
4. **H.264 chosen**: the recording is normal and the Status page and the Quality page say H.264 cannot hold HDR.
5. **A normal recording after an HDR one**, and the other way round, with the app left running: each file is what was asked for. This is `reset_video` changing the format with encoders already made.
6. **An HDR game through the game capture** (not the screen): its colours and brightness match the game. Washed out means `rgb10a2_space` is wrong for that game.
7. **A black-picture check still works in HDR**: nothing in the activity says `frames cannot be looked at`.

## Instant replay: the replay buffer

Read from OBS 32.1.0's source (`plugins/obs-ffmpeg/obs-ffmpeg-mux.c`, the output with the id `replay_buffer`) and libobs-wrapper 10.0.2's `ObsReplayBufferOutputRef` on 2026-12-10. **None of it has run.** The code is `crates/recorder/src/capture.rs`.

- **What it is**: an output that takes encoded packets and keeps them in memory, dropping the oldest once it holds more than `max_time_sec` seconds or `max_size_mb` megabytes. Both are read when the output starts, so another length means stopping and starting it, which empties it.
- **One encode**: a replay buffer is attached to the same video encoder object as the pipeline's file writer (`mp4_output`). OBS runs an encoder once for all the outputs that hold it, so a recording started while instant replay is kept, and the other way round, costs no second encode. The one that starts second takes the encoder as it is: its settings, and OBS's picture size and frame rate, cannot change while an output is active.
- **Sound**: each output gets its own sound encoders, one per sound track (`Obs::set_tracks`), made when it starts. The replay buffer's flags include multi-track.
- **Saving**: the output's `save` procedure, called through the wrapper's `save_buffer_with_timeout`, which blocks until the output's `saved` signal; the recorder calls it on a thread. The file is written by `obs-ffmpeg-mux.exe`, which must be in the OBS runtime beside the exe, without encoding again. It starts at the oldest keyframe kept, so a clip can be a little longer than asked.
- **The file's name** is read from the output's settings at each save: `directory`, `format`, `extension` and `allow_spaces`. `format` is a date pattern in which `%` starts a specifier, so a literal `%` in a name is sent as `%%`. The muxer picks the container from the extension, which is why the working name ends in `.mp4`.
- **No word on failure**: OBS sends `saved` only for a file it wrote. A save that fails gives nothing, so the recorder waits (`CLIP_WITHIN`) and then says it failed.
- **Paused**: the flags include `OBS_OUTPUT_CAN_PAUSE`, and pausing the recording pauses the encoder the two share. A save asked for while the encoder is paused is dropped by OBS without a word; the recorder refuses it itself.
- **The shorter save** is a second replay buffer on the same video encoder, with its own length. It costs its length again in memory and no encode.
- **Progress**: `total_output_frames` of the replay buffer, as for a recording.

## What a first run must show

CI's `recorder` job runs `crates/recorder/tests/record.rs` on a Windows runner and puts each step's outcome in the job summary. No step can fail the job yet.

1. **OBS's engine comes up**: the process answers `ready`. If it does not, the reason is in the `engine_failed` event the test prints. A runner has no graphics card, so Direct3D 11 may refuse.
2. **Three seconds become a normal MP4**: one video track, five sound tracks (the full mix and the four standard sound rows), a picture size, a stated length of 2 to 6 s, and no fragments at the top level. On a runner the encoder should be `obs_x264`. A runner has no sound device; the tracks are written all the same, and the log may say OBS would not capture the microphone.
3. **A recorder process killed while recording** leaves a file whose header and tracks can still be read.

4. **A followed game that is not in front is recorded from the screen**: the process answers a `follow` with a `capture` event. This proves OBS made the game capture and that the engine gets its ticks. It does not attach to anything.

If step 2 or 3 fails on `fragmented`, OBS's hybrid MP4 does not look the way `recorder_core::mp4` expects, and that module's test files need correcting from a real file.

## Instant replay on disk: the ring's output

Read from OBS 32.1.0's source (`libobs/obs-output.c`, `libobs/obs-output.h`) and the `libobs` 6.0.1 bindings on 2026-12-11. **None of it has run.** The code is `crates/recorder/src/ring_output.rs`; what the ring file is, is in `docs/apis/replay-ring.md`.

- **An output of the project's own.** `obs_register_output_s` takes an `obs_output_info` and copies it; `get_name`, `create`, `destroy`, `start`, `stop` and, for an encoded output, `encoded_packet` are required. The id is `recorder_ring_output`, with the flags `OBS_OUTPUT_AV | OBS_OUTPUT_ENCODED | OBS_OUTPUT_MULTI_TRACK`, the same as the replay buffer's. It is registered once, on OBS's thread, the first time a ring is asked for. The bindings' `ObsOutputRef` then makes and starts it by id like any other output.
- **Starting**: `start` calls `obs_output_can_begin_data_capture`, then `obs_output_initialize_encoders`, reads each encoder's codec (`obs_encoder_get_codec`), header (`obs_encoder_get_extra_data`) and size, makes the ring, and calls `obs_output_begin_data_capture`. Returning `false` fails `obs_output_start`. A ring that cannot be made is told apart from an encoder that cannot start by a reason kept beside the output.
- **Packets**: for an output with both video and sound OBS interleaves the packets by decoding time and offsets their times to start together before calling `encoded_packet`. A packet's `pts` and `dts` are in `timebase_num / timebase_den` seconds; `type` says picture or sound, `track_idx` which sound track, `keyframe` whether a picture stands by itself. The data must be copied before the callback returns. The callback runs on the encoder's thread, so it only copies and hands over.
- **Stopping**: `stop` calls `obs_output_end_data_capture`, which raises the output's `stop` signal.
- **One encode**: as for the replay buffer, the output holds the pipeline's video encoder, so a recording beside it costs no second encode.

## Not known yet

- Whether a replay buffer and `mp4_output` on one video encoder really share the encode, start and stop independently, and leave the other untouched. Whether `total_output_frames` grows on a replay buffer.
- How long a save of five minutes takes, whether the clip plays, and whether `obs-ffmpeg-mux.exe` is among the files the build script places.
- How much memory instant replay really takes at each level, against the cap the app sends.
- Everything about the ring's output: that OBS accepts the registration and starts it, that the packets arrive as described, that hardware encoders give their header before the first packet (`obs_encoder_get_extra_data` after `obs_output_initialize_encoders`), that H.264, HEVC and AV1 packets written as they are make a clip that plays, and that it shares the encode with a recording.
- Whether `total_output_frames` grows as described above on `mp4_output`.
- Whether a paused and resumed recording plays back without a jump in its sound, and what length the file states.
- How long a real stop takes. The app waits 40 s for the answer, then ends the recorder process and keeps the fragments.
- Whether GitHub's Windows runner can start Direct3D 11 for OBS, record its desktop, or encode.
- Whether the setting names and values under "Video encoders" are accepted by real encoders. The recorder's log says for each: `<encoder>: <name> = <value>` when taken, `has no setting` or `refused` when not.
- What a quality level averages in real play. The top bitrate is a ceiling; the comparison's 16 Mbps at 1080p60 should fall under Balanced's 24 Mbps, and only a recorded match can say where.
- Whether `reset_video` to a smaller output size or another frame rate between recordings works with the scene and the encoders already made.
- How long OBS takes to come up on a real PC. The app waits 30 s.
- Whether the frame counters under "Frame counters" read as described, and whether each lighter setting under "Video encoders" is taken (the log says `<encoder>: preset = "p3"` or `refused`).
- Everything under "HDR recordings": whether OBS's video resets to P010 and back between recordings, whether each maker's encoder takes it, and what the file's boxes say.
- Whether the game capture attaches to a real game from the recorder process, and how long that takes. A try is 7 s.
- Whether a look gets a frame. If three in a row get none the recorder stops looking and says so in its log; a black picture then goes unnoticed.
- Whether duplication gives a picture once the process is made DPI aware after OBS's video is set up. If it is black the rules change to Windows Graphics Capture after about 8 s.
- Whether the picture is the right size when a game runs at another size than the screen.
- Whether a rebuild as described above gives a working encoder after a stall, and whether `reset_video` is refused for any reason other than an active output.
- Whether the device-loss line appears when a driver is restarted (Win+Ctrl+Shift+B) or updated while OBS's engine runs, and whether an encoder survives it. The app replaces the recorder process 15 s later either way.
- Real capture, on any card: #77.
- Whether the window capture reports a width of zero when its window closes, how soon it has a picture after it is aimed (the screen stands in after 2 s), and what it gives for a minimised window: #90.
- Everything under Sound: #90. In particular whether a sound source in the scene with mix 0 switched off really stays out of track 1, whether six sound encoders on `mp4_output` start, and whether an output keeps working when a later recording has fewer tracks than an earlier one.
- Everything under Screenshots: #90. In particular whether drawing a source from the recorder's own thread inside `obs_enter_graphics` is as safe as from OBS's tick, whether the map waits for the copy (a black or stale PNG means it does not, and the three steps must then be spread over ticks as OBS Studio does), how long a 4K screenshot takes (the app gives up after 2 s), and what an HDR game gives.
